//! Screen-space indirect light for Realistic mode: GTAO on the ambient term, one-bounce SSGI and
//! SSR, traced together at half resolution from the depth prepass, a small G-buffer the prepass
//! writes (normal, albedo, roughness) and the direct-lit HDR frame, then blurred and composited
//! additively into the HDR. See shaders/screen_space.wgsl.
// shortcut: no temporal accumulation (the blur alone hides the noise), SSR/SSGI only see what is on
// screen and in the current frame; add a history buffer when the TAA pass lands.

use crate::{DEPTH_FORMAT, HDR_FORMAT, gpu_timer::GpuTimer};
use bytemuck::{Pod, Zeroable};

const GBUF_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Index of the pass group in `gpu_timer::STAGES`.
pub const TIMER_STAGE: usize = 6;

/// Which effects run this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Effects {
    pub ao: bool,
    pub gi: bool,
    pub ssr: bool,
}

impl Effects {
    pub fn any(self) -> bool {
        self.ao || self.gi || self.ssr
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    ao: [f32; 4],
    gi: [f32; 4],
    rf: [f32; 4],
}

struct Targets {
    size: (u32, u32),
    generation: u64,
    gbuf: [wgpu::TextureView; 2],
    /// Half-res ping-pong pairs (gi, reflection): a is written by the trace and read by the composite.
    a: [wgpu::TextureView; 2],
    b: [wgpu::TextureView; 2],
    trace: wgpu::BindGroup,
    blur_h: wgpu::BindGroup,
    blur_v: wgpu::BindGroup,
    composite: wgpu::BindGroup,
}

pub struct ScreenSpace {
    layout: wgpu::BindGroupLayout,
    gbuf_pipeline: wgpu::RenderPipeline,
    trace: wgpu::RenderPipeline,
    blur_h: wgpu::RenderPipeline,
    blur_v: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    params: wgpu::Buffer,
    sampler: wgpu::Sampler,
    targets: Option<Targets>,
}

impl ScreenSpace {
    pub fn new(
        device: &wgpu::Device,
        group0: &wgpu::BindGroupLayout,
        scene_sm: &wgpu::ShaderModule,
        scene_layout: &wgpu::PipelineLayout,
        vertex_layouts: &[Option<wgpu::VertexBufferLayout>],
    ) -> Self {
        let sm = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("screen_space.wgsl"),
            source: wgpu::ShaderSource::Wgsl(
                format!("{}\n{}", include_str!("../../../shaders/common.wgsl"), include_str!("../../../shaders/screen_space.wgsl")).into(),
            ),
        });
        let tex = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let float = wgpu::TextureSampleType::Float { filterable: true };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("screen space"),
            entries: &[
                tex(0, wgpu::TextureSampleType::Depth),
                tex(1, float),
                tex(2, float),
                tex(3, float),
                tex(4, float),
                tex(5, float),
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<Params>() as u64),
                    },
                    count: None,
                },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("screen space"),
            bind_group_layouts: &[Some(group0), Some(&layout)],
            immediate_size: 0,
        });
        let gbuf_targets = [Some(GBUF_FORMAT.into()), Some(GBUF_FORMAT.into())];
        // The depth prepass again, with the G-buffer as colour: same depth state, so the depth is identical.
        let gbuf_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("depth prepass + gbuffer"),
            layout: Some(scene_layout),
            vertex: wgpu::VertexState {
                module: scene_sm,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: vertex_layouts,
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
                module: scene_sm,
                entry_point: Some("fs_gbuf"),
                compilation_options: Default::default(),
                targets: &gbuf_targets,
            }),
            multiview_mask: None,
            cache: None,
        });
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::REPLACE,
        };
        let fullscreen = |label, entry, targets: &[Option<wgpu::ColorTargetState>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &sm,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &sm,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let two = [Some(HDR_FORMAT.into()), Some(HDR_FORMAT.into())];
        let trace = fullscreen("ss trace", "fs_trace", &two);
        let blur_h = fullscreen("ss blur h", "fs_blur_h", &two);
        let blur_v = fullscreen("ss blur v", "fs_blur_v", &two);
        let composite = fullscreen(
            "ss composite",
            "fs_composite",
            &[Some(wgpu::ColorTargetState { format: HDR_FORMAT, blend: Some(additive), write_mask: wgpu::ColorWrites::ALL })],
        );
        Self {
            layout,
            gbuf_pipeline,
            trace,
            blur_h,
            blur_v,
            composite,
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("screen space params"),
                size: std::mem::size_of::<Params>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("screen space"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            targets: None,
        }
    }

    /// (Re)creates the half-res targets and bind groups when the frame size or the renderer's HDR /
    /// depth textures changed (`generation` is `Renderer::output_generation`).
    pub fn ensure(&mut self, device: &wgpu::Device, size: (u32, u32), generation: u64, depth: &wgpu::TextureView, hdr: &wgpu::TextureView) {
        if self.targets.as_ref().is_some_and(|t| t.size == size && t.generation == generation) {
            return;
        }
        let make = |label, (w, h): (u32, u32), format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let half = (size.0.div_ceil(2), size.1.div_ceil(2));
        let gbuf = [make("gbuf normal", size, GBUF_FORMAT), make("gbuf surface", size, GBUF_FORMAT)];
        let a = [make("ss gi a", half, HDR_FORMAT), make("ss refl a", half, HDR_FORMAT)];
        let b = [make("ss gi b", half, HDR_FORMAT), make("ss refl b", half, HDR_FORMAT)];
        let group = |gi: &wgpu::TextureView, refl: &wgpu::TextureView, hdr: &wgpu::TextureView| {
            let tv = |binding, v| wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::TextureView(v) };
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("screen space"),
                layout: &self.layout,
                entries: &[
                    tv(0, depth),
                    tv(1, &gbuf[0]),
                    tv(2, &gbuf[1]),
                    tv(3, gi),
                    tv(4, refl),
                    tv(5, hdr),
                    wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    wgpu::BindGroupEntry { binding: 7, resource: self.params.as_entire_binding() },
                ],
            })
        };
        self.targets = Some(Targets {
            size,
            generation,
            // Each pass binds the pair it does not write. The composite writes the HDR, so it gets a
            // spare texture in the HDR slot (it never reads it).
            trace: group(&b[0], &b[1], hdr),
            blur_h: group(&a[0], &a[1], hdr),
            blur_v: group(&b[0], &b[1], hdr),
            composite: group(&a[0], &a[1], &b[0]),
            gbuf,
            a,
            b,
        });
    }

    /// Colour attachments of the depth prepass when the effects are on.
    pub fn gbuf_attachments(&self) -> [Option<wgpu::RenderPassColorAttachment<'_>>; 2] {
        let t = self.targets.as_ref().expect("ensure() ran");
        let at = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })
        };
        [at(&t.gbuf[0]), at(&t.gbuf[1])]
    }

    pub fn gbuf_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.gbuf_pipeline
    }

    pub fn write_params(&self, queue: &wgpu::Queue, fx: Effects, exposure: f32) {
        let on = |b: bool| b as u32 as f32;
        let p = Params {
            // AO radius (m) and power; GI radius (m), strength and the radiance clamp (display 40, so
            // a bare lens cannot flood the neighbourhood); reflection reach (m) and strength.
            ao: [1.2, 1.4, on(fx.ao), on(fx.ssr)],
            gi: [4.0, 3.0, on(fx.gi), 40.0 / exposure.max(1e-6)],
            rf: [40.0, 1.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&p));
    }

    /// Trace, blur and composite into `hdr_view` (after the scene pass, before the haze).
    pub fn encode(&self, enc: &mut wgpu::CommandEncoder, group0: &wgpu::BindGroup, hdr_view: &wgpu::TextureView, timer: Option<&GpuTimer>) {
        let t = self.targets.as_ref().expect("ensure() ran");
        let attach = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })
        };
        let passes = [
            ("ss trace", &self.trace, &t.trace, [Some(&t.a[0]), Some(&t.a[1])]),
            ("ss blur h", &self.blur_h, &t.blur_h, [Some(&t.b[0]), Some(&t.b[1])]),
            ("ss blur v", &self.blur_v, &t.blur_v, [Some(&t.a[0]), Some(&t.a[1])]),
            ("ss composite", &self.composite, &t.composite, [None, None]),
        ];
        let last = passes.len() - 1;
        for (i, (label, pipeline, group, targets)) in passes.into_iter().enumerate() {
            let colors: Vec<_> = if i == last {
                // The HDR already holds the lit frame: keep it and add to it.
                vec![Some(wgpu::RenderPassColorAttachment {
                    view: hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })]
            } else {
                targets.into_iter().map(|v| attach(v.unwrap())).collect()
            };
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &colors,
                depth_stencil_attachment: None,
                timestamp_writes: timer.and_then(|t| t.writes(TIMER_STAGE, i == 0, i == last)),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group0, &[]);
            pass.set_bind_group(1, group, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}
