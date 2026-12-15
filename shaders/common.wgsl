// Shared declarations for every GNOM3D Engine pass. Keep in sync with `Globals`/`GpuLight` in
// crates/renderer/src/lib.rs.

const PI: f32 = 3.14159265;

struct Globals {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    cam_pos: vec4<f32>,
    viewport: vec4<f32>, // width, height, 1/width, 1/height (internal render resolution)
    atmos: vec4<f32>,    // extinction σt (1/m), Henyey-Greenstein g, scattering albedo, -
    params: vec4<f32>,   // ambient work light (lux), exposure, volumetric samples, frame index
    counts: vec4<u32>,   // light count, grid on, beam (haze) light count, orthographic
};

struct Light {
    pos: vec4<f32>,   // xyz position, w = range (m)
    dir: vec4<f32>,   // xyz unit beam axis, w = cos(cut-off angle)
    color: vec4<f32>, // rgb = linear colour × peak candela
    cone: vec4<f32>,  // x = half beam angle (rad)
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var<storage, read> lights: array<Light>;

// Same distribution as gnom3d_core::photometry::relative_intensity.
fn profile(cos_a: f32, beam_half: f32) -> f32 {
    let x = acos(clamp(cos_a, -1.0, 1.0)) / beam_half;
    return select(0.0, exp(-0.6931472 * x * x), x < 2.2782688);
}

@vertex
fn vs_fullscreen(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}
