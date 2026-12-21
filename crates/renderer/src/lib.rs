//! GNOM3D Engine. Renders a `gnom3d_core::Scene` into an offscreen sRGB texture:
//!
//! 1. shadow pass: the most important luminaires get a depth map in a shared atlas (bigger tiles for
//!    the more important), drawing only the casters inside the frustum and only when the light or
//!    those casters changed since the map was last drawn,
//! 2. depth prepass, then the forward HDR pass (instanced primitives, the luminaires of each screen
//!    tile evaluated per pixel, shadowed),
//! 3. volumetric single-scattering pass at half resolution (analytic cone segments, adaptive
//!    shadowed samples), added back with a depth-aware upsample,
//! 4. temporal anti-aliasing (realistic mode): jittered projection resolved against the
//!    reprojected previous frame,
//! 5. bloom (HDR mip chain) + exposure (manual or metered) + tone mapping + dither.
//!
//! Realistic mode also runs screen-space AO, one-bounce GI and reflections (`screen_space`) between
//! the forward pass and the haze.
//!
//! Venue captures (`splat`) are blended into a layer of their own, lit per pixel like the rest and
//! laid over the scene before the haze; their proxy meshes cast the shadows.
//!
//! The same code path serves the desktop viewport (shared egui device), headless captures for
//! MCP/CLI and the benchmarks.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use gnom3d_core::camera::Camera;
use gnom3d_core::fixtures::PROFILE_SAMPLES;
use gnom3d_core::geometry::{self, Part, Primitive, Surface};
use gnom3d_core::photometry::{self, CUTOFF_TO_BEAM};
use gnom3d_core::{ObjectId, Scene, SceneObject};
use serde::{Deserialize, Serialize};
use std::time::Instant;

mod bvh;
pub mod gpu_timer;
mod mesh;
mod pathtrace;
mod screen_space;
mod splat;
mod tiles;

pub use wgpu;

const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const EXPOSURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
pub const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// Dynamic-offset stride for the per-light shadow matrix (uniform alignment).
const SHADOW_STRIDE: u64 = 256;
/// Radius of a luminaire's lens for shadow penumbrae.
// shortcut: one lens size for every fixture; read it from the fixture type if penumbrae need to differ.
const LENS_RADIUS: f32 = 0.08;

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
    /// Shadow map resolution of a mid-importance luminaire; the atlas is 16 of these wide.
    pub fn shadow_size(self) -> u32 {
        match self {
            Quality::UltraLow => 128,
            Quality::Low => 192,
            Quality::Medium => 256,
            Quality::High => 384,
            Quality::Ultra => 512,
        }
    }
    /// Shadow atlas budget: `(tile size, tile count)` per importance tier, most important first.
    /// The last tier gives small maps to the rest of a big rig (from Medium up): a light without a
    /// map shines through walls and people and washes the set out. Its maps are refreshed in turn
    /// (`DEFERRED_TIER`). Medium holds 368 maps in 50 MB.
    fn shadow_tiers(self) -> [(u32, u32); 5] {
        let s = self.shadow_size();
        let rest = if matches!(self, Quality::UltraLow | Quality::Low) { 0 } else { 256 };
        [(4 * s, 4), (2 * s, 12), (s, 32), (s / 2, 64), (s / 4, rest)]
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
    /// Screen-space AO, GI and reflections (Realistic mode); too costly for the two lowest profiles.
    pub fn screen_space(self) -> bool {
        !matches!(self, Quality::UltraLow | Quality::Low)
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

/// Display transform from scene radiance to the 8-bit output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToneMapper {
    /// Narkowicz fit of the ACES filmic curve (per channel: saturated colours skew in hue).
    Aces,
    /// AgX: highlights roll off to white without hue skew, at the price of a greyer, flatter image.
    Agx,
    /// Khronos PBR Neutral: colours below the knee stay as authored (LED colours keep their
    /// saturation and hue), the top of the range rolls off to white. Default for stage looks.
    #[default]
    Neutral,
}

impl ToneMapper {
    pub const ALL: [ToneMapper; 3] = [ToneMapper::Aces, ToneMapper::Agx, ToneMapper::Neutral];

    pub fn label(self) -> &'static str {
        match self {
            ToneMapper::Aces => "ACES",
            ToneMapper::Agx => "AgX",
            ToneMapper::Neutral => "Neutral",
        }
    }
}

/// Frames a still capture accumulates through TAA (the history weight ramps to its 1/10 floor).
const TAA_STILL_FRAMES: u32 = 16;
/// Frames of an unchanged view after which TAA has converged (e^-2.4 of the old image is left).
const TAA_SETTLE_FRAMES: u32 = 24;

/// Halton sequence value `i` (1-based) in `base`, in [0, 1).
fn halton(mut i: u32, base: u32) -> f32 {
    let (mut f, mut r) = (1.0, 0.0);
    while i > 0 {
        f /= base as f32;
        r += f * (i % base) as f32;
        i /= base;
    }
    r
}

/// Fraction of each strobe period the light is on (estimate for an LED strobe flash).
const STROBE_DUTY: f32 = 0.25;
/// Gobo image layers in the GPU texture array, shared by every fixture type in the scene.
const MAX_GOBO_LAYERS: u32 = 32;
const GOBO_SIZE: u32 = gnom3d_core::fixtures::GOBO_IMAGE_SIZE as u32;
/// `cone.y` at or above this selects gobo image layer `cone.y - GOBO_IMAGE_ID`; keep in sync with common.wgsl.
const GOBO_IMAGE_ID: u32 = 16;
/// Angle between the beam axis and each prism facet's copy (estimate for a 3-facet prism).
const PRISM_SPREAD_RAD: f32 = 0.105;

/// Same frame as `gobo_mask` in common.wgsl, so prism facets and gobos agree.
fn beam_basis(a: Vec3) -> (Vec3, Vec3) {
    let up = if a.y.abs() > 0.99 { Vec3::X } else { Vec3::Y };
    let u = up.cross(a).normalize();
    (u, a.cross(u))
}

/// What the frame is for. `Work` is the editing viewport: flat studio shading, beams as simple
/// cones, no shadows, haze, bloom or per-pixel show lighting, so it costs almost nothing.
/// `Realistic` is the full photometric simulation. The rest are analysis views of it: `LuxMap`
/// false-colours the illuminance from the show lights (see `LUX_STOPS`), `Clay` shows the lighting
/// on neutral grey matte without haze, `Wireframe` draws edges over a dark fill (work-style
/// viewport) and `BeamsOnly` keeps just the volumetric beams and lenses over black.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderMode {
    Work,
    #[default]
    Realistic,
    LuxMap,
    Clay,
    Wireframe,
    BeamsOnly,
    /// Progressive path tracer: every `render` call refines one picture until `path_max_samples`.
    PathTraced,
}

/// Lux-map colour stops (lux, sRGB). The ramp is log-interpolated between them and fades to black
/// below the first. Keep in sync with `lux_colour` in scene.wgsl; the desktop legend draws these.
pub const LUX_STOPS: [(f32, [u8; 3]); 8] = [
    (10.0, [40, 20, 110]),
    (50.0, [30, 80, 200]),
    (100.0, [20, 170, 210]),
    (300.0, [40, 190, 90]),
    (500.0, [170, 210, 40]),
    (1000.0, [250, 200, 30]),
    (3000.0, [240, 110, 30]),
    (10000.0, [230, 30, 50]),
];

#[derive(Clone, Debug)]
pub struct RenderOptions {
    pub mode: RenderMode,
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
    /// Glow around bright lenses and hot spots (fraction of the blurred HDR added back).
    pub bloom: f32,
    /// Objects drawn with the selection tint.
    pub selected: Vec<ObjectId>,
    pub frame: u32,
    /// Show clock in seconds: drives strobes and gobo/prism rotation.
    pub time_s: f32,
    pub tone_mapper: ToneMapper,
    /// Meter the exposure from the image (within a few stops of `exposure`) instead of fixing it.
    pub auto_exposure: bool,
    /// Temporal anti-aliasing and temporally accumulated haze (realistic mode only).
    pub taa: bool,
    /// Screen-space effects (Realistic mode, and only where `Quality::screen_space`): ambient
    /// occlusion, one-bounce indirect light, glossy reflections.
    pub ssao: bool,
    pub ssgi: bool,
    pub ssr: bool,
    /// `PathTraced`: samples per pixel added by each `render` call.
    pub path_spp: u32,
    /// `PathTraced`: the accumulation stops refining at this many samples per pixel.
    pub path_max_samples: u32,
    /// `PathTraced`: edge-aware denoise of the accumulation (fades out as the samples add up).
    pub path_denoise: bool,
    /// Camera colour and lens settings applied before the tone curve.
    pub look: Look,
    /// Auto exposure: stops brighter (+) or darker (-) than the metered value.
    pub ae_compensation_ev: f32,
}

/// What the camera does with the light after the lens: colour balance, grade and lens shading.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Look {
    /// White balance of the camera in kelvin: a light of this colour temperature renders white
    /// (6500 = daylight, neutral; 3200 = tungsten looks white, cool LEDs turn blue).
    pub white_balance_k: f32,
    /// Slope of the image around mid grey in log space (1 = as lit).
    pub contrast: f32,
    /// 0 = black and white, 1 = as lit.
    pub saturation: f32,
    /// Lens darkening towards the corners, 0..1.
    pub vignette: f32,
}

impl Default for Look {
    fn default() -> Self {
        Self { white_balance_k: 6500.0, contrast: 1.0, saturation: 1.0, vignette: 0.0 }
    }
}

impl Look {
    /// Per-channel gains that turn a `white_balance_k` light neutral, unit luminance.
    pub fn white_balance_gains(&self) -> [f32; 3] {
        // The same colour of a light at a colour temperature as the fixtures use.
        let bb = |k: f32| glam::Vec3::from(gnom3d_core::photometry::cct_to_rgb(k)).max(glam::Vec3::splat(1e-4));
        let g = bb(6500.0) / bb(self.white_balance_k);
        (g / g.dot(glam::Vec3::new(0.2126, 0.7152, 0.0722))).to_array()
    }

    /// `Globals::grade` and `grade2` (the last value is the auto exposure blend of this frame).
    fn rows(&self, ae_compensation_ev: f32, ae_blend: f32) -> [[f32; 4]; 2] {
        let [r, g, b] = self.white_balance_gains();
        [[r, g, b, self.contrast.max(0.05)], [self.saturation.max(0.0), self.vignette.clamp(0.0, 1.0), ae_compensation_ev.exp2(), ae_blend]]
    }
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            mode: RenderMode::Realistic,
            width: 1280,
            height: 720,
            quality: Quality::Medium,
            exposure: 0.02,
            ambient_lux: 12.0,
            work_light: None,
            grid: true,
            bloom: 0.05,
            selected: Vec::new(),
            frame: 0,
            time_s: 0.0,
            tone_mapper: ToneMapper::default(),
            auto_exposure: false,
            taa: true,
            ssao: true,
            ssgi: true,
            ssr: true,
            path_spp: 1,
            path_max_samples: 1024,
            path_denoise: true,
            look: Look::default(),
            ae_compensation_ev: 0.0,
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
    /// Lights a pixel walks on average (whole-screen ones plus its tile's), and the whole-screen ones.
    pub lights_per_pixel: f32,
    pub global_lights: u32,
    /// `PathTraced`: samples per pixel accumulated so far.
    pub samples: u32,
    /// Luminaires with a shadow map this frame, and how many of those maps were drawn again
    /// (the rest were reused from an earlier frame).
    pub shadow_maps: u32,
    pub shadow_redrawn: u32,
    /// Splats of venue captures sent to the GPU.
    pub splats: u64,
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
    /// Per haze volume: rows 0..3 of its world-to-local affine matrix, then (half size, density).
    haze: [[f32; 4]; 4 * gnom3d_core::MAX_HAZE_VOLUMES],
    /// x = haze volume count, y = light tiles across, z = tile size (px).
    misc: [u32; 4],
    /// x = LED screens acting as area lights. Per screen, 4 rows: centre + half width, right axis +
    /// half height, normal, radiance (rgb, cd/m²).
    screen_count: [u32; 4],
    screens: [[f32; 4]; 4 * MAX_SCREEN_LIGHTS],
    /// Previous frame's view-projection without jitter.
    prev_view_proj: [[f32; 4]; 4],
    /// xy = jitter in NDC (already in `view_proj`), z = weight of the current frame in the TAA blend (0 = no history).
    taa: [f32; 4],
    /// x = tone mapper, y = auto exposure, z = dither, w = restart the exposure history.
    post: [u32; 4],
    /// rgb = white balance gains, w = contrast.
    grade: [f32; 4],
    /// x = saturation, y = vignette, z = auto exposure compensation (linear), w = auto exposure blend.
    grade2: [f32; 4],
}

/// Most lit LED screens that cast light on the scene (keep in sync with `scene.wgsl` loops).
const MAX_SCREEN_LIGHTS: usize = 16;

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

/// Emitted white luminance (cd/m²) of a lit LED screen face at full DMX (255).
const LED_SCREEN_LUMINANCE: f32 = 80.0;

/// Mean linear colour of an sRGB RGBA8 buffer, from at most ~1024 evenly spaced pixels.
fn mean_linear(rgba: &[u8]) -> Vec3 {
    let n = rgba.len() / 4;
    let step = (n / 1024).max(1);
    let lin = |b: u8| {
        let c = b as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let (mut sum, mut k) = (Vec3::ZERO, 0.0f32);
    for p in rgba.as_chunks::<4>().0.iter().step_by(step) {
        sum += Vec3::new(lin(p[0]), lin(p[1]), lin(p[2]));
        k += 1.0;
    }
    sum / k.max(1.0)
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ScreenUniform {
    model: [[f32; 4]; 4],
    params: [f32; 4],
}

struct ScreenGpu {
    size: (u16, u16),
    texture: wgpu::Texture,
    uniform_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    last_pixels: Vec<u8>,
    /// The texture holds the dark fallback (the screen has no pixels), so `last_pixels` is empty.
    dark: bool,
    /// Mean linear colour of `last_pixels`, the colour the screen lights the scene with.
    mean: Vec3,
}

/// Instances (with their world bounding spheres: xyz centre, w radius) of one kind of mesh.
#[derive(Default)]
struct Batch {
    inst: Vec<Instance>,
    sphere: Vec<glam::Vec4>,
}

/// Instances of one object from the last frame it was built, reused while nothing it depends on changes.
struct CachedObject {
    /// The object as built; `None` for LED screens (their pixels are checked by the texture upload).
    obj: Option<SceneObject>,
    world: Mat4,
    selected: bool,
    /// Address of the model asset the geometry came from (0 if none): a replaced asset rebuilds.
    asset: usize,
    stamp: u64,
    cubes: Batch,
    cylinders: Batch,
    /// Shadow-caster boxes of fixture bodies.
    proxies: Batch,
    /// Model instances keyed by scene asset id, or `family:<n>`.
    models: Vec<(String, Instance, glam::Vec4)>,
}

impl CachedObject {
    /// Same instance counts and model meshes: new instances can overwrite the old ones in place.
    fn same_shape(&self, o: &CachedObject) -> bool {
        self.cubes.inst.len() == o.cubes.inst.len()
            && self.cylinders.inst.len() == o.cylinders.inst.len()
            && self.proxies.inst.len() == o.proxies.inst.len()
            && self.models.len() == o.models.len()
            && self.models.iter().zip(&o.models).all(|(a, b)| a.0 == b.0)
    }
}

/// Where an object's instances sit in the instance buffer.
struct Slot {
    cube_at: usize,
    /// Index among the cylinders (they follow all the cubes).
    cylinder_at: usize,
    proxy_at: usize,
    model_at: Vec<usize>,
}

/// The GPU instance of a part of surface `kind` (0 matte, 1 metal, 2 emissive, 3 floor).
fn make_instance(p: &Part, kind: f32, selected: bool) -> Instance {
    Instance {
        model: p.matrix.to_cols_array_2d(),
        color: [p.color.x, p.color.y, p.color.z, if p.surface == Surface::Emissive { p.emission } else { 0.0 }],
        // z = roughness, w = metalness. shortcut: derived from the surface kind; a per-part
        // value in `Part` (and the project file) is the upgrade.
        material: match kind as u32 {
            1 => [kind, if selected { 1.0 } else { 0.0 }, 0.35, 1.0],
            // Stage floors, grass and painted set pieces are matte (the path tracer treats them as
            // Lambert): a glossy floor streaked every stage light across the audience.
            3 => [kind, 0.0, 0.85, 0.0],
            _ => [kind, if selected { 1.0 } else { 0.0 }, 0.8, 0.0],
        },
    }
}

/// Hidden instances a visible range may swallow rather than split into two draw calls.
const CULL_GAP: u32 = 32;

/// World bounding sphere of `inst` drawn with a mesh whose object-space sphere is `bounds`.
fn world_sphere(inst: &Instance, bounds: glam::Vec4) -> glam::Vec4 {
    let model = Mat4::from_cols_array_2d(&inst.model);
    let scale = model.x_axis.truncate().length().max(model.y_axis.truncate().length()).max(model.z_axis.truncate().length());
    model.transform_point3(bounds.truncate()).extend(bounds.w * scale)
}

/// One tile of the shadow atlas.
struct ShadowSlot {
    x: u32,
    y: u32,
    size: u32,
    tier: u8,
    /// Light index that drew it last, `u32::MAX` if none.
    owner: u32,
    /// Hash of what the tile holds (light matrix and casters); a map is only redrawn when it changes.
    hash: u64,
    /// Light the map was last drawn for, with the matrix and parameters it was drawn with: a
    /// deferred map is read with these until its turn to redraw comes.
    drawn: Option<(u32, ShadowInfo)>,
}

/// Maps of this tier and below are redrawn one frame in `DEFERRED_TURNS` (a quarter each frame):
/// the least important lights' shadows trail a moving head by up to 3 frames, for a quarter of the cost.
const DEFERRED_TIER: u8 = 4;
const DEFERRED_TURNS: u32 = 4;

struct Shadows {
    /// The quality the atlas was sized for (None: the 1×1 placeholder).
    quality: Option<Quality>,
    view: wgpu::TextureView,
    slots: Vec<ShadowSlot>,
}

/// What the shaders read per light, indexed like `lights` (see `ShadowInfo` in common.wgsl).
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct ShadowInfo {
    view_proj: [[f32; 4]; 4],
    rect: [f32; 4],
    params: [f32; 4],
}

/// Gives the most important lights (`scores`, 0 = never) the atlas tiles, best tier first. A light
/// that held a tile of the right tier keeps it (and its cached map); a held tile is favoured so the
/// ranking does not flicker. Returns each light's tile.
fn assign_slots(slots: &mut [ShadowSlot], scores: &[f32]) -> Vec<Option<usize>> {
    let held: Vec<Option<usize>> = {
        let mut h = vec![None; scores.len()];
        for (k, s) in slots.iter().enumerate() {
            if let Some(slot) = h.get_mut(s.owner as usize) {
                *slot = Some(k);
            }
        }
        h
    };
    let mut order: Vec<usize> = (0..scores.len()).filter(|&i| scores[i] > 0.0).collect();
    let key = |i: usize| scores[i] * if held[i].is_some() { 1.25 } else { 1.0 };
    order.sort_by(|&a, &b| key(b).total_cmp(&key(a)));
    let tiers = slots.iter().map(|s| s.tier as usize + 1).max().unwrap_or(0);
    let capacity: Vec<usize> = (0..tiers).map(|t| slots.iter().filter(|s| s.tier as usize == t).count()).collect();
    let mut out = vec![None; scores.len()];
    let mut pending: Vec<(usize, usize)> = Vec::new();
    let (mut tier, mut left) = (0, capacity.first().copied().unwrap_or(0));
    let mut kept = vec![false; slots.len()];
    for i in order {
        while left == 0 && tier + 1 < tiers {
            tier += 1;
            left = capacity[tier];
        }
        if left == 0 {
            break;
        }
        left -= 1;
        match held[i] {
            Some(k) if slots[k].tier as usize == tier => {
                out[i] = Some(k);
                kept[k] = true;
            }
            _ => pending.push((i, tier)),
        }
    }
    for (i, tier) in pending {
        let k = (0..slots.len()).find(|&k| !kept[k] && slots[k].tier as usize == tier).expect("a free tile in every tier with demand");
        out[i] = Some(k);
        kept[k] = true;
    }
    for s in slots.iter_mut() {
        s.owner = u32::MAX;
    }
    for (i, k) in out.iter().enumerate() {
        if let Some(k) = k {
            slots[*k].owner = i as u32;
        }
    }
    out
}

/// How much a light deserves a shadow map: peak intensity times the screen tiles its beam covers,
/// falling off with distance from the camera. 0 when it is off screen.
fn shadow_importance(l: &GpuLight, view_proj: Mat4, width: u32, height: u32, eye: Vec3) -> f32 {
    let area = tiles::covered_tiles(l, view_proj, width, height) as f32;
    let peak = l.color[0].max(l.color[1]).max(l.color[2]);
    peak * area / (10.0 + eye.distance(Vec3::from_slice(&l.pos[..3])))
}

/// FNV-1a step over one 32-bit word.
fn mix(h: u64, x: u32) -> u64 {
    (h ^ x as u64).wrapping_mul(0x100000001b3)
}

struct Targets {
    size: (u32, u32),
    /// Mip 0 of the HDR target (render attachment).
    hdr_view: wgpu::TextureView,
    /// Bloom chain: (target view of mip k, bind group reading mip k-1), for k = 1..mips.
    bloom_chain: Vec<(wgpu::TextureView, wgpu::BindGroup)>,
    depth_view: wgpu::TextureView,
    output: wgpu::Texture,
    output_view: wgpu::TextureView,
    /// `output` without the sRGB decode on sampling: what egui wants.
    ui_view: wgpu::TextureView,
    depth_group: wgpu::BindGroup,
    hdr_group: wgpu::BindGroup,
    /// Half-resolution volumetric target (rgb = in-scattered light, a = view distance it was
    /// integrated to) and the group the upsample reads it through, with the full depth.
    vol_view: wgpu::TextureView,
    upsample_group: wgpu::BindGroup,
    /// TAA history, ping-pong: `taa_groups[i]` resolves into `history_views[i]` reading the other one.
    history: [wgpu::Texture; 2],
    history_views: [wgpu::TextureView; 2],
    taa_groups: [wgpu::BindGroup; 2],
    /// Metered exposure (1×1), ping-pong: `exposure_ae[i]` writes `exposure_views[i]`, `exposure_groups[i]` reads it.
    exposure_views: [wgpu::TextureView; 2],
    exposure_ae: [wgpu::BindGroup; 2],
    exposure_groups: [wgpu::BindGroup; 2],
}

/// What the TAA and auto exposure carry from frame to frame.
#[derive(Default)]
struct TaaState {
    /// Frames resolved into the history since it was last reset (0 = nothing to blend with).
    age: u32,
    /// Index of the history texture written last frame; likewise the exposure texture.
    written: usize,
    exposure_written: usize,
    exposure_valid: bool,
    prev_vp: Mat4,
    prev_eye: Vec3,
    prev_forward: Vec3,
    prev_ortho: bool,
    lights_hash: u64,
    /// Frames since the view or the lights last changed.
    settle: u32,
    active: bool,
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    scene_pipeline: wgpu::RenderPipeline,
    work_pipeline: wgpu::RenderPipeline,
    beam_cone_pipeline: wgpu::RenderPipeline,
    depth_pipeline: wgpu::RenderPipeline,
    screen_pipeline: wgpu::RenderPipeline,
    screen_layout: wgpu::BindGroupLayout,
    screen_sampler: wgpu::Sampler,
    screen_gpus: std::collections::HashMap<ObjectId, ScreenGpu>,
    screen_draws: Vec<ObjectId>,
    /// Number of RGBA texture uploads performed for LED screens (increases only when pixels change).
    pub screen_texture_uploads: u64,
    volume_pipeline: wgpu::RenderPipeline,
    upsample_pipeline: wgpu::RenderPipeline,
    tonemap_pipeline: wgpu::RenderPipeline,
    taa_pipeline: wgpu::RenderPipeline,
    exposure_pipeline: wgpu::RenderPipeline,
    downsample_pipeline: wgpu::RenderPipeline,
    linear_sampler: wgpu::Sampler,
    shadow_pipeline: wgpu::RenderPipeline,
    shadow_clear_pipeline: wgpu::RenderPipeline,
    shadow_uniform: wgpu::Buffer,
    shadow_layout: wgpu::BindGroupLayout,
    /// Per shadowed light, the caster instances inside its frustum (indices into the instances).
    caster_ids_buf: wgpu::Buffer,
    shadow_info_buf: wgpu::Buffer,
    shadow_sampler: wgpu::Sampler,
    shadows: Shadows,
    globals_buf: wgpu::Buffer,
    lights_buf: wgpu::Buffer,
    lights_cap: usize,
    /// Measured beam profiles, `PROFILE_SAMPLES` floats each; a light uses one through color.w.
    profiles: Vec<f32>,
    profiles_buf: wgpu::Buffer,
    profiles_cap: usize,
    /// Gobo images of the fixture types in use, one layer each (`GOBO_SIZE`², R8).
    gobo_tex: wgpu::Texture,
    gobo_view: wgpu::TextureView,
    /// Address of each type's `gobo_images` uploaded, in layer order (types are `'static`).
    gobo_keys: Vec<usize>,
    /// Per screen tile `(first, count)` into `tile_lights_buf` (see `tiles`).
    tile_ranges_buf: wgpu::Buffer,
    tile_lights_buf: wgpu::Buffer,
    group0_layout: wgpu::BindGroupLayout,
    group0: wgpu::BindGroup,
    depth_layout: wgpu::BindGroupLayout,
    upsample_layout: wgpu::BindGroupLayout,
    hdr_layout: wgpu::BindGroupLayout,
    taa_layout: wgpu::BindGroupLayout,
    ae_layout: wgpu::BindGroupLayout,
    exposure_layout: wgpu::BindGroupLayout,
    taa: TaaState,
    meshes: [mesh::GpuMesh; 2],
    instance_buf: wgpu::Buffer,
    instance_cap: usize,
    targets: Option<Targets>,
    /// Bumped whenever the output texture is recreated (consumers must re-bind it).
    pub output_generation: u64,
    parts: Vec<Part>,
    /// Instances are stored cubes first, then cylinders, then models, then shadow proxies.
    instances: Vec<Instance>,
    /// World bounding sphere of each instance, same order.
    spheres: Vec<glam::Vec4>,
    obj_cache: std::collections::HashMap<ObjectId, CachedObject>,
    build_stamp: u64,
    /// `instances` differs from what `instance_buf` holds.
    instances_dirty: bool,
    /// Frames this renderer drew: paces the deferred shadow maps and the TAA jitter whatever rate
    /// the caller draws at (\`RenderOptions::frame\` is the caller's clock).
    drawn_frames: u32,
    /// Light count of the last frame: a change renumbers the lights, so no deferred map is reused.
    last_light_count: usize,
    /// Visible objects, in order, and the slot of each, as of the last full layout of `instances`.
    layout: Vec<ObjectId>,
    slots: std::collections::HashMap<ObjectId, Slot>,
    cube_count: u32,
    /// Bounding boxes of the fixture bodies: cubes that only cast shadows (see `cull_casters`).
    proxy_range: std::ops::Range<u32>,
    /// Imported models: instance range per asset (after cubes and cylinders) and GPU mesh cache.
    model_batches: Vec<(String, std::ops::Range<u32>)>,
    model_meshes: std::collections::HashMap<String, mesh::GpuMesh>,
    splats: splat::Splats,
    /// Proxy pieces of the captures in use and their colours, by `splat:<asset>:<cuts>`.
    splat_chunks: std::collections::HashMap<String, Vec<(mesh::MeshData, Vec3)>>,
    /// A capture brings its own ground: the built-in floor (instance 0) is left out.
    hide_floor: bool,
    /// Light of the captured venue (lux), already part of the ambient light of the frame.
    house_lux: f32,
    lights: Vec<GpuLight>,
    /// Rows of the LED screens that light the scene (see `Globals::screens`).
    screen_lights: Vec<[f32; 4]>,
    /// Lights[..beam_lights] are show fixtures (also scattered in haze); the rest are work lights.
    beam_lights: u32,
    pub adapter_info: Option<wgpu::AdapterInfo>,
    gpu_timer: Option<gpu_timer::GpuTimer>,
    /// When the last frame was drawn, to ease the auto exposure by time.
    ae_clock: Option<std::time::Instant>,
    lux_pipeline: wgpu::RenderPipeline,
    clay_pipeline: wgpu::RenderPipeline,
    beams_only_pipeline: wgpu::RenderPipeline,
    tonemap_raw_pipeline: wgpu::RenderPipeline,
    /// Wireframe fill and edge pipelines; None when the device lacks `POLYGON_MODE_LINE`, in which
    /// case Wireframe falls back to the work shading.
    wire_pipelines: Option<(wgpu::RenderPipeline, wgpu::RenderPipeline)>,
    ss: screen_space::ScreenSpace,
    path: Option<pathtrace::PathState>,
    /// Path trace with the GPU's ray tracing hardware when the device has ray queries (tests turn
    /// it off to check the software traversal against it).
    pub(crate) path_hardware: bool,
    /// The last frame reused a shadow map drawn for an older view of its light.
    stale_shadows: bool,
}

/// Device features, limits and opt-ins the renderer uses where the adapter has them: line fill
/// for Wireframe, timestamps for benchmarks, ray queries for hardware path tracing.
pub fn device_wishes(adapter: &wgpu::Adapter) -> (wgpu::Features, wgpu::Limits, wgpu::ExperimentalFeatures) {
    let wanted = wgpu::Features::POLYGON_MODE_LINE | wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::EXPERIMENTAL_RAY_QUERY;
    let mut features = adapter.features() & wanted;
    // The software fallback must also work where the driver fails to open a device with ray queries.
    if std::env::var_os("GNOM3D_SOFTWARE_RT").is_some() {
        features.remove(wgpu::Features::EXPERIMENTAL_RAY_QUERY);
    }
    let max_tex = adapter.limits().max_texture_dimension_2d.min(8192);
    let mut limits = wgpu::Limits { max_texture_dimension_2d: max_tex, ..wgpu::Limits::default() };
    // Room for venue captures (32 bytes a splat) where the GPU has it.
    let has = adapter.limits();
    limits.max_buffer_size = limits.max_buffer_size.max(has.max_buffer_size.min(1 << 30));
    limits.max_storage_buffer_binding_size = limits.max_storage_buffer_binding_size.max(has.max_storage_buffer_binding_size.min(1 << 30));
    let mut experimental = wgpu::ExperimentalFeatures::disabled();
    if features.contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY) {
        limits = limits.using_acceleration_structure_values(adapter.limits());
        // SAFETY: wgpu marks ray queries experimental; they are only used by the path tracer, which
        // keeps its software traversal for devices without them.
        experimental = unsafe { wgpu::ExperimentalFeatures::enabled() };
    }
    (features, limits, experimental)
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
        let (required_features, required_limits, experimental_features) = device_wishes(&adapter);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("gnom3d-headless"),
            required_features,
            required_limits,
            experimental_features,
            ..Default::default()
        }))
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
        let screen_sm = module("screen.wgsl", include_str!("../../../shaders/screen.wgsl"));
        let volume_sm = module("volume.wgsl", include_str!("../../../shaders/volume.wgsl"));
        let tonemap_sm = module("tonemap.wgsl", include_str!("../../../shaders/tonemap.wgsl"));
        let downsample_sm = module("downsample.wgsl", include_str!("../../../shaders/downsample.wgsl"));
        let taa_sm = module("taa.wgsl", include_str!("../../../shaders/taa.wgsl"));
        let exposure_sm = module("exposure.wgsl", include_str!("../../../shaders/exposure.wgsl"));
        let shadow_sm = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shadow.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../../../shaders/shadow.wgsl").into()),
        });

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
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: vf,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: vf,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 9,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let ro_storage = |binding, visibility| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let shadow_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow matrix"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(64),
                    },
                    count: None,
                },
                ro_storage(1, wgpu::ShaderStages::VERTEX),
                ro_storage(2, wgpu::ShaderStages::VERTEX),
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
        let tex_entry = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let upsample_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("volume upsample"),
            entries: &[tex_entry(0, wgpu::TextureSampleType::Depth), tex_entry(1, wgpu::TextureSampleType::Float { filterable: false })],
        });
        // HDR with its mip chain + a linear sampler: read by the tone map and by each downsample step.
        let hdr_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hdr"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let unfiltered = wgpu::TextureSampleType::Float { filterable: false };
        let exposure_layout = tex_layout("exposure", unfiltered);
        let ae_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("auto exposure"),
            entries: &[tex_entry(0, unfiltered), tex_entry(1, unfiltered)],
        });
        let taa_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("taa"),
            entries: &[
                tex_entry(0, unfiltered),
                tex_entry(1, wgpu::TextureSampleType::Float { filterable: true }),
                tex_entry(2, wgpu::TextureSampleType::Depth),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let screen_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("led screen"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: vf,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<ScreenUniform>() as u64),
                    },
                    count: None,
                },
            ],
        });

        let layout = |groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: groups, immediate_size: 0 })
        };
        let scene_layout = layout(&[Some(&group0_layout)]);
        let screen_pipeline_layout = layout(&[Some(&group0_layout), Some(&screen_layout)]);
        let volume_layout = layout(&[Some(&group0_layout), Some(&depth_layout)]);
        let upsample_pipeline_layout = layout(&[Some(&group0_layout), Some(&upsample_layout)]);
        let tonemap_layout = layout(&[Some(&group0_layout), Some(&hdr_layout), Some(&exposure_layout)]);
        let taa_pipeline_layout = layout(&[Some(&group0_layout), Some(&taa_layout)]);
        let ae_pipeline_layout = layout(&[Some(&group0_layout), Some(&ae_layout)]);
        let shadow_pipeline_layout = layout(&[Some(&shadow_layout)]);
        let downsample_layout = layout(&[Some(&group0_layout), Some(&hdr_layout)]);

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
        // Depth prepass, then shading at `LessEqual` without depth writes: each pixel runs the light
        // loop once, for the surface that is actually visible, instead of once per overlapping layer.
        let hdr_target = [Some(wgpu::ColorTargetState::from(HDR_FORMAT))];
        // `entry` None = depth only; `write` = depth writes at `Less` (else `LessEqual` read-only).
        let scene_pipe = |label, entry: Option<&'static str>, write: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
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
                    depth_write_enabled: Some(write),
                    depth_compare: Some(if write { wgpu::CompareFunction::Less } else { wgpu::CompareFunction::LessEqual }),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: entry.map(|entry| wgpu::FragmentState {
                    module: &scene_sm,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &hdr_target,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let depth_pipeline = scene_pipe("depth prepass", None, true);
        let scene_pipeline = scene_pipe("scene", Some("fs_main"), false);
        // Work mode shades so little that a prepass would cost more than the overdraw it saves.
        let work_pipeline = scene_pipe("work", Some("fs_work"), true);
        let lux_pipeline = scene_pipe("lux map", Some("fs_lux"), false);
        let clay_pipeline = scene_pipe("clay", Some("fs_clay"), false);
        let beams_only_pipeline = scene_pipe("beams only", Some("fs_beams_only"), false);
        // Edges need line fill mode (desktop requests it from eframe too); without it Wireframe is the work shading.
        let wire_pipelines = device.features().contains(wgpu::Features::POLYGON_MODE_LINE).then(|| {
            let edges = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("wire edges"),
                layout: Some(&scene_layout),
                vertex: wgpu::VertexState {
                    module: &scene_sm,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &vertex_layouts,
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: Some(wgpu::Face::Back),
                    polygon_mode: wgpu::PolygonMode::Line,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    // Pull the edges toward the eye so they win the tie with their own fill.
                    bias: wgpu::DepthBiasState { constant: -2, slope_scale: -1.0, clamp: 0.0 },
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &scene_sm,
                    entry_point: Some("fs_wire"),
                    compilation_options: Default::default(),
                    targets: &hdr_target,
                }),
                multiview_mask: None,
                cache: None,
            });
            (scene_pipe("wire fill", Some("fs_wire_fill"), true), edges)
        });
        // Work-mode beams: the cylinder mesh bent into a cone per light, added over the scene.
        let beam_cone_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("beam cones"),
            layout: Some(&scene_layout),
            vertex: wgpu::VertexState {
                module: &scene_sm,
                entry_point: Some("vs_beam"),
                compilation_options: Default::default(),
                buffers: &vertex_layouts[..1],
            },
            primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &scene_sm,
                entry_point: Some("fs_beam"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::REPLACE,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let screen_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("led screen"),
            layout: Some(&screen_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &screen_sm,
                entry_point: Some("vs_screen"),
                compilation_options: Default::default(),
                buffers: &[],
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
                module: &screen_sm,
                entry_point: Some("fs_screen"),
                compilation_options: Default::default(),
                targets: &[Some(HDR_FORMAT.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let screen_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("led screen nearest"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shadow"),
            layout: Some(&shadow_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shadow_sm,
                entry_point: Some("vs_shadow"),
                compilation_options: Default::default(),
                buffers: &vertex_layouts[..1],
            },
            // Thin parts (truss tubes, decks seen edge-on) must cast from both sides.
            primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: wgpu::DepthBiasState { constant: 2, slope_scale: 2.0, clamp: 0.0 },
            }),
            multisample: Default::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });
        // Clears one atlas tile to the far plane: a triangle over the viewport that always passes.
        let shadow_clear_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shadow clear"),
            layout: Some(&shadow_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shadow_sm,
                entry_point: Some("vs_clear"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });
        let caster_ids_buf = Self::u32_buffer(&device, "caster ids", 1024);
        let shadow_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shadow matrices (uniform)"),
            // One dynamic-offset slot per shadow map of the largest atlas.
            size: SHADOW_STRIDE * Quality::Ultra.shadow_tiers().iter().map(|t| t.1 as u64).sum::<u64>(),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let lights_cap = 64;
        let shadow_info_buf = Self::shadow_info_buffer(&device, lights_cap);
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let shadows = Self::shadow_atlas(&device, None);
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
        let volume_pipeline = fullscreen("volume", &volume_layout, &volume_sm, "fs_volume", HDR_FORMAT, None);
        let upsample_pipeline =
            fullscreen("volume upsample", &upsample_pipeline_layout, &volume_sm, "fs_upsample", HDR_FORMAT, Some(additive));
        let tonemap_pipeline = fullscreen("tonemap", &tonemap_layout, &tonemap_sm, "fs_tonemap", OUTPUT_FORMAT, None);
        let tonemap_raw_pipeline = fullscreen("lux passthrough", &tonemap_layout, &tonemap_sm, "fs_passthrough", OUTPUT_FORMAT, None);
        let taa_pipeline = fullscreen("taa", &taa_pipeline_layout, &taa_sm, "fs_taa", HDR_FORMAT, None);
        let exposure_pipeline = fullscreen("exposure", &ae_pipeline_layout, &exposure_sm, "fs_exposure", EXPOSURE_FORMAT, None);
        let downsample_pipeline = fullscreen("downsample", &downsample_layout, &downsample_sm, "fs_down", HDR_FORMAT, None);
        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear clamp"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let lights_buf = Self::storage(&device, lights_cap);
        let profiles_cap = 4;
        let profiles_buf = Self::profile_buffer(&device, profiles_cap);
        let gobo_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gobo images"),
            size: wgpu::Extent3d { width: GOBO_SIZE, height: GOBO_SIZE, depth_or_array_layers: MAX_GOBO_LAYERS },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let gobo_view = gobo_tex
            .create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        let tile_ranges_buf = Self::u32_buffer(&device, "light tiles", 4096);
        let tile_lights_buf = Self::u32_buffer(&device, "tile lights", 65536);
        let group0 = Self::make_group0(
            &device,
            &group0_layout,
            &globals_buf,
            &lights_buf,
            &shadows.view,
            &shadow_sampler,
            &shadow_info_buf,
            &profiles_buf,
            (&gobo_view, &linear_sampler),
            (&tile_ranges_buf, &tile_lights_buf),
        );
        let instance_cap = 1024;
        let instance_buf = Self::instance_buffer(&device, instance_cap);
        let meshes = [mesh::GpuMesh::new(&device, &mesh::cube()), mesh::GpuMesh::new(&device, &mesh::cylinder(24))];
        let gpu_timer = gpu_timer::GpuTimer::new(&device, &queue);
        let ss = screen_space::ScreenSpace::new(&device, &group0_layout, &scene_sm, &scene_layout, &vertex_layouts);

        let splats = splat::Splats::new(&device, &group0_layout);
        Self {
            lux_pipeline,
            clay_pipeline,
            beams_only_pipeline,
            tonemap_raw_pipeline,
            wire_pipelines,
            ss,
            gpu_timer,
            ae_clock: None,
            device,
            queue,
            scene_pipeline,
            work_pipeline,
            beam_cone_pipeline,
            depth_pipeline,
            screen_pipeline,
            screen_layout,
            screen_sampler,
            screen_gpus: Default::default(),
            screen_draws: Vec::new(),
            screen_texture_uploads: 0,
            volume_pipeline,
            upsample_pipeline,
            tonemap_pipeline,
            taa_pipeline,
            exposure_pipeline,
            downsample_pipeline,
            linear_sampler,
            shadow_pipeline,
            shadow_clear_pipeline,
            shadow_uniform,
            shadow_layout,
            caster_ids_buf,
            shadow_info_buf,
            shadow_sampler,
            shadows,
            globals_buf,
            lights_buf,
            lights_cap,
            profiles: Vec::new(),
            profiles_buf,
            profiles_cap,
            gobo_tex,
            gobo_view,
            gobo_keys: Vec::new(),
            tile_ranges_buf,
            tile_lights_buf,
            group0_layout,
            group0,
            depth_layout,
            upsample_layout,
            hdr_layout,
            taa_layout,
            ae_layout,
            exposure_layout,
            taa: TaaState::default(),
            meshes,
            instance_buf,
            instance_cap,
            targets: None,
            output_generation: 0,
            parts: Vec::new(),
            instances: Vec::new(),
            cube_count: 0,
            spheres: Vec::new(),
            obj_cache: Default::default(),
            build_stamp: 0,
            instances_dirty: true,
            drawn_frames: 0,
            last_light_count: 0,
            layout: Vec::new(),
            slots: Default::default(),
            proxy_range: 0..0,
            model_batches: Vec::new(),
            model_meshes: Default::default(),
            splats,
            splat_chunks: Default::default(),
            hide_floor: false,
            house_lux: 0.0,
            lights: Vec::new(),
            screen_lights: Vec::new(),
            beam_lights: 0,
            adapter_info: None,
            path: None,
            // GNOM3D_SOFTWARE_RT=1 forces the software traversal (a driver with broken ray queries).
            path_hardware: std::env::var_os("GNOM3D_SOFTWARE_RT").is_none(),
            stale_shadows: false,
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

    fn shadow_info_buffer(device: &wgpu::Device, cap: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shadow info"),
            size: (cap * std::mem::size_of::<ShadowInfo>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Storage buffer of `len` u32 (at least one, as bindings cannot be empty).
    fn u32_buffer(device: &wgpu::Device, label: &str, len: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: (len.max(1) * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn profile_buffer(device: &wgpu::Device, cap: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("beam profiles"),
            size: (cap * PROFILE_SAMPLES * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn instance_buffer(device: &wgpu::Device, cap: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("instances"),
            size: (cap * std::mem::size_of::<Instance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn shadow_group(&self) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow matrix"),
            layout: &self.shadow_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.shadow_uniform,
                        offset: 0,
                        size: wgpu::BufferSize::new(64),
                    }),
                },
                wgpu::BindGroupEntry { binding: 1, resource: self.instance_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: self.caster_ids_buf.as_entire_binding() },
            ],
        })
    }

    #[allow(clippy::too_many_arguments)] // one per binding of group 0
    fn make_group0(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        globals: &wgpu::Buffer,
        lights: &wgpu::Buffer,
        shadow_maps: &wgpu::TextureView,
        shadow_sampler: &wgpu::Sampler,
        shadow_info: &wgpu::Buffer,
        profiles: &wgpu::Buffer,
        (gobo_view, gobo_sampler): (&wgpu::TextureView, &wgpu::Sampler),
        (tile_ranges, tile_lights): (&wgpu::Buffer, &wgpu::Buffer),
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("group0"),
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: lights.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(shadow_maps) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(shadow_sampler) },
                wgpu::BindGroupEntry { binding: 4, resource: shadow_info.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: profiles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(gobo_view) },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::Sampler(gobo_sampler) },
                wgpu::BindGroupEntry { binding: 8, resource: tile_ranges.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 9, resource: tile_lights.as_entire_binding() },
            ],
        })
    }

    fn rebuild_group0(&mut self) {
        self.group0 = Self::make_group0(
            &self.device,
            &self.group0_layout,
            &self.globals_buf,
            &self.lights_buf,
            &self.shadows.view,
            &self.shadow_sampler,
            &self.shadow_info_buf,
            &self.profiles_buf,
            (&self.gobo_view, &self.linear_sampler),
            (&self.tile_ranges_buf, &self.tile_lights_buf),
        );
    }

    /// The shadow atlas for `quality`: tiles of each tier packed in rows (None: a 1×1 placeholder).
    fn shadow_atlas(device: &wgpu::Device, quality: Option<Quality>) -> Shadows {
        let mut slots = Vec::new();
        let (mut w, mut h) = (1, 1);
        if let Some(q) = quality {
            w = 16 * q.shadow_size();
            h = 0;
            for (tier, (size, count)) in q.shadow_tiers().into_iter().enumerate() {
                let per_row = w / size;
                for k in 0..count {
                    slots.push(ShadowSlot {
                        x: k % per_row * size,
                        y: h + k / per_row * size,
                        size,
                        tier: tier as u8,
                        owner: u32::MAX,
                        hash: 0,
                        drawn: None,
                    });
                }
                h += count.div_ceil(per_row) * size;
            }
        }
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow atlas"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        Shadows { quality, view: tex.create_view(&Default::default()), slots }
    }

    /// `(mesh, instance range)` draws of the instances inside the `vp` frustum. Hidden gaps of up to
    /// `CULL_GAP` instances stay in a range: a draw call costs more than a few instances.
    fn visible_draws(&self, vp: &Mat4, builtin_end: u32, proxies: bool) -> Vec<(&mesh::GpuMesh, std::ops::Range<u32>)> {
        let (r0, r1, r2, r3) = (vp.row(0), vp.row(1), vp.row(2), vp.row(3));
        let planes = [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r2, r3 - r2].map(|p| p / p.truncate().length().max(1e-12));
        let mut out = Vec::new();
        let batches = self.meshes.iter().zip([self.hide_floor as u32..self.cube_count, self.cube_count..builtin_end]).chain(
            self.model_batches
                .iter()
                .filter(|(a, _)| proxies || !a.starts_with(splat::PROXY_HIDDEN))
                .map(|(a, r)| (&self.model_meshes[a], r.clone())),
        );
        for (m, range) in batches {
            let mut run: Option<std::ops::Range<u32>> = None;
            for k in range {
                let s = self.spheres[k as usize];
                if !planes.iter().all(|p| p.truncate().dot(s.truncate()) + p.w >= -s.w) {
                    continue;
                }
                match &mut run {
                    Some(r) if k - r.end <= CULL_GAP => r.end = k + 1,
                    _ => {
                        if let Some(r) = run.replace(k..k + 1) {
                            out.push((m, r));
                        }
                    }
                }
            }
            out.extend(run.map(|r| (m, r)));
        }
        out
    }

    /// For each shadow matrix, the non-emissive caster instances whose bounding sphere touches its
    /// frustum: one flat id list, per light the `(caster, range in the list)` draws, and a hash of
    /// the matrix and of those instances' transforms (equal hash, equal depth map). The `proxy`
    /// caster group (fixture bounding boxes) skips the box that holds the light itself.
    #[allow(clippy::type_complexity)]
    fn cull_casters(
        &self,
        casters: &[(&mesh::GpuMesh, std::ops::Range<u32>)],
        proxy: Option<usize>,
        mats: &[Mat4],
        origins: &[Vec3],
    ) -> (Vec<u32>, Vec<Vec<(usize, std::ops::Range<u32>)>>, Vec<u64>) {
        if mats.is_empty() {
            return (Vec::new(), Vec::new(), Vec::new());
        }
        // The cached world bounding spheres, in one list ordered by caster group; emissive parts
        // (lenses, LED faces) block no light.
        let mut all: Vec<(usize, u32, glam::Vec4)> = Vec::new();
        for (c, (_, range)) in casters.iter().enumerate() {
            for k in range.clone() {
                let inst = &self.instances[k as usize];
                if (inst.material[0] - 2.0).abs() < 0.5 {
                    continue;
                }
                all.push((c, k, self.spheres[k as usize]));
            }
        }
        // A light only tests the spheres in the grid cells (on the ground plane) its frustum's box
        // touches, plus the few too big for the grid, instead of every sphere in the scene.
        let (mut lo, mut hi) = (glam::Vec2::MAX, glam::Vec2::MIN);
        let mut big = Vec::new();
        for (n, (_, _, s)) in all.iter().enumerate() {
            if s.w > 48.0 {
                big.push(n as u32);
                continue;
            }
            let c = glam::Vec2::new(s.x, s.z);
            lo = lo.min(c - s.w);
            hi = hi.max(c + s.w);
        }
        let cell_size = ((hi - lo).max_element() / 128.0).max(16.0);
        let dims = ((hi - lo) / cell_size).ceil().max(glam::Vec2::ONE).as_uvec2();
        let cell_range = |a: glam::Vec2, b: glam::Vec2| {
            let f = |v: glam::Vec2| ((v - lo) / cell_size).floor().clamp(glam::Vec2::ZERO, (dims - 1).as_vec2()).as_uvec2();
            (f(a), f(b))
        };
        let mut starts = vec![0u32; (dims.x * dims.y) as usize + 1];
        let each_cell = |f: &mut dyn FnMut(usize, u32)| {
            for (n, (_, _, s)) in all.iter().enumerate().filter(|(_, (_, _, s))| s.w <= 48.0) {
                let (a, b) = cell_range(glam::Vec2::new(s.x - s.w, s.z - s.w), glam::Vec2::new(s.x + s.w, s.z + s.w));
                for y in a.y..=b.y {
                    for x in a.x..=b.x {
                        f((y * dims.x + x) as usize, n as u32);
                    }
                }
            }
        };
        each_cell(&mut |cell, _| starts[cell + 1] += 1);
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut grid = vec![0u32; *starts.last().unwrap() as usize];
        let mut fill = starts.clone();
        // Height range of what each cell holds, to reject whole cells against a frustum.
        let mut cell_y = vec![(f32::MAX, f32::MIN); starts.len() - 1];
        each_cell(&mut |cell, n| {
            grid[fill[cell] as usize] = n;
            fill[cell] += 1;
            let s = all[n as usize].2;
            cell_y[cell] = (cell_y[cell].0.min(s.y - s.w), cell_y[cell].1.max(s.y + s.w));
        });
        // Transform hashes, worked out when a light first needs an instance.
        let mut inst_hash = vec![0u64; self.instances.len()];
        let mut seen = vec![0u32; all.len()];
        let mut by_group: Vec<Vec<u32>> = vec![Vec::new(); casters.len()];
        let mut ids = Vec::new();
        let mut hashes = Vec::with_capacity(mats.len());
        let draws = mats
            .iter()
            .zip(origins)
            .enumerate()
            .map(|(li, (vp, &origin))| {
                let (r0, r1, r2, r3) = (vp.row(0), vp.row(1), vp.row(2), vp.row(3));
                let planes = [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r2, r3 - r2].map(|p| p / p.truncate().length().max(1e-12));
                let inv = vp.inverse();
                let (mut blo, mut bhi) = (glam::Vec2::MAX, glam::Vec2::MIN);
                for corner in 0..8 {
                    let ndc =
                        Vec3::new(if corner & 1 == 0 { -1.0 } else { 1.0 }, if corner & 2 == 0 { -1.0 } else { 1.0 }, (corner >> 2) as f32);
                    let w = inv.project_point3(ndc);
                    blo = blo.min(glam::Vec2::new(w.x, w.z));
                    bhi = bhi.max(glam::Vec2::new(w.x, w.z));
                }
                by_group.iter_mut().for_each(Vec::clear);
                let stamp = li as u32 + 1;
                let mut test = |n: u32, by_group: &mut Vec<Vec<u32>>| {
                    if seen[n as usize] == stamp {
                        return;
                    }
                    seen[n as usize] = stamp;
                    let (c, k, s) = all[n as usize];
                    if !planes.iter().all(|p| p.truncate().dot(s.truncate()) + p.w >= -s.w) {
                        return;
                    }
                    if proxy == Some(c) && s.truncate().distance(origin) <= s.w + 0.3 {
                        // The light sits in its own fixture: only that body is left out.
                        let model = Mat4::from_cols_array_2d(&self.instances[k as usize].model);
                        let local = model.inverse().transform_point3(origin).abs();
                        let sx = model.x_axis.truncate().length().max(1e-4);
                        let sy = model.y_axis.truncate().length().max(1e-4);
                        let sz = model.z_axis.truncate().length().max(1e-4);
                        if local.x <= 0.5 + 0.15 / sx && local.y <= 0.5 + 0.15 / sy && local.z <= 0.5 + 0.15 / sz {
                            return;
                        }
                    }
                    by_group[c].push(n);
                };
                for &n in &big {
                    test(n, &mut by_group);
                }
                if lo.x <= hi.x {
                    let (a, b) = cell_range(blo, bhi);
                    for y in a.y..=b.y {
                        for x in a.x..=b.x {
                            let cell = (y * dims.x + x) as usize;
                            if starts[cell] == starts[cell + 1] {
                                continue;
                            }
                            let (y0, y1) = cell_y[cell];
                            let c0 = lo + glam::Vec2::new(x as f32, y as f32) * cell_size;
                            let centre = Vec3::new(c0.x + cell_size * 0.5, (y0 + y1) * 0.5, c0.y + cell_size * 0.5);
                            let half = Vec3::new(cell_size * 0.5, (y1 - y0) * 0.5, cell_size * 0.5);
                            if planes.iter().any(|p| p.truncate().dot(centre) + p.w + p.truncate().abs().dot(half) < 0.0) {
                                continue;
                            }
                            for &n in &grid[starts[cell] as usize..starts[cell + 1] as usize] {
                                test(n, &mut by_group);
                            }
                        }
                    }
                }
                let mut hash = vp.to_cols_array().iter().fold(0xcbf29ce484222325, |h, f| mix(h, f.to_bits()));
                let mut list = Vec::new();
                for (c, group) in by_group.iter().enumerate() {
                    if group.is_empty() {
                        continue;
                    }
                    let start = ids.len() as u32;
                    hash = mix(hash, c as u32);
                    for &n in group {
                        let k = all[n as usize].1;
                        let h = &mut inst_hash[k as usize];
                        if *h == 0 {
                            *h = self.instances[k as usize].model.iter().flatten().fold(0xcbf29ce484222325, |h, f| mix(h, f.to_bits())) | 1;
                        }
                        hash = mix(mix(hash, *h as u32), (*h >> 32) as u32);
                        ids.push(k);
                    }
                    list.push((c, start..ids.len() as u32));
                }
                hashes.push(hash);
                list
            })
            .collect();
        (ids, draws, hashes)
    }

    /// Shadow-map projection of a luminaire (a square frustum covering its whole cone, out to twice
    /// its haze range) and the world size of one texel per metre of depth for a `size` map.
    fn light_view_proj(l: &GpuLight, size: u32) -> (Mat4, f32, f32, f32) {
        let (pos, dir) = (Vec3::from_slice(&l.pos[..3]), Vec3::from_slice(&l.dir[..3]));
        let cutoff_deg = l.dir[3].clamp(-1.0, 1.0).acos().to_degrees();
        // 8 % margin so PCF at the cone edge never samples outside the map.
        let fov = (2.0 * cutoff_deg * 1.08).clamp(1.0, 170.0).to_radians();
        let (near, far) = (0.1, (l.pos[3] * 2.0).max(5.0));
        let eye = Camera { eye: pos, target: pos + dir, fov_y_deg: 50.0, ortho_height: None };
        let proj = glam::camera::rh::proj::directx::perspective(fov, 1.0, near, far);
        (proj * eye.view(), 2.0 * (fov / 2.0).tan() / size as f32, near, far)
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The last rendered frame for egui: sampling it gives the sRGB-encoded values, not linear ones.
    pub fn output_view(&self) -> Option<&wgpu::TextureView> {
        self.targets.as_ref().map(|t| &t.ui_view)
    }

    fn ensure_targets(&mut self, w: u32, h: u32) {
        if self.targets.as_ref().is_some_and(|t| t.size == (w, h)) {
            return;
        }
        // Bloom chain down to ~1/32 of the frame.
        let mips = (w.min(h).max(1).ilog2() + 1).min(6);
        let tex = |label, format, usage, mip_level_count| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: if format == OUTPUT_FORMAT { &[wgpu::TextureFormat::Rgba8Unorm] } else { &[] },
            })
        };
        let attach_and_bind = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let hdr = tex("hdr", HDR_FORMAT, attach_and_bind | wgpu::TextureUsages::COPY_DST, mips);
        let depth = tex("depth", DEPTH_FORMAT, attach_and_bind, 1);
        let output = tex("output", OUTPUT_FORMAT, attach_and_bind | wgpu::TextureUsages::COPY_SRC, 1);
        let mip_view =
            |k: u32| hdr.create_view(&wgpu::TextureViewDescriptor { base_mip_level: k, mip_level_count: Some(1), ..Default::default() });
        let hdr_view = mip_view(0);
        let hdr_group_for = |view: &wgpu::TextureView| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("hdr"),
                layout: &self.hdr_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.linear_sampler) },
                ],
            })
        };
        let bloom_chain = (1..mips).map(|k| (mip_view(k), hdr_group_for(&mip_view(k - 1)))).collect();
        let hdr_group = hdr_group_for(&hdr.create_view(&Default::default()));
        let depth_view = depth.create_view(&Default::default());
        let output_view = output.create_view(&Default::default());
        let ui_view = output.create_view(&wgpu::TextureViewDescriptor {
            format: Some(wgpu::TextureFormat::Rgba8Unorm),
            usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
            ..Default::default()
        });
        let group = |layout, view| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }],
            })
        };
        let depth_group = group(&self.depth_layout, &depth_view);
        let vol = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("volume"),
            size: wgpu::Extent3d { width: w.div_ceil(2), height: h.div_ceil(2), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: attach_and_bind,
            view_formats: &[],
        });
        let vol_view = vol.create_view(&Default::default());
        let upsample_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("volume upsample"),
            layout: &self.upsample_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&depth_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&vol_view) },
            ],
        });
        let history = [0, 1].map(|_| tex("taa history", HDR_FORMAT, attach_and_bind | wgpu::TextureUsages::COPY_SRC, 1));
        let history_views = [0, 1].map(|i| history[i].create_view(&Default::default()));
        let taa_groups = [0, 1].map(|i| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("taa"),
                layout: &self.taa_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&hdr_view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&history_views[1 - i]) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&depth_view) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.linear_sampler) },
                ],
            })
        });
        let exposure_tex = [0, 1].map(|_| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("exposure"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: EXPOSURE_FORMAT,
                usage: attach_and_bind,
                view_formats: &[],
            })
        });
        let exposure_views = [0, 1].map(|i| exposure_tex[i].create_view(&Default::default()));
        let smallest = mip_view(mips - 1);
        let exposure_ae = [0, 1].map(|i| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("auto exposure"),
                layout: &self.ae_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&smallest) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&exposure_views[1 - i]) },
                ],
            })
        });
        let exposure_groups = [0, 1].map(|i| group(&self.exposure_layout, &exposure_views[i]));
        self.taa.age = 0;
        self.taa.exposure_valid = false;
        self.targets = Some(Targets {
            size: (w, h),
            hdr_view,
            bloom_chain,
            depth_view,
            output,
            output_view,
            ui_view,
            depth_group,
            hdr_group,
            vol_view,
            upsample_group,
            history,
            history_views,
            taa_groups,
            exposure_views,
            exposure_ae,
            exposure_groups,
        });
        self.output_generation += 1;
    }

    /// The first `MAX_HAZE_VOLUMES` visible haze volumes with some density, packed for `Globals`.
    fn haze_volumes(scene: &Scene) -> ([[f32; 4]; 4 * gnom3d_core::MAX_HAZE_VOLUMES], u32) {
        let mut out = [[0.0; 4]; 4 * gnom3d_core::MAX_HAZE_VOLUMES];
        let worlds = scene.world_transforms();
        // Haze volumes, and the plume in front of each running haze machine.
        let volumes = scene.objects.iter().filter(|o| o.visible).filter_map(|o| match o.kind {
            gnom3d_core::ObjectKind::HazeVolume { size, density } if density > 0.0 => Some((o, Vec3::ZERO, Vec3::ZERO, size, density)),
            gnom3d_core::ObjectKind::HazeMachine { fill, low_fog, .. } if fill > 0.0 => {
                let (centre, size, density) = gnom3d_core::haze::plume(fill, low_fog);
                Some((o, gnom3d_core::haze::drift(scene.atmosphere.wind, size.z, low_fog), centre, size, density))
            }
            _ => None,
        });
        let mut n = 0;
        for (o, drift, centre, size, density) in volumes.take(gnom3d_core::MAX_HAZE_VOLUMES) {
            let world = glam::Mat4::from_translation(drift)
                * worlds.get(&o.id).copied().unwrap_or(o.transform).matrix()
                * glam::Mat4::from_translation(centre);
            let inv = world.inverse();
            for r in 0..3 {
                out[n * 4 + r] = inv.row(r).to_array();
            }
            out[n * 4 + 3] = (size / 2.0).extend(density).to_array();
            n += 1;
        }
        (out, n as u32)
    }

    /// The proxy piece a `splat:<asset>:<cuts>:<piece>` model key names.
    fn splat_chunk(&self, key: &str) -> Option<&(mesh::MeshData, Vec3)> {
        let (base, i) = key.strip_prefix(splat::PROXY_SHOWN).or_else(|| key.strip_prefix(splat::PROXY_HIDDEN))?.rsplit_once(':')?;
        self.splat_chunks.get(base)?.get(i.parse::<usize>().ok()?)
    }

    /// The instances of a capture's proxy pieces, built on first use.
    fn proxy_models(&mut self, scene: &Scene, o: &SceneObject, world: Mat4) -> Vec<(String, Instance, glam::Vec4)> {
        let gnom3d_core::ObjectKind::Splat { asset, scale, gain, show_proxy, cuts, .. } = &o.kind else { return Vec::new() };
        let Some(cloud) = scene.splats.get(asset) else { return Vec::new() };
        // The cuts are in metres, the mesh in capture units: both make a distinct mesh.
        let words = cuts.iter().flat_map(|c| [c.min.to_array(), c.max.to_array(), [c.keep_inside as u32 as f32, *scale, 0.0]]).flatten();
        let base = format!("{asset}:{:x}", words.fold(0xcbf29ce484222325 ^ cloud.hash, |h, w| mix(h, w.to_bits())));
        self.splat_chunks.entry(base.clone()).or_insert_with(|| splat::proxy_chunks(cloud, *scale, cuts));
        let model = world * Mat4::from_scale(Vec3::splat(*scale));
        // A capture too big for this GPU is seen through its proxy.
        let prefix = if *show_proxy || cloud.splats.len() > self.max_splats() { splat::PROXY_SHOWN } else { splat::PROXY_HIDDEN };
        let mut out = Vec::new();
        for (i, (m, color)) in self.splat_chunks[&base].iter().enumerate() {
            let key = format!("{prefix}{base}:{i}");
            let part = Part { primitive: Primitive::Model, matrix: model, color: *color * *gain, surface: Surface::Matte, emission: 0.0 };
            let inst = make_instance(&part, 0.0, false);
            let gpu = self.model_meshes.entry(key.clone()).or_insert_with(|| mesh::GpuMesh::new(&self.device, m));
            out.push((key, inst, world_sphere(&inst, gpu.bounds)));
        }
        out
    }

    /// The GPU mesh of an imported asset or `family:<n>` model, created on first use.
    fn model_mesh(&mut self, scene: &Scene, key: &str) -> &mesh::GpuMesh {
        if !self.model_meshes.contains_key(key) {
            let data = match key.strip_prefix("family:").and_then(|i| i.parse().ok()) {
                Some(i) => mesh::from_model(gnom3d_core::families::mesh(i)),
                None => mesh::from_model(&scene.assets[key]),
            };
            self.model_meshes.insert(key.to_string(), mesh::GpuMesh::new(&self.device, &data));
        }
        &self.model_meshes[key]
    }

    /// Lays every cached object of `order` out in `instances`: the floor, all cubes, all cylinders,
    /// then one batch per model mesh.
    fn layout_instances(&mut self, order: Vec<ObjectId>) {
        self.instances.truncate(1);
        self.spheres.truncate(1);
        self.slots.clear();
        let mut cylinders = 0;
        for id in &order {
            let c = &self.obj_cache[id];
            let slot = Slot { cube_at: self.instances.len(), cylinder_at: cylinders, proxy_at: 0, model_at: vec![0; c.models.len()] };
            self.instances.extend_from_slice(&c.cubes.inst);
            self.spheres.extend_from_slice(&c.cubes.sphere);
            cylinders += c.cylinders.inst.len();
            self.slots.insert(*id, slot);
        }
        self.cube_count = self.instances.len() as u32;
        let mut models: std::collections::BTreeMap<&str, Vec<(ObjectId, usize)>> = Default::default();
        for id in &order {
            let c = &self.obj_cache[id];
            self.instances.extend_from_slice(&c.cylinders.inst);
            self.spheres.extend_from_slice(&c.cylinders.sphere);
            for (k, (key, ..)) in c.models.iter().enumerate() {
                models.entry(key).or_default().push((*id, k));
            }
        }
        self.model_batches.clear();
        for (key, list) in models {
            let start = self.instances.len();
            for (j, (id, k)) in list.into_iter().enumerate() {
                let (_, inst, sphere) = &self.obj_cache[&id].models[k];
                self.instances.push(*inst);
                self.spheres.push(*sphere);
                self.slots.get_mut(&id).expect("laid out above").model_at[k] = start + j;
            }
            self.model_batches.push((key.to_string(), start as u32..self.instances.len() as u32));
        }
        // Fixture bodies cast shadows as their bounding boxes, after everything the camera draws.
        let start = self.instances.len();
        for id in &order {
            let c = &self.obj_cache[id];
            self.slots.get_mut(id).expect("laid out above").proxy_at = self.instances.len();
            self.instances.extend_from_slice(&c.proxies.inst);
            self.spheres.extend_from_slice(&c.proxies.sphere);
        }
        self.proxy_range = start as u32..self.instances.len() as u32;
        self.layout = order;
    }

    /// The instances `o` draws: one entry of the per-object cache.
    #[allow(clippy::too_many_arguments)]
    fn cache_object(
        &mut self,
        scene: &Scene,
        o: &SceneObject,
        world: Mat4,
        selected: bool,
        asset: usize,
        stamp: u64,
        cacheable: bool,
    ) -> CachedObject {
        let mut parts = std::mem::take(&mut self.parts);
        parts.clear();
        geometry::parts_at(scene, o, world, &mut parts);
        let mut e = CachedObject {
            obj: cacheable.then(|| o.clone()),
            world,
            selected,
            asset,
            stamp,
            cubes: Batch::default(),
            cylinders: Batch::default(),
            proxies: Batch::default(),
            models: Vec::new(),
        };
        for p in &parts {
            let kind = match p.surface {
                Surface::Matte => 0.0,
                Surface::Metal => 1.0,
                Surface::Emissive => 2.0,
            };
            let inst = |p: &Part| make_instance(p, kind, selected);
            match (p.primitive, &o.kind) {
                (Primitive::Cube, _) => {
                    let i = inst(p);
                    e.cubes.inst.push(i);
                    e.cubes.sphere.push(world_sphere(&i, self.meshes[0].bounds));
                }
                (Primitive::Cylinder, _) => {
                    let i = inst(p);
                    e.cylinders.inst.push(i);
                    e.cylinders.sphere.push(world_sphere(&i, self.meshes[1].bounds));
                }
                // The part is the bounding box; the mesh is already in object space.
                (Primitive::Model, gnom3d_core::ObjectKind::Model { asset, .. }) => {
                    let i = inst(&Part { matrix: world, ..*p });
                    let b = self.model_mesh(scene, asset).bounds;
                    e.models.push((asset.clone(), i, world_sphere(&i, b)));
                }
                (Primitive::Model, _) => {}
                (Primitive::Mesh(m), _) => {
                    // The fixture body also casts shadows as its bounding box (see `cull_casters`).
                    let b = make_instance(p, 0.0, false);
                    e.proxies.inst.push(b);
                    e.proxies.sphere.push(world_sphere(&b, self.meshes[0].bounds));
                    let i = inst(&Part { matrix: gnom3d_core::geometry::mesh_frame(p), ..*p });
                    let key = format!("family:{m}");
                    let b = self.model_mesh(scene, &key).bounds;
                    e.models.push((key, i, world_sphere(&i, b)));
                }
            }
        }
        self.parts = parts;
        e.models.extend(self.proxy_models(scene, o, world));
        e
    }

    fn build(&mut self, scene: &Scene, opts: &RenderOptions) {
        // Floor: large thin slab under the origin carrying the measurement grid.
        let floor = Part {
            primitive: Primitive::Cube,
            matrix: Mat4::from_scale_rotation_translation(Vec3::new(400.0, 0.02, 400.0), Default::default(), Vec3::new(0.0, -0.01, 0.0)),
            color: Vec3::splat(0.06),
            surface: Surface::Matte,
            emission: 0.0,
        };
        let first = self.instances.is_empty();
        if first {
            self.instances.push(make_instance(&floor, 3.0, false));
            self.spheres.push(world_sphere(&self.instances[0], self.meshes[0].bounds));
        }
        let worlds = scene.world_transforms();
        self.build_stamp += 1;
        let stamp = self.build_stamp;
        self.model_meshes.retain(|k, _| k.starts_with("family:") || splat::is_proxy(k) || scene.assets.contains_key(k));
        let hide_floor = scene
            .objects
            .iter()
            .any(|o| o.visible && matches!(&o.kind, gnom3d_core::ObjectKind::Splat { asset, .. } if scene.splats.contains_key(asset)));
        self.instances_dirty |= std::mem::replace(&mut self.hide_floor, hide_floor) != hide_floor;
        // Objects whose instances were rebuilt; `relayout` if any of them changed size.
        let mut dirty: Vec<ObjectId> = Vec::new();
        let mut order: Vec<ObjectId> = Vec::new();
        let mut relayout = first;
        self.screen_draws.clear();
        self.screen_lights.clear();
        let active_screens: std::collections::HashSet<ObjectId> =
            scene.objects.iter().filter(|o| matches!(o.kind, gnom3d_core::ObjectKind::LedScreen { .. })).map(|o| o.id).collect();
        self.screen_gpus.retain(|id, _| active_screens.contains(id));
        for o in scene.objects.iter().filter(|o| o.visible) {
            let world = worlds.get(&o.id).copied().unwrap_or(o.transform).matrix();
            let selected = opts.selected.contains(&o.id);
            order.push(o.id);
            if let gnom3d_core::ObjectKind::LedScreen { width, height, pixels_x, pixels_y, pixels, .. } = &o.kind {
                let (px, py) = (*pixels_x, *pixels_y);
                if px > 0 && py > 0 {
                    let needs_new = self.screen_gpus.get(&o.id).is_none_or(|g| g.size != (px, py));
                    if needs_new {
                        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                            label: Some("led screen texture"),
                            size: wgpu::Extent3d { width: px as u32, height: py as u32, depth_or_array_layers: 1 },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::Rgba8UnormSrgb,
                            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                            view_formats: &[],
                        });
                        let tex_view = texture.create_view(&Default::default());
                        let uniform_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("led screen uniform"),
                            size: std::mem::size_of::<ScreenUniform>() as u64,
                            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        });
                        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("led screen"),
                            layout: &self.screen_layout,
                            entries: &[
                                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&tex_view) },
                                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.screen_sampler) },
                                wgpu::BindGroupEntry { binding: 2, resource: uniform_buf.as_entire_binding() },
                            ],
                        });
                        self.screen_gpus.insert(
                            o.id,
                            ScreenGpu {
                                size: (px, py),
                                texture,
                                uniform_buf,
                                bind_group,
                                last_pixels: Vec::new(),
                                dark: false,
                                mean: Vec3::ZERO,
                            },
                        );
                    }
                    let gpu = self.screen_gpus.get_mut(&o.id).expect("inserted above");
                    let expected = px as usize * py as usize * 4;
                    // No (or a wrong-sized) pixel buffer shows dark; that upload happens once, not every frame.
                    let live = pixels.len() == expected;
                    if if live { gpu.dark || gpu.last_pixels != *pixels } else { !gpu.dark } {
                        let fallback;
                        let rgba: &[u8] = if live {
                            pixels.as_slice()
                        } else {
                            fallback = [0u8, 0, 0, 255].repeat(px as usize * py as usize);
                            &fallback
                        };
                        self.queue.write_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: &gpu.texture,
                                mip_level: 0,
                                origin: wgpu::Origin3d::ZERO,
                                aspect: wgpu::TextureAspect::All,
                            },
                            rgba,
                            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(px as u32 * 4), rows_per_image: Some(py as u32) },
                            wgpu::Extent3d { width: px as u32, height: py as u32, depth_or_array_layers: 1 },
                        );
                        gpu.last_pixels.clear();
                        gpu.dark = !live;
                        gpu.mean = if live { mean_linear(rgba) } else { Vec3::ZERO };
                        if live {
                            gpu.last_pixels.extend_from_slice(rgba);
                        }
                        self.screen_texture_uploads += 1;
                    }
                    let face = world * Mat4::from_translation(Vec3::Z * 0.003) * Mat4::from_scale(Vec3::new(*width, *height, 1.0));
                    let uniform = ScreenUniform {
                        model: face.to_cols_array_2d(),
                        params: [LED_SCREEN_LUMINANCE, if selected { 1.0 } else { 0.0 }, px as f32, py as f32],
                    };
                    self.queue.write_buffer(&gpu.uniform_buf, 0, bytemuck::bytes_of(&uniform));
                    self.screen_draws.push(o.id);
                    // shortcut: a screen lights the scene with the mean colour of its pixels and no
                    // shadows; the first MAX_SCREEN_LIGHTS lit ones win. Upgrade: per-region average.
                    let radiance = gpu.mean * LED_SCREEN_LUMINANCE;
                    if radiance.max_element() > 1.0 && self.screen_lights.len() < 4 * MAX_SCREEN_LIGHTS {
                        let (c, x, n) = (face.w_axis.truncate(), face.x_axis, face.z_axis.truncate().normalize());
                        let y = face.y_axis;
                        self.screen_lights.extend([
                            c.extend(x.truncate().length() * 0.5).to_array(),
                            (x.truncate().normalize()).extend(y.truncate().length() * 0.5).to_array(),
                            n.extend(0.0).to_array(),
                            radiance.extend(0.0).to_array(),
                        ]);
                    }
                }
            }
            // Rebuild the object's instances only if it, its world matrix, its selection or its
            // model asset changed since last frame. LED screens are not cached: their pixels are
            // compared by the texture upload above.
            // shortcut: re-registering an imported fixture type under the same id is not seen
            // until the objects using it change; a registry revision would fix it.
            let cacheable = !matches!(o.kind, gnom3d_core::ObjectKind::LedScreen { .. });
            let asset = match &o.kind {
                gnom3d_core::ObjectKind::Model { asset, .. } => scene.assets.get(asset).map_or(0, |a| std::sync::Arc::as_ptr(a) as usize),
                gnom3d_core::ObjectKind::Splat { asset, .. } => scene.splats.get(asset).map_or(0, |a| std::sync::Arc::as_ptr(a) as usize),
                _ => 0,
            };
            let hit = cacheable
                && self.obj_cache.get_mut(&o.id).is_some_and(|c| {
                    let same = c.obj.as_ref() == Some(o) && c.world == world && c.selected == selected && c.asset == asset;
                    c.stamp = if same { stamp } else { c.stamp };
                    same
                });
            if !hit {
                let entry = self.cache_object(scene, o, world, selected, asset, stamp, cacheable);
                relayout |= !self.obj_cache.get(&o.id).is_some_and(|old| old.same_shape(&entry));
                self.obj_cache.insert(o.id, entry);
                dirty.push(o.id);
            }
        }
        self.obj_cache.retain(|_, c| c.stamp == stamp);
        if !self.splat_chunks.is_empty() && (relayout || order != self.layout) {
            // Proxies of removed captures and of cuts since changed.
            let live: std::collections::HashSet<&str> =
                self.obj_cache.values().flat_map(|c| &c.models).map(|m| m.0.as_str()).filter(|k| splat::is_proxy(k)).collect();
            self.model_meshes.retain(|k, _| !splat::is_proxy(k) || live.contains(k.as_str()));
            self.splat_chunks.retain(|base, _| live.iter().any(|k| k.contains(base.as_str())));
        }
        self.instances_dirty |= relayout || order != self.layout || !dirty.is_empty();
        if relayout || order != self.layout {
            self.layout_instances(order);
        } else {
            let cube_count = self.cube_count as usize;
            for id in dirty {
                let (c, slot) = (&self.obj_cache[&id], &self.slots[&id]);
                self.instances[slot.cube_at..][..c.cubes.inst.len()].copy_from_slice(&c.cubes.inst);
                self.spheres[slot.cube_at..][..c.cubes.inst.len()].copy_from_slice(&c.cubes.sphere);
                let at = cube_count + slot.cylinder_at;
                self.instances[at..][..c.cylinders.inst.len()].copy_from_slice(&c.cylinders.inst);
                self.spheres[at..][..c.cylinders.inst.len()].copy_from_slice(&c.cylinders.sphere);
                let at = slot.proxy_at;
                self.instances[at..][..c.proxies.inst.len()].copy_from_slice(&c.proxies.inst);
                self.spheres[at..][..c.proxies.inst.len()].copy_from_slice(&c.proxies.sphere);
                for ((_, inst, sphere), &at) in c.models.iter().zip(&slot.model_at) {
                    self.instances[at] = *inst;
                    self.spheres[at] = *sphere;
                }
            }
        }
        self.lights.clear();
        self.profiles.clear();
        let mut profile_ids: Vec<*const f32> = Vec::new();
        // Image gobos: give each fixture type's images consecutive layers, in order of first use.
        let mut gobo_types: Vec<&'static [Vec<u8>]> = Vec::new();
        let mut gobo_layer = |images: &'static [Vec<u8>], gobo: u8| -> Option<u32> {
            let i = (gobo as usize).checked_sub(1).filter(|&i| i < images.len())?;
            let base = match gobo_types.iter().position(|t| t.as_ptr() == images.as_ptr()) {
                Some(k) => gobo_types[..k].iter().map(|t| t.len()).sum::<usize>(),
                None => {
                    let used: usize = gobo_types.iter().map(|t| t.len()).sum();
                    if used + images.len() > MAX_GOBO_LAYERS as usize {
                        return None; // full: this type falls back to the generic gobos
                    }
                    gobo_types.push(images);
                    used
                }
            };
            Some((base + i) as u32)
        };
        let t = opts.time_s;
        let turns = |rpm: f32| (t * rpm / 60.0).fract() * std::f32::consts::TAU;
        for e in photometry::emitters(scene) {
            let o = e.optics;
            if o.strobe_hz > 0.0 && (t * o.strobe_hz).fract() >= STROBE_DUTY {
                continue;
            }
            let peak = photometry::luminance(e.intensity);
            let cutoff = (e.beam_half_rad * CUTOFF_TO_BEAM).min(85f32.to_radians());
            let gobo = match gobo_layer(e.gobo_images, o.gobo) {
                Some(layer) => (GOBO_IMAGE_ID + layer) as f32,
                None => o.gobo.min(gnom3d_core::fixtures::GOBO_COUNT) as f32,
            };
            let cone = [e.beam_half_rad, gobo, turns(o.gobo_rpm), 0.03 + 0.3 * o.frost];
            // 0 = analytic beam, n = measured profile n - 1.
            let profile = match e.profile.filter(|p| p.len() == PROFILE_SAMPLES) {
                None => 0.0,
                Some(p) => match profile_ids.iter().position(|&q| q == p.as_ptr()) {
                    Some(i) => (i + 1) as f32,
                    None => {
                        profile_ids.push(p.as_ptr());
                        self.profiles.extend_from_slice(p);
                        profile_ids.len() as f32
                    }
                },
            };
            let mut push = |dir: Vec3, intensity: Vec3| {
                self.lights.push(GpuLight {
                    pos: [e.position.x, e.position.y, e.position.z, (peak / 1.0).sqrt().clamp(1.0, 300.0)],
                    dir: [dir.x, dir.y, dir.z, cutoff.cos()],
                    color: [intensity.x, intensity.y, intensity.z, profile],
                    cone,
                });
            };
            if o.prism {
                // Three facets: three copies of the beam tilted off-axis, sharing the light.
                let (u, v) = beam_basis(e.direction);
                let spin = turns(o.prism_rpm);
                for k in 0..3 {
                    let phi = spin + k as f32 * std::f32::consts::TAU / 3.0;
                    let off = u * phi.cos() + v * phi.sin();
                    push((e.direction * PRISM_SPREAD_RAD.cos() + off * PRISM_SPREAD_RAD.sin()).normalize(), e.intensity / 3.0);
                }
            } else {
                push(e.direction, e.intensity);
            }
        }
        self.beam_lights = self.lights.len() as u32;
        let keys: Vec<usize> = gobo_types.iter().map(|t| t.as_ptr() as usize).collect();
        if keys != self.gobo_keys {
            for (layer, img) in gobo_types.iter().flat_map(|t| t.iter()).enumerate() {
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.gobo_tex,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: 0, y: 0, z: layer as u32 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    img,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(GOBO_SIZE), rows_per_image: Some(GOBO_SIZE) },
                    wgpu::Extent3d { width: GOBO_SIZE, height: GOBO_SIZE, depth_or_array_layers: 1 },
                );
            }
            self.gobo_keys = keys;
        }
        if let Some(p) = opts.work_light.filter(|_| opts.mode != RenderMode::LuxMap) {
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
        // The house light of a captured venue fills everything in it, not only its splats.
        let house = scene.objects.iter().filter(|o| o.visible).filter_map(|o| match &o.kind {
            gnom3d_core::ObjectKind::Splat { asset, light_lux, .. } if scene.splats.contains_key(asset) => Some(*light_lux),
            _ => None,
        });
        self.house_lux = house.fold(0.0, f32::max);
        let opts = &RenderOptions { ambient_lux: opts.ambient_lux + self.house_lux, ..opts.clone() };
        let scale = opts.quality.render_scale();
        let max = self.device.limits().max_texture_dimension_2d;
        let w = ((opts.width.max(1) as f32 * scale).round() as u32).clamp(1, max);
        let h = ((opts.height.max(1) as f32 * scale).round() as u32).clamp(1, max);
        self.ensure_targets(w, h);
        self.build(scene, opts);
        if opts.mode == RenderMode::PathTraced {
            // No shadow maps or TAA here: nothing for a caller to wait on.
            self.stale_shadows = false;
            self.taa.active = false;
            self.splats.prepare(&self.device, &self.queue, scene, camera, (w, h), false);
            let mut stats = self.render_path_traced(scene, camera, opts, (w, h));
            stats.cpu_ms = t0.elapsed().as_secs_f32() * 1000.0;
            return stats;
        }
        self.release_path_buffers();
        // The rest of the modes look at surfaces, and draw the proxies.
        let draw_splats = matches!(opts.mode, RenderMode::Work | RenderMode::Realistic);
        self.splats.prepare(&self.device, &self.queue, scene, camera, (w, h), draw_splats);
        // Lux, clay, wireframe and beams-only views measure or isolate direct light: no indirect terms.
        let on = opts.mode == RenderMode::Realistic && opts.quality.screen_space();
        let fx = screen_space::Effects { ao: on && opts.ssao, gi: on && opts.ssgi, ssr: on && opts.ssr };
        if fx.any() {
            let t = self.targets.as_ref().expect("targets created above");
            self.ss.ensure(&self.device, t.size, self.output_generation, &t.depth_view, &t.hdr_view);
            self.ss.write_params(&self.queue, fx, opts.exposure);
        }

        if self.instances.len() > self.instance_cap {
            self.instance_cap = self.instances.len().next_power_of_two();
            self.instance_buf = Self::instance_buffer(&self.device, self.instance_cap);
            self.instances_dirty = true;
        }
        if self.lights.len() > self.lights_cap {
            self.lights_cap = self.lights.len().next_power_of_two();
            self.lights_buf = Self::storage(&self.device, self.lights_cap);
            self.shadow_info_buf = Self::shadow_info_buffer(&self.device, self.lights_cap);
            self.rebuild_group0();
        }
        // Work-style viewport (no shadows, haze, bloom or light loop) vs the photometric passes, and
        // which of haze and bloom each photometric mode keeps.
        let work = matches!(opts.mode, RenderMode::Work | RenderMode::Wireframe);
        let haze_on = matches!(opts.mode, RenderMode::Realistic | RenderMode::BeamsOnly);
        let bloom_on = matches!(opts.mode, RenderMode::Realistic | RenderMode::Clay | RenderMode::BeamsOnly);
        let vp = camera.view_proj(w as f32 / h as f32);
        // Shadow maps go to the most important lights; each keeps its tile while it stays in its tier.
        let mut shadow_info = vec![ShadowInfo::default(); self.lights.len()];
        let mut jobs: Vec<(usize, usize)> = Vec::new(); // (light, tile)
        let mut deferred = 0; // maps kept from an earlier frame (DEFERRED_TIER)
        let mut stale_shadows = false;
        let turn = self.drawn_frames;
        self.drawn_frames = self.drawn_frames.wrapping_add(1);
        // Moved geometry or renumbered lights: every map must be drawn again now.
        let fresh = self.instances_dirty || self.lights.len() != self.last_light_count;
        self.last_light_count = self.lights.len();
        if fresh {
            // The change is consumed this frame, but a light without a tile now (off screen,
            // blacked out, or in work mode) would find its old map later: none may be reused.
            for slot in &mut self.shadows.slots {
                slot.drawn = None;
            }
        }
        if !work {
            if self.shadows.quality != Some(opts.quality) {
                self.shadows = Self::shadow_atlas(&self.device, Some(opts.quality));
                self.rebuild_group0();
            }
            let scores: Vec<f32> =
                self.lights[..self.beam_lights as usize].iter().map(|l| shadow_importance(l, vp, w, h, camera.eye)).collect();
            let tiles = assign_slots(&mut self.shadows.slots, &scores);
            let atlas = self.shadows.view.texture().size();
            for (i, t) in tiles.iter().enumerate() {
                let Some(t) = *t else { continue };
                let slot = &mut self.shadows.slots[t];
                let (mat, texel, near, far) = Self::light_view_proj(&self.lights[i], slot.size);
                if slot.tier >= DEFERRED_TIER
                    && !fresh
                    && !(t as u32 + turn).is_multiple_of(DEFERRED_TURNS)
                    && let Some((_, info)) = slot.drawn.filter(|d| d.0 == i as u32)
                {
                    shadow_info[i] = info;
                    deferred += 1;
                    // A light that panned, tilted or zoomed keeps its old map for a turn or two:
                    // the caller draws again until every map is current.
                    stale_shadows |= info.view_proj != mat.to_cols_array_2d();
                    continue;
                }
                shadow_info[i] = ShadowInfo {
                    view_proj: mat.to_cols_array_2d(),
                    rect: [
                        slot.x as f32 / atlas.width as f32,
                        slot.y as f32 / atlas.height as f32,
                        slot.size as f32 / atlas.width as f32,
                        slot.size as f32 / atlas.height as f32,
                    ],
                    // Negative lens radius: the shaders take the cheap single-compare path.
                    params: [texel, near, far, if slot.tier >= DEFERRED_TIER { -LENS_RADIUS } else { LENS_RADIUS }],
                };
                slot.drawn = Some((i as u32, shadow_info[i]));
                jobs.push((i, t));
            }
        }
        let shadow_mats: Vec<Mat4> = jobs.iter().map(|&(i, _)| Mat4::from_cols_array_2d(&shadow_info[i].view_proj)).collect();
        let origins: Vec<Vec3> = jobs.iter().map(|&(i, _)| Vec3::from_slice(&self.lights[i].pos[..3])).collect();
        if !self.lights.is_empty() {
            self.queue.write_buffer(&self.shadow_info_buf, 0, bytemuck::cast_slice(&shadow_info));
        }
        if std::mem::take(&mut self.instances_dirty) {
            self.queue.write_buffer(&self.instance_buf, 0, bytemuck::cast_slice(&self.instances));
        }
        if !self.lights.is_empty() {
            self.queue.write_buffer(&self.lights_buf, 0, bytemuck::cast_slice(&self.lights));
        }
        let n_profiles = self.profiles.len() / PROFILE_SAMPLES;
        if n_profiles > self.profiles_cap {
            self.profiles_cap = n_profiles.next_power_of_two();
            self.profiles_buf = Self::profile_buffer(&self.device, self.profiles_cap);
            self.rebuild_group0();
        }
        if !self.profiles.is_empty() {
            self.queue.write_buffer(&self.profiles_buf, 0, bytemuck::cast_slice(&self.profiles));
        }
        // TAA: sub-pixel jitter of the projection, and a restart of the history at a camera cut.
        let taa_on = opts.taa && !work;
        let forward = (camera.target - camera.eye).normalize_or_zero();
        let cut = (camera.eye - self.taa.prev_eye).length() > 10.0
            || forward.dot(self.taa.prev_forward) < 0.5
            || camera.ortho_height.is_some() != self.taa.prev_ortho;
        if !taa_on || cut {
            self.taa.age = 0;
        }
        let lights_hash = {
            use std::hash::Hasher;
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            hasher.write(bytemuck::cast_slice(&self.lights));
            hasher.finish()
        };
        // Moved geometry restarts the settling too, so the window keeps drawing until TAA is clean.
        self.taa.settle = if !fresh && vp == self.taa.prev_vp && lights_hash == self.taa.lights_hash { self.taa.settle + 1 } else { 0 };
        let weight = if self.taa.age == 0 { 0.0 } else { (1.0 / (self.taa.age + 1) as f32).max(0.1) };
        let jitter = if taa_on {
            let i = turn % 8 + 1;
            Vec3::new((halton(i, 2) - 0.5) * 2.0 / w as f32, (halton(i, 3) - 0.5) * 2.0 / h as f32, 0.0)
        } else {
            Vec3::ZERO
        };
        let jittered = Mat4::from_translation(jitter) * vp;
        let (haze, haze_count) = Self::haze_volumes(scene);
        // Running haze machines thicken the whole room on top of the scene's haze setting.
        let room_density = scene.atmosphere.density + gnom3d_core::haze::room_density(scene);
        let max_entries = self.device.limits().max_storage_buffer_binding_size as usize / 4;
        // Work mode never walks the light list per pixel: skip the binning.
        let tiles::Binned { ranges: tile_ranges, list: tile_lights, global } = if work {
            tiles::Binned { ranges: vec![[0, 0]], list: Vec::new(), global: 0 }
        } else {
            tiles::bin(&self.lights, vp, w, h, max_entries)
        };
        let (ranges_len, lights_len) = (tile_ranges.len() * 2, tile_lights.len());
        let per_tile = tile_ranges.iter().map(|r| r[1] as f32).sum::<f32>() / tile_ranges.len().max(1) as f32;
        let mut regroup = false;
        if (self.tile_ranges_buf.size() as usize) < ranges_len * 4 {
            self.tile_ranges_buf = Self::u32_buffer(&self.device, "light tiles", ranges_len.next_power_of_two());
            regroup = true;
        }
        if (self.tile_lights_buf.size() as usize) < lights_len * 4 {
            self.tile_lights_buf = Self::u32_buffer(&self.device, "tile lights", lights_len.next_power_of_two().min(max_entries));
            regroup = true;
        }
        if regroup {
            self.rebuild_group0();
        }
        self.queue.write_buffer(&self.tile_ranges_buf, 0, bytemuck::cast_slice(&tile_ranges));
        if !tile_lights.is_empty() {
            self.queue.write_buffer(&self.tile_lights_buf, 0, bytemuck::cast_slice(&tile_lights));
        }
        // TAA averages the per-pixel jitter of the haze over frames, so each frame needs fewer samples.
        let volume_samples = if taa_on { (opts.quality.volume_samples() / 2).max(2) } else { opts.quality.volume_samples() };
        // Auto exposure eases with time, not frames: about 63% of the way in 0.5 s at any frame rate.
        let now = std::time::Instant::now();
        // After a pause (an idle window draws nothing) count one frame, not the whole gap.
        let dt = self.ae_clock.map(|t| now.duration_since(t).as_secs_f32()).filter(|&d| d < 0.25).unwrap_or(1.0 / 30.0);
        self.ae_clock = Some(now);
        // Work shading is calibrated in display terms: no grade.
        let grade = if work { Look::default() } else { opts.look }.rows(opts.ae_compensation_ev, 1.0 - (-dt / 0.5).exp());
        let globals = Globals {
            view_proj: jittered.to_cols_array_2d(),
            inv_view_proj: jittered.inverse().to_cols_array_2d(),
            cam_pos: camera.eye.extend(if bloom_on { opts.bloom.clamp(0.0, 1.0) } else { 0.0 }).to_array(),
            viewport: [w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32],
            atmos: [if haze_on { room_density } else { 0.0 }, scene.atmosphere.anisotropy, 1.0, (jobs.len() + deferred) as f32],
            params: [opts.ambient_lux, opts.exposure, volume_samples as f32, opts.frame as f32],
            counts: [self.lights.len() as u32, opts.grid as u32, self.beam_lights, camera.ortho_height.is_some() as u32],
            haze,
            misc: [haze_count, w.div_ceil(tiles::TILE_PX), tiles::TILE_PX, global],
            screen_count: [(self.screen_lights.len() / 4) as u32, 0, 0, 0],
            screens: {
                let mut rows = [[0.0; 4]; 4 * MAX_SCREEN_LIGHTS];
                rows[..self.screen_lights.len()].copy_from_slice(&self.screen_lights);
                rows
            },
            prev_view_proj: self.taa.prev_vp.to_cols_array_2d(),
            taa: [jitter.x, jitter.y, weight, 0.0],
            // Work shading is calibrated in display terms: it keeps the ACES curve and no dither.
            post: [
                if work { 0 } else { opts.tone_mapper as u32 },
                (opts.auto_exposure && !work) as u32,
                !work as u32,
                !self.taa.exposure_valid as u32,
            ],
            grade: grade[0],
            grade2: grade[1],
        };
        self.queue.write_buffer(&self.globals_buf, 0, bytemuck::bytes_of(&globals));

        let targets = self.targets.as_ref().expect("targets created above");
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        let builtin_end = self.model_batches.first().map_or(self.proxy_range.start, |(_, r)| r.start);
        // Fixture bodies are most of the triangles, so they cast as their bounding boxes (the last
        // group); the set, trusses and stage are drawn as they are.
        fn casters(r: &Renderer, builtin_end: u32) -> Vec<(&mesh::GpuMesh, std::ops::Range<u32>)> {
            r.meshes
                .iter()
                .zip([r.hide_floor as u32..r.cube_count, r.cube_count..builtin_end])
                .chain(r.model_batches.iter().filter(|(a, _)| !a.starts_with("family:")).map(|(a, r2)| (&r.model_meshes[a], r2.clone())))
                .chain(std::iter::once((&r.meshes[0], r.proxy_range.clone())))
                .filter(|(_, r)| !r.is_empty())
                .collect()
        }
        let (caster_ids, shadow_draws, hashes) = {
            let casters = casters(self, builtin_end);
            let proxy = (!self.proxy_range.is_empty()).then(|| casters.len() - 1);
            self.cull_casters(&casters, proxy, &shadow_mats, &origins)
        };
        if (self.caster_ids_buf.size() as usize) < caster_ids.len() * 4 {
            self.caster_ids_buf = Self::u32_buffer(&self.device, "caster ids", caster_ids.len().next_power_of_two());
        }
        if !caster_ids.is_empty() {
            self.queue.write_buffer(&self.caster_ids_buf, 0, bytemuck::cast_slice(&caster_ids));
        }
        // A map is drawn again only when its light or the casters in its frustum changed.
        let redraw: Vec<usize> = (0..jobs.len()).filter(|&j| self.shadows.slots[jobs[j].1].hash != hashes[j]).collect();
        for &j in &redraw {
            self.shadows.slots[jobs[j].1].hash = hashes[j];
        }
        let mut padded = vec![0u8; SHADOW_STRIDE as usize * redraw.len()];
        for (k, &j) in redraw.iter().enumerate() {
            let at = k * SHADOW_STRIDE as usize;
            padded[at..at + 64].copy_from_slice(bytemuck::bytes_of(&shadow_mats[j]));
        }
        if !padded.is_empty() {
            self.queue.write_buffer(&self.shadow_uniform, 0, &padded);
        }
        // The camera only draws instances whose bounding sphere touches its frustum; the instance
        // buffer stays whole because shadow casters outside the view still shadow it.
        self.stale_shadows = stale_shadows;
        let draws = self.visible_draws(&vp, builtin_end, !draw_splats);
        let shadow_group = self.shadow_group();
        let casters = casters(self, builtin_end);
        let timer = self.gpu_timer.as_ref();
        let mut written = [false; gpu_timer::STAGES.len()];
        written[0] = !redraw.is_empty();
        if !redraw.is_empty() {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shadow"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadows.view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: timer.and_then(|t| t.writes(0, true, true)),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            for (k, &j) in redraw.iter().enumerate() {
                let slot = &self.shadows.slots[jobs[j].1];
                pass.set_viewport(slot.x as f32, slot.y as f32, slot.size as f32, slot.size as f32, 0.0, 1.0);
                pass.set_scissor_rect(slot.x, slot.y, slot.size, slot.size);
                pass.set_bind_group(0, &shadow_group, &[(k as u64 * SHADOW_STRIDE) as u32]);
                pass.set_pipeline(&self.shadow_clear_pipeline);
                pass.draw(0..3, 0..1);
                pass.set_pipeline(&self.shadow_pipeline);
                for (c, ids) in &shadow_draws[j] {
                    let m = casters[*c].0;
                    pass.set_vertex_buffer(0, m.vertices.slice(..));
                    pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.index_count, 0, ids.clone());
                }
            }
        }
        let mut stats = FrameStats {
            fixtures: scene.fixtures().count() as u32,
            active_lights: self.beam_lights,
            instances: self.instances.len() as u32,
            internal_width: w,
            internal_height: h,
            lights_per_pixel: global as f32 + per_tile,
            global_lights: global,
            shadow_maps: (jobs.len() + deferred) as u32,
            shadow_redrawn: redraw.len() as u32,
            ..Default::default()
        };
        written[1] = true;
        if !work {
            let gbuf = if fx.any() { self.ss.gbuf_attachments() } else { [None, None] };
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("depth prepass"),
                color_attachments: if fx.any() { &gbuf } else { &[] },
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth_view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: timer.and_then(|t| t.writes(1, true, false)),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(if fx.any() { self.ss.gbuf_pipeline() } else { &self.depth_pipeline });
            pass.set_bind_group(0, &self.group0, &[]);
            pass.set_vertex_buffer(1, self.instance_buf.slice(..));
            for (m, range) in draws.iter().cloned() {
                pass.set_vertex_buffer(0, m.vertices.slice(..));
                pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.index_count, 0, range);
            }
        }
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(if work {
                            // Neutral studio backdrop, in display terms like the work shading.
                            let k = 1.0 / opts.exposure.max(1e-6) as f64;
                            wgpu::Color { r: 0.11 * k, g: 0.115 * k, b: 0.13 * k, a: 1.0 }
                        } else if matches!(opts.mode, RenderMode::LuxMap | RenderMode::BeamsOnly) {
                            wgpu::Color::BLACK
                        } else {
                            wgpu::Color { r: 0.06, g: 0.065, b: 0.08, a: 1.0 }
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: if work { wgpu::LoadOp::Clear(1.0) } else { wgpu::LoadOp::Load },
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: timer.and_then(|t| t.writes(1, work, true)),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let wire = self.wire_pipelines.as_ref().filter(|_| opts.mode == RenderMode::Wireframe);
            pass.set_pipeline(match (opts.mode, wire) {
                (_, Some((fill, _))) => fill,
                (RenderMode::Realistic, _) => &self.scene_pipeline,
                (RenderMode::LuxMap, _) => &self.lux_pipeline,
                (RenderMode::Clay, _) => &self.clay_pipeline,
                (RenderMode::BeamsOnly, _) => &self.beams_only_pipeline,
                _ => &self.work_pipeline,
            });
            pass.set_bind_group(0, &self.group0, &[]);
            pass.set_vertex_buffer(1, self.instance_buf.slice(..));
            for (m, range) in draws.iter().cloned() {
                pass.set_vertex_buffer(0, m.vertices.slice(..));
                pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                stats.triangles += (m.index_count / 3) as u64 * range.len() as u64;
                pass.draw_indexed(0..m.index_count, 0, range);
                stats.draw_calls += 1;
            }
            if let Some((_, edges)) = wire {
                pass.set_pipeline(edges);
                for (m, range) in draws.iter().cloned() {
                    pass.set_vertex_buffer(0, m.vertices.slice(..));
                    pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.index_count, 0, range);
                    stats.draw_calls += 1;
                }
            }
            // shortcut: LED screens are not lit surfaces, so the analysis modes leave them out; draw them with their own lux if that matters.
            let screens = matches!(opts.mode, RenderMode::Work | RenderMode::Realistic | RenderMode::Wireframe);
            if screens && !self.screen_draws.is_empty() {
                pass.set_pipeline(&self.screen_pipeline);
                pass.set_bind_group(0, &self.group0, &[]);
                for id in &self.screen_draws {
                    if let Some(gpu) = self.screen_gpus.get(id) {
                        pass.set_bind_group(1, &gpu.bind_group, &[]);
                        pass.draw(0..6, 0..1);
                        stats.triangles += 2;
                        stats.draw_calls += 1;
                    }
                }
            }
            if work && self.beam_lights > 0 && !self.splats.active() {
                self.draw_cones(&mut pass, &mut stats);
            }
        }
        if fx.any() {
            self.ss.encode(&mut enc, &self.group0, &targets.hdr_view, timer);
            written[screen_space::TIMER_STAGE] = true;
        }
        if self.splats.active() {
            stats.splats = self.splats.encode(&mut enc, &self.group0, &targets.hdr_view, &targets.depth_view, work, timer);
            written[7] = true;
            stats.draw_calls += 3;
            if work && self.beam_lights > 0 {
                // The cones are see-through: they go over the capture.
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("beam cones"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &targets.hdr_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &targets.depth_view,
                        depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                self.draw_cones(&mut pass, &mut stats);
            }
        }
        if haze_on && (room_density > 0.0 || haze_count > 0) && self.beam_lights > 0 {
            written[2] = true;
            {
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("volume"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &targets.vol_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: timer.and_then(|t| t.writes(2, true, false)),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.volume_pipeline);
                pass.set_bind_group(0, &self.group0, &[]);
                pass.set_bind_group(1, &targets.depth_group, &[]);
                pass.draw(0..3, 0..1);
            }
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("volume upsample"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: timer.and_then(|t| t.writes(2, false, true)),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.upsample_pipeline);
            pass.set_bind_group(0, &self.group0, &[]);
            pass.set_bind_group(1, &targets.upsample_group, &[]);
            pass.draw(0..3, 0..1);
            stats.draw_calls += 2;
        }
        let taa_write = 1 - self.taa.written;
        written[5] = taa_on;
        if taa_on {
            {
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("taa"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &targets.history_views[taa_write],
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: timer.and_then(|t| t.writes(5, true, true)),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.taa_pipeline);
                pass.set_bind_group(0, &self.group0, &[]);
                pass.set_bind_group(1, &targets.taa_groups[taa_write], &[]);
                pass.draw(0..3, 0..1);
                stats.draw_calls += 1;
            }
            // Bloom and the tone map read the resolved image from the HDR target.
            enc.copy_texture_to_texture(
                targets.history[taa_write].as_image_copy(),
                targets.hdr_view.texture().as_image_copy(),
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
        }
        let n_bloom = if bloom_on { targets.bloom_chain.len() } else { 0 };
        written[3] = n_bloom > 0;
        for (bi, (target, source)) in targets.bloom_chain.iter().take(n_bloom).enumerate() {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("bloom downsample"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: timer.and_then(|t| t.writes(3, bi == 0, bi + 1 == n_bloom)),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.downsample_pipeline);
            pass.set_bind_group(0, &self.group0, &[]);
            pass.set_bind_group(1, source, &[]);
            pass.draw(0..3, 0..1);
            stats.draw_calls += 1;
        }
        let metering = opts.auto_exposure && !work && n_bloom > 0;
        let ae_write = 1 - self.taa.exposure_written;
        if metering {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("auto exposure"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.exposure_views[ae_write],
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.exposure_pipeline);
            pass.set_bind_group(0, &self.group0, &[]);
            pass.set_bind_group(1, &targets.exposure_ae[ae_write], &[]);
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
                timestamp_writes: timer.and_then(|t| t.writes(4, true, true)),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(if opts.mode == RenderMode::LuxMap { &self.tonemap_raw_pipeline } else { &self.tonemap_pipeline });
            pass.set_bind_group(0, &self.group0, &[]);
            pass.set_bind_group(1, &targets.hdr_group, &[]);
            pass.set_bind_group(2, &targets.exposure_groups[if metering { ae_write } else { self.taa.exposure_written }], &[]);
            pass.draw(0..3, 0..1);
            stats.draw_calls += 1;
        }
        written[4] = true;
        if let Some(t) = timer {
            t.resolve(&mut enc);
        }
        self.queue.submit([enc.finish()]);
        if let Some(t) = &mut self.gpu_timer {
            t.written = written;
        }
        if metering {
            self.taa.exposure_written = ae_write;
        }
        self.taa.exposure_valid = metering;
        if taa_on {
            self.taa.written = taa_write;
            self.taa.age += 1;
        }
        self.taa.active = taa_on;
        self.taa.lights_hash = lights_hash;
        self.taa.prev_vp = vp;
        self.taa.prev_eye = camera.eye;
        self.taa.prev_forward = forward;
        self.taa.prev_ortho = camera.ortho_height.is_some();
        stats.cpu_ms = t0.elapsed().as_secs_f32() * 1000.0;
        stats
    }

    /// Work-mode beams, one cone per show light.
    fn draw_cones(&self, pass: &mut wgpu::RenderPass, stats: &mut FrameStats) {
        let m = &self.meshes[1];
        pass.set_pipeline(&self.beam_cone_pipeline);
        pass.set_bind_group(0, &self.group0, &[]);
        pass.set_vertex_buffer(0, m.vertices.slice(..));
        pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..m.index_count, 0, 0..self.beam_lights);
        stats.triangles += (m.index_count / 3) as u64 * self.beam_lights as u64;
        stats.draw_calls += 1;
    }

    /// True while the last frame still changes noticeably if drawn again with the same view, as the
    /// TAA history converges: a caller that only redraws on change should keep drawing.
    /// Also true while a venue capture waits for its new draw order, and while a deferred shadow map is older than its light's current aim or zoom.
    pub fn taa_converging(&self) -> bool {
        (self.taa.active && self.taa.settle < TAA_SETTLE_FRAMES) || self.stale_shadows || self.splats.pending
    }

    /// A venue capture is still being sorted for the current camera: draw again soon.
    pub fn sorting(&self) -> bool {
        self.splats.pending
    }

    /// Largest capture this GPU can draw, in splats.
    pub fn max_splats(&self) -> usize {
        let l = self.device.limits();
        (l.max_buffer_size.min(l.max_storage_buffer_binding_size) / 32) as usize
    }

    /// GPU milliseconds per pass of the last frame (`gpu_timer::STAGES`), when the device can time
    /// passes. Waits for the GPU: for benchmarks and profiling only.
    pub fn gpu_pass_ms(&self) -> Option<[f32; gpu_timer::STAGES.len()]> {
        self.gpu_timer.as_ref().map(|t| t.read(&self.device))
    }

    /// Block until the GPU has finished all submitted work.
    pub fn wait_idle(&self) {
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
    }

    /// Render and read the frame back as an RGBA8 (sRGB) image of the internal resolution.
    pub fn capture(&mut self, scene: &Scene, camera: &Camera, opts: &RenderOptions) -> Result<(image::RgbaImage, FrameStats), String> {
        self.splats.sync = true;
        // A still has no previous frame: restart the history and let TAA accumulate jitters,
        // and meter its exposure from scratch.
        self.taa.exposure_valid = false;
        self.drawn_frames = opts.frame;
        self.last_light_count = usize::MAX; // no deferred shadow map from before the still
        if opts.taa && opts.mode == RenderMode::Realistic {
            self.taa.age = 0;
            for i in 0..TAA_STILL_FRAMES - 1 {
                self.render(scene, camera, &RenderOptions { frame: opts.frame.wrapping_add(i), ..opts.clone() });
            }
        }
        let stats = self.render(scene, camera, &RenderOptions { frame: opts.frame.wrapping_add(TAA_STILL_FRAMES - 1), ..opts.clone() });
        self.splats.sync = false;
        Ok((self.read_output()?, stats))
    }

    /// The last rendered frame as 8-bit sRGB, read back from the GPU (waits for it).
    pub fn read_output(&self) -> Result<image::RgbaImage, String> {
        let t = self.targets.as_ref().ok_or("nothing rendered yet")?;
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
        image::RgbaImage::from_raw(w, h, pixels).ok_or_else(|| "bad image size".to_string())
    }
}

/// A renderer on one GPU device shared by every test, as the desktop shares eframe's device.
/// One device per test (up to ~24 in parallel in one process) made the NVIDIA driver time out
/// and reset the GPU under the realistic passes' load, losing every device mid-test.
#[cfg(test)]
pub(crate) fn test_renderer() -> Result<Renderer, String> {
    static DEVICE: std::sync::OnceLock<Result<(wgpu::Device, wgpu::Queue), String>> = std::sync::OnceLock::new();
    let shared = DEVICE.get_or_init(|| Renderer::headless().map(|r| (r.device.clone(), r.queue.clone())));
    shared.clone().map(|(device, queue)| Renderer::new(device, queue))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mean_luma(img: &image::RgbaImage) -> f32 {
        img.pixels().map(|p| (p[0] as f32 + p[1] as f32 + p[2] as f32) / 3.0).sum::<f32>() / img.pixels().len() as f32
    }

    #[test]
    fn white_balance_neutral_at_6500_and_cools_a_tungsten_balance() {
        let g = |k| Look { white_balance_k: k, ..Default::default() }.white_balance_gains();
        for c in g(6500.0) {
            assert!((c - 1.0).abs() < 1e-3, "6500 K is neutral: {:?}", g(6500.0));
        }
        let [r, _, b] = g(3200.0);
        assert!(b > 1.5 * r, "balancing for tungsten lifts blue over red: {:?}", g(3200.0));
        let [r, _, b] = g(9000.0);
        assert!(r > b, "balancing for a cold light warms the picture: {:?}", g(9000.0));
    }

    /// egui takes what it samples as already sRGB-encoded: an sRGB view would show every picture
    /// in the app darker than the file it exports.
    #[test]
    fn the_app_samples_the_same_picture_that_is_exported() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let opts = RenderOptions { width: 320, height: 180, ..Default::default() };
        let (exported, _) = r.capture(&gnom3d_core::templates::concert(12), &Camera::default(), &opts).unwrap();
        let shown = r.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shown"),
            size: wgpu::Extent3d { width: 320, height: 180, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let mut enc = r.device.create_command_encoder(&Default::default());
        wgpu::util::TextureBlitter::new(&r.device, shown.format()).copy(
            &r.device,
            &mut enc,
            r.output_view().unwrap(),
            &shown.create_view(&Default::default()),
        );
        r.queue.submit([enc.finish()]);
        r.targets.as_mut().unwrap().output = shown;
        let (shown, exported) = (mean_luma(&r.read_output().unwrap()), mean_luma(&exported));
        assert!(exported > 5.0 && (shown - exported).abs() < 0.5, "shown {shown} vs exported {exported}");
    }

    /// Needs a GPU (or a software adapter). Skips, loudly, when none is available.
    #[test]
    fn headless_capture_shows_beams_in_haze() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let mut scene = gnom3d_core::templates::concert(12);
        let cam = Camera::default();
        let opts = RenderOptions { width: 320, height: 180, ambient_lux: 0.0, ..Default::default() };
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
    fn work_mode_is_readable_and_shows_beams_without_haze() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let mut scene = gnom3d_core::templates::concert(12);
        scene.atmosphere.density = 0.0;
        let cam = Camera::default();
        let opts = RenderOptions { mode: RenderMode::Work, width: 320, height: 180, ..Default::default() };
        let (lit, stats) = r.capture(&scene, &cam, &opts).unwrap();
        assert_eq!(stats.active_lights, 20);
        for o in &mut scene.objects {
            if let gnom3d_core::ObjectKind::Fixture(f) = &mut o.kind {
                f.state.dimmer = 0.0;
            }
        }
        let (dark, _) = r.capture(&scene, &cam, &opts).unwrap();
        // Studio shading keeps a blacked-out rig readable; the cones add light on top.
        assert!(mean_luma(&dark) > 20.0, "work mode must not depend on show light: {}", mean_luma(&dark));
        assert!(mean_luma(&lit) > mean_luma(&dark) + 1.0, "beam cones should show: {} vs {}", mean_luma(&lit), mean_luma(&dark));
        // Exposure must not change the work look.
        let (bright, _) = r.capture(&scene, &cam, &RenderOptions { exposure: opts.exposure * 8.0, ..opts.clone() }).unwrap();
        assert!((mean_luma(&bright) - mean_luma(&dark)).abs() < 2.0);
    }

    #[test]
    fn local_haze_volume_shows_beams_only_where_it_is() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let mut scene = gnom3d_core::templates::concert(12);
        scene.atmosphere.density = 0.0;
        let cam = Camera::default();
        let opts = RenderOptions { width: 320, height: 180, ambient_lux: 0.0, ..Default::default() };
        let clear = mean_luma(&r.capture(&scene, &cam, &opts).unwrap().0);
        let mut haze = gnom3d_core::SceneObject::new(
            "Haze",
            gnom3d_core::Transform { position: glam::Vec3::new(0.0, 6.0, 0.0), ..Default::default() },
            gnom3d_core::ObjectKind::HazeVolume { size: glam::Vec3::new(30.0, 12.0, 30.0), density: 0.05 },
        );
        haze.id = gnom3d_core::ObjectId(scene.next_id);
        scene.objects.push(haze);
        let hazy = mean_luma(&r.capture(&scene, &cam, &opts).unwrap().0);
        assert!(hazy > clear + 1.0, "a haze volume around the rig must scatter light: {hazy} vs {clear}");
        // Far away from every beam it changes nothing.
        scene.objects.last_mut().unwrap().transform.position = glam::Vec3::new(200.0, 6.0, 0.0);
        let away = mean_luma(&r.capture(&scene, &cam, &opts).unwrap().0);
        assert!((away - clear).abs() < 0.5, "a distant haze volume must not light the rig: {away} vs {clear}");
    }

    #[test]
    fn orthographic_views_see_haze_wherever_the_eye_is() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let mut scene = gnom3d_core::templates::concert(12);
        scene.atmosphere.density = 0.03;
        let opts = RenderOptions { width: 160, height: 90, ambient_lux: 0.0, ..Default::default() };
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
        scene.atmosphere.density = 0.0;
        let background = mean_luma(&r.capture(&scene, &under, &opts).unwrap().0);
        assert!(below - background < 0.5, "beams must stop at the floor: {below} vs {background}");
        let clear = shot(&mut r, &scene, 500.0);
        assert!(far > clear + 1.0, "haze must add scattered light in orthographic views: {far} vs {clear}");
    }

    #[test]
    fn shadow_tiles_go_to_the_most_important_lights_and_stay_put() {
        let slot = |tier| ShadowSlot { x: 0, y: 0, size: 64, tier, owner: u32::MAX, hash: 0, drawn: None };
        let mut slots = vec![slot(0), slot(1)];
        let first = assign_slots(&mut slots, &[1.0, 0.0, 9.0, 7.0]);
        assert_eq!(first[1], None, "a light off screen gets no map");
        assert_eq!(slots[first[2].unwrap()].tier, 0, "the best light gets the big tile");
        assert!(first[3].is_some() && first[0].is_none(), "the weakest light is left without");
        // A slightly better rival does not evict a light that already holds a tile of its tier.
        slots[first[3].unwrap()].hash = 42;
        let again = assign_slots(&mut slots, &[1.0, 0.0, 9.0, 6.0, 7.0]);
        assert_eq!((again[3], again[4]), (first[3], None));
        assert_eq!(slots[again[3].unwrap()].hash, 42, "a kept tile keeps its cached map");
    }

    #[test]
    fn objects_cast_shadows_on_surfaces_and_beams() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        use gnom3d_core::{Command, Document, Fixture, FixtureState, ObjectKind, SceneObject, Transform};
        let mut doc = Document::default();
        let state = FixtureState { dimmer: 1.0, zoom_deg: 30.0, ..Default::default() };
        let spot = ObjectKind::Fixture(Fixture { type_id: "generic.spot".into(), mode: 0, patch: None, state });
        let hung = Transform { position: glam::Vec3::new(0.0, 8.0, 0.0), rotation_deg: glam::Vec3::new(180.0, 0.0, 0.0) };
        doc.execute(Command::Insert { object: SceneObject::new("spot", hung, spot), index: None }).unwrap();
        doc.scene.atmosphere.density = 0.03;
        // Front orthographic view; the image centre is the beam at 1.5 m, below where the block goes.
        let target = glam::Vec3::new(0.0, 1.5, 0.0);
        let cam = Camera { eye: target + glam::Vec3::Z * 50.0, target, fov_y_deg: 45.0, ortho_height: Some(6.0) };
        let opts = RenderOptions { width: 64, height: 64, ambient_lux: 0.0, grid: false, ..Default::default() };
        let centre = |r: &mut Renderer, scene: &Scene| {
            let img = r.capture(scene, &cam, &opts).unwrap().0;
            img.get_pixel(32, 32).0[..3].iter().map(|&c| c as f32).sum::<f32>()
        };
        let open = centre(&mut r, &doc.scene);
        let block = ObjectKind::Block { size: glam::Vec3::new(2.0, 0.3, 2.0), color: [0.5; 3] };
        doc.execute(Command::Insert { object: SceneObject::new("b", Transform::at(glam::Vec3::new(0.0, 3.5, 0.0)), block), index: None })
            .unwrap();
        let shaded = centre(&mut r, &doc.scene);
        // The view ray still crosses the unshadowed outer parts of the cone in front of and behind the block shadow.
        assert!(open > 30.0 && shaded < open * 0.5, "the block must cut the beam below it: {open} -> {shaded}");
    }

    /// One spot hung 8 m above the origin pointing down (a 30 degree zoom lights a ~4 m circle on the floor).
    fn spot_over_floor(haze: f32) -> gnom3d_core::Document {
        use gnom3d_core::{Command, Document, Fixture, FixtureState, ObjectKind, SceneObject, Transform};
        let mut doc = Document::default();
        let state = FixtureState { dimmer: 1.0, zoom_deg: 30.0, ..Default::default() };
        let spot = ObjectKind::Fixture(Fixture { type_id: "generic.spot".into(), mode: 0, patch: None, state });
        let hung = Transform { position: glam::Vec3::new(0.0, 8.0, 0.0), rotation_deg: glam::Vec3::new(180.0, 0.0, 0.0) };
        doc.execute(Command::Insert { object: SceneObject::new("spot", hung, spot), index: None }).unwrap();
        doc.scene.atmosphere.density = haze;
        doc
    }

    fn sum_rgb(img: &image::RgbaImage, x: u32, y: u32) -> f32 {
        img.get_pixel(x, y).0[..3].iter().map(|&c| c as f32).sum()
    }

    #[test]
    fn lux_map_is_hotter_inside_the_beam_and_ignores_exposure() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let doc = spot_over_floor(0.0);
        // Seen from above and in front: the floor point under the spot is the image centre.
        let cam = Camera { eye: glam::Vec3::new(0.0, 30.0, 20.0), target: glam::Vec3::ZERO, fov_y_deg: 45.0, ortho_height: Some(12.0) };
        let opts = RenderOptions { mode: RenderMode::LuxMap, width: 64, height: 64, ..Default::default() };
        let img = r.capture(&doc.scene, &cam, &opts).unwrap().0;
        let (inside, outside) = (sum_rgb(&img, 32, 32), sum_rgb(&img, 3, 3));
        assert!(outside < 5.0, "no ambient or work light: outside the beam is black, got {outside}");
        assert!(inside > 100.0, "the spot must light the floor on the map: {inside}");
        let (img2, _) = r.capture(&doc.scene, &cam, &RenderOptions { exposure: opts.exposure * 8.0, ..opts.clone() }).unwrap();
        assert_eq!(img.get_pixel(32, 32), img2.get_pixel(32, 32), "lux colours do not depend on exposure");
    }

    #[test]
    fn beams_only_is_black_without_haze_and_shows_beams_in_it() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let mut doc = spot_over_floor(0.0);
        // Front orthographic view of the lower 6 m: the lit floor and the beam, but not the fixture.
        let target = glam::Vec3::new(0.0, 1.5, 0.0);
        let cam = Camera { eye: target + glam::Vec3::Z * 50.0, target, fov_y_deg: 45.0, ortho_height: Some(6.0) };
        let opts =
            RenderOptions { mode: RenderMode::BeamsOnly, width: 64, height: 64, ambient_lux: 0.0, grid: false, ..Default::default() };
        let clear = r.capture(&doc.scene, &cam, &opts).unwrap().0;
        assert!(clear.pixels().all(|p| p.0[..3].iter().all(|&c| c < 3)), "no haze, no lenses in view: black");
        doc.scene.atmosphere.density = 0.03;
        let hazy = r.capture(&doc.scene, &cam, &opts).unwrap().0;
        assert!(sum_rgb(&hazy, 32, 32) > 30.0, "the beam must show in haze: {}", sum_rgb(&hazy, 32, 32));
    }

    #[test]
    fn clay_lights_neutral_grey_and_wireframe_draws_edges() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let mut doc = spot_over_floor(0.03);
        let cam = Camera { eye: glam::Vec3::new(0.0, 30.0, 20.0), target: glam::Vec3::ZERO, fov_y_deg: 45.0, ortho_height: Some(12.0) };
        let opts = RenderOptions { mode: RenderMode::Clay, width: 64, height: 64, ambient_lux: 0.0, grid: false, ..Default::default() };
        let clay = r.capture(&doc.scene, &cam, &opts).unwrap().0;
        let p = clay.get_pixel(32, 32).0;
        assert!(p[0] > 20 && p[0].abs_diff(p[2]) < 40, "lit grey floor under the spot: {p:?}");
        assert!(sum_rgb(&clay, 3, 3) < sum_rgb(&clay, 32, 32), "darker outside the beam");
        // Wireframe: edges over a dark fill, not the bright work shading.
        doc.scene.atmosphere.density = 0.0;
        let wire = RenderOptions { mode: RenderMode::Wireframe, ..opts.clone() };
        let work = RenderOptions { mode: RenderMode::Work, ..opts };
        let (w, k) = (r.capture(&doc.scene, &cam, &wire).unwrap().0, r.capture(&doc.scene, &cam, &work).unwrap().0);
        assert!(mean_luma(&w) < mean_luma(&k), "wireframe is darker than the work shading: {} vs {}", mean_luma(&w), mean_luma(&k));
    }

    #[test]
    fn work_light_lights_surfaces_not_haze() {
        let mut r = match test_renderer() {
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
    fn measured_profiles_reach_the_gpu_once_per_type() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let mut t = gnom3d_core::fixtures::find("generic.par64").unwrap().clone();
        t.id = "test.ring-profile".into();
        // A hollow beam: dark centre, bright ring.
        t.beam_profile = Some((0..PROFILE_SAMPLES).map(|i| if (12..30).contains(&i) { 1.0 } else { 0.0 }).collect());
        gnom3d_core::fixtures::register(t).unwrap();
        let mut scene = gnom3d_core::templates::theatre();
        let cam = Camera::default();
        let opts = RenderOptions { width: 160, height: 90, ambient_lux: 0.0, ..Default::default() };
        let (analytic, _) = r.capture(&scene, &cam, &opts).unwrap();
        for o in &mut scene.objects {
            if let gnom3d_core::ObjectKind::Fixture(f) = &mut o.kind
                && f.type_id == "generic.par64"
            {
                f.type_id = "test.ring-profile".into();
            }
        }
        let (ring, _) = r.capture(&scene, &cam, &opts).unwrap();
        assert_eq!(r.profiles.len(), PROFILE_SAMPLES, "six FOH PARs share one profile");
        assert_eq!(r.lights.iter().filter(|l| l.color[3] == 1.0).count(), 6);
        assert_ne!(mean_luma(&ring), mean_luma(&analytic), "the measured shape changes the picture");
    }

    #[test]
    fn strobe_prism_and_gobo_shape_the_light() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let mut scene = gnom3d_core::templates::concert(12);
        let cam = Camera::default();
        let opts = RenderOptions { width: 160, height: 90, ambient_lux: 0.0, ..Default::default() };
        let set = |scene: &mut Scene, f: &dyn Fn(&mut gnom3d_core::FixtureState)| {
            for o in &mut scene.objects {
                if let gnom3d_core::ObjectKind::Fixture(x) = &mut o.kind {
                    f(&mut x.state);
                }
            }
        };
        let (open, s) = r.capture(&scene, &cam, &opts).unwrap();
        let lights = s.active_lights;
        set(&mut scene, &|s| s.strobe_hz = 10.0);
        assert_eq!(r.capture(&scene, &cam, &opts).unwrap().1.active_lights, lights, "flash at the start of each period");
        let dark = RenderOptions { time_s: 0.05, ..opts.clone() };
        assert_eq!(r.capture(&scene, &cam, &dark).unwrap().1.active_lights, 0, "half a period later the strobe is off");
        set(&mut scene, &|s| (s.strobe_hz, s.prism) = (0.0, true));
        assert_eq!(r.capture(&scene, &cam, &opts).unwrap().1.active_lights, lights * 3, "a 3-facet prism makes three beams");
        set(&mut scene, &|s| (s.prism, s.gobo) = (false, 5));
        let (bars, _) = r.capture(&scene, &cam, &opts).unwrap();
        let (lo, hi) = (mean_luma(&bars), mean_luma(&open));
        assert!(lo < hi - 0.5 && lo > 0.2, "a gobo blocks part of the beam, not all of it: {lo} vs {hi}");
    }

    #[test]
    fn gobo_images_mask_the_beam() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let mut scene = gnom3d_core::templates::concert(12);
        let spot = scene
            .objects
            .iter()
            .filter_map(|o| o.fixture())
            .map(|f| f.type_id.clone())
            .find(|id| gnom3d_core::fixtures::find(id).is_some_and(|t| t.supports(&gnom3d_core::fixtures::Attribute::Gobo)))
            .expect("the concert rig has a gobo fixture");
        let mut t = gnom3d_core::fixtures::find(&spot).unwrap().clone();
        t.id = "test.image-gobos".into();
        let n = gnom3d_core::fixtures::GOBO_IMAGE_SIZE;
        // Gobo 1: fully open image; gobo 2: only the left quarter lets light through.
        t.gobo_images = vec![vec![255; n * n], (0..n * n).map(|i| if i % n < n / 4 { 255 } else { 0 }).collect()];
        gnom3d_core::fixtures::register(t).unwrap();
        let cam = Camera::default();
        let opts = RenderOptions { width: 160, height: 90, ambient_lux: 0.0, ..Default::default() };
        let mut shot = |gobo: u8| {
            for o in &mut scene.objects {
                if let gnom3d_core::ObjectKind::Fixture(f) = &mut o.kind
                    && (f.type_id == spot || f.type_id == "test.image-gobos")
                {
                    f.type_id = "test.image-gobos".into();
                    f.state.gobo = gobo;
                }
            }
            mean_luma(&r.capture(&scene, &cam, &opts).unwrap().0)
        };
        let (open, image_open, quarter) = (shot(0), shot(1), shot(2));
        // Like any gobo, an all-white image still crops the soft outer edge of the beam.
        assert!(image_open <= open && image_open > open * 0.9, "an all-white image is nearly an open beam: {image_open} vs {open}");
        assert!(quarter < image_open - 0.5 && quarter > 0.2, "the image blocks part of the beam: {quarter} vs {image_open}");
        assert_eq!(r.gobo_keys.len(), 1, "one fixture type, uploaded once");
    }

    #[test]
    fn imported_model_is_drawn() {
        let mut r = match test_renderer() {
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
        assert!(with_model > empty + 0.2, "the white triangle should brighten the frame: {with_model} vs {empty}");
    }

    #[test]
    fn lit_led_screen_brightens_the_floor_in_front() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        use gnom3d_core::{Command, Document, ObjectKind, SceneObject, Transform};

        let wall = |pixels: Vec<u8>| {
            let mut doc = Document::default();
            let screen = SceneObject::new(
                "Wall",
                Transform::at(Vec3::new(0.0, 2.0, 0.0)),
                ObjectKind::LedScreen { width: 6.0, height: 3.0, pixels_x: 1, pixels_y: 1, patch: None, pixels, media: None },
            );
            doc.execute(Command::Insert { object: screen, index: None }).unwrap();
            doc
        };
        // Looks at the floor 4 m in front of the wall; the wall itself is outside the frame.
        let cam = Camera { eye: Vec3::new(0.0, 5.0, 9.0), target: Vec3::new(0.0, 0.0, 5.0), fov_y_deg: 30.0, ortho_height: None };
        let opts = RenderOptions { width: 160, height: 90, ambient_lux: 0.0, grid: false, bloom: 0.0, exposure: 0.2, ..Default::default() };
        let (dark, _) = r.capture(&wall(vec![0, 0, 0, 255]).scene, &cam, &opts).unwrap();
        let (lit, _) = r.capture(&wall(vec![255; 4]).scene, &cam, &opts).unwrap();
        assert!(mean_luma(&lit) > mean_luma(&dark) + 5.0, "lit {} dark {}", mean_luma(&lit), mean_luma(&dark));
    }

    #[test]
    fn led_screen_uploads_texture_only_when_pixels_change() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        use gnom3d_core::dmx::{self, DmxAddress, Universes};
        use gnom3d_core::{Command, Document, ObjectKind, SceneObject, Transform};

        let mut doc = Document::default();
        let screen = SceneObject::new(
            "Wall",
            Transform::at(Vec3::new(0.0, 2.0, 0.0)),
            ObjectKind::LedScreen {
                width: 4.0,
                height: 2.0,
                pixels_x: 4,
                pixels_y: 2,
                patch: Some(DmxAddress { universe: 1, address: 1 }),
                pixels: Vec::new(),
                media: None,
            },
        );
        doc.execute(Command::Insert { object: screen, index: None }).unwrap();

        let cam = Camera { eye: Vec3::new(0.0, 2.0, 4.0), target: Vec3::new(0.0, 2.0, 0.0), fov_y_deg: 45.0, ortho_height: None };
        let opts = RenderOptions {
            width: 128,
            height: 64,
            ambient_lux: 0.0,
            grid: false,
            bloom: 0.0,
            tone_mapper: ToneMapper::Aces,
            ..Default::default()
        };

        // Frame 1: initial dark upload.
        let (dark, _) = r.capture(&doc.scene, &cam, &opts).unwrap();
        assert_eq!(r.screen_texture_uploads, 1, "initial dark texture uploaded once");
        // Frame 2: unchanged pixels must not re-upload.
        let _ = r.capture(&doc.scene, &cam, &opts).unwrap();
        assert_eq!(r.screen_texture_uploads, 1, "unchanged screen skips texture upload");

        // Feed DMX: left two columns pure red, right two columns pure blue.
        let mut u = [0u8; 512];
        for y in 0..2 {
            for x in 0..4 {
                let slot = (y * 4 + x) * 3;
                if x < 2 {
                    u[slot] = 255;
                } else {
                    u[slot + 2] = 255;
                }
            }
        }
        let mut unis = Universes::new();
        unis.insert(1, u);
        dmx::decode_into(&mut doc.scene, &unis);

        // Frame 3: changed pixels trigger an upload and render red on left, blue on right.
        let (lit, _) = r.capture(&doc.scene, &cam, &opts).unwrap();
        assert_eq!(r.screen_texture_uploads, 2, "DMX pixel update uploads once");
        let left = lit.get_pixel(40, 32).0;
        let right = lit.get_pixel(88, 32).0;
        assert!(left[0] > 180 && left[2] < 30, "left half must be red: {left:?}");
        assert!(right[2] > 180 && right[0] < 30, "right half must be blue: {right:?}");
        assert!(mean_luma(&lit) > mean_luma(&dark) + 10.0);

        // Frame 4: identical DMX frame must not re-upload.
        let _ = r.capture(&doc.scene, &cam, &opts).unwrap();
        assert_eq!(r.screen_texture_uploads, 2, "repeated identical frame skips upload");
    }

    #[test]
    fn pixel_bar_renders_per_cell_segments_and_lights() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        use gnom3d_core::{Command, Document, Fixture, FixtureState, ObjectKind, SceneObject, Transform};

        let mut doc = Document::default();
        let mut cells = vec![[1.0, 0.0, 0.0]; 4];
        cells.extend_from_slice(&[[0.0, 0.0, 1.0]; 4]);
        let bar = SceneObject::new(
            "Pixel Bar",
            Transform { position: Vec3::new(0.0, 1.5, 0.0), rotation_deg: Vec3::new(90.0, 0.0, 0.0) },
            ObjectKind::Fixture(Fixture {
                type_id: "generic.pixelbar".into(),
                mode: 0,
                patch: None,
                state: FixtureState { dimmer: 1.0, zoom_deg: 25.0, cell_colors: cells, ..Default::default() },
            }),
        );
        doc.execute(Command::Insert { object: bar, index: None }).unwrap();
        doc.scene.atmosphere.density = 0.0;

        let cam = Camera { eye: Vec3::new(0.0, 1.5, 1.2), target: Vec3::new(0.0, 1.5, 0.0), fov_y_deg: 40.0, ortho_height: None };
        let opts = RenderOptions {
            width: 160,
            height: 80,
            ambient_lux: 0.0,
            grid: false,
            bloom: 0.0,
            tone_mapper: ToneMapper::Aces,
            ..Default::default()
        };
        let (img, stats) = r.capture(&doc.scene, &cam, &opts).unwrap();
        assert_eq!(stats.active_lights, 8, "each lit cell emits its own light");
        // Cells have gaps between them: look along the bar's middle row, half by half.
        let half = |xs: std::ops::Range<u32>| xs.map(|x| img.get_pixel(x, 40).0).collect::<Vec<_>>();
        let (left, right) = (half(20..78), half(82..140));
        assert!(left.iter().any(|p| p[0] > 150) && left.iter().all(|p| p[2] < 30), "left cells must glow red only");
        assert!(right.iter().any(|p| p[2] > 150) && right.iter().all(|p| p[0] < 30), "right cells must glow blue only");
    }

    /// The realistic post chain: TAA stills, tone mappers, auto exposure.
    #[test]
    fn taa_tone_mappers_and_auto_exposure() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        let scene = gnom3d_core::templates::concert(12);
        let cam = Camera::default();
        let opts = RenderOptions { width: 160, height: 90, ambient_lux: 0.0, ..Default::default() };
        // A still restarts the history, so it does not depend on what was drawn before it.
        let (a, _) = r.capture(&scene, &cam, &opts).unwrap();
        let cut = Camera { eye: Vec3::new(0.0, 30.0, -20.0), ..cam };
        r.render(&scene, &cut, &opts);
        let (b, _) = r.capture(&scene, &cam, &opts).unwrap();
        assert_eq!(a.as_raw(), b.as_raw(), "TAA stills are reproducible");
        // A resize recreates the targets and the history with them.
        let (small, _) = r.capture(&scene, &cam, &RenderOptions { width: 96, height: 54, ..opts.clone() }).unwrap();
        assert_eq!((small.width(), small.height()), (96, 54));
        let mut seen = Vec::new();
        for t in ToneMapper::ALL {
            let (img, _) = r.capture(&scene, &cam, &RenderOptions { tone_mapper: t, ..opts.clone() }).unwrap();
            assert!(mean_luma(&img) > 1.0, "{t:?} must show the lit scene");
            let raw = img.into_raw();
            assert!(!seen.contains(&raw), "{t:?} must differ from the other tone mappers");
            seen.push(raw);
        }
        let dim = RenderOptions { exposure: 0.0005, ..opts };
        let fixed = mean_luma(&r.capture(&scene, &cam, &dim).unwrap().0);
        let auto = mean_luma(&r.capture(&scene, &cam, &RenderOptions { auto_exposure: true, ..dim }).unwrap().0);
        assert!(auto > fixed * 2.0, "auto exposure must lift an underexposed frame: {auto} vs {fixed}");
    }

    /// A spot lights a wall and a floor patch beside a white block: the block's face turned to the
    /// pool gets bounce light (GI), ambient light is occluded near the block (AO), and the glossy
    /// floor mirrors the lit wall (SSR).
    #[test]
    fn screen_space_effects_add_indirect_light_occlusion_and_reflections() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        use gnom3d_core::{Command, Document, Fixture, FixtureState, ObjectKind, SceneObject, Transform};
        let mut doc = Document::default();
        let state = FixtureState { dimmer: 1.0, zoom_deg: 12.0, ..Default::default() };
        let spot = ObjectKind::Fixture(Fixture { type_id: "generic.spot".into(), mode: 0, patch: None, state });
        let hung = Transform { position: Vec3::new(0.0, 5.0, 0.0), rotation_deg: Vec3::new(180.0, 0.0, 0.0) };
        doc.execute(Command::Insert { object: SceneObject::new("spot", hung, spot), index: None }).unwrap();
        let block = ObjectKind::Block { size: Vec3::new(1.0, 2.0, 2.0), color: [0.8; 3] };
        doc.execute(Command::Insert { object: SceneObject::new("b", Transform::at(Vec3::new(2.5, 1.0, 0.0)), block), index: None })
            .unwrap();
        // A second, wide spot washes a white wall that the camera sees reflected in the floor.
        let wash = FixtureState { dimmer: 1.0, zoom_deg: 40.0, ..Default::default() };
        let wash = ObjectKind::Fixture(Fixture { type_id: "generic.spot".into(), mode: 0, patch: None, state: wash });
        let side = Transform { position: Vec3::new(-6.0, 3.0, 2.0), rotation_deg: Vec3::new(0.0, 0.0, -90.0) };
        doc.execute(Command::Insert { object: SceneObject::new("wash", side, wash), index: None }).unwrap();
        let wall = ObjectKind::Block { size: Vec3::new(0.2, 5.0, 9.0), color: [0.8; 3] };
        doc.execute(Command::Insert { object: SceneObject::new("w", Transform::at(Vec3::new(5.0, 2.5, 0.0)), wall), index: None }).unwrap();
        // A black stage deck in front of it: the ground is matte, decks are glossy.
        let deck = ObjectKind::Block { size: Vec3::new(6.0, 0.1, 8.0), color: [0.04; 3] };
        doc.execute(Command::Insert { object: SceneObject::new("d", Transform::at(Vec3::new(1.5, 0.05, 0.0)), deck), index: None })
            .unwrap();
        doc.scene.atmosphere.density = 0.0;
        let cam = Camera { eye: Vec3::new(-1.5, 1.6, 6.0), target: Vec3::new(1.5, 0.8, 0.0), fov_y_deg: 50.0, ortho_height: None };
        let opts = RenderOptions { width: 320, height: 180, ambient_lux: 0.0, grid: false, bloom: 0.0, ..Default::default() };
        let luma = |r: &mut Renderer, o: &RenderOptions| mean_luma(&r.capture(&doc.scene, &cam, o).unwrap().0);
        let off = RenderOptions { ssao: false, ssgi: false, ssr: false, ..opts.clone() };
        let base = luma(&mut r, &off);
        let gi = luma(&mut r, &RenderOptions { ssgi: true, ..off.clone() });
        let ssr = luma(&mut r, &RenderOptions { ssr: true, ..off.clone() });
        assert!(gi > base + 0.01, "the lit floor must bounce light onto its surroundings: {base} -> {gi}");
        assert!(ssr > base + 0.01, "the glossy deck must reflect what is lit: {base} -> {ssr}");
        // AO only takes ambient light away: no change without any.
        assert!((luma(&mut r, &RenderOptions { ssao: true, ..off.clone() }) - base).abs() < 0.05, "no ambient, nothing to occlude");
        let lit = RenderOptions { ambient_lux: 800.0, ..off.clone() };
        let (a, b) = (luma(&mut r, &lit), luma(&mut r, &RenderOptions { ssao: true, ..lit.clone() }));
        assert!(b < a - 0.05, "ambient light must be occluded near the block: {a} -> {b}");
        // The effects are a Realistic-mode feature: a low profile skips them.
        let low = RenderOptions { quality: Quality::Low, ..opts.clone() };
        let low_off = RenderOptions { ssao: false, ssgi: false, ssr: false, ..low.clone() };
        assert_eq!(luma(&mut r, &low), luma(&mut r, &low_off));
    }

    #[test]
    fn incremental_build_matches_a_fresh_build_after_every_edit() {
        let (mut r, mut fresh) = match (test_renderer(), test_renderer()) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        use gnom3d_core::{Command, Document, Fixture, FixtureState, ObjectId, ObjectKind, SceneObject, Transform};
        let mut doc = Document::default();
        let head = |name: &str, x: f32| {
            let state = FixtureState { dimmer: 1.0, ..Default::default() };
            let kind = ObjectKind::Fixture(Fixture { type_id: "generic.spot".into(), mode: 0, patch: None, state });
            SceneObject::new(name, Transform::at(Vec3::new(x, 6.0, 0.0)), kind)
        };
        let block = ObjectKind::Block { size: Vec3::splat(1.0), color: [0.5; 3] };
        let audience = ObjectKind::Audience { width: 6.0, depth: 4.0, spacing: 1.0 };
        for o in [
            head("a", -2.0),
            head("b", 2.0),
            SceneObject::new("block", Transform::at(Vec3::new(0.0, 0.5, 3.0)), block),
            SceneObject::new("crowd", Transform::at(Vec3::new(0.0, 0.0, -8.0)), audience),
        ] {
            doc.execute(Command::Insert { object: o, index: None }).unwrap();
        }
        let id = |doc: &Document, name: &str| doc.scene.objects.iter().find(|o| o.name == name).map(|o| o.id).unwrap();
        let (a, block_id, crowd) = (id(&doc, "a"), id(&doc, "block"), id(&doc, "crowd"));
        let mut opts = RenderOptions::default();
        let mut check = |r: &mut Renderer, doc: &Document, opts: &RenderOptions, what: &str| {
            r.build(&doc.scene, opts);
            fresh.instances.clear();
            fresh.obj_cache.clear();
            fresh.build(&doc.scene, opts);
            assert_eq!(bytemuck::cast_slice::<_, u8>(&r.instances), bytemuck::cast_slice::<_, u8>(&fresh.instances), "{what}: instances");
            assert_eq!(r.spheres, fresh.spheres, "{what}: bounding spheres");
            assert_eq!(r.model_batches, fresh.model_batches, "{what}: model batches");
            assert_eq!(r.cube_count, fresh.cube_count, "{what}: cube count");
            assert_eq!(r.proxy_range, fresh.proxy_range, "{what}: proxy range");
        };
        check(&mut r, &doc, &opts, "first build");
        assert!(!r.proxy_range.is_empty(), "fixture bodies have shadow proxies");
        check(&mut r, &doc, &opts, "no change");
        r.instances_dirty = false;
        r.build(&doc.scene, &opts);
        assert!(!r.instances_dirty, "an unchanged scene keeps the instance buffer");

        let moved = Transform::at(Vec3::new(1.0, 0.5, 2.0));
        doc.execute(Command::SetTransform { id: block_id, transform: moved }).unwrap();
        check(&mut r, &doc, &opts, "moved block");
        let state = FixtureState { dimmer: 1.0, pan_deg: 40.0, tilt_deg: -20.0, ..Default::default() };
        doc.execute(Command::SetFixtureState { id: a, state }).unwrap();
        check(&mut r, &doc, &opts, "fixture pan/tilt");
        opts.selected = vec![block_id, crowd];
        check(&mut r, &doc, &opts, "selection");
        doc.execute(Command::SetParent { id: block_id, parent: Some(a), keep_world: false }).unwrap();
        check(&mut r, &doc, &opts, "parent moves the child");
        doc.execute(Command::SetVisible { id: crowd, visible: false }).unwrap();
        check(&mut r, &doc, &opts, "hidden audience");
        doc.execute(Command::SetKind { id: block_id, kind: ObjectKind::Block { size: Vec3::new(2.0, 0.5, 0.5), color: [1.0; 3] } })
            .unwrap();
        check(&mut r, &doc, &opts, "block resized");
        doc.execute(Command::Insert { object: head("c", 0.0), index: Some(1) }).unwrap();
        check(&mut r, &doc, &opts, "object inserted");
        doc.execute(Command::Delete { id: ObjectId(a.0) }).unwrap();
        check(&mut r, &doc, &opts, "object deleted");
    }

    #[test]
    fn camera_draws_only_instances_in_view() {
        let mut r = match test_renderer() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIPPED: {e}");
                return;
            }
        };
        use gnom3d_core::{Command, Document, ObjectKind, SceneObject, Transform};
        let mut doc = Document::default();
        // Enough blocks behind the camera that their gap is not merged into one draw, then one ahead.
        for z in std::iter::repeat_n(-30.0, CULL_GAP as usize + 8).chain([30.0]) {
            let block = ObjectKind::Block { size: Vec3::splat(1.0), color: [0.5; 3] };
            doc.execute(Command::Insert { object: SceneObject::new("b", Transform::at(Vec3::new(0.0, 0.5, z)), block), index: None })
                .unwrap();
        }
        r.build(&doc.scene, &RenderOptions::default());
        let drawn = |r: &Renderer, cam: Camera| {
            let draws = r.visible_draws(&cam.view_proj(1.0), r.proxy_range.start, true);
            draws.iter().map(|(_, range)| range.len()).sum::<usize>()
        };
        let looking =
            |dir: f32| Camera { eye: Vec3::new(0.0, 2.0, 0.0), target: Vec3::new(0.0, 2.0, dir), fov_y_deg: 40.0, ortho_height: None };
        // The floor slab is in both views; each block only in the view that faces it.
        assert_eq!(drawn(&r, looking(1.0)), 2, "floor and the block ahead");
        assert_eq!(drawn(&r, looking(-1.0)), 1 + CULL_GAP as usize + 8, "floor and the blocks behind");
        assert_eq!(r.instances.len(), CULL_GAP as usize + 10, "the buffer keeps every instance for the shadow passes");
    }
}
