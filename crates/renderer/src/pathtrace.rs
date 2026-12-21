//! `RenderMode::PathTraced`: a path tracer on a wgpu compute shader. The scene the raster passes
//! would draw (`Renderer::build`) becomes two levels: one BLAS per distinct mesh, one TLAS over
//! every instance, rebuilt only when the geometry changes. On a device with ray queries
//! (`wgpu::Features::EXPERIMENTAL_RAY_QUERY`: RTX-class GPUs on Vulkan) they are hardware
//! acceleration structures traversed by the RT cores; elsewhere a BVH built on the CPU and walked
//! in the shader. Each `render` call adds samples per pixel to an accumulation buffer, which restarts
//! whenever the camera, the scene, the lights or the options change, and goes out through the
//! normal bloom + tone map. See `shaders/pathtrace.wgsl` for the light transport.

use super::*;
use crate::bvh::{self, Aabb};
use std::collections::HashMap;

/// Colour a ray that leaves the scene on the first bounce sees: the raster clear colour.
const BACKGROUND: [f32; 3] = [0.06, 0.065, 0.08];
/// Triangles per BLAS leaf and instances per TLAS leaf.
const BLAS_LEAF: usize = 4;
const TLAS_LEAF: usize = 2;
/// Words per LED screen in the `screens` buffer; keep in sync with `SCREEN_WORDS` in pathtrace.wgsl.
const SCREEN_WORDS: usize = 20;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PtParams {
    inv_view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
    size: [u32; 4],
    counts: [u32; 4],
    atmos: [f32; 4],
    misc: [f32; 4],
    /// x = denoise the resolve, y = exposure bits.
    denoise: [u32; 4],
    prev_view_proj: [[f32; 4]; 4],
    prev_eye: [f32; 4],
    /// History written by this dispatch, drop every history, longest history.
    hist: [u32; 4],
}

/// Longest history (samples) a pixel keeps while the camera moves: long enough to look clean,
/// short enough that what the reprojection gets wrong (reflections, haze seen from a new angle)
/// fades in a fraction of a second.
const MOVING_HISTORY: u32 = 24;
/// À-trous denoiser passes (holes 1, 2, 4, … px) and the uniform stride between their parameters.
const ATROUS_PASSES: u32 = 5;
const ATROUS_STRIDE: u64 = 256;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PtInstance {
    w2o: [[f32; 4]; 4],
    o2w: [[f32; 4]; 4],
    color: [f32; 4],
    /// BLAS root node, kind, screen index, casts shadows.
    info: [u32; 4],
}

/// A mesh's own BVH: node and leaf indices are local, shifted when it is placed in the shared buffers.
struct Blas {
    nodes: Vec<bvh::Node>,
    /// Per triangle in leaf order: three positions then three normals.
    tris: Vec<[f32; 4]>,
    count: u32,
}

struct Screen<'a> {
    face: Mat4,
    px: u32,
    py: u32,
    pixels: Option<&'a [u8]>,
}

/// Hardware acceleration structures: a BLAS per mesh and the TLAS.
struct HwScene {
    blas: HashMap<String, wgpu::Blas>,
    tlas: Option<wgpu::Tlas>,
}

pub(crate) struct PathState {
    /// Some: rays are traced by the GPU's ray tracing hardware.
    hw: Option<HwScene>,
    pipeline: wgpu::ComputePipeline,
    atrous_pipeline: wgpu::ComputePipeline,
    atrous_params: wgpu::Buffer,
    layout2: wgpu::BindGroupLayout,
    /// Two halves of the denoiser's ping-pong: squashed colour + variance per pixel.
    filt: wgpu::Buffer,
    resolve_pipeline: wgpu::RenderPipeline,
    layout0: wgpu::BindGroupLayout,
    layout1: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    lights: wgpu::Buffer,
    profiles: wgpu::Buffer,
    nodes: wgpu::Buffer,
    tris: wgpu::Buffer,
    insts: wgpu::Buffer,
    screens: wgpu::Buffer,
    accum: wgpu::Buffer,
    /// First-hit normal and distance per pixel, for the denoiser.
    guide: wgpu::Buffer,
    blas: HashMap<String, Blas>,
    /// Hash of what the triangles and instances were built from (None: nothing built yet).
    geometry: Option<u64>,
    /// Bind groups of the tracing pass and of each denoiser pass, until a buffer they bind changes.
    groups: Option<(wgpu::BindGroup, wgpu::BindGroup, Vec<wgpu::BindGroup>)>,
    screen_hash: u64,
    /// Everything but the camera that restarts the accumulation.
    key: u64,
    /// Samples since the accumulation restarted or the camera last moved.
    samples: u32,
    /// Dispatches ever: the random seed, so a restart does not repeat the same noise.
    frame: u32,
    /// History written last (0/1), and the camera that frame saw.
    cur: u32,
    prev_vp: Mat4,
    prev_eye: Vec3,
    size: (u32, u32),
    triangles: u64,
}

fn hash_bytes(mut h: u64, b: &[u8]) -> u64 {
    let (words, rest) = b.as_chunks::<8>();
    for w in words {
        h = (h.rotate_left(5) ^ u64::from_le_bytes(*w)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    for &x in rest {
        h = (h.rotate_left(5) ^ x as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    (h.rotate_left(5) ^ b.len() as u64).wrapping_mul(0x517c_c1b7_2722_0a95)
}

fn storage(device: &wgpu::Device, label: &str, size: u64, extra: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        // Room for one element of the widest binding (an instance, 160 bytes): bindings cannot be smaller.
        size: size.max(256),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | extra,
        mapped_at_creation: false,
    })
}

/// Writes `data` to `buf`, growing it when needed.
fn fit(device: &wgpu::Device, queue: &wgpu::Queue, buf: &mut wgpu::Buffer, data: &[u8]) {
    if (buf.size() as usize) < data.len() {
        *buf = storage(device, "path tracer", data.len().next_power_of_two() as u64, wgpu::BufferUsages::empty());
    }
    if !data.is_empty() {
        queue.write_buffer(buf, 0, data);
    }
}

/// The triangles of `m` in the order the traversal wants. Hardware builds its own BVH: then the
/// only node is the bounds, used to place the instances.
fn blas_of(m: &mesh::MeshData, hardware: bool) -> Blas {
    let v = |i: u32| m.vertices[i as usize];
    let p = |i: u32| Vec3::from_slice(&v(i)[..3]);
    let boxes: Vec<Aabb> = m
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| {
            let (a, b, c) = (p(t[0]), p(t[1]), p(t[2]));
            Aabb { lo: a.min(b).min(c), hi: a.max(b).max(c) }
        })
        .collect();
    let (nodes, order) = if hardware {
        let b = boxes.iter().fold(Aabb::EMPTY, |mut b, t| {
            b.grow(t);
            b
        });
        (vec![bvh::Node { lo: b.lo.to_array(), a: 0, hi: b.hi.to_array(), n: boxes.len() as u32 }], (0..boxes.len() as u32).collect())
    } else {
        bvh::build(&boxes, BLAS_LEAF)
    };
    let mut tris = Vec::with_capacity(order.len() * 6);
    for &t in &order {
        // The spare component of the positions carries the triangle's colour factor (0 = none).
        let c = m.colors.get(t as usize).copied().unwrap_or_default();
        let t = &m.indices[t as usize * 3..][..3];
        tris.extend(t.iter().zip(c).map(|(&i, c)| [v(i)[0], v(i)[1], v(i)[2], c]));
        tris.extend(t.iter().map(|&i| [v(i)[3], v(i)[4], v(i)[5], 0.0]));
    }
    Blas { nodes, tris, count: order.len() as u32 }
}

/// Unit quad in z = 0 facing +Z: the LED screen face.
fn quad() -> mesh::MeshData {
    let v = |x: f32, y: f32| [x, y, 0.0, 0.0, 0.0, 1.0];
    mesh::MeshData {
        vertices: vec![v(-0.5, -0.5), v(0.5, -0.5), v(0.5, 0.5), v(-0.5, 0.5)],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    }
}

fn mesh_for(key: &str, scene: &Scene) -> mesh::MeshData {
    match key {
        "cube" => mesh::cube(),
        "cylinder" => mesh::cylinder(24),
        "quad" => quad(),
        _ => match key.strip_prefix("family:").and_then(|i| i.parse().ok()) {
            Some(i) => mesh::from_model(gnom3d_core::families::mesh(i)),
            None => mesh::from_model(&scene.assets[key]),
        },
    }
}

fn screen_words(screens: &[Screen]) -> Vec<u32> {
    let mut words = vec![0u32; screens.len() * SCREEN_WORDS];
    let mut data: Vec<u32> = Vec::new();
    for (k, s) in screens.iter().enumerate() {
        let at = k * SCREEN_WORDS;
        for (i, f) in s.face.to_cols_array().iter().enumerate() {
            words[at + i] = f.to_bits();
        }
        (words[at + 16], words[at + 17], words[at + 18]) = (s.px, s.py, (screens.len() * SCREEN_WORDS + data.len()) as u32);
        match s.pixels {
            Some(p) => data.extend(p.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c))),
            None => data.extend(std::iter::repeat_n(0xff00_0000, s.px as usize * s.py as usize)),
        }
    }
    words.extend(data);
    words
}

impl PathState {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, hardware: bool) -> Self {
        let hardware = hardware && device.features().contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY);
        let (enable, traversal) = if hardware {
            ("enable wgpu_ray_query;\n", include_str!("../../../shaders/pathtrace_hw.wgsl"))
        } else {
            ("", include_str!("../../../shaders/pathtrace_sw.wgsl"))
        };
        let source = format!(
            "{enable}{}\n{}\n{traversal}",
            include_str!("../../../shaders/common.wgsl"),
            include_str!("../../../shaders/pathtrace.wgsl")
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pathtrace.wgsl"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None };
        let ro = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let rw = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: false },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let (cs, cs_fs) = (wgpu::ShaderStages::COMPUTE, wgpu::ShaderStages::COMPUTE | wgpu::ShaderStages::FRAGMENT);
        // Same binding numbers as common.wgsl's group 0, restricted to what the path tracer reads.
        let layout0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("path lights"),
            entries: &[
                entry(1, cs, ro),
                entry(5, cs, ro),
                entry(
                    6,
                    cs,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                ),
                entry(7, cs, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            ],
        });
        let uniform = wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None };
        // Binding 1 = software BVH nodes, 7 = hardware acceleration structure.
        let traversal =
            if hardware { entry(7, cs, wgpu::BindingType::AccelerationStructure { vertex_return: false }) } else { entry(1, cs, ro) };
        let layout1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("path scene"),
            entries: &[
                entry(0, cs_fs, uniform),
                traversal,
                entry(2, cs, ro),
                entry(3, cs, ro),
                entry(4, cs_fs, rw),
                entry(5, cs, ro),
                entry(6, cs_fs, rw),
            ],
        });
        // The denoiser's own group (the tracing pass is at the 8 storage buffers WebGPU allows).
        let layout2 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("path denoise pass"),
            entries: &[
                entry(
                    0,
                    cs,
                    wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                ),
                entry(1, cs_fs, rw),
            ],
        });
        let atrous_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("path denoise passes"),
            size: ATROUS_STRIDE * ATROUS_PASSES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // Hole size, source and destination of each pass never change.
        let mut passes = vec![0u8; (ATROUS_STRIDE * ATROUS_PASSES as u64) as usize];
        for k in 0..ATROUS_PASSES {
            let src = if k == 0 { 0 } else { 2 - (k % 2) };
            let at = (ATROUS_STRIDE * k as u64) as usize;
            passes[at..at + 16].copy_from_slice(bytemuck::cast_slice(&[1u32 << k, src, 1 + (k % 2), 0]));
        }
        queue.write_buffer(&atrous_params, 0, &passes);

        let layout = |groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: groups, immediate_size: 0 })
        };
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("path trace"),
            layout: Some(&layout(&[Some(&layout0), Some(&layout1)])),
            module: &module,
            entry_point: Some("cs_main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let atrous_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("path denoise"),
            layout: Some(&layout(&[None, Some(&layout1), Some(&layout2)])),
            module: &module,
            entry_point: Some("cs_atrous"),
            compilation_options: Default::default(),
            cache: None,
        });
        let resolve_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("path resolve"),
            layout: Some(&layout(&[None, Some(&layout1), Some(&layout2)])),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_resolve"),
                compilation_options: Default::default(),
                targets: &[Some(HDR_FORMAT.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self {
            hw: hardware.then(|| HwScene { blas: HashMap::new(), tlas: None }),
            pipeline,
            atrous_pipeline,
            atrous_params,
            layout2,
            filt: storage(device, "path denoise", 16, wgpu::BufferUsages::empty()),
            resolve_pipeline,
            layout0,
            layout1,
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("path params"),
                size: std::mem::size_of::<PtParams>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            lights: storage(device, "path lights", 16, wgpu::BufferUsages::empty()),
            profiles: storage(device, "path profiles", 16, wgpu::BufferUsages::empty()),
            nodes: storage(device, "path nodes", 16, wgpu::BufferUsages::empty()),
            tris: storage(device, "path triangles", 16, wgpu::BufferUsages::empty()),
            insts: storage(device, "path instances", 16, wgpu::BufferUsages::empty()),
            screens: storage(device, "path screens", 16, wgpu::BufferUsages::empty()),
            accum: storage(device, "path accumulation", 16, wgpu::BufferUsages::empty()),
            guide: storage(device, "path guide", 16, wgpu::BufferUsages::empty()),
            blas: HashMap::new(),
            geometry: None,
            groups: None,
            screen_hash: 0,
            key: 0,
            samples: 0,
            frame: 0,
            cur: 0,
            prev_vp: Mat4::IDENTITY,
            prev_eye: Vec3::ZERO,
            size: (0, 0),
            triangles: 0,
        }
    }
}

impl Renderer {
    /// Whether path tracing runs on the GPU's ray tracing hardware (false before the first
    /// path-traced frame, or on a GPU without ray queries).
    pub fn path_hardware_active(&self) -> bool {
        self.path.as_ref().is_some_and(|p| p.hw.is_some())
    }

    /// Frees the per-pixel histories and the acceleration structures when another mode is shown
    /// (hundreds of MB at 1080p); the compiled pipelines stay, so coming back starts at once.
    pub(crate) fn release_path_buffers(&mut self) {
        let Some(st) = self.path.as_mut() else { return };
        if st.geometry.is_none() && st.size == (0, 0) {
            return;
        }
        let small = |label| storage(&self.device, label, 16, wgpu::BufferUsages::empty());
        (st.accum, st.guide, st.filt) = (small("path accumulation"), small("path guide"), small("path denoise"));
        (st.tris, st.insts, st.nodes, st.screens) =
            (small("path triangles"), small("path instances"), small("path nodes"), small("path screens"));
        if let Some(hw) = st.hw.as_mut() {
            hw.blas.clear();
            hw.tlas = None;
        }
        st.blas.clear();
        (st.size, st.geometry, st.groups, st.key, st.samples, st.screen_hash) = ((0, 0), None, None, 0, 0, 0);
    }

    /// Adds `opts.path_spp` samples per pixel to the accumulation (nothing once it holds
    /// `opts.path_max_samples`) and tone maps it into the output. Called by `render` after `build`.
    pub(crate) fn render_path_traced(&mut self, scene: &Scene, camera: &Camera, opts: &RenderOptions, (w, h): (u32, u32)) -> FrameStats {
        let mut st = self.path.take().unwrap_or_else(|| PathState::new(&self.device, &self.queue, self.path_hardware));
        let (device, queue) = (&self.device, &self.queue);

        // LED screens: the same faces `build` draws, read from the scene so the pixels can be hashed.
        let worlds = scene.world_transforms();
        let screens: Vec<Screen> = scene
            .objects
            .iter()
            .filter(|o| o.visible)
            .filter_map(|o| match &o.kind {
                gnom3d_core::ObjectKind::LedScreen { width, height, pixels_x, pixels_y, pixels, .. } if *pixels_x > 0 && *pixels_y > 0 => {
                    let world = worlds.get(&o.id).copied().unwrap_or(o.transform).matrix();
                    let face = world * Mat4::from_translation(Vec3::Z * 0.003) * Mat4::from_scale(Vec3::new(*width, *height, 1.0));
                    let (px, py) = (*pixels_x as u32, *pixels_y as u32);
                    Some(Screen { face, px, py, pixels: (pixels.len() == px as usize * py as usize * 4).then_some(pixels.as_slice()) })
                }
                _ => None,
            })
            .collect();
        let mut faces = 0;
        for s in &screens {
            faces = hash_bytes(hash_bytes(faces, bytemuck::bytes_of(&s.face.to_cols_array())), bytemuck::bytes_of(&[s.px, s.py]));
        }
        let mut geometry = hash_bytes(faces, bytemuck::cast_slice(&self.instances));
        geometry = hash_bytes(geometry, &[self.hide_floor as u8]);
        for (asset, r) in &self.model_batches {
            geometry = hash_bytes(hash_bytes(geometry, asset.as_bytes()), bytemuck::bytes_of(&[r.start, r.end]));
        }
        let screen_hash = screens.iter().fold(faces, |h, s| hash_bytes(h, s.pixels.unwrap_or(&[])));

        let rebuilt = st.geometry != Some(geometry);
        if rebuilt {
            st.triangles = self.path_geometry(&mut st, scene, &screens);
            st.geometry = Some(geometry);
            st.groups = None;
        }
        if rebuilt || screen_hash != st.screen_hash {
            fit(device, queue, &mut st.screens, bytemuck::cast_slice(&screen_words(&screens)));
            st.screen_hash = screen_hash;
            st.groups = None;
        }

        let vp = camera.view_proj(w as f32 / h as f32);
        let room_density = scene.atmosphere.density + gnom3d_core::haze::room_density(scene);
        // The light of a captured venue is inside it: a flat fill, not a sky its ceiling would stop.
        let house = self.house_lux / PI_F32;
        let ambient = opts.ambient_lux / PI_F32 - house;
        let mut p = PtParams {
            inv_view_proj: vp.inverse().to_cols_array_2d(),
            eye: camera.eye.extend(camera.ortho_height.is_some() as u32 as f32).to_array(),
            size: [w, h, 0, house.to_bits()],
            counts: [self.lights.len() as u32, self.beam_lights, screens.len() as u32, 0],
            atmos: [room_density, scene.atmosphere.anisotropy, 1.0, ambient],
            misc: [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2], LED_SCREEN_LUMINANCE],
            denoise: [0; 4],
            prev_view_proj: st.prev_vp.to_cols_array_2d(),
            prev_eye: st.prev_eye.extend(0.0).to_array(),
            hist: [0; 4],
        };
        // Whatever changes what a sample sees restarts the average: the scene, lights and screens
        // (hashed above and here), the haze and ambient settings, the size. The camera does not:
        // the histories follow it by reprojection, except across a perspective/orthographic switch.
        let mut key = hash_bytes(
            hash_bytes(
                geometry,
                bytemuck::cast_slice(&[
                    p.atmos,
                    p.misc,
                    [w as f32, h as f32, p.counts[0] as f32, p.counts[2] as f32],
                    [p.eye[3], house, 0.0, 0.0],
                ]),
            ),
            bytemuck::cast_slice(&self.lights),
        );
        key = hash_bytes(hash_bytes(key, bytemuck::cast_slice(&self.profiles)), bytemuck::bytes_of(&screen_hash));
        if (w, h) != st.size {
            st.accum = storage(device, "path accumulation", w as u64 * h as u64 * 64, wgpu::BufferUsages::empty());
            st.guide = storage(device, "path guide", w as u64 * h as u64 * 32, wgpu::BufferUsages::empty());
            st.filt = storage(device, "path denoise", w as u64 * h as u64 * 32, wgpu::BufferUsages::empty());
            st.size = (w, h);
            st.groups = None;
        }
        let reset = key != st.key;
        let moved = reset || vp != st.prev_vp;
        if reset {
            st.key = key;
            fit(device, queue, &mut st.lights, bytemuck::cast_slice(&self.lights));
            fit(device, queue, &mut st.profiles, bytemuck::cast_slice(&self.profiles));
            st.groups = None;
        }
        if moved {
            st.samples = 0;
        }
        // Denoising only changes the resolve: toggling it keeps the samples.
        p.denoise = [opts.path_denoise as u32, opts.exposure.max(1e-6).to_bits(), 0, 0];
        let cap = opts.path_max_samples.max(1);
        let add = opts.path_spp.max(1).min(cap.saturating_sub(st.samples));

        if st.groups.is_none() {
            let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("path lights"),
                layout: &st.layout0,
                entries: &[
                    wgpu::BindGroupEntry { binding: 1, resource: st.lights.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 5, resource: st.profiles.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&self.gobo_view) },
                    wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::Sampler(&self.linear_sampler) },
                ],
            });
            let group1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("path scene"),
                layout: &st.layout1,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: st.params.as_entire_binding() },
                    match st.hw.as_ref().and_then(|h| h.tlas.as_ref()) {
                        Some(tlas) => wgpu::BindGroupEntry { binding: 7, resource: tlas.as_binding() },
                        None => wgpu::BindGroupEntry { binding: 1, resource: st.nodes.as_entire_binding() },
                    },
                    wgpu::BindGroupEntry { binding: 2, resource: st.tris.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: st.insts.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 4, resource: st.accum.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 5, resource: st.screens.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 6, resource: st.guide.as_entire_binding() },
                ],
            });

            // One group per denoiser pass, each seeing its own parameters.
            let groups2: Vec<wgpu::BindGroup> = (0..ATROUS_PASSES as u64)
                .map(|k| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("path denoise pass"),
                        layout: &st.layout2,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: &st.atrous_params,
                                    offset: ATROUS_STRIDE * k,
                                    size: std::num::NonZeroU64::new(16),
                                }),
                            },
                            wgpu::BindGroupEntry { binding: 1, resource: st.filt.as_entire_binding() },
                        ],
                    })
                })
                .collect();
            st.groups = Some((group0, group1, groups2));
        }
        let (group0, group1, groups2) = st.groups.as_ref().expect("built above");

        // Bloom and the tone map read `Globals`: the view, bloom strength, exposure and tone mapper matter.
        let mut globals: Globals = Zeroable::zeroed();
        globals.viewport = [w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32];
        globals.cam_pos = camera.eye.extend(opts.bloom.clamp(0.0, 1.0)).to_array();
        globals.params = [opts.ambient_lux, opts.exposure, 0.0, opts.frame as f32];
        // Same tone mapper and dither as the raster realistic view; no auto exposure.
        globals.post = [opts.tone_mapper as u32, 0, 1, 0];
        [globals.grade, globals.grade2] = opts.look.rows(opts.ae_compensation_ev, 1.0);
        queue.write_buffer(&self.globals_buf, 0, bytemuck::bytes_of(&globals));

        let targets = self.targets.as_ref().expect("targets created by render");
        // One sample per dispatch, each in its own submission: a dispatch holding several samples of a
        // big show can run past Windows' ~2 s GPU timeout (TDR), which resets the GPU and loses every
        // device on it, the desktop's included.
        for k in 0..add {
            // The first dispatch after a move reprojects from the old camera; the rest of this
            // call's samples see the same one.
            st.cur ^= 1;
            st.frame = st.frame.wrapping_add(1);
            let longest = if moved && k == 0 { MOVING_HISTORY } else { cap };
            p.size[2] = st.frame;
            // hist.w = 1: the camera has not moved since the last sample (jittered, own history).
            p.hist = [st.cur, (reset && k == 0) as u32, longest, (k > 0 || !moved || reset) as u32];
            queue.write_buffer(&st.params, 0, bytemuck::bytes_of(&p));
            p.prev_view_proj = vp.to_cols_array_2d();
            p.prev_eye = camera.eye.extend(0.0).to_array();
            let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("path trace sample") });
            {
                let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("path trace"), timestamp_writes: None });
                pass.set_pipeline(&st.pipeline);
                pass.set_bind_group(0, group0, &[]);
                pass.set_bind_group(1, group1, &[]);
                pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
            }
            queue.submit([enc.finish()]);
        }
        (st.prev_vp, st.prev_eye) = (vp, camera.eye);
        p.hist[0] = st.cur;
        // Denoise: history -> half 1 -> half 2 -> half 1 …; the resolve shows the last one written.
        let last = if ATROUS_PASSES % 2 == 1 { 1 } else { 2 };
        p.denoise[2] = last;
        queue.write_buffer(&st.params, 0, bytemuck::bytes_of(&p));
        if opts.path_denoise {
            let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("path denoise") });
            {
                let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("path denoise"), timestamp_writes: None });
                pass.set_pipeline(&st.atrous_pipeline);
                pass.set_bind_group(1, group1, &[]);
                for k in 0..ATROUS_PASSES {
                    pass.set_bind_group(2, &groups2[k as usize], &[]);
                    pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
                }
            }
            queue.submit([enc.finish()]);
        }
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("path traced frame") });
        let fullscreen = |enc: &mut wgpu::CommandEncoder,
                          label,
                          view: &wgpu::TextureView,
                          pipeline: &wgpu::RenderPipeline,
                          binds: &[(u32, &wgpu::BindGroup)]| {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            for (i, g) in binds {
                pass.set_bind_group(*i, *g, &[]);
            }
            pass.draw(0..3, 0..1);
        };
        fullscreen(&mut enc, "path resolve", &targets.hdr_view, &st.resolve_pipeline, &[(1, group1), (2, &groups2[0])]);
        for (target, source) in &targets.bloom_chain {
            fullscreen(&mut enc, "bloom downsample", target, &self.downsample_pipeline, &[(0, &self.group0), (1, source)]);
        }
        fullscreen(
            &mut enc,
            "tonemap",
            &targets.output_view,
            &self.tonemap_pipeline,
            &[(0, &self.group0), (1, &targets.hdr_group), (2, &targets.exposure_groups[0])],
        );
        queue.submit([enc.finish()]);

        st.samples += add;
        let stats = FrameStats {
            fixtures: scene.fixtures().count() as u32,
            active_lights: self.beam_lights,
            instances: self.instances.len() as u32,
            triangles: st.triangles,
            internal_width: w,
            internal_height: h,
            samples: st.samples,
            ..Default::default()
        };
        self.path = Some(st);
        stats
    }

    /// Builds the BLAS of every mesh in use and the TLAS over all instances (and LED screen faces),
    /// and uploads them. Returns the triangle count of the scene as instanced.
    fn path_geometry(&self, st: &mut PathState, scene: &Scene, screens: &[Screen]) -> u64 {
        let builtin_end = self.model_batches.first().map_or(self.instances.len() as u32, |(_, r)| r.start);
        let mut groups: Vec<(&str, std::ops::Range<u32>)> =
            vec![("cube", self.hide_floor as u32..self.cube_count), ("cylinder", self.cube_count..builtin_end)];
        groups.extend(self.model_batches.iter().map(|(a, r)| (a.as_str(), r.clone())));
        groups.retain(|(_, r)| !r.is_empty());
        st.blas.retain(|k, _| {
            matches!(k.as_str(), "cube" | "cylinder" | "quad")
                || k.starts_with("family:")
                || scene.assets.contains_key(k)
                || self.splat_chunk(k).is_some()
        });
        if let Some(hw) = &mut st.hw {
            hw.blas.retain(|k, _| st.blas.contains_key(k));
        }
        let mut keys: Vec<&str> = Vec::new();
        for k in groups.iter().map(|(k, _)| *k).chain((!screens.is_empty()).then_some("quad")) {
            if !keys.contains(&k) {
                keys.push(k);
            }
            if !st.blas.contains_key(k) {
                let blas = match self.splat_chunk(k) {
                    Some((m, _)) => blas_of(m, st.hw.is_some()),
                    None => blas_of(&mesh_for(k, scene), st.hw.is_some()),
                };
                st.blas.insert(k.to_string(), blas);
            }
        }

        // Instances with their world bounds; the BLAS root is patched in once the layout is known.
        let mut items: Vec<(PtInstance, usize, Aabb)> = Vec::new();
        let mut place = |st: &PathState, key: &str, model: Mat4, color: [f32; 4], kind: u32, screen: u32, casts: bool| {
            let blas = &st.blas[key];
            if blas.count == 0 {
                return;
            }
            let (lo, hi) = (Vec3::from(blas.nodes[0].lo), Vec3::from(blas.nodes[0].hi));
            let mut b = Aabb::EMPTY;
            for c in 0..8 {
                let q = model.transform_point3(Vec3::new(
                    if c & 1 == 0 { lo.x } else { hi.x },
                    if c & 2 == 0 { lo.y } else { hi.y },
                    if c & 4 == 0 { lo.z } else { hi.z },
                ));
                b.grow(&Aabb { lo: q, hi: q });
            }
            let inv = model.inverse();
            if !(b.lo.is_finite() && b.hi.is_finite() && inv.is_finite()) {
                return;
            }
            let key = keys.iter().position(|k| *k == key).expect("listed above");
            let inst =
                PtInstance { w2o: inv.to_cols_array_2d(), o2w: model.to_cols_array_2d(), color, info: [0, kind, screen, casts as u32] };
            items.push((inst, key, b));
        };
        for (key, range) in &groups {
            // Fixture bodies are not casters in the raster passes either; lenses and LED faces block no light.
            let family = key.starts_with("family:");
            for inst in &self.instances[range.start as usize..range.end as usize] {
                let kind = (inst.material[0] + 0.5) as u32;
                let color = [inst.color[0], inst.color[1], inst.color[2], inst.color[3]];
                place(st, key, Mat4::from_cols_array_2d(&inst.model), color, kind, 0, !family && kind != 2);
            }
        }
        for (i, s) in screens.iter().enumerate() {
            place(st, "quad", s.face, [0.0; 4], 4, i as u32, false);
        }

        // Software: a BVH over the instances whose leaves list them in `insts` order. Hardware: the
        // TLAS takes them as they come.
        let (mut nodes, order) = if st.hw.is_some() {
            (Vec::new(), (0..items.len() as u32).collect())
        } else {
            bvh::build(&items.iter().map(|i| i.2).collect::<Vec<_>>(), TLAS_LEAF)
        };
        let mut tris: Vec<[f32; 4]> = Vec::new();
        let mut roots = Vec::new();
        for k in &keys {
            let b = &st.blas[*k];
            let (node_at, tri_at) = (nodes.len() as u32, (tris.len() / 6) as u32);
            if st.hw.is_some() {
                roots.push(tri_at);
            } else {
                roots.push(node_at);
                nodes.extend(b.nodes.iter().map(|n| bvh::Node { a: n.a + if n.n == 0 { node_at } else { tri_at }, ..*n }));
            }
            tris.extend_from_slice(&b.tris);
        }
        let mut triangles = 0;
        let insts: Vec<PtInstance> = order
            .iter()
            .map(|&i| {
                let (mut inst, key, _) = items[i as usize];
                inst.info[0] = roots[key];
                triangles += st.blas[keys[key]].count as u64;
                inst
            })
            .collect();
        if st.hw.is_some() {
            let key_of: Vec<usize> = order.iter().map(|&i| items[i as usize].1).collect();
            self.path_hw_build(st, &keys, &insts, &key_of);
        } else {
            fit(&self.device, &self.queue, &mut st.nodes, bytemuck::cast_slice(&nodes));
        }
        fit(&self.device, &self.queue, &mut st.tris, bytemuck::cast_slice(&tris));
        fit(&self.device, &self.queue, &mut st.insts, bytemuck::cast_slice(&insts));
        triangles
    }

    /// Builds the hardware BLAS of the meshes that have none yet and a new TLAS over `insts`
    /// (custom index = row in `insts`, mask bit 0 = casts shadows, bit 1 = seen by camera rays).
    fn path_hw_build(&self, st: &mut PathState, keys: &[&str], insts: &[PtInstance], key_of: &[usize]) {
        use wgpu::util::DeviceExt;
        let device = &self.device;
        let hw = st.hw.as_mut().expect("hardware path state");
        let size = |count: u32| wgpu::BlasTriangleGeometrySizeDescriptor {
            vertex_format: wgpu::VertexFormat::Float32x3,
            vertex_count: count * 3,
            index_format: None,
            index_count: None,
            // Every hit is final: no any-hit shading, so the RT cores report hits at all.
            flags: wgpu::AccelerationStructureGeometryFlags::OPAQUE,
        };
        let mut new_keys = Vec::new();
        // Read by the build only: dropped once it is submitted (wgpu keeps them alive until then).
        let mut vbufs = Vec::new();
        for k in keys {
            if hw.blas.contains_key(*k) || st.blas[*k].count == 0 {
                continue;
            }
            // The triangles in the same order as `tris`, so a hit's primitive index finds its normals.
            let verts: Vec<[f32; 3]> = st.blas[*k].tris.chunks(6).flat_map(|t| [t[0], t[1], t[2]]).map(|v| [v[0], v[1], v[2]]).collect();
            let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("path blas vertices"),
                contents: bytemuck::cast_slice(&verts),
                usage: wgpu::BufferUsages::BLAS_INPUT,
            });
            let blas = device.create_blas(
                &wgpu::CreateBlasDescriptor {
                    label: Some("path blas"),
                    flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                    update_mode: wgpu::AccelerationStructureUpdateMode::Build,
                },
                wgpu::BlasGeometrySizeDescriptors::Triangles { descriptors: vec![size(st.blas[*k].count)] },
            );
            hw.blas.insert(k.to_string(), blas);
            vbufs.push(vbuf);
            new_keys.push(*k);
        }
        let sizes: Vec<_> = new_keys.iter().map(|k| size(st.blas[*k].count)).collect();
        let entries: Vec<wgpu::BlasBuildEntry> = new_keys
            .iter()
            .zip(&sizes)
            .zip(&vbufs)
            .map(|((k, s), vbuf)| wgpu::BlasBuildEntry {
                blas: &hw.blas[*k],
                geometry: wgpu::BlasGeometries::TriangleGeometries(vec![wgpu::BlasTriangleGeometry {
                    size: s,
                    vertex_buffer: vbuf,
                    first_vertex: 0,
                    vertex_stride: 12,
                    index_buffer: None,
                    first_index: None,
                    transform_buffer: None,
                    transform_buffer_offset: None,
                }]),
            })
            .collect();
        let mut tlas = device.create_tlas(&wgpu::CreateTlasDescriptor {
            label: Some("path tlas"),
            max_instances: insts.len().max(1) as u32,
            flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
            update_mode: wgpu::AccelerationStructureUpdateMode::Build,
        });
        for (i, (inst, &key)) in insts.iter().zip(key_of).enumerate() {
            let m = Mat4::from_cols_array_2d(&inst.o2w);
            let r = |k: usize| m.row(k).to_array();
            let [r0, r1, r2] = [r(0), r(1), r(2)];
            let transform = [r0[0], r0[1], r0[2], r0[3], r1[0], r1[1], r1[2], r1[3], r2[0], r2[1], r2[2], r2[3]];
            let mask = if inst.info[3] != 0 { 0x3 } else { 0x2 };
            tlas[i] = Some(wgpu::TlasInstance::new(&hw.blas[keys[key]], transform, i as u32, mask));
        }
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("path acceleration structures") });
        enc.build_acceleration_structures(entries.iter(), [&tlas]);
        self.queue.submit([enc.finish()]);
        drop(entries);
        hw.tlas = Some(tlas);
    }
}

const PI_F32: f32 = std::f32::consts::PI;

#[cfg(test)]
mod tests {
    use super::*;
    use gnom3d_core::{Command, Document, Fixture, FixtureState, ObjectKind, SceneObject, Transform};

    /// Pixel (x, y) of a world point in the output image.
    fn project(cam: &Camera, size: (u32, u32), p: Vec3) -> (u32, u32) {
        let c = cam.view_proj(size.0 as f32 / size.1 as f32) * p.extend(1.0);
        let n = c.truncate() / c.w;
        (((n.x * 0.5 + 0.5) * size.0 as f32) as u32, ((0.5 - n.y * 0.5) * size.1 as f32) as u32)
    }

    fn luma(img: &image::RgbaImage, (x, y): (u32, u32)) -> f32 {
        let p = img.get_pixel(x, y).0;
        (p[0] as f32 + p[1] as f32 + p[2] as f32) / 3.0
    }

    /// Mean of the 5×5 pixels around (x, y): one pixel of sparse bounce light is a coin toss.
    fn patch(img: &image::RgbaImage, (x, y): (u32, u32)) -> f32 {
        (y - 2..=y + 2).flat_map(|y| (x - 2..=x + 2).map(move |x| (x, y))).map(|p| luma(img, p)).sum::<f32>() / 25.0
    }

    /// A spot over the floor next to a tall wall that its cone cannot reach.
    fn spot_and_wall(dimmer: f32) -> Document {
        let mut doc = Document::default();
        let state = FixtureState { dimmer, zoom_deg: 30.0, ..Default::default() };
        let spot = ObjectKind::Fixture(Fixture { type_id: "generic.spot".into(), mode: 0, patch: None, state });
        // Hung at 6 m pointing straight down: lit floor within about 4 m of the origin.
        let hung = Transform { position: Vec3::new(0.0, 6.0, 0.0), rotation_deg: Vec3::new(180.0, 0.0, 0.0) };
        doc.execute(Command::Insert { object: SceneObject::new("spot", hung, spot), index: None }).unwrap();
        let wall = ObjectKind::Block { size: Vec3::new(0.4, 8.0, 14.0), color: [0.8; 3] };
        doc.execute(Command::Insert { object: SceneObject::new("wall", Transform::at(Vec3::new(6.0, 4.0, 0.0)), wall), index: None })
            .unwrap();
        doc.scene.atmosphere.density = 0.0;
        doc
    }

    #[test]
    fn spot_makes_a_pool_and_bounces_light_onto_a_wall_it_does_not_reach() {
        let mut r = match crate::test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let cam = Camera { eye: Vec3::new(-2.0, 4.0, 16.0), target: Vec3::new(2.0, 2.5, 0.0), fov_y_deg: 50.0, ortho_height: None };
        let size = (192, 108);
        let opts = RenderOptions {
            mode: RenderMode::PathTraced,
            width: size.0,
            height: size.1,
            ambient_lux: 0.0,
            grid: false,
            bloom: 0.0,
            path_spp: 16,
            path_max_samples: 64,
            path_denoise: false,
            ..Default::default()
        };
        // The wall's face at x = 5.8, 3 m up, is 58° off the beam axis: past the 34° cut-off.
        let (pool, wall) = (project(&cam, size, Vec3::new(0.5, 0.0, 0.0)), project(&cam, size, Vec3::new(5.79, 3.0, 0.0)));
        let doc = spot_and_wall(1.0);
        let mut last = FrameStats::default();
        for _ in 0..4 {
            last = r.render(&doc.scene, &cam, &opts);
        }
        assert_eq!(last.samples, 64, "four calls of 16 samples");
        let (img, stats) = r.capture(&doc.scene, &cam, &opts).unwrap();
        assert_eq!(stats.samples, 64, "the cap stops the accumulation");
        let (lit, bounced) = (luma(&img, pool), patch(&img, wall));
        let dark = spot_and_wall(0.0);
        let (img0, _) = r.capture(&dark.scene, &cam, &opts).unwrap();
        let wall_dark = patch(&img0, wall);
        assert!(lit > 100.0, "the spot must make a bright pool: {lit}");
        assert!(
            bounced > wall_dark + 3.0 && bounced < lit * 0.5,
            "indirect light must reach the wall: {bounced} vs dark {wall_dark} and pool {lit}"
        );
        // Moving the camera restarts the accumulation.
        let moved = Camera { eye: cam.eye + Vec3::X, ..cam };
        assert_eq!(r.render(&doc.scene, &moved, &opts).samples, 16);
    }

    /// Orbiting through haze: the beams must follow the view, not trail behind it. Haze glow depends
    /// on the view direction, so reprojecting it with the surface behind (as surfaces are) dragged
    /// the old beams along for MOVING_HISTORY frames.
    #[test]
    fn orbiting_in_haze_leaves_no_trails() {
        let (mut r, mut fresh) = match (crate::test_renderer(), crate::test_renderer()) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let scene = gnom3d_core::templates::concert(12);
        let target = Vec3::new(0.0, 3.0, 0.0);
        let cam_at = |deg: f32| {
            let a = deg.to_radians();
            Camera { eye: target + Vec3::new(18.0 * a.sin(), 4.0, 18.0 * a.cos()), target, fov_y_deg: 50.0, ortho_height: None }
        };
        let size = (192, 108);
        let opts = RenderOptions {
            mode: RenderMode::PathTraced,
            width: size.0,
            height: size.1,
            grid: false,
            bloom: 0.0,
            path_spp: 1,
            path_max_samples: 256,
            path_denoise: false,
            ..Default::default()
        };
        r.render(&scene, &cam_at(0.0), &RenderOptions { path_spp: 64, ..opts.clone() });
        let steps = 30;
        for i in 1..steps {
            r.render(&scene, &cam_at(i as f32 * 1.5), &opts);
        }
        let end = cam_at(steps as f32 * 1.5);
        let (moved, _) = r.capture(&scene, &end, &opts).unwrap();
        let (truth, _) = fresh.capture(&scene, &end, &RenderOptions { path_spp: 32, path_max_samples: 32, ..opts.clone() }).unwrap();
        // Mean luma difference of 12×12 blocks: blind to the noise, not to beams in the wrong place.
        let block = |img: &image::RgbaImage, bx: u32, by: u32| {
            (0..12).flat_map(|y| (0..12).map(move |x| (bx * 12 + x, by * 12 + y))).map(|p| luma(img, p)).sum::<f32>() / 144.0
        };
        let blocks = (size.0 / 12) * (size.1 / 12);
        let err = (0..size.1 / 12)
            .flat_map(|by| (0..size.0 / 12).map(move |bx| (bx, by)))
            .map(|(bx, by)| (block(&moved, bx, by) - block(&truth, bx, by)).abs())
            .sum::<f32>()
            / blocks as f32;
        assert!(err < 4.0, "orbiting leaves trails: mean block error {err}");
    }

    /// A small camera move keeps what was traced: the first frame from the new spot is as good as
    /// the history it reprojects (capped at MOVING_HISTORY samples), not a fresh single sample.
    #[test]
    fn moving_the_camera_reprojects_the_history() {
        let (mut r, mut fresh) = match (crate::test_renderer(), crate::test_renderer()) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let cam = Camera { eye: Vec3::new(-2.0, 4.0, 16.0), target: Vec3::new(2.0, 2.5, 0.0), fov_y_deg: 50.0, ortho_height: None };
        let size = (192, 108);
        let opts = RenderOptions {
            mode: RenderMode::PathTraced,
            width: size.0,
            height: size.1,
            ambient_lux: 0.0,
            grid: false,
            bloom: 0.0,
            path_spp: 64,
            path_max_samples: 64,
            path_denoise: false,
            exposure: 0.1,
            ..Default::default()
        };
        let doc = spot_and_wall(1.0);
        r.render(&doc.scene, &cam, &opts);
        let moved = Camera { eye: cam.eye + Vec3::new(0.15, 0.05, 0.0), ..cam };
        let one = RenderOptions { path_spp: 1, ..opts.clone() };
        let reprojected = r.render(&doc.scene, &moved, &one);
        assert_eq!(reprojected.samples, 1, "a move restarts the count of still samples");
        let (a, _) = r.capture(&doc.scene, &moved, &one).unwrap();
        let (b, _) = fresh.capture(&doc.scene, &moved, &one).unwrap();
        let n = MOVING_HISTORY + 1;
        let mut third = crate::test_renderer().expect("device");
        let (as_many, _) = third.capture(&doc.scene, &moved, &RenderOptions { path_spp: n, path_max_samples: n, ..opts.clone() }).unwrap();
        let (truth, _) =
            fresh.capture(&doc.scene, &moved, &RenderOptions { path_spp: 256, path_max_samples: 256, ..opts.clone() }).unwrap();
        // Error against the converged picture over the wall lit only by bounce light and the pool.
        let err = |img: &image::RgbaImage| {
            let (x0, y0) = project(&moved, size, Vec3::new(5.79, 5.0, -3.0));
            let (x1, y1) = project(&moved, size, Vec3::new(1.5, 0.0, 0.0));
            let wall = (y0..y0 + 8).flat_map(|y| (x0..x0 + 6).map(move |x| (x, y)));
            let pool = (y1..y1 + 6).flat_map(|y| (x1 - 6..x1 + 6).map(move |x| (x, y)));
            wall.chain(pool).map(|p| (luma(img, p) - luma(&truth, p)).abs()).sum::<f32>()
        };
        assert!(
            err(&a) < err(&as_many) * 1.15 && err(&a) < err(&b) * 0.8,
            "reprojected history off by {} vs {n} fresh samples {} and a single one {}",
            err(&a),
            err(&as_many),
            err(&b)
        );
    }

    #[test]
    fn denoise_smooths_the_bounce_light_and_keeps_the_samples() {
        let mut r = match crate::test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let cam = Camera { eye: Vec3::new(-2.0, 4.0, 16.0), target: Vec3::new(2.0, 2.5, 0.0), fov_y_deg: 50.0, ortho_height: None };
        let size = (192, 108);
        let opts = RenderOptions {
            mode: RenderMode::PathTraced,
            width: size.0,
            height: size.1,
            ambient_lux: 0.0,
            grid: false,
            bloom: 0.0,
            path_spp: 4,
            path_max_samples: 4,
            exposure: 0.1,
            ..Default::default()
        };
        let doc = spot_and_wall(1.0);
        // Pixel-to-pixel roughness of the wall, lit only by bounce light (very noisy at 4 samples).
        let rough = |img: &image::RgbaImage| {
            let (x0, y0) = project(&cam, size, Vec3::new(5.79, 5.0, -3.0));
            let mut d = 0.0;
            for y in y0..y0 + 8 {
                for x in x0..x0 + 6 {
                    d += (luma(img, (x + 1, y)) - luma(img, (x, y))).abs();
                }
            }
            d
        };
        let (raw, _) = r.capture(&doc.scene, &cam, &RenderOptions { path_denoise: false, ..opts.clone() }).unwrap();
        let (clean, stats) = r.capture(&doc.scene, &cam, &opts).unwrap();
        assert_eq!(stats.samples, 4, "toggling the denoiser must not restart the accumulation");
        let mean = |img: &image::RgbaImage| {
            let (x0, y0) = project(&cam, size, Vec3::new(5.79, 5.0, -3.0));
            (y0..y0 + 8).flat_map(|y| (x0..x0 + 6).map(move |x| (x, y))).map(|p| luma(img, p)).sum::<f32>() / 48.0
        };
        // The filter moves no light around: same brightness as the same 64 samples unfiltered.
        let still = |denoise| RenderOptions { path_denoise: denoise, path_spp: 64, path_max_samples: 64, ..opts.clone() };
        let (clean64, _) = r.capture(&doc.scene, &cam, &still(true)).unwrap();
        let (raw64, _) = r.capture(&doc.scene, &cam, &still(false)).unwrap();
        let (m, t) = (mean(&clean64), mean(&raw64));
        assert!((m - t).abs() < t * 0.05, "denoised wall {m} must keep the brightness of the raw one {t}");
        let (a, b) = (rough(&raw), rough(&clean));
        assert!(b < a * 0.5, "denoised wall must be much smoother: {b} vs raw {a}");
    }
}
