//! Venue captures (`ObjectKind::Splat`): the splat layer of splat.wgsl, its far-to-near sorting and
//! the meshes of the proxies that stand for the captures in every other pass.

use std::collections::HashMap;
use std::sync::{Arc, mpsc};

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use gnom3d_core::camera::Camera;
use gnom3d_core::splat::{self, SplatCloud, SplatCut};
use gnom3d_core::{ObjectId, ObjectKind, Scene};

use super::{DEPTH_FORMAT, HDR_FORMAT, gpu_timer::GpuTimer, mesh::MeshData};

/// Model batches of capture proxies: hidden from the camera in the modes that draw the splats,
/// unless the object shows its proxy.
pub(crate) const PROXY_HIDDEN: &str = "splat:";
pub(crate) const PROXY_SHOWN: &str = "splatx:";

/// Whether a model mesh key names a piece of a capture's proxy (imported models have ids of their own).
pub(crate) fn is_proxy(key: &str) -> bool {
    key.starts_with(PROXY_HIDDEN) || key.starts_with(PROXY_SHOWN)
}

/// A still-moving camera sorts in the background; past this jump (metres) the old order would show.
const SYNC_JUMP: f32 = 2.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ObjectUniform {
    model: [[f32; 4]; 4],
    right: [f32; 4],
    up: [f32; 4],
    forward: [f32; 4],
    params: [f32; 4],
    cuts: [[f32; 4]; 2 * splat::MAX_CUTS],
}

/// One capture on screen: its uniform, its draw order and the sort in flight.
struct View {
    cloud: Arc<SplatCloud>,
    uniform: wgpu::Buffer,
    order: wgpu::Buffer,
    group: wgpu::BindGroup,
    /// Where `order` was sorted from (capture units).
    eye: Option<Vec3>,
    job: Option<(Vec3, mpsc::Receiver<Vec<u32>>)>,
}

/// The layer the splats are blended into.
struct Layer {
    size: (u32, u32),
    color: wgpu::TextureView,
    surface: wgpu::TextureView,
    group: wgpu::BindGroup,
}

pub(crate) struct Splats {
    object_layout: wgpu::BindGroupLayout,
    layer_layout: wgpu::BindGroupLayout,
    draw: wgpu::RenderPipeline,
    lit: wgpu::RenderPipeline,
    work: wgpu::RenderPipeline,
    depth: wgpu::RenderPipeline,
    /// Uniform of the layer passes: the camera axes.
    camera: wgpu::Buffer,
    /// Splat buffers by address of their cloud.
    clouds: HashMap<usize, wgpu::Buffer>,
    views: HashMap<ObjectId, View>,
    /// Captures to draw this frame, farthest first.
    draws: Vec<ObjectId>,
    layer: Option<Layer>,
    /// Finish every sort before drawing (stills).
    pub sync: bool,
    /// An order drawn this frame is older than the camera.
    pub pending: bool,
}

/// Indices of `cloud` from the farthest to the nearest to `eye`.
fn sort(cloud: &SplatCloud, eye: Vec3) -> Vec<u32> {
    // A positive float's bits grow with it: 16 of them over the range in use are the sort key.
    let keys: Vec<u32> = cloud.splats.iter().map(|s| s.pos().distance_squared(eye).to_bits()).collect();
    let (lo, hi) = keys.iter().fold((u32::MAX, 0), |(lo, hi), &k| (lo.min(k), hi.max(k)));
    let shift = (32 - (hi - lo).leading_zeros()).saturating_sub(16);
    let bucket = |k: u32| ((hi - k) >> shift) as usize;
    let mut start = vec![0u32; (1 << 16) + 1];
    keys.iter().for_each(|&k| start[bucket(k) + 1] += 1);
    for i in 1..start.len() {
        start[i] += start[i - 1];
    }
    let mut out = vec![0u32; keys.len()];
    for (i, &k) in keys.iter().enumerate() {
        let at = &mut start[bucket(k)];
        out[*at as usize] = i as u32;
        *at += 1;
    }
    out
}

/// The proxy of a capture without what its cuts hide, in pieces small enough for the per-light
/// culling of the shadow pass, each with its mean linear colour (the triangle colours are relative
/// to it).
pub(crate) fn proxy_chunks(cloud: &SplatCloud, scale: f32, cuts: &[SplatCut]) -> Vec<(MeshData, Vec3)> {
    let p = &cloud.proxy;
    let cell = ((cloud.max - cloud.min).max_element() / 12.0).max(1e-6);
    let mut chunks: std::collections::BTreeMap<[i32; 3], (MeshData, HashMap<u32, u32>)> = Default::default();
    let linear = |i: u32| Vec3::from([0, 1, 2].map(|k| p.colors[i as usize][k] as f32 / 255.0).map(|c| ((c + 0.055) / 1.055).powf(2.4)));
    for t in p.indices.as_chunks::<3>().0 {
        let mid = t.iter().map(|&i| Vec3::from(p.positions[i as usize])).sum::<Vec3>() / 3.0;
        if !splat::kept(cuts, mid * scale) {
            continue;
        }
        let (m, map) = chunks.entry(((mid - cloud.min) / cell).floor().as_ivec3().to_array()).or_default();
        for &i in t {
            let j = *map.entry(i).or_insert_with(|| {
                let (a, n) = (p.positions[i as usize], p.normals[i as usize]);
                m.vertices.push([a[0], a[1], a[2], n[0], n[1], n[2]]);
                m.vertices.len() as u32 - 1
            });
            m.indices.push(j);
        }
        m.colors.push((t.iter().map(|&i| linear(i)).sum::<Vec3>() / 3.0).to_array());
    }
    chunks
        .into_values()
        .map(|(mut m, _)| {
            let mean = (m.colors.iter().map(|&c| Vec3::from(c)).sum::<Vec3>() / m.colors.len() as f32).max(Vec3::splat(1e-3));
            m.colors.iter_mut().for_each(|c| *c = (Vec3::from(*c) / mean).max(Vec3::splat(1e-3)).to_array());
            (m, mean)
        })
        .collect()
}

impl Splats {
    pub fn new(device: &wgpu::Device, group0: &wgpu::BindGroupLayout) -> Self {
        let source = concat!(
            include_str!("../../../shaders/common.wgsl"),
            "\n",
            include_str!("../../../shaders/scene.wgsl"),
            "\n",
            include_str!("../../../shaders/splat.wgsl")
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("splat.wgsl"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let buffer = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let storage = wgpu::BufferBindingType::Storage { read_only: true };
        let object_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("splat object"),
            entries: &[
                buffer(0, wgpu::ShaderStages::VERTEX, wgpu::BufferBindingType::Uniform),
                buffer(1, wgpu::ShaderStages::VERTEX, storage),
                buffer(2, wgpu::ShaderStages::VERTEX, storage),
            ],
        });
        let layer_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("splat layer"),
            entries: &[buffer(0, wgpu::ShaderStages::FRAGMENT, wgpu::BufferBindingType::Uniform), texture(3), texture(4)],
        });
        // Premultiplied "over" onto what is already there.
        let over = |format| {
            Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })
        };
        let depth_state = |write| {
            Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(write),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            })
        };
        let pipeline = |label,
                        group1: &wgpu::BindGroupLayout,
                        vs,
                        fs,
                        topology,
                        targets: &[Option<wgpu::ColorTargetState>],
                        depth_stencil| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(group0), Some(group1)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some(vs), compilation_options: Default::default(), buffers: &[] },
                primitive: wgpu::PrimitiveState { topology, ..Default::default() },
                depth_stencil,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let (strip, list) = (wgpu::PrimitiveTopology::TriangleStrip, wgpu::PrimitiveTopology::TriangleList);
        let hdr = || [over(HDR_FORMAT)];
        Self {
            draw: pipeline(
                "splats",
                &object_layout,
                "vs_splat",
                "fs_splat",
                strip,
                &[over(HDR_FORMAT), over(HDR_FORMAT)],
                depth_state(false),
            ),
            lit: pipeline("splats lit", &layer_layout, "vs_fullscreen", "fs_splat_lit", list, &hdr(), None),
            work: pipeline("splats work", &layer_layout, "vs_fullscreen", "fs_splat_work", list, &hdr(), None),
            depth: pipeline("splats depth", &layer_layout, "vs_fullscreen", "fs_splat_depth", list, &[], depth_state(true)),
            camera: Self::uniform(device),
            object_layout,
            layer_layout,
            clouds: HashMap::new(),
            views: HashMap::new(),
            draws: Vec::new(),
            layer: None,
            sync: false,
            pending: false,
        }
    }

    fn uniform(device: &wgpu::Device) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("splat object"),
            size: std::mem::size_of::<ObjectUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn view(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, splats: &wgpu::Buffer, cloud: &Arc<SplatCloud>) -> View {
        let uniform = Self::uniform(device);
        let order = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("splat order"),
            size: cloud.splats.len() as u64 * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("splat object"),
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: splats.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: order.as_entire_binding() },
            ],
        });
        View { cloud: cloud.clone(), uniform, order, group, eye: None, job: None }
    }

    /// Uploads and sorts the captures this frame draws. With `draw` false (modes that show the
    /// proxies instead) nothing is drawn; what is loaded stays for the way back.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, scene: &Scene, camera: &Camera, size: (u32, u32), draw: bool) {
        self.draws.clear();
        self.pending = false;
        let used: Vec<usize> = scene.splats.values().map(|c| Arc::as_ptr(c) as usize).collect();
        self.views.retain(|id, v| {
            let asset =
                scene.get(*id).and_then(|o| if let ObjectKind::Splat { asset, .. } = &o.kind { scene.splats.get(asset) } else { None });
            asset.is_some_and(|c| Arc::ptr_eq(c, &v.cloud))
        });
        self.clouds.retain(|k, _| used.contains(k));
        if scene.splats.is_empty() {
            self.layer = None;
        }
        if !draw {
            return;
        }
        let forward = (camera.target - camera.eye).normalize_or(Vec3::NEG_Z);
        let right = camera.view_proj(1.0).row(0).truncate().normalize_or(Vec3::X);
        let up = right.cross(forward);
        // An orthographic view orders by depth, which is distance to an eye far behind it.
        let eye = if camera.ortho_height.is_some() { camera.eye - forward * 5000.0 } else { camera.eye };
        let worlds = scene.world_transforms();
        let mut push = 0f32;
        let mut order: Vec<(f32, ObjectId)> = Vec::new();
        for o in scene.objects.iter().filter(|o| o.visible) {
            let ObjectKind::Splat { asset, scale, gain, show_proxy: false, cuts, .. } = &o.kind else { continue };
            let Some(cloud) = scene.splats.get(asset) else { continue };
            let bytes = cloud.splats.len() as u64 * 32;
            let limits = device.limits();
            if bytes > limits.max_buffer_size.min(limits.max_storage_buffer_binding_size) {
                continue; // too big for this GPU: the inspector says so
            }
            let splats = self.clouds.entry(Arc::as_ptr(cloud) as usize).or_insert_with(|| {
                use wgpu::util::DeviceExt;
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("splats"),
                    contents: bytemuck::cast_slice(&cloud.splats),
                    usage: wgpu::BufferUsages::STORAGE,
                })
            });
            let view = self.views.entry(o.id).or_insert_with(|| Self::view(device, &self.object_layout, splats, cloud));
            let model = worlds.get(&o.id).copied().unwrap_or(o.transform).matrix() * Mat4::from_scale(Vec3::splat(*scale));
            let local = model.inverse().transform_point3(eye);
            // The far eye of an orthographic view swings tens of metres with a degree of orbit.
            let jump = if camera.ortho_height.is_some() { 250.0 } else { SYNC_JUMP };
            view.sort(queue, local, jump / scale, self.sync);
            self.pending |= view.eye != Some(local);
            let mut u = ObjectUniform {
                model: model.to_cols_array_2d(),
                right: right.extend(0.0).to_array(),
                up: up.extend(0.0).to_array(),
                forward: forward.extend(0.0).to_array(),
                params: [gain.powf(1.0 / 2.2), cuts.len() as f32, *scale, 0.0],
                cuts: [[0.0; 4]; 2 * splat::MAX_CUTS],
            };
            for (k, c) in cuts.iter().take(splat::MAX_CUTS).enumerate() {
                u.cuts[2 * k] = c.min.extend(c.keep_inside as u32 as f32).to_array();
                u.cuts[2 * k + 1] = c.max.extend(0.0).to_array();
            }
            queue.write_buffer(&view.uniform, 0, bytemuck::bytes_of(&u));
            // The proxy wraps the surface at up to about a voxel.
            push = push.max(1.5 * cloud.voxel * scale);
            order.push((model.transform_point3((cloud.min + cloud.max) / 2.0).distance(eye), o.id));
        }
        if order.is_empty() {
            return;
        }
        // shortcut: captures that overlap are drawn one after the other, not merged; sort them together if that shows.
        order.sort_by(|a, b| b.0.total_cmp(&a.0));
        self.draws.extend(order.iter().map(|o| o.1));
        let u = ObjectUniform {
            right: right.extend(0.0).to_array(),
            up: up.extend(0.0).to_array(),
            forward: forward.extend(push).to_array(),
            ..Zeroable::zeroed()
        };
        queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(&u));
        if self.layer.as_ref().is_none_or(|l| l.size != size) {
            let target = |label| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: HDR_FORMAT,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            };
            let (color, surface) = (target("splat colour"), target("splat surface"));
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("splat layer"),
                layout: &self.layer_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.camera.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&color) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&surface) },
                ],
            });
            self.layer = Some(Layer { size, color, surface, group });
        }
    }

    pub fn active(&self) -> bool {
        !self.draws.is_empty()
    }

    /// Draws the captures over `hdr`, behind and in front of what `depth` holds, and adds them to
    /// it. Returns the splats drawn.
    pub fn encode(
        &self,
        enc: &mut wgpu::CommandEncoder,
        group0: &wgpu::BindGroup,
        hdr: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        work: bool,
        timer: Option<&GpuTimer>,
    ) -> u64 {
        let Some(layer) = self.layer.as_ref().filter(|_| self.active()) else { return 0 };
        let color = |view, load| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
            })
        };
        let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        let depth = || wgpu::RenderPassDepthStencilAttachment {
            view: depth,
            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
            stencil_ops: None,
        };
        let mut count = 0;
        let mut run = |label, colors: &[Option<wgpu::RenderPassColorAttachment>], depth, draw: &mut dyn FnMut(&mut wgpu::RenderPass)| {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: colors,
                depth_stencil_attachment: depth,
                timestamp_writes: timer.and_then(|t| t.writes(7, label == "splats", label == "splats depth")),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, group0, &[]);
            draw(&mut pass);
        };
        run("splats", &[color(&layer.color, clear), color(&layer.surface, clear)], Some(depth()), &mut |pass| {
            pass.set_pipeline(&self.draw);
            for v in self.draws.iter().map(|id| &self.views[id]) {
                pass.set_bind_group(1, &v.group, &[]);
                pass.draw(0..4, 0..v.cloud.splats.len() as u32);
                count += v.cloud.splats.len() as u64;
            }
        });
        run("splats shade", &[color(hdr, wgpu::LoadOp::Load)], None, &mut |pass| {
            pass.set_pipeline(if work { &self.work } else { &self.lit });
            pass.set_bind_group(1, &layer.group, &[]);
            pass.draw(0..3, 0..1);
        });
        run("splats depth", &[], Some(depth()), &mut |pass| {
            pass.set_pipeline(&self.depth);
            pass.set_bind_group(1, &layer.group, &[]);
            pass.draw(0..3, 0..1);
        });
        count
    }
}

impl View {
    /// Brings the draw order towards `eye` (capture units): at once for the first one, after a
    /// jump or when `sync`, else on a thread whose result a later frame picks up.
    fn sort(&mut self, queue: &wgpu::Queue, eye: Vec3, jump: f32, sync: bool) {
        if let Some((from, rx)) = &self.job {
            match rx.try_recv() {
                Ok(order) => {
                    queue.write_buffer(&self.order, 0, bytemuck::cast_slice(&order));
                    self.eye = Some(*from);
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.job = None,
            }
        }
        if self.eye == Some(eye) {
            return;
        }
        if sync || self.eye.is_none_or(|e| e.distance(eye) > jump) {
            queue.write_buffer(&self.order, 0, bytemuck::cast_slice(&sort(&self.cloud, eye)));
            (self.eye, self.job) = (Some(eye), None);
        } else if self.job.is_none() {
            let (tx, rx) = mpsc::channel();
            let cloud = self.cloud.clone();
            std::thread::spawn(move || tx.send(sort(&cloud, eye)));
            self.job = Some((eye, rx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RenderMode, RenderOptions, Renderer};
    use gnom3d_core::{Command, Document, Fixture, FixtureState, SceneObject, Transform};

    const ROOM: Vec3 = Vec3::new(12.0, 5.0, 8.0);

    fn room() -> (Document, ObjectId) {
        let cloud = splat::load(&splat::sample_room(ROOM, 0.05, 1.0), "splat").unwrap();
        let mut d = Document::default();
        d.scene.atmosphere.density = 0.0;
        let commands = splat::import_commands(&d.scene, "sala", cloud, Transform::default(), 1.0);
        let id = d.execute(Command::Batch { commands }).unwrap().affected[0];
        (d, id)
    }

    fn add(d: &mut Document, at: Vec3, rotation_deg: Vec3, kind: ObjectKind) -> ObjectId {
        let object = SceneObject::new("o", Transform { position: at, rotation_deg }, kind);
        d.execute(Command::Insert { object, index: None }).unwrap().affected[0]
    }

    fn set(d: &mut Document, id: ObjectId, f: impl FnOnce(&mut f32, &mut bool, &mut Vec<SplatCut>)) {
        let mut kind = d.scene.get(id).unwrap().kind.clone();
        let ObjectKind::Splat { light_lux, show_proxy, cuts, .. } = &mut kind else { unreachable!() };
        f(light_lux, show_proxy, cuts);
        d.execute(Command::SetKind { id, kind }).unwrap();
    }

    fn renderer() -> Option<Renderer> {
        crate::test_renderer().map_err(|e| eprintln!("SKIPPED: {e}")).ok()
    }

    fn at(img: &image::RgbaImage, x: f32, y: f32) -> [f32; 3] {
        // Mean of 5×5 pixels.
        let (cx, cy) = ((x * img.width() as f32) as u32, (y * img.height() as f32) as u32);
        let mut s = [0.0; 3];
        for (dx, dy) in (0..25).map(|i| (i % 5, i / 5)) {
            let p = img.get_pixel(cx + dx - 2, cy + dy - 2);
            (0..3).for_each(|k| s[k] += p[k] as f32 / 25.0);
        }
        s
    }

    fn luma(c: [f32; 3]) -> f32 {
        (c[0] + c[1] + c[2]) / 3.0
    }

    /// Looking along -Z at the back wall from the middle of the room.
    fn camera() -> Camera {
        Camera { eye: Vec3::new(0.0, 2.5, 3.0), target: Vec3::new(0.0, 2.5, -4.0), fov_y_deg: 50.0, ortho_height: None }
    }

    fn options(mode: RenderMode) -> RenderOptions {
        RenderOptions { mode, width: 320, height: 180, ambient_lux: 0.0, bloom: 0.0, ..Default::default() }
    }

    #[test]
    fn order_runs_from_far_to_near() {
        let cloud = splat::load(&splat::sample_room(ROOM, 0.2, 1.0), "splat").unwrap();
        let eye = Vec3::new(1.0, 2.0, 3.0);
        let order = sort(&cloud, eye);
        let d: Vec<f32> = order.iter().map(|&i| cloud.splats[i as usize].pos().distance(eye)).collect();
        assert!(d.windows(2).all(|w| w[1] <= w[0] + 0.01), "far first");
        let mut all = order.clone();
        all.sort_unstable();
        assert!(all.iter().enumerate().all(|(i, &k)| i as u32 == k), "every splat once");
    }

    #[test]
    fn chunks_hold_the_whole_proxy_but_the_cuts() {
        let cloud = splat::load(&splat::sample_room(ROOM, 0.1, 1.0), "splat").unwrap();
        let count = |cuts: &[SplatCut]| proxy_chunks(&cloud, 1.0, cuts).iter().map(|(m, _)| m.indices.len()).sum::<usize>();
        assert_eq!(count(&[]), cloud.proxy.indices.len());
        let all = SplatCut { min: Vec3::splat(-50.0), max: Vec3::splat(50.0), keep_inside: false };
        assert_eq!(count(&[all]), 0);
        assert_eq!(count(&[SplatCut { keep_inside: true, ..all }]), cloud.proxy.indices.len());
    }

    #[test]
    fn house_light_and_show_light_paint_the_capture() {
        let Some(mut r) = renderer() else { return };
        let (mut d, id) = room();
        let shot = |r: &mut Renderer, d: &Document, mode| r.capture(&d.scene, &camera(), &options(mode)).unwrap().0;
        // The back wall is (180, 190, 210): about that in work mode and with the house light.
        for mode in [RenderMode::Work, RenderMode::Realistic] {
            let c = at(&shot(&mut r, &d, mode), 0.5, 0.5);
            assert!(luma(c) > 100.0 && c[2] > c[0] + 5.0, "{mode:?}: {c:?}");
            let off = (0..3).map(|k| (c[k] - [180.0, 190.0, 210.0][k]).abs()).fold(0.0, f32::max);
            assert!(mode != RenderMode::Work || off < 4.0, "the captured colour itself: {c:?}");
        }
        set(&mut d, id, |light, _, _| *light = 0.0);
        let dark = shot(&mut r, &d, RenderMode::Realistic);
        assert!(luma(at(&dark, 0.5, 0.5)) < 3.0, "house light off, no show light: {:?}", at(&dark, 0.5, 0.5));
        // A red spot over the room aimed at the back wall lights it, and only where it points.
        let f = Fixture {
            type_id: "generic.spot".into(),
            mode: 0,
            patch: None,
            state: FixtureState { dimmer: 0.03, color: [1.0, 0.0, 0.0], zoom_deg: 12.0, ..Default::default() },
        };
        add(&mut d, Vec3::new(0.0, 3.6, 2.0), Vec3::new(-90.0, 0.0, 0.0), ObjectKind::Fixture(f));
        let lit = shot(&mut r, &d, RenderMode::Realistic);
        let (hit, side) = (at(&lit, 0.5, 0.33), at(&lit, 0.08, 0.33));
        assert!(hit[0] > 40.0 && hit[0] > 4.0 * hit[2].max(1.0), "the spot reddens the wall: {hit:?}");
        assert!(luma(side) < luma(hit) / 4.0, "only where it points: {side:?}");
        // Something in the beam shadows the capture behind it.
        let block = ObjectKind::Block { size: Vec3::new(2.5, 2.5, 0.1), color: [0.5; 3] };
        add(&mut d, Vec3::new(0.0, 3.6, -1.0), Vec3::ZERO, block);
        let c = Camera { eye: Vec3::new(-5.0, 4.5, -3.0), target: Vec3::new(0.0, 3.6, -4.0), ..camera() };
        let behind = r.capture(&d.scene, &c, &options(RenderMode::Realistic)).unwrap().0;
        assert!(luma(at(&behind, 0.5, 0.5)) < luma(hit) / 4.0, "in the shadow: {:?}", at(&behind, 0.5, 0.5));
    }

    #[test]
    fn capture_walls_stop_light_and_hide_what_is_behind() {
        let Some(mut r) = renderer() else { return };
        let (mut d, id) = room();
        set(&mut d, id, |light, _, _| *light = 0.0);
        // Outside the room, behind the back wall: a lamp aimed at the room through the wall.
        let f = Fixture {
            type_id: "generic.spot".into(),
            mode: 0,
            patch: None,
            state: FixtureState { dimmer: 1.0, zoom_deg: 12.0, ..Default::default() },
        };
        add(&mut d, Vec3::new(0.0, 2.5, -7.0), Vec3::new(90.0, 0.0, 0.0), ObjectKind::Fixture(f));
        let back = Camera { eye: Vec3::new(0.0, 2.5, -1.0), target: Vec3::new(0.0, 2.5, 4.0), ..camera() };
        let wall =
            |r: &mut Renderer, d: &Document| luma(at(&r.capture(&d.scene, &back, &options(RenderMode::Realistic)).unwrap().0, 0.5, 0.5));
        assert!(wall(&mut r, &d) < 3.0, "the proxy of the wall blocks the beam: {}", wall(&mut r, &d));
        // Erase the back wall: the beam comes in.
        let cut = SplatCut { min: Vec3::new(-7.0, 0.3, -4.5), max: Vec3::new(7.0, 4.7, -3.5), keep_inside: false };
        set(&mut d, id, |_, _, cuts| cuts.push(cut));
        assert!(wall(&mut r, &d) > 20.0, "through the hole: {}", wall(&mut r, &d));
        // A green block beyond the wall shows only through the hole; one inside always does.
        let block = ObjectKind::Block { size: Vec3::splat(2.0), color: [0.0, 0.9, 0.0] };
        add(&mut d, Vec3::new(0.0, 2.5, -9.0), Vec3::ZERO, block.clone());
        let green = |r: &mut Renderer, d: &Document| {
            let c = at(&r.capture(&d.scene, &camera(), &options(RenderMode::Work)).unwrap().0, 0.465, 0.5); // beside the lamp
            c[1] > c[0] + 40.0
        };
        assert!(green(&mut r, &d), "seen through the hole");
        set(&mut d, id, |_, _, cuts| cuts.clear());
        assert!(!green(&mut r, &d), "hidden by the wall");
        add(&mut d, Vec3::new(0.0, 2.5, -2.0), Vec3::ZERO, block);
        assert!(green(&mut r, &d), "in front of the wall");
    }

    #[test]
    fn haze_ends_at_the_capture() {
        let Some(mut r) = renderer() else { return };
        let (mut d, id) = room();
        set(&mut d, id, |light, _, _| *light = 0.0);
        d.scene.atmosphere.density = 0.05;
        let f = Fixture {
            type_id: "generic.spot".into(),
            mode: 0,
            patch: None,
            state: FixtureState { dimmer: 1.0, zoom_deg: 12.0, ..Default::default() },
        };
        // A vertical beam behind the back wall: in plain sight without the capture, hidden with it.
        add(&mut d, Vec3::new(0.0, 8.0, -6.0), Vec3::new(180.0, 0.0, 0.0), ObjectKind::Fixture(f));
        let beam = |r: &mut Renderer, d: &Document| {
            luma(at(&r.capture(&d.scene, &camera(), &options(RenderMode::Realistic)).unwrap().0, 0.5, 0.5))
        };
        let hidden = beam(&mut r, &d);
        d.execute(Command::SetVisible { id, visible: false }).unwrap();
        let seen = beam(&mut r, &d);
        assert!(seen > hidden + 10.0, "the wall hides the beam: {seen} vs {hidden}");
    }

    #[test]
    fn the_proxy_stands_in_where_splats_are_not_drawn() {
        let Some(mut r) = renderer() else { return };
        let (mut d, id) = room();
        let f = Fixture {
            type_id: "generic.spot".into(),
            mode: 0,
            patch: None,
            state: FixtureState { dimmer: 1.0, zoom_deg: 20.0, ..Default::default() },
        };
        add(&mut d, Vec3::new(0.0, 3.6, 2.0), Vec3::new(-90.0, 0.0, 0.0), ObjectKind::Fixture(f));
        for mode in [RenderMode::LuxMap, RenderMode::Clay, RenderMode::PathTraced] {
            let o = RenderOptions { path_spp: 16, ..options(mode) };
            let c = at(&r.capture(&d.scene, &camera(), &o).unwrap().0, 0.5, 0.33);
            assert!(luma(c) > 30.0, "{mode:?} shows the lit wall: {c:?}");
        }
        set(&mut d, id, |_, proxy, _| *proxy = true);
        let c = at(&r.capture(&d.scene, &camera(), &options(RenderMode::Realistic)).unwrap().0, 0.5, 0.33);
        assert!(luma(c) > 30.0, "the proxy on request: {c:?}");
    }
}
