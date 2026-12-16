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
    // Per haze volume: rows 0..3 of world-to-local, then (half size, density). Keep the size in
    // sync with gnom3d_core::MAX_HAZE_VOLUMES.
    haze: array<vec4<f32>, 32>,
    misc: vec4<u32>, // haze volume count, light tiles across, tile size (px), whole-screen lights
    // LED screens as area lights: x = count; per screen 4 rows: centre + half width, right axis +
    // half height, normal, radiance (cd/m²). Keep the size in sync with MAX_SCREEN_LIGHTS.
    screen_count: vec4<u32>,
    screens: array<vec4<f32>, 64>,
    prev_view_proj: mat4x4<f32>, // previous frame's view-projection without jitter (TAA reprojection)
    taa: vec4<f32>,  // xy = sub-pixel jitter in NDC (already inside view_proj), z = history weight of the current frame (0 = no history)
    post: vec4<u32>, // tone mapper, auto exposure on, dither on, exposure history reset
};

struct Light {
    pos: vec4<f32>,   // xyz position, w = range (m)
    dir: vec4<f32>,   // xyz unit beam axis, w = cos(cut-off angle)
    color: vec4<f32>, // rgb = linear colour × peak candela, w = measured profile + 1 (0 = analytic)
    cone: vec4<f32>,  // x = half beam angle (rad), y = gobo slot (0 open), z = gobo turn (rad), w = edge softness
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var<storage, read> lights: array<Light>;
@group(0) @binding(2) var shadow_maps: texture_depth_2d_array;
@group(0) @binding(3) var shadow_sampler: sampler_comparison;
@group(0) @binding(4) var<storage, read> shadow_mats: array<mat4x4<f32>>;
@group(0) @binding(5) var<storage, read> profiles: array<f32>;
@group(0) @binding(6) var gobo_images: texture_2d_array<f32>;
@group(0) @binding(7) var gobo_sampler: sampler;
@group(0) @binding(8) var<storage, read> tile_ranges: array<vec2<u32>>;
@group(0) @binding(9) var<storage, read> tile_lights: array<u32>;

// (first, count) into `tile_lights` for the screen tile holding pixel `frag` (see renderer tiles.rs).
fn tile_range(frag: vec2<f32>) -> vec2<u32> {
    let t = vec2<u32>(frag) / g.misc.z;
    return tile_ranges[t.y * g.misc.y + t.x];
}

// Lights a pixel shades: `j` runs over 0..g.misc.w + tr.y, the whole-screen lights listed first
// in `tile_lights`, then its tile's own (`tr` from `tile_range`).
fn tile_light(tr: vec2<u32>, j: u32) -> u32 {
    if j < g.misc.w {
        return tile_lights[j];
    }
    return tile_lights[tr.x + j - g.misc.w];
}

// `cone.y` at or above this is a gobo image layer; keep in sync with GOBO_IMAGE_ID in the renderer.
const GOBO_IMAGE_ID: u32 = 16u;

// Keep in sync with gnom3d_core::fixtures::PROFILE_SAMPLES and photometry::CUTOFF_TO_BEAM.
const PROFILE_SAMPLES: u32 = 64u;
const CUTOFF_TO_BEAM: f32 = 2.2782688;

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

// Same distribution as gnom3d_core::photometry::shaped_intensity.
fn profile(light: Light, cos_a: f32) -> f32 {
    let x = acos(clamp(cos_a, -1.0, 1.0)) / light.cone.x;
    let id = u32(light.color.w + 0.5);
    if id == 0u {
        return select(0.0, exp(-0.6931472 * x * x), x < CUTOFF_TO_BEAM);
    }
    let f = x / CUTOFF_TO_BEAM * f32(PROFILE_SAMPLES - 1u);
    if f >= f32(PROFILE_SAMPLES - 1u) {
        return 0.0;
    }
    let i = u32(f);
    let base = (id - 1u) * PROFILE_SAMPLES;
    return mix(profiles[base + i], profiles[base + i + 1u], fract(f));
}

fn hash2(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = mix(hash2(i), hash2(i + vec2<f32>(1.0, 0.0)), u.x);
    let b = mix(hash2(i + vec2<f32>(0.0, 1.0)), hash2(i + vec2<f32>(1.0, 1.0)), u.x);
    return mix(a, b, u.y);
}

// Transmission of the gobo for light leaving along unit direction `l`. Procedural patterns (no
// image assets): 1 dots, 2 star, 3 breakup, 4 ring, 5 bars. The gate (r = 1) sits at 1.6 × the
// half beam angle; frost widens every edge. Basis matches `beam_basis` in lib.rs.
fn gobo_mask(light: Light, l: vec3<f32>) -> f32 {
    let id = u32(light.cone.y + 0.5);
    if id == 0u {
        return 1.0;
    }
    let a = light.dir.xyz;
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(a.y) > 0.99);
    let u = normalize(cross(up, a));
    let v = cross(a, u);
    let r = acos(clamp(dot(l, a), -1.0, 1.0)) / (light.cone.x * 1.6);
    let theta = atan2(dot(l, v), dot(l, u)) + light.cone.z;
    let q = r * vec2<f32>(cos(theta), sin(theta));
    let w = light.cone.w;
    var m = 1.0;
    if id >= GOBO_IMAGE_ID {
        // The image spans the beam edge (r = 1); its top row points along v.
        let uv = vec2<f32>(0.5 + 0.5 * q.x, 0.5 - 0.5 * q.y);
        m = textureSampleLevel(gobo_images, gobo_sampler, uv, i32(id - GOBO_IMAGE_ID), 0.0).r;
        return m * (1.0 - smoothstep(1.0 - w, 1.0 + w, r));
    }
    switch id {
        case 1u: {
            let slot = PI / 4.0;
            let k = round(theta / slot);
            let c = 0.62 * vec2<f32>(cos(k * slot), sin(k * slot));
            let centre = 1.0 - smoothstep(0.16 - w, 0.16 + w, r);
            m = max(1.0 - smoothstep(0.17 - w, 0.17 + w, length(q - c)), centre);
        }
        case 2u: {
            let spoke = abs(cos(3.0 * theta)) * r;
            m = max(smoothstep(0.82 * r - w, 0.82 * r + w, spoke), 1.0 - smoothstep(0.2 - w, 0.2 + w, r));
        }
        case 3u: {
            m = smoothstep(0.52 - w, 0.52 + w, value_noise(q * 3.5 + vec2<f32>(7.0, 3.0)));
        }
        case 4u: {
            m = 1.0 - smoothstep(0.12 - w, 0.12 + w, abs(r - 0.68));
        }
        default: {
            m = smoothstep(-w * 4.0, w * 4.0, sin(q.x * 11.0));
        }
    }
    return m * (1.0 - smoothstep(1.0 - w, 1.0 + w, r));
}

@vertex
fn vs_fullscreen(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}
