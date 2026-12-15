// Shared declarations for every GNOM3D Engine pass. Keep in sync with `Globals`/`GpuLight` in
// crates/renderer/src/lib.rs.

const PI: f32 = 3.14159265;

struct Globals {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    cam_pos: vec4<f32>,  // xyz eye, w = bloom strength
    viewport: vec4<f32>, // width, height, 1/width, 1/height (internal render resolution)
    atmos: vec4<f32>,    // extinction σt (1/m), Henyey-Greenstein g, scattering albedo, shadowed light count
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
@group(0) @binding(2) var shadow_maps: texture_depth_2d_array;
@group(0) @binding(3) var shadow_sampler: sampler_comparison;
@group(0) @binding(4) var<storage, read> shadow_mats: array<mat4x4<f32>>;

// 1 = lit, 0 = occluded, for light `i` at world point `p` (lights past the shadowed count are always lit).
fn shadow(i: u32, p: vec3<f32>) -> f32 {
    if i >= u32(g.atmos.w) {
        return 1.0;
    }
    let c = shadow_mats[i] * vec4<f32>(p, 1.0);
    if c.w <= 0.0 {
        return 1.0;
    }
    let n = c.xyz / c.w;
    if abs(n.x) > 1.0 || abs(n.y) > 1.0 || n.z > 1.0 {
        return 1.0;
    }
    let uv = vec2<f32>(n.x * 0.5 + 0.5, 0.5 - n.y * 0.5);
    return textureSampleCompareLevel(shadow_maps, shadow_sampler, uv, i32(i), n.z);
}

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
