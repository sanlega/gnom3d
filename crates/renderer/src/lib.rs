//! GNOM3D Engine. Renders a `gnom3d_core::Scene` into an offscreen sRGB texture:
//!
//! 1. forward HDR pass (instanced primitives, every luminaire evaluated per pixel),
//! 2. volumetric single-scattering pass (analytic cone segments, additive),
//! 3. exposure + ACES tone mapping.
//!
//! The same code path serves the desktop viewport (shared egui device), headless captures for
//! MCP/CLI and the benchmarks.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use gnom3d_core::camera::Camera;
use gnom3d_core::geometry::{self, Part, Primitive, Surface};
use gnom3d_core::photometry::{self, CUTOFF_TO_BEAM};
use gnom3d_core::{ObjectId, Scene};
use serde::{Deserialize, Serialize};
use std::time::Instant;

mod mesh;

pub use wgpu;

const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
pub const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// Graphics profiles. Each trades resolution and volumetric sampling for speed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    UltraLow,
    Low,
    #[default]
    Medium,
    High,
    Ultra,
}

impl Quality {
    pub const ALL: [Quality; 5] = [Quality::UltraLow, Quality::Low, Quality::Medium, Quality::High, Quality::Ultra];

    /// Internal resolution relative to the output (Ultra supersamples).
    pub fn render_scale(self) -> f32 {
        match self {
            Quality::UltraLow => 0.5,
            Quality::Low => 0.75,
            Quality::Medium | Quality::High => 1.0,
            Quality::Ultra => 1.5,
        }
    }
    /// Samples per beam segment in the volumetric pass.
    pub fn volume_samples(self) -> u32 {
        match self {
            Quality::UltraLow => 4,
            Quality::Low => 8,
            Quality::Medium => 16,
            Quality::High => 32,
            Quality::Ultra => 48,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Quality::UltraLow => "Ultra Low",
            Quality::Low => "Low",
            Quality::Medium => "Medium",
            Quality::High => "High",
            Quality::Ultra => "Ultra",
        }
    }
}

#[derive(Clone, Debug)]
pub struct RenderOptions {
    /// Output size in pixels (the internal size is scaled by the quality profile).
    pub width: u32,
    pub height: u32,
    pub quality: Quality,
    /// Multiplier from scene radiance to display value.
    pub exposure: f32,
    /// Hemispherical fill, in lux (keeps geometry readable in a blackout).
    pub ambient_lux: f32,
    /// Work light: a wide white downlight at this position. It lights surfaces with real falloff
    /// but is kept out of the haze pass, like house lights rigged above the stage.
    pub work_light: Option<glam::Vec3>,
    pub grid: bool,
    /// Objects drawn with the selection tint.
    pub selected: Vec<ObjectId>,
    pub frame: u32,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            quality: Quality::Medium,
            exposure: 0.02,
            ambient_lux: 3.0,
            work_light: None,
            grid: true,
            selected: Vec::new(),
            frame: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct FrameStats {
    pub instances: u32,
    pub draw_calls: u32,
    pub triangles: u64,
    pub fixtures: u32,
    pub active_lights: u32,
    pub internal_width: u32,
    pub internal_height: u32,
    /// CPU time spent building and encoding the frame (excludes GPU execution).
    pub cpu_ms: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    inv_view_proj: [[f32; 4]; 4],
    cam_pos: [f32; 4],
    viewport: [f32; 4],
    atmos: [f32; 4],
    params: [f32; 4],
    counts: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuLight {
    pos: [f32; 4],
    dir: [f32; 4],
    color: [f32; 4],
    cone: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    model: [[f32; 4]; 4],
    color: [f32; 4],
    material: [f32; 4],
}

struct Targets {
    size: (u32, u32),
    hdr_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    output: wgpu::Texture,
    output_view: wgpu::TextureView,
    depth_group: wgpu::BindGroup,
    hdr_group: wgpu::BindGroup,
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    scene_pipeline: wgpu::RenderPipeline,
    volume_pipeline: wgpu::RenderPipeline,
    tonemap_pipeline: wgpu::RenderPipeline,
    globals_buf: wgpu::Buffer,
    lights_buf: wgpu::Buffer,
    lights_cap: usize,
    group0_layout: wgpu::BindGroupLayout,
    group0: wgpu::BindGroup,
    depth_layout: wgpu::BindGroupLayout,
    hdr_layout: wgpu::BindGroupLayout,
    meshes: [mesh::GpuMesh; 2],
    instance_buf: wgpu::Buffer,
    instance_cap: usize,
    targets: Option<Targets>,
    /// Bumped whenever the output texture is recreated (consumers must re-bind it).
    pub output_generation: u64,
    parts: Vec<Part>,
    /// Instances are stored cubes first, then cylinders.
    instances: Vec<Instance>,
    cube_count: u32,
    /// Imported models: instance range per asset (after cubes and cylinders) and GPU mesh cache.
    model_batches: Vec<(String, std::ops::Range<u32>)>,
    model_meshes: std::collections::HashMap<String, mesh::GpuMesh>,
    lights: Vec<GpuLight>,
    /// Lights[..beam_lights] are show fixtures (also scattered in haze); the rest are work lights.
    beam_lights: u32,
    pub adapter_info: Option<wgpu::AdapterInfo>,
}

impl Renderer {
    /// Creates its own device, without any window. Used by the CLI, MCP server and tests.
    pub fn headless() -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU adapter available: {e}"))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("gnom3d-headless"), ..Default::default() }))
                .map_err(|e| format!("cannot open GPU device: {e}"))?;
        let mut r = Self::new(device, queue);
        r.adapter_info = Some(adapter.get_info());
        Ok(r)
    }

    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let src = |body: &str| format!("{}\n{}", include_str!("../../../shaders/common.wgsl"), body);
        let module = |label: &str, body: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(src(body).into()),
            })
        };
        let scene_sm = module("scene.wgsl", include_str!("../../../shaders/scene.wgsl"));
        let volume_sm = module("volume.wgsl", include_str!("../../../shaders/volume.wgsl"));
        let tonemap_sm = module("tonemap.wgsl", include_str!("../../../shaders/tonemap.wgsl"));

        let vf = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let group0_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals+lights"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: vf,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: vf,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let tex_layout = |label: &str, sample_type| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                }],
            })
        };
        let depth_layout = tex_layout("depth", wgpu::TextureSampleType::Depth);
        let hdr_layout = tex_layout("hdr", wgpu::TextureSampleType::Float { filterable: false });

        let layout = |groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: groups, immediate_size: 0 })
        };
        let scene_layout = layout(&[Some(&group0_layout)]);
        let volume_layout = layout(&[Some(&group0_layout), Some(&depth_layout)]);
        let tonemap_layout = layout(&[Some(&group0_layout), Some(&hdr_layout)]);

        let vertex_layouts = [
            Some(wgpu::VertexBufferLayout {
                array_stride: 24,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Instance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4],
            }),
        ];
        let scene_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scene"),
            layout: Some(&scene_layout),
            vertex: wgpu::VertexState {
                module: &scene_sm,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &vertex_layouts,
            },
            primitive: wgpu::PrimitiveState { cull_mode: Some(wgpu::Face::Back), ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &scene_sm,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(HDR_FORMAT.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let fullscreen = |label, layout: &wgpu::PipelineLayout, sm: &wgpu::ShaderModule, entry, format: wgpu::TextureFormat, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: sm,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: sm,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::REPLACE,
        };
        let volume_pipeline = fullscreen("volume", &volume_layout, &volume_sm, "fs_volume", HDR_FORMAT, Some(additive));
        let tonemap_pipeline = fullscreen("tonemap", &tonemap_layout, &tonemap_sm, "fs_tonemap", OUTPUT_FORMAT, None);

        let globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let lights_cap = 64;
        let lights_buf = Self::storage(&device, lights_cap);
        let group0 = Self::make_group0(&device, &group0_layout, &globals_buf, &lights_buf);
        let instance_cap = 1024;
        let instance_buf = Self::instance_buffer(&device, instance_cap);
        let meshes = [mesh::GpuMesh::new(&device, &mesh::cube()), mesh::GpuMesh::new(&device, &mesh::cylinder(24))];

        Self {
            device,
            queue,
            scene_pipeline,
            volume_pipeline,
            tonemap_pipeline,
            globals_buf,
            lights_buf,
            lights_cap,
            group0_layout,
            group0,
            depth_layout,
            hdr_layout,
            meshes,
            instance_buf,
            instance_cap,
            targets: None,
            output_generation: 0,
            parts: Vec::new(),
            instances: Vec::new(),
            cube_count: 0,
            model_batches: Vec::new(),
            model_meshes: Default::default(),
            lights: Vec::new(),
            beam_lights: 0,
            adapter_info: None,
        }
    }

    fn storage(device: &wgpu::Device, cap: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lights"),
            size: (cap * std::mem::size_of::<GpuLight>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn instance_buffer(device: &wgpu::Device, cap: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("instances"),
            size: (cap * std::mem::size_of::<Instance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn make_group0(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        globals: &wgpu::Buffer,
        lights: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("group0"),
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: lights.as_entire_binding() },
            ],
        })
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The last rendered frame (sRGB, output usage: texture binding + copy source).
    pub fn output_view(&self) -> Option<&wgpu::TextureView> {
        self.targets.as_ref().map(|t| &t.output_view)
    }

    fn ensure_targets(&mut self, w: u32, h: u32) {
        if self.targets.as_ref().is_some_and(|t| t.size == (w, h)) {
            return;
        }
        let tex = |label, format, usage| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let attach_and_bind = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let hdr = tex("hdr", HDR_FORMAT, attach_and_bind);
        let depth = tex("depth", DEPTH_FORMAT, attach_and_bind);
        let output = tex("output", OUTPUT_FORMAT, attach_and_bind | wgpu::TextureUsages::COPY_SRC);
        let hdr_view = hdr.create_view(&Default::default());
        let depth_view = depth.create_view(&Default::default());
        let output_view = output.create_view(&Default::default());
        let group = |layout, view| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }],
            })
        };
        let depth_group = group(&self.depth_layout, &depth_view);
        let hdr_group = group(&self.hdr_layout, &hdr_view);
        self.targets = Some(Targets { size: (w, h), hdr_view, depth_view, output, output_view, depth_group, hdr_group });
        self.output_generation += 1;
    }

    fn build(&mut self, scene: &Scene, opts: &RenderOptions) {
        let instance = |p: &Part, kind: f32, selected: bool| Instance {
            model: p.matrix.to_cols_array_2d(),
            color: [p.color.x, p.color.y, p.color.z, if p.surface == Surface::Emissive { p.emission } else { 0.0 }],
            material: [kind, if selected { 1.0 } else { 0.0 }, 0.0, 0.0],
        };
        // Floor: large thin slab under the origin carrying the measurement grid.
        let floor = Part {
            primitive: Primitive::Cube,
            matrix: Mat4::from_scale_rotation_translation(Vec3::new(400.0, 0.02, 400.0), Default::default(), Vec3::new(0.0, -0.01, 0.0)),
            color: Vec3::splat(0.06),
            surface: Surface::Matte,
            emission: 0.0,
        };
        self.instances.clear();
        self.instances.push(instance(&floor, 3.0, false));
        let mut cylinders = Vec::new();
        let mut models: std::collections::BTreeMap<&str, Vec<Instance>> = Default::default();
        for o in scene.objects.iter().filter(|o| o.visible) {
            self.parts.clear();
            geometry::parts(scene, o, &mut self.parts);
            let selected = opts.selected.contains(&o.id);
            for p in &self.parts {
                let kind = match p.surface {
                    Surface::Matte => 0.0,
                    Surface::Metal => 1.0,
                    Surface::Emissive => 2.0,
                };
                match (p.primitive, &o.kind) {
                    (Primitive::Cube, _) => self.instances.push(instance(p, kind, selected)),
                    (Primitive::Cylinder, _) => cylinders.push(instance(p, kind, selected)),
                    // The part is the bounding box; the mesh is already in object space.
                    (Primitive::Model, gnom3d_core::ObjectKind::Model { asset, .. }) => {
                        let whole = Part { matrix: o.transform.matrix(), ..*p };
                        models.entry(asset).or_default().push(instance(&whole, kind, selected));
                    }
                    (Primitive::Model, _) => {}
                }
            }
        }
        self.cube_count = self.instances.len() as u32;
        self.instances.extend(cylinders);
        self.model_meshes.retain(|k, _| scene.assets.contains_key(k));
        self.model_batches.clear();
        for (asset, list) in models {
            if !self.model_meshes.contains_key(asset) {
                let data = mesh::from_model(&scene.assets[asset]);
                self.model_meshes.insert(asset.to_owned(), mesh::GpuMesh::new(&self.device, &data));
            }
            let start = self.instances.len() as u32;
            self.instances.extend(list);
            self.model_batches.push((asset.to_owned(), start..self.instances.len() as u32));
        }
        self.lights.clear();
        for e in photometry::emitters(scene) {
            let peak = photometry::luminance(e.intensity);
            let cutoff = (e.beam_half_rad * CUTOFF_TO_BEAM).min(85f32.to_radians());
            self.lights.push(GpuLight {
                pos: [e.position.x, e.position.y, e.position.z, (peak / 1.0).sqrt().clamp(1.0, 300.0)],
                dir: [e.direction.x, e.direction.y, e.direction.z, cutoff.cos()],
                color: [e.intensity.x, e.intensity.y, e.intensity.z, 0.0],
                cone: [e.beam_half_rad, 0.0, 0.0, 0.0],
            });
        }
        self.beam_lights = self.lights.len() as u32;
        if let Some(p) = opts.work_light {
            // ~940 lux on the floor 8 m below: bright enough to work, below show levels.
            let (half, cd) = (45f32.to_radians(), 60_000.0);
            let c = glam::Vec3::from(photometry::cct_to_rgb(4000.0)) * cd;
            self.lights.push(GpuLight {
                pos: [p.x, p.y, p.z, 300.0],
                dir: [0.0, -1.0, 0.0, (half * CUTOFF_TO_BEAM).min(85f32.to_radians()).cos()],
                color: [c.x, c.y, c.z, 0.0],
                cone: [half, 0.0, 0.0, 0.0],
            });
        }
    }

    /// Render `scene` into the internal output texture and submit the GPU work.
    pub fn render(&mut self, scene: &Scene, camera: &Camera, opts: &RenderOptions) -> FrameStats {
        let t0 = Instant::now();
        let scale = opts.quality.render_scale();
        let w = ((opts.width.max(1) as f32 * scale).round() as u32).clamp(1, 8192);
        let h = ((opts.height.max(1) as f32 * scale).round() as u32).clamp(1, 8192);
        self.ensure_targets(w, h);
        self.build(scene, opts);

        if self.instances.len() > self.instance_cap {
            self.instance_cap = self.instances.len().next_power_of_two();
            self.instance_buf = Self::instance_buffer(&self.device, self.instance_cap);
        }
        if self.lights.len() > self.lights_cap {
            self.lights_cap = self.lights.len().next_power_of_two();
            self.lights_buf = Self::storage(&self.device, self.lights_cap);
            self.group0 = Self::make_group0(&self.device, &self.group0_layout, &self.globals_buf, &self.lights_buf);
        }
        self.queue.write_buffer(&self.instance_buf, 0, bytemuck::cast_slice(&self.instances));
        if !self.lights.is_empty() {
            self.queue.write_buffer(&self.lights_buf, 0, bytemuck::cast_slice(&self.lights));
        }
        let vp = camera.view_proj(w as f32 / h as f32);
        let globals = Globals {
            view_proj: vp.to_cols_array_2d(),
            inv_view_proj: vp.inverse().to_cols_array_2d(),
            cam_pos: camera.eye.extend(1.0).to_array(),
            viewport: [w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32],
            atmos: [scene.atmosphere.density, scene.atmosphere.anisotropy, 1.0, 0.0],
            params: [opts.ambient_lux, opts.exposure, opts.quality.volume_samples() as f32, opts.frame as f32],
            counts: [self.lights.len() as u32, opts.grid as u32, self.beam_lights, camera.ortho_height.is_some() as u32],
        };
        self.queue.write_buffer(&self.globals_buf, 0, bytemuck::bytes_of(&globals));

        let targets = self.targets.as_ref().expect("targets created above");
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        let mut stats = FrameStats {
            fixtures: scene.fixtures().count() as u32,
            active_lights: self.beam_lights,
            instances: self.instances.len() as u32,
            internal_width: w,
            internal_height: h,
            ..Default::default()
        };
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.004, g: 0.004, b: 0.005, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth_view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.scene_pipeline);
            pass.set_bind_group(0, &self.group0, &[]);
            pass.set_vertex_buffer(1, self.instance_buf.slice(..));
            let builtin_end = self.model_batches.first().map_or(self.instances.len() as u32, |(_, r)| r.start);
            let builtin = self.meshes.iter().zip([0..self.cube_count, self.cube_count..builtin_end]);
            let models = self.model_batches.iter().map(|(a, r)| (&self.model_meshes[a], r.clone()));
            for (m, range) in builtin.chain(models) {
                if range.is_empty() {
                    continue;
                }
                pass.set_vertex_buffer(0, m.vertices.slice(..));
                pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                stats.triangles += (m.index_count / 3) as u64 * range.len() as u64;
                pass.draw_indexed(0..m.index_count, 0, range);
                stats.draw_calls += 1;
            }
        }
        if scene.atmosphere.density > 0.0 && self.beam_lights > 0 {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("volume"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.volume_pipeline);
            pass.set_bind_group(0, &self.group0, &[]);
            pass.set_bind_group(1, &targets.depth_group, &[]);
            pass.draw(0..3, 0..1);
            stats.draw_calls += 1;
        }
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tonemap"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.output_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.tonemap_pipeline);
            pass.set_bind_group(0, &self.group0, &[]);
            pass.set_bind_group(1, &targets.hdr_group, &[]);
            pass.draw(0..3, 0..1);
            stats.draw_calls += 1;
        }
        self.queue.submit([enc.finish()]);
        stats.cpu_ms = t0.elapsed().as_secs_f32() * 1000.0;
        stats
    }

    /// Block until the GPU has finished all submitted work.
    pub fn wait_idle(&self) {
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
    }

    /// Render and read the frame back as an RGBA8 (sRGB) image of the internal resolution.
    pub fn capture(&mut self, scene: &Scene, camera: &Camera, opts: &RenderOptions) -> Result<(image::RgbaImage, FrameStats), String> {
        let stats = self.render(scene, camera, opts);
        let t = self.targets.as_ref().expect("rendered");
        let (w, h) = t.size;
        let row = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &t.output, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| format!("GPU wait failed: {e}"))?;
        rx.recv().map_err(|e| e.to_string())?.map_err(|e| format!("readback failed: {e}"))?;
        let data = buf.get_mapped_range(..).map_err(|e| format!("readback failed: {e:?}"))?;
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            let start = y * row as usize;
            pixels.extend_from_slice(&data[start..start + w as usize * 4]);
        }
        drop(data);
        buf.unmap();
        let img = image::RgbaImage::from_raw(w, h, pixels).ok_or("bad image size")?;
        Ok((img, stats))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mean_luma(img: &image::RgbaImage) -> f32 {
        img.pixels().map(|p| (p[0] as f32 + p[1] as f32 + p[2] as f32) / 3.0).sum::<f32>() / img.pixels().len() as f32
    }

    /// Needs a GPU (or a software adapter). Skips, loudly, when none is available.
    #[test]
    fn headless_capture_shows_beams_in_haze() {
        let mut r = match Renderer::headless() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let mut scene = gnom3d_core::templates::concert(12);
        let cam = Camera::default();
        let opts = RenderOptions { width: 320, height: 180, ..Default::default() };
        let (img, stats) = r.capture(&scene, &cam, &opts).unwrap();
        assert_eq!((img.width(), img.height()), (320, 180));
        assert_eq!(stats.active_lights, 20);
        let with_haze = mean_luma(&img);
        scene.atmosphere.density = 0.0;
        let (img2, _) = r.capture(&scene, &cam, &opts).unwrap();
        let clear = mean_luma(&img2);
        assert!(with_haze > clear + 1.0, "haze should add visible scattered light: {with_haze} vs {clear}");
        for o in &mut scene.objects {
            if let gnom3d_core::ObjectKind::Fixture(f) = &mut o.kind {
                f.state.dimmer = 0.0;
            }
        }
        let (dark, s) = r.capture(&scene, &cam, &opts).unwrap();
        assert_eq!(s.active_lights, 0);
        assert!(mean_luma(&dark) < clear, "blackout must be darker");
    }

    #[test]
    fn orthographic_views_see_haze_wherever_the_eye_is() {
        let mut r = match Renderer::headless() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let mut scene = gnom3d_core::templates::concert(12);
        scene.atmosphere.density = 0.03;
        let opts = RenderOptions { width: 160, height: 90, ..Default::default() };
        let target = glam::Vec3::new(0.0, 3.0, 0.0);
        // Front view (looking along -Z) from 30 m and from 500 m: an orthographic image must not change.
        let shot = |r: &mut Renderer, scene: &Scene, dist: f32| {
            let cam = Camera { eye: target + glam::Vec3::Z * dist, target, fov_y_deg: 45.0, ortho_height: Some(20.0) };
            mean_luma(&r.capture(scene, &cam, &opts).unwrap().0)
        };
        let (near, far) = (shot(&mut r, &scene, 30.0), shot(&mut r, &scene, 500.0));
        assert!((near - far).abs() < 1.0, "orthographic image depends on eye distance: {near} vs {far}");
        // Looking up from below the floor, every beam is above the ground: nothing scatters below it.
        let under = Camera {
            eye: glam::Vec3::new(0.0, -0.5, 30.0),
            target: glam::Vec3::new(0.0, -0.5, 0.0),
            fov_y_deg: 45.0,
            ortho_height: Some(0.5),
        };
        let below = mean_luma(&r.capture(&scene, &under, &opts).unwrap().0);
        assert!(below < 0.5, "beams must stop at the floor: {below}");
        scene.atmosphere.density = 0.0;
        let clear = shot(&mut r, &scene, 500.0);
        assert!(far > clear + 1.0, "haze must add scattered light in orthographic views: {far} vs {clear}");
    }

    #[test]
    fn work_light_lights_surfaces_not_haze() {
        let mut r = match Renderer::headless() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let mut scene = gnom3d_core::templates::concert(12);
        let cam = Camera::default();
        let off = RenderOptions { width: 160, height: 90, ..Default::default() };
        let on = RenderOptions { work_light: Some(glam::Vec3::new(0.0, 9.0, 0.0)), ..off.clone() };
        let (lit, s) = r.capture(&scene, &cam, &on).unwrap();
        assert_eq!(s.active_lights, 20, "the work light is not a show fixture");
        assert!(mean_luma(&lit) > mean_luma(&r.capture(&scene, &cam, &off).unwrap().0) + 1.0, "work light must brighten the stage");
        // With the show dark, haze must not add light from the work light.
        for o in &mut scene.objects {
            if let gnom3d_core::ObjectKind::Fixture(f) = &mut o.kind {
                f.state.dimmer = 0.0;
            }
        }
        let hazy = mean_luma(&r.capture(&scene, &cam, &on).unwrap().0);
        scene.atmosphere.density = 0.0;
        let clear = mean_luma(&r.capture(&scene, &cam, &on).unwrap().0);
        assert!(hazy <= clear + 0.5, "work light must not glow in haze: {hazy} vs {clear}");
    }

    #[test]
    fn imported_model_is_drawn() {
        let mut r = match Renderer::headless() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let mut doc = gnom3d_core::Document::default();
        let glb = gnom3d_core::model::sample_triangle_glb();
        // The sample triangle spans x 2..3, y 0..1 in model space; centre it on the default camera axis, 10 m away.
        let at = gnom3d_core::Transform::at(glam::Vec3::new(-2.5, 4.3, 12.0));
        let cmds = gnom3d_core::model::import_commands(&doc.scene, "tri", &glb, at, [1.0, 1.0, 1.0]).unwrap();
        let cam = Camera::default();
        let opts = RenderOptions { width: 160, height: 90, ambient_lux: 500.0, grid: false, ..Default::default() };
        let empty = mean_luma(&r.capture(&doc.scene, &cam, &opts).unwrap().0);
        doc.execute(gnom3d_core::command::Command::Batch { commands: cmds }).unwrap();
        let with_model = mean_luma(&r.capture(&doc.scene, &cam, &opts).unwrap().0);
        assert!(with_model > empty + 0.5, "the white triangle should brighten the frame: {with_model} vs {empty}");
    }
}
