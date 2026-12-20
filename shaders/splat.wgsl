// Gaussian splat captures of venues, drawn as a deferred layer over the scene. Prepended with
// common.wgsl and scene.wgsl (for its lighting).
//
// 1. `vs_splat`/`fs_splat`: every splat, far to near and depth-tested against the scene, blended
//    into two targets: captured colour (sRGB, as the captures are trained) and surface data.
// 2. `fs_splat_lit` (or `fs_splat_work`): each pixel is lit once, by the same lights and shadows
//    as everything else, with the captured colour as its albedo.
// 3. `fs_splat_depth`: where the layer is mostly opaque it becomes the depth the haze stops at.

// Keep in sync with gnom3d_core::splat::Splat.
struct Splat {
    pos: vec3<f32>,
    color: u32,
    rot: vec2<u32>,
    scale: vec2<u32>, // three 16-bit log2 scales, then the octahedral normal
};

struct SplatObject {
    model: mat4x4<f32>, // capture units to world
    // Camera axes; `forward.w` = metres to push a lit point out of the shadow mesh around it.
    right: vec4<f32>,
    up: vec4<f32>,
    forward: vec4<f32>,
    params: vec4<f32>, // colour gain (display space), cut count, metres per capture unit
    cuts: array<vec4<f32>, 16>, // per cut: min xyz + (1 = keep the inside), max xyz
};

@group(1) @binding(0) var<uniform> so: SplatObject;
@group(1) @binding(1) var<storage, read> splats: array<Splat>;
@group(1) @binding(2) var<storage, read> splat_order: array<u32>;
@group(1) @binding(3) var layer_color: texture_2d<f32>;
@group(1) @binding(4) var layer_surface: texture_2d<f32>;

struct SplatOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>, // in standard deviations
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) surface: vec3<f32>, // normal along the camera's right and up, distance
};

@vertex
fn vs_splat(@builtin(vertex_index) corner: u32, @builtin(instance_index) i: u32) -> SplatOut {
    let s = splats[splat_order[i]];
    var out: SplatOut;
    out.clip = vec4<f32>(0.0, 0.0, 2.0, 1.0); // outside: culled
    let p = (so.model * vec4<f32>(s.pos, 1.0)).xyz;
    let c = g.view_proj * vec4<f32>(p, 1.0);
    if c.w < 0.05 || c.z < 0.0 || abs(c.x) > 1.5 * c.w || abs(c.y) > 1.5 * c.w {
        return out;
    }
    let local = s.pos * so.params.z;
    for (var k = 0u; k < u32(so.params.y); k++) {
        let lo = so.cuts[2u * k];
        let inside = all(local >= lo.xyz) && all(local <= so.cuts[2u * k + 1u].xyz);
        if inside != (lo.w > 0.5) {
            return out;
        }
    }
    let q = normalize(vec4<f32>(unpack2x16snorm(s.rot.x), unpack2x16snorm(s.rot.y)));
    let sd = exp2(vec3<f32>(unpack2x16unorm(s.scale.x), unpack2x16unorm(s.scale.y).x) * 32.0 - 20.0);
    let m = mat3x3<f32>(so.model[0].xyz, so.model[1].xyz, so.model[2].xyz);
    // Columns of rotation × scale, in world space: the covariance is a·aᵀ.
    let a = m * mat3x3<f32>(
        vec3<f32>(1.0 - 2.0 * (q.y * q.y + q.z * q.z), 2.0 * (q.x * q.y + q.w * q.z), 2.0 * (q.x * q.z - q.w * q.y)) * sd.x,
        vec3<f32>(2.0 * (q.x * q.y - q.w * q.z), 1.0 - 2.0 * (q.x * q.x + q.z * q.z), 2.0 * (q.y * q.z + q.w * q.x)) * sd.y,
        vec3<f32>(2.0 * (q.x * q.z + q.w * q.y), 2.0 * (q.y * q.z - q.w * q.x), 1.0 - 2.0 * (q.x * q.x + q.y * q.y)) * sd.z,
    );
    // Screen position (pixels) differentiated by world position: rows straight from the projection,
    // so perspective and orthographic cameras are the same code.
    let vp = transpose(g.view_proj);
    let ndc = c.xy / c.w;
    let half = g.viewport.xy * 0.5;
    let bx = ((vp[0].xyz - ndc.x * vp[3].xyz) / c.w * half.x) * a;
    let by = ((vp[1].xyz - ndc.y * vp[3].xyz) / c.w * half.y) * a;
    // A quarter pixel of blur keeps splats thinner than a pixel from flickering.
    let xx = dot(bx, bx) + 0.25;
    let yy = dot(by, by) + 0.25;
    let xy = dot(bx, by);
    let mean = 0.5 * (xx + yy);
    let spread = length(vec2<f32>(0.5 * (xx - yy), xy));
    let l1 = mean + spread;
    let l2 = max(mean - spread, 0.1);
    var u = vec2<f32>(1.0, 0.0);
    if abs(xy) > 1e-5 {
        u = normalize(vec2<f32>(xy, l1 - xx));
    } else if yy > xx {
        u = vec2<f32>(0.0, 1.0);
    }
    let v = vec2<f32>(-u.y, u.x);
    let uv = (vec2<f32>(f32(corner & 1u), f32(corner >> 1u)) * 2.0 - 1.0) * 2.8284271;
    let offset = u * uv.x * min(sqrt(l1), 2048.0) + v * uv.y * min(sqrt(l2), 2048.0);

    let oct = unpack4x8snorm(s.scale.y).zw;
    var n = vec3<f32>(oct, 1.0 - abs(oct.x) - abs(oct.y));
    let t = max(-n.z, 0.0);
    n = normalize(m * vec3<f32>(n.xy - select(vec2<f32>(-t), vec2<f32>(t), n.xy >= vec2<f32>(0.0)), n.z));
    let ortho = g.counts.w == 1u;
    let to_cam = select(g.cam_pos.xyz - p, -so.forward.xyz, ortho);
    n = select(-n, n, dot(n, to_cam) > 0.0);
    out.clip = vec4<f32>((ndc + offset / half) * c.w, c.z, c.w);
    out.uv = uv;
    let color = unpack4x8unorm(s.color);
    out.color = vec4<f32>(color.rgb * so.params.x, color.a);
    out.surface = vec3<f32>(dot(n, so.right.xyz), dot(n, so.up.xyz), select(length(to_cam), dot(p - g.cam_pos.xyz, so.forward.xyz), ortho));
    return out;
}

struct Layer {
    @location(0) color: vec4<f32>,
    @location(1) surface: vec4<f32>,
};

@fragment
fn fs_splat(in: SplatOut) -> Layer {
    let r2 = dot(in.uv, in.uv);
    if r2 > 8.0 {
        discard;
    }
    let a = in.color.a * exp(-0.5 * r2);
    return Layer(vec4<f32>(in.color.rgb * a, a), vec4<f32>(in.surface * a, a));
}

struct LayerPoint {
    albedo: vec3<f32>,
    alpha: f32,
    dist: f32,
    n: vec3<f32>,
    world: vec3<f32>,
};

fn layer_point(frag: vec2<f32>) -> LayerPoint {
    let px = vec2<i32>(frag);
    let c = textureLoad(layer_color, px, 0);
    let s = textureLoad(layer_surface, px, 0);
    var p: LayerPoint;
    p.alpha = min(c.a, 1.0);
    if c.a < 0.004 {
        p.alpha = 0.0;
        return p;
    }
    p.albedo = srgb_to_linear(c.rgb / c.a);
    let xy = s.xy / s.a;
    p.dist = s.z / s.a;
    p.n = normalize(so.right.xyz * xy.x + so.up.xyz * xy.y - so.forward.xyz * sqrt(max(1.0 - dot(xy, xy), 0.0025)));
    let ndc = vec2<f32>(frag.x * g.viewport.z * 2.0 - 1.0, 1.0 - frag.y * g.viewport.w * 2.0);
    if g.counts.w == 1u {
        let near = (g.inv_view_proj * vec4<f32>(ndc, 0.0, 1.0)).xyz;
        p.world = near + so.forward.xyz * (p.dist - dot(near - g.cam_pos.xyz, so.forward.xyz));
    } else {
        let far = g.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
        p.world = g.cam_pos.xyz + normalize(far.xyz / far.w - g.cam_pos.xyz) * p.dist;
    }
    return p;
}

@fragment
fn fs_splat_lit(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let s = layer_point(frag.xy);
    if s.alpha == 0.0 {
        discard;
    }
    // The house light is flat: the capture already holds the room's own shading.
    let at = s.world + s.n * so.forward.w;
    var radiance = s.albedo / PI * (vec3<f32>(g.params.x) + show_illuminance(at, s.n, frag.xy));
    let v = select(normalize(g.cam_pos.xyz - s.world), -so.forward.xyz, g.counts.w == 1u);
    for (var k = 0u; k < g.screen_count.x; k++) {
        radiance += screen_light(k, at, s.n, v, s.albedo, vec3<f32>(0.0), 1.0);
    }
    let fog = select(exp(-g.atmos.x * s.dist), 1.0, g.counts.w == 1u);
    return vec4<f32>(radiance * fog, 1.0) * s.alpha;
}

// Work mode: the capture as photographed, whatever the exposure. The work view always ends in the
// `aces` curve of tonemap.wgsl, undone here in advance.
@fragment
fn fs_splat_work(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let s = layer_point(frag.xy);
    if s.alpha == 0.0 {
        discard;
    }
    let y = min(s.albedo, vec3<f32>(0.98));
    let a = 2.51 - 2.43 * y;
    let b = 0.03 - 0.59 * y;
    let x = (sqrt(b * b + 0.56 * a * y) - b) / (2.0 * a);
    return vec4<f32>(x / g.params.y, 1.0) * s.alpha;
}

@fragment
fn fs_splat_depth(@builtin(position) frag: vec4<f32>) -> @builtin(frag_depth) f32 {
    let s = layer_point(frag.xy);
    if s.alpha < 0.5 {
        discard;
    }
    let c = g.view_proj * vec4<f32>(s.world, 1.0);
    return clamp(c.z / c.w, 0.0, 1.0);
}
