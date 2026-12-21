// Progressive path tracer (RenderMode::PathTraced). common.wgsl is prepended: `profile` and
// `gobo_mask` give the same photometric spot lights as the raster passes (only bindings 1, 5, 6 and
// 7 of its group 0 are used here).
//
// Scene: `trace` comes from pathtrace_hw.wgsl (hardware ray queries over a TLAS of per-mesh
// BLAS, on GPUs with ray tracing cores) or pathtrace_sw.wgsl (the same two-level layout as a
// BVH walked in software). Each dispatch traces
// one path per pixel and folds it into that pixel's history, found again in the previous frame by
// reprojecting the first hit (so a moving camera keeps what it already traced and only disoccluded
// pixels start over); while the camera is still the history is a plain running mean that
// converges like progressive rendering. `fs_resolve` filters the history with an edge-aware
// filter driven by each pixel's remaining variance into the HDR target, which the normal bloom +
// tone map turn into the picture.
//
// Lighting: next-event estimation with resampled candidates over spot lights and LED screens,
// Lambert for matte and floor, GGX for metals, Russian roulette, ambient as a uniform sky, and
// single scattering in the haze with equiangular sampling along the camera ray.

struct Params {
    inv_view_proj: mat4x4<f32>,
    eye: vec4<f32>,    // xyz, w = 1 for an orthographic camera
    size: vec4<u32>,   // width, height, random seed of this dispatch, flat fill radiance (f32 bits)
    counts: vec4<u32>, // lights, beam (haze) lights, LED screens, 0
    atmos: vec4<f32>,  // extinction (1/m), Henyey-Greenstein g, scattering albedo, ambient sky radiance
    misc: vec4<f32>,   // background radiance rgb, LED screen white luminance
    denoise: vec4<u32>, // x = denoise the resolve, y = exposure (f32 bits), z = filt half to show
    prev_view_proj: mat4x4<f32>,
    prev_eye: vec4<f32>,
    // x = history written by this dispatch (0/1; the other one is the previous frame), y = 1: drop
    // every history, z = longest history (samples) a pixel may average, w = 1: the camera has not
    // moved since the previous frame (each pixel continues its own history, whatever it hit).
    hist: vec4<u32>,
};

struct Inst {
    w2o: mat4x4<f32>,
    o2w: mat4x4<f32>,
    color: vec4<f32>, // rgb albedo or emission colour, a = emitted cd/m²
    // BLAS root node (software) or first triangle of its mesh in `tris` (hardware), kind (0 matte,
    // 1 metal, 2 emissive, 3 floor, 4 screen), screen index, casts shadows.
    info: vec4<u32>,
};

@group(1) @binding(0) var<uniform> pt: Params;
// Six vec4 per triangle: three positions (their w = a factor on the colour, 0 = none), then three normals.
@group(1) @binding(2) var<storage, read> tris: array<vec4<f32>>;
@group(1) @binding(3) var<storage, read> insts: array<Inst>;
// Two histories (this frame and the previous one), two vec4 per pixel: rgb mean + samples, then
// the mean of |rgb|² (the pixel's colour variance, for the denoiser).
@group(1) @binding(4) var<storage, read_write> accum: array<vec4<f32>>;
// Per screen 20 words (model matrix as f32 bits, pixels x, pixels y, offset of its RGBA8 pixels), then the pixels.
@group(1) @binding(5) var<storage, read> screens: array<u32>;
// Per pixel and history: normal and distance of the first hit: w = t on a surface, -1 for sky,
// -(2 + t) on a light-emitting face (a lens or a lit LED). Guides the reprojection and the
// denoiser, which only mixes pixels of one kind and never blurs across an edge.
@group(1) @binding(6) var<storage, read_write> guide: array<vec4<f32>>;

const NONE: u32 = 0xffffffffu;
const FAR: f32 = 1e30;
const MAX_DEPTH: u32 = 5u;
// Longest haze history while the camera moves. Haze glow depends on the view direction, not on the
// surface behind it, so reprojecting it with the surface leaves trails of the old beams.
const HAZE_MOVING: f32 = 2.0;
const HAZE_PICKS: u32 = 2u;
// Spot lights weighed per bounce after the first (see `direct`).
const BOUNCE_LIGHTS: u32 = 32u;
// Indirect light per sample is clamped here (radiance): kills fireflies at the price of a little bias.
const INDIRECT_CLAMP: f32 = 3000.0;
const METAL_ROUGHNESS: f32 = 0.35;
const FLOOR_ALBEDO: f32 = 0.06;
const SCREEN_WORDS: u32 = 20u;

fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn rand(st: ptr<function, u32>) -> f32 {
    *st = pcg(*st);
    return f32(*st >> 8u) * (1.0 / 16777216.0);
}

fn unproject(ndc: vec3<f32>) -> vec3<f32> {
    let p = pt.inv_view_proj * vec4<f32>(ndc, 1.0);
    return p.xyz / p.w;
}

struct Hit {
    t: f32,
    inst: u32,
    tri: u32,
    u: f32,
    v: f32,
};

fn occluded(o: vec3<f32>, d: vec3<f32>, tmax: f32) -> bool {
    if tmax <= 0.0 {
        return false;
    }
    return trace(o, d, tmax, true).inst != NONE;
}

struct Surf {
    p: vec3<f32>,
    n: vec3<f32>,    // shading normal, on the side the ray came from
    ng: vec3<f32>,   // geometric normal, same side
    albedo: vec3<f32>,
    metal: bool,
    emit: vec3<f32>, // radiance leaving towards the ray (lens, lit LED face)
    kind: u32,
};

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(c / 12.92, pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c > vec3<f32>(0.04045));
}

// Linear colour of the nearest pixel of LED screen `k` at uv (0..1, v down).
fn screen_texel(k: u32, uv: vec2<f32>) -> vec3<f32> {
    let h = k * SCREEN_WORDS;
    let px = screens[h + 16u];
    let py = screens[h + 17u];
    let x = min(u32(clamp(uv.x, 0.0, 0.9999) * f32(px)), px - 1u);
    let y = min(u32(clamp(uv.y, 0.0, 0.9999) * f32(py)), py - 1u);
    let c = screens[screens[h + 18u] + y * px + x];
    return srgb_to_linear(vec3<f32>(f32(c & 255u), f32((c >> 8u) & 255u), f32((c >> 16u) & 255u)) / 255.0);
}

fn screen_matrix(k: u32) -> mat4x4<f32> {
    let h = k * SCREEN_WORDS;
    return mat4x4<f32>(
        vec4<f32>(bitcast<f32>(screens[h]), bitcast<f32>(screens[h + 1u]), bitcast<f32>(screens[h + 2u]), bitcast<f32>(screens[h + 3u])),
        vec4<f32>(bitcast<f32>(screens[h + 4u]), bitcast<f32>(screens[h + 5u]), bitcast<f32>(screens[h + 6u]), bitcast<f32>(screens[h + 7u])),
        vec4<f32>(bitcast<f32>(screens[h + 8u]), bitcast<f32>(screens[h + 9u]), bitcast<f32>(screens[h + 10u]), bitcast<f32>(screens[h + 11u])),
        vec4<f32>(bitcast<f32>(screens[h + 12u]), bitcast<f32>(screens[h + 13u]), bitcast<f32>(screens[h + 14u]), bitcast<f32>(screens[h + 15u])),
    );
}

fn surface(o: vec3<f32>, d: vec3<f32>, hit: Hit) -> Surf {
    let inst = insts[hit.inst];
    let b = hit.tri * 6u;
    let w = 1.0 - hit.u - hit.v;
    let nm = mat3x3<f32>(inst.w2o[0].xyz, inst.w2o[1].xyz, inst.w2o[2].xyz);
    let nobj = tris[b + 3u].xyz * w + tris[b + 4u].xyz * hit.u + tris[b + 5u].xyz * hit.v;
    let gobj = cross(tris[b + 1u].xyz - tris[b].xyz, tris[b + 2u].xyz - tris[b].xyz);
    // Row-vector product = transpose(w2o) · n: normals stay perpendicular under non-uniform scale.
    var ng = normalize(gobj * nm);
    var n = normalize(nobj * nm);
    let front = dot(ng, d) < 0.0;
    if !front {
        ng = -ng;
    }
    n = select(-n, n, dot(n, ng) > 0.0);
    var s: Surf;
    s.p = o + d * hit.t;
    s.n = n;
    s.ng = ng;
    s.kind = inst.info.y;
    s.albedo = inst.color.rgb;
    let tint = vec3<f32>(tris[b].w, tris[b + 1u].w, tris[b + 2u].w);
    if tint.x > 0.0 {
        s.albedo = min(s.albedo * tint, vec3<f32>(0.95));
    }
    s.metal = s.kind == 1u;
    s.emit = vec3<f32>(0.0);
    if s.kind == 2u {
        s.emit = inst.color.rgb * inst.color.a;
    } else if s.kind == 3u {
        s.albedo = vec3<f32>(FLOOR_ALBEDO);
    } else if s.kind == 4u {
        s.albedo = vec3<f32>(0.02);
        if front {
            let q = (inst.w2o * vec4<f32>(s.p, 1.0)).xy;
            s.emit = screen_texel(inst.info.z, vec2<f32>(q.x + 0.5, 0.5 - q.y)) * pt.misc.w;
        }
    }
    return s;
}

fn basis(n: vec3<f32>) -> mat3x3<f32> {
    let s = select(-1.0, 1.0, n.z >= 0.0);
    let a = -1.0 / (s + n.z);
    let b = n.x * n.y * a;
    return mat3x3<f32>(
        vec3<f32>(1.0 + s * n.x * n.x * a, s * b, -s * n.x),
        vec3<f32>(b, s + n.y * n.y * a, -n.y),
        n,
    );
}

fn ggx_alpha() -> f32 {
    return max(METAL_ROUGHNESS * METAL_ROUGHNESS, 0.02);
}

fn smith_g1(x: f32, a2: f32) -> f32 {
    return 2.0 * x / (x + sqrt(a2 + (1.0 - a2) * x * x));
}

fn fresnel(f0: vec3<f32>, vh: f32) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - vh, 5.0);
}

// BSDF value (without the cosine) for light arriving along `l`, viewer along `v`.
fn bsdf(s: Surf, v: vec3<f32>, l: vec3<f32>) -> vec3<f32> {
    if !s.metal {
        return s.albedo / PI;
    }
    let nl = dot(s.n, l);
    let nv = max(dot(s.n, v), 1e-3);
    let h = normalize(l + v);
    let nh = dot(s.n, h);
    let a2 = ggx_alpha() * ggx_alpha();
    let dd = nh * nh * (a2 - 1.0) + 1.0;
    let big_d = a2 / (PI * dd * dd);
    return fresnel(s.albedo, max(dot(v, h), 0.0)) * big_d * smith_g1(nl, a2) * smith_g1(nv, a2) / (4.0 * nl * nv);
}

struct Emit {
    li: vec3<f32>, // radiance-weighted: lux per unit cosine at the surface, before the BSDF
    wi: vec3<f32>,
    dist: f32,
    margin: f32,   // end the shadow ray this far before the emitter (fixture bodies sit around a lens)
};

// Emitter `e`: spot lights first, then LED screens. Returns li = 0 where it does not reach `p`.
fn sample_emitter(e: u32, p: vec3<f32>, u: vec2<f32>) -> Emit {
    if e < pt.counts.x {
        let light = lights[e];
        let tl = light.pos.xyz - p;
        let d2 = max(dot(tl, tl), 1e-4);
        let dist = sqrt(d2);
        let wi = tl / dist;
        let cos_a = dot(-wi, light.dir.xyz);
        if cos_a < light.dir.w {
            return Emit(vec3<f32>(0.0), wi, dist, 0.0);
        }
        return Emit(light.color.rgb * profile(light, cos_a) * gobo_mask(light, -wi) / d2, wi, dist, 0.3);
    }
    let k = e - pt.counts.x;
    let m = screen_matrix(k);
    let q = (m * vec4<f32>(u.x - 0.5, u.y - 0.5, 0.0, 1.0)).xyz;
    let tl = q - p;
    let d2 = max(dot(tl, tl), 1e-4);
    let dist = sqrt(d2);
    let wi = tl / dist;
    let ns = normalize(cross(m[0].xyz, m[1].xyz));
    let cos_l = dot(ns, -wi);
    if cos_l <= 0.0 {
        return Emit(vec3<f32>(0.0), wi, dist, 0.0);
    }
    let area = length(cross(m[0].xyz, m[1].xyz));
    let li = screen_texel(k, vec2<f32>(u.x, 1.0 - u.y)) * pt.misc.w * cos_l * area / d2;
    return Emit(li, wi, dist, 0.02);
}

// Direct light at `s` seen from `v`. Every spot light is weighed by a cheap estimate of what it
// gives here (intensity, cone, distance, cosine; no shadow, gobo or BSDF), plus one random point
// per LED screen; one emitter is picked in proportion (resampled importance sampling over all of
// them) and only it gets a shadow ray. A show of hundreds of lights where a handful reach a point
// then costs one shadow ray instead of a lottery of mostly dark candidates. Bounce light, which
// is dim and averaged anyway, weighs only `budget` spot lights: an evenly spread random subset,
// each standing for n / budget of them.
fn direct(s: Surf, v: vec3<f32>, rng: ptr<function, u32>, budget: u32) -> vec3<f32> {
    let nl_ = pt.counts.x;
    let total = nl_ + pt.counts.z;
    if total == 0u {
        return vec3<f32>(0.0);
    }
    var sum_w = 0.0;
    var sel = NONE;
    var sel_w = 0.0;
    var sel_u = vec2<f32>(0.0);
    let visits = min(nl_, budget);
    let scale = f32(nl_) / f32(max(visits, 1u));
    let start = u32(rand(rng) * f32(nl_));
    for (var j = 0u; j < visits; j++) {
        // Stride through the lights from a random start: every light equally likely.
        let e = (start + u32(f32(j) * scale)) % nl_;
        let light = lights[e];
        let tl = light.pos.xyz - s.p;
        let d2 = max(dot(tl, tl), 1e-4);
        let wi = tl * inverseSqrt(d2);
        let cos_a = dot(-wi, light.dir.xyz);
        let nl = dot(s.n, wi);
        if cos_a < light.dir.w || nl <= 0.0 {
            continue;
        }
        let w = luma(light.color.rgb) * profile(light, cos_a) * nl / d2 * scale;
        if !(w > 0.0 && w < FAR) {
            continue;
        }
        sum_w += w;
        if rand(rng) * sum_w < w {
            sel = e;
            sel_w = w / scale; // the target itself: the resampling weight also held 1 / P(visited)
        }
    }
    for (var k = 0u; k < pt.counts.z; k++) {
        let u = vec2<f32>(rand(rng), rand(rng));
        let em = sample_emitter(nl_ + k, s.p, u);
        let nl = dot(s.n, em.wi);
        let w = luma(em.li) * max(nl, 0.0);
        if !(w > 0.0 && w < FAR) {
            continue;
        }
        sum_w += w;
        if rand(rng) * sum_w < w {
            sel = nl_ + k;
            sel_w = w;
            sel_u = u;
        }
    }
    if sel == NONE {
        return vec3<f32>(0.0);
    }
    let em = sample_emitter(sel, s.p, sel_u);
    let nl = dot(s.n, em.wi);
    if nl <= 0.0 {
        return vec3<f32>(0.0);
    }
    let eps = 0.003 + 1e-5 * length(s.p - pt.eye.xyz);
    if occluded(s.p + s.ng * eps, em.wi, em.dist - em.margin) {
        return vec3<f32>(0.0);
    }
    return em.li * bsdf(s, v, em.wi) * nl * (sum_w / sel_w);
}

fn henyey_greenstein(cos_t: f32, k: f32) -> f32 {
    let d = 1.0 + k * k - 2.0 * k * cos_t;
    return (1.0 - k * k) / (4.0 * PI * d * sqrt(d));
}

// Single scattering along the camera ray [0, tmax]. Every beam light the ray crosses gets one
// point inside its cone (equiangular sampling, which follows the 1/d² around the lens) and its
// unshadowed in-scattering there; HAZE_PICKS of them are picked in proportion and only those trace
// a shadow ray. Same cone test as volume.wgsl.
fn haze(o: vec3<f32>, d: vec3<f32>, tmax: f32, rng: ptr<function, u32>) -> vec3<f32> {
    let sig = pt.atmos.x;
    let n = pt.counts.y;
    if sig <= 0.0 || n == 0u {
        return vec3<f32>(0.0);
    }
    let view_k = select(1.0, 0.0, pt.eye.w > 0.5);
    var sum_w = 0.0;
    var pick: array<vec4<f32>, HAZE_PICKS>; // point on the ray (xyz) and its light (w)
    var pick_f: array<vec3<f32>, HAZE_PICKS>;
    var pick_w: array<f32, HAZE_PICKS>;
    for (var j = 0u; j < HAZE_PICKS; j++) {
        pick_w[j] = 0.0;
    }
    for (var i = 0u; i < n; i++) {
        let light = lights[i];
        let p = light.pos.xyz;
        let a = light.dir.xyz;
        let c2 = light.dir.w * light.dir.w;
        let co = o - p;
        let dv = dot(d, a);
        let cv = dot(co, a);
        let qa = dv * dv - c2;
        let qb = 2.0 * (dv * cv - dot(d, co) * c2);
        let qc = cv * cv - dot(co, co) * c2;
        if abs(qa) < 1e-6 {
            continue;
        }
        var t0 = 0.0;
        var t1 = -1.0;
        let disc = qb * qb - 4.0 * qa * qc;
        if disc < 0.0 {
            if qa > 0.0 && cv > 0.0 && qc >= 0.0 {
                t1 = 1e9;
            }
        } else {
            let sq = sqrt(disc);
            let r0 = (-qb - sq) / (2.0 * qa);
            let r1 = (-qb + sq) / (2.0 * qa);
            let lo = min(r0, r1);
            let hi = max(r0, r1);
            if qa < 0.0 {
                if dot(co + d * (0.5 * (lo + hi)), a) > 0.0 {
                    t0 = lo;
                    t1 = hi;
                }
            } else if dot(co + d * (hi + 1.0), a) > 0.0 {
                t0 = hi;
                t1 = 1e9;
            } else if dot(co + d * (lo - 1.0), a) > 0.0 {
                t0 = -1e9;
                t1 = lo;
            }
        }
        let tc = dot(p - o, d);
        t0 = max(t0, max(0.0, tc - light.pos.w));
        t1 = min(t1, min(tmax, tc + light.pos.w));
        if t1 <= t0 {
            continue;
        }
        let h = max(length(o + d * tc - p), 0.1);
        let th0 = atan((t0 - tc) / h);
        let th1 = atan((t1 - tc) / h);
        let th = mix(th0, th1, rand(rng));
        let t = tc + h * tan(th);
        let pdf = h / ((th1 - th0) * (h * h + (t - tc) * (t - tc)));
        let x = o + d * t;
        let lv = x - p;
        let dist2 = max(dot(lv, lv), 0.01);
        let dist = sqrt(dist2);
        let l = lv / dist;
        let cos_a = dot(l, a);
        if cos_a < light.dir.w {
            continue;
        }
        let inten = profile(light, cos_a) * gobo_mask(light, l);
        let scatter = sig * pt.atmos.z * henyey_greenstein(dot(l, -d), pt.atmos.y);
        let f = light.color.rgb * (inten / dist2 * scatter * exp(-sig * (view_k * t + dist)) / pdf);
        let w = luma(f);
        if !(w > 0.0 && w < FAR) {
            continue;
        }
        sum_w += w;
        // Independent reservoirs over the same stream: HAZE_PICKS shadow rays, averaged.
        for (var j = 0u; j < HAZE_PICKS; j++) {
            if rand(rng) * sum_w < w {
                pick[j] = vec4<f32>(x, f32(i));
                pick_f[j] = f;
                pick_w[j] = w;
            }
        }
    }
    var acc = vec3<f32>(0.0);
    for (var j = 0u; j < HAZE_PICKS; j++) {
        if pick_w[j] <= 0.0 {
            continue;
        }
        let lp = lights[u32(pick[j].w)].pos.xyz;
        let lv = pick[j].xyz - lp;
        let dist = length(lv);
        if !occluded(pick[j].xyz, -lv / dist, dist - 0.3) {
            acc += pick_f[j] * (sum_w / pick_w[j]);
        }
    }
    return acc / f32(HAZE_PICKS);
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// Returns the light reflected by surfaces; `hz` gets the haze scattered along the primary ray.
fn path(o0: vec3<f32>, d0: vec3<f32>, rng: ptr<function, u32>, first: ptr<function, vec4<f32>>, hz: ptr<function, vec3<f32>>) -> vec3<f32> {
    *first = vec4<f32>(0.0, 0.0, 0.0, -1.0);
    var o = o0;
    var d = d0;
    var thr = vec3<f32>(1.0);
    var rad = vec3<f32>(0.0);
    var fog = 1.0;
    var tprim = select(300.0, 1e4, pt.eye.w > 0.5);
    for (var depth = 0u; depth < MAX_DEPTH; depth++) {
        let hit = trace(o, d, FAR, false);
        if hit.inst == NONE {
            rad += thr * select(vec3<f32>(pt.atmos.w), pt.misc.xyz, depth == 0u);
            break;
        }
        let s = surface(o, d, hit);
        if depth == 0u {
            *first = vec4<f32>(s.n, select(hit.t, -2.0 - hit.t, luma(s.emit) > 0.0));
            tprim = min(tprim, hit.t);
            fog = select(exp(-pt.atmos.x * hit.t), 1.0, pt.eye.w > 0.5);
        }
        var add = vec3<f32>(0.0);
        // Lenses and lit LED faces are seen directly; as light sources they are the spot lights and
        // the screen emitters sampled below.
        if depth == 0u {
            add += s.emit + select(s.albedo * bitcast<f32>(pt.size.w), vec3<f32>(0.0), s.kind == 2u);
        }
        if s.kind == 2u {
            rad += thr * add;
            break;
        }
        let v = -d;
        add += direct(s, v, rng, select(BOUNCE_LIGHTS, 0xffffffffu, depth == 0u));
        if depth == 0u {
            rad += thr * add;
        } else {
            let a = thr * add;
            rad += a * min(1.0, INDIRECT_CLAMP / max(luma(a), 1e-6));
        }
        // Next bounce.
        let b = basis(s.n);
        var nd: vec3<f32>;
        if s.metal {
            let a = ggx_alpha();
            let u1 = rand(rng);
            let u2 = rand(rng);
            let phi = 2.0 * PI * u1;
            let ct = sqrt((1.0 - u2) / (1.0 + (a * a - 1.0) * u2));
            let st = sqrt(max(1.0 - ct * ct, 0.0));
            let hv = b * vec3<f32>(st * cos(phi), st * sin(phi), ct);
            nd = reflect(-v, hv);
            let nl = dot(s.n, nd);
            let nv = max(dot(s.n, v), 1e-3);
            let vh = max(dot(v, hv), 1e-3);
            if nl <= 0.0 {
                break;
            }
            let a2 = a * a;
            thr *= fresnel(s.albedo, vh) * smith_g1(nl, a2) * smith_g1(nv, a2) * vh / (nv * max(ct, 1e-3));
        } else {
            let r = sqrt(rand(rng));
            let phi = 2.0 * PI * rand(rng);
            nd = b * vec3<f32>(r * cos(phi), r * sin(phi), sqrt(max(1.0 - r * r, 0.0)));
            thr *= s.albedo;
        }
        if depth >= 2u {
            let q = clamp(max(thr.x, max(thr.y, thr.z)), 0.05, 1.0);
            if rand(rng) > q {
                break;
            }
            thr /= q;
        }
        o = s.p + s.ng * (0.003 + 1e-5 * hit.t);
        d = nd;
    }
    *hz = haze(o0, d0, tprim, rng);
    return rad * fog;
}

// Whether a previous frame's first hit `pg` is the same surface as this one, `g`, seen at the
// distance `expect` from the previous eye.
fn same_hit(pg: vec4<f32>, g: vec4<f32>, expect: f32) -> bool {
    if kind(pg.w) != kind(g.w) {
        return false;
    }
    return kind(g.w) == 1 || (dot(pg.xyz, g.xyz) >= 0.8 && abs(hit_t(pg.w) - expect) <= 0.03 * expect + 0.05);
}

// 0 surface, 1 sky, 2 light-emitting face.
fn kind(w: f32) -> i32 {
    return select(select(1, 2, w < -1.5), 0, w >= 0.0);
}

// Distance along the ray of a guide's first hit (sky: far away).
fn hit_t(w: f32) -> f32 {
    return select(select(1e4, -w - 2.0, w < -1.5), w, w >= 0.0);
}

@compute @workgroup_size(8, 8)
fn cs_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= pt.size.x || gid.y >= pt.size.y {
        return;
    }
    let idx = gid.y * pt.size.x + gid.x;
    let npix = pt.size.x * pt.size.y;
    var rng = pcg(idx ^ pcg(pt.size.z * 2654435761u + 1u));
    // Anti-aliasing jitter while still; the pixel centre while moving, so the first hit found
    // again in the previous frame is the same surface and not a random neighbour of it.
    var jitter = vec2<f32>(rand(&rng), rand(&rng));
    if pt.hist.w == 0u {
        jitter = vec2<f32>(0.5);
    }
    let px = (vec2<f32>(gid.xy) + jitter) / vec2<f32>(f32(pt.size.x), f32(pt.size.y));
    let ndc = vec2<f32>(px.x * 2.0 - 1.0, 1.0 - px.y * 2.0);
    let near = unproject(vec3<f32>(ndc, 0.0));
    let far = unproject(vec3<f32>(ndc, 1.0));
    // Perspective rays start at the eye; orthographic ones on the near plane.
    let o = select(pt.eye.xyz, near, pt.eye.w > 0.5);
    let dir = normalize(far - o);
    var g: vec4<f32>;
    var hz: vec3<f32>;
    var c = path(o, dir, &rng, &g, &hz);
    // A NaN or infinite sample would poison the pixel for good.
    if !(c.x >= 0.0 && c.y >= 0.0 && c.z >= 0.0 && c.x < FAR && c.y < FAR && c.z < FAR) {
        c = vec3<f32>(0.0);
    }
    if !(hz.x >= 0.0 && hz.y >= 0.0 && hz.z >= 0.0 && hz.x < FAR && hz.y < FAR && hz.z < FAR) {
        hz = vec3<f32>(0.0);
    }
    let cc = min(c + hz, vec3<f32>(1e4)); // a lens squared stays far from f32 overflow

    // Where this first hit was in the previous frame, and whether that pixel saw the same surface.
    let cur = pt.hist.x;
    let prev = 1u - cur;
    var len = 0.0;
    var h0 = vec4<f32>(0.0);
    var m0 = vec4<f32>(0.0);
    if pt.hist.y == 0u && pt.hist.w == 1u {
        let pi = prev * npix + idx;
        h0 = accum[pi * 2u];
        m0 = accum[pi * 2u + 1u];
        len = h0.w;
    } else if pt.hist.y == 0u {
        let x = o + dir * hit_t(g.w);
        let clip = pt.prev_view_proj * vec4<f32>(x, 1.0);
        if clip.w > 1e-6 || pt.eye.w > 0.5 {
            let q = clip.xy / clip.w;
            let fp = vec2<f32>(q.x * 0.5 + 0.5, 0.5 - q.y * 0.5) * vec2<f32>(pt.size.xy);
            let pp = vec2<i32>(floor(fp));
            let expect = select(distance(pt.prev_eye.xyz, x), hit_t(g.w), pt.eye.w > 0.5);
            // Bilinear between the four pixel centres around the landing point when all of them saw
            // this surface: taking the nearest one shifts the picture by up to half a pixel every
            // frame, always the same way while orbiting, and the history drags behind the view.
            let b = fp - 0.5;
            let b0 = vec2<i32>(floor(b));
            let f = b - floor(b);
            var hb = vec4<f32>(0.0);
            var mb = vec4<f32>(0.0);
            var wb = 0.0;
            for (var k = 0; k < 4; k++) {
                let o2 = vec2<i32>(k & 1, k >> 1u);
                let c2 = b0 + o2;
                if any(c2 < vec2<i32>(0)) || any(c2 >= vec2<i32>(pt.size.xy)) {
                    continue;
                }
                let pi = prev * npix + u32(c2.y) * pt.size.x + u32(c2.x);
                if !same_hit(guide[pi], g, expect) {
                    continue;
                }
                let wv = select(1.0 - f, f, vec2<f32>(o2) > vec2<f32>(0.5));
                let w = wv.x * wv.y;
                hb += accum[pi * 2u] * w;
                mb += accum[pi * 2u + 1u] * w;
                wb += w;
            }
            // Otherwise (an edge) the landing pixel or the neighbour that saw the same surface
            // closest to where this hit should be (its own sample was jittered elsewhere in it).
            var best = select(1e30, -1.0, wb > 0.999);
            if wb > 0.999 {
                h0 = hb / wb;
                m0 = mb / wb;
                len = h0.w;
            }
            for (var dy = -1; dy <= 1; dy++) {
                for (var dx = -1; dx <= 1; dx++) {
                    let c2 = pp + vec2<i32>(dx, dy);
                    if any(c2 < vec2<i32>(0)) || any(c2 >= vec2<i32>(pt.size.xy)) {
                        continue;
                    }
                    let pi = prev * npix + u32(c2.y) * pt.size.x + u32(c2.x);
                    let pg = guide[pi];
                    if kind(pg.w) != kind(g.w) {
                        continue;
                    }
                    var err = f32(dx * dx + dy * dy) * 1e-3;
                    if kind(g.w) != 1 {
                        let de = abs(hit_t(pg.w) - expect);
                        if dot(pg.xyz, g.xyz) < 0.8 || de > 0.03 * expect + 0.05 {
                            continue;
                        }
                        err += de / expect;
                    }
                    if err < best {
                        best = err;
                        h0 = accum[pi * 2u];
                        m0 = accum[pi * 2u + 1u];
                        len = h0.w;
                    }
                }
            }
        }
    }
    // Sky pixels carry the haze beams with no depth to reproject them by: a short history while
    // moving, or orbiting leaves trails behind the beams.
    if pt.hist.w == 0u && kind(g.w) == 1 {
        len = min(len, 3.0);
    }
    len = min(len + 1.0, f32(pt.hist.z));
    let a = 1.0 / len;
    // Haze keeps only a couple of samples of the reprojected history while moving (see HAZE_MOVING).
    let ah = 1.0 / select(len, min(len, HAZE_MOVING), pt.hist.w == 0u);
    let i = cur * npix + idx;
    accum[i * 2u] = vec4<f32>(mix(h0.xyz, c, a), len);
    accum[i * 2u + 1u] = vec4<f32>(mix(m0.x, dot(cc, cc), a), mix(m0.yzw, hz, ah));
    guide[i] = g;
}

// History mean and the variance of that mean (summed over r, g, b) at pixel `i` of this frame.
fn pixel(i: u32) -> vec4<f32> {
    let j = pt.hist.x * pt.size.x * pt.size.y + i;
    let h = accum[j * 2u];
    let m = accum[j * 2u + 1u];
    // Surface light in `h.xyz`, haze in `m.yzw`; `m.x` is the second moment of their sum.
    let mean = h.xyz + m.yzw;
    return vec4<f32>(mean, max(m.x - dot(mean, mean), 0.0) / max(h.w, 1.0));
}

fn samples_at(i: u32) -> f32 {
    return accum[(pt.hist.x * pt.size.x * pt.size.y + i) * 2u].w;
}

fn guide_at(i: u32) -> vec4<f32> {
    return guide[pt.hist.x * pt.size.x * pt.size.y + i];
}

// Display-like compression: colours are compared as the tone map will show them, so a lens a
// thousand times brighter than the set differs by "white vs grey", not by a thousand.
fn squash(c: vec3<f32>) -> vec3<f32> {
    let e = bitcast<f32>(pt.denoise.y);
    return c * e / (1.0 + luma(c) * e);
}

// Denoiser: an edge-avoiding à-trous wavelet filter (SVGF-style), ATROUS_PASSES passes of a 5×5
// B-spline kernel with holes 1, 2, 4, 8, 16 px wide, so the last pass reaches ~60 px (the blotchy,
// low-frequency noise of haze and bounce light). A neighbour counts by how alike its first hit is
// (kind, normal, depth) and by how far its colour is from this pixel's, measured against the
// pixel's own remaining noise: where the history is long the noise is small and the filter only
// touches what is still grain. Colours are averaged as they are (an average of light keeps its
// energy), with the variance carried through each pass. Light-emitting faces (lit LEDs) are
// filtered only among themselves on their own plane; the resolve keeps the brightest ones
// (lenses) exactly as traced.
struct Atrous {
    step: u32, // hole size in pixels
    src: u32,  // 0 = this frame's history, 1/2 = filt buffer half
    dst: u32,  // 1/2 = filt buffer half
    pad: u32,
};
@group(2) @binding(0) var<uniform> at: Atrous;
@group(2) @binding(1) var<storage, read_write> filt: array<vec4<f32>>;

// How alike two first hits are: same kind, and for surfaces and lit faces the same plane (normal
// and depth, the depth tolerance growing with the distance `dist` in pixels between them).
fn alike(g0: vec4<f32>, gq: vec4<f32>, dist: f32) -> f32 {
    if kind(gq.w) != kind(g0.w) {
        return 0.0;
    }
    if kind(g0.w) == 1 {
        return 1.0;
    }
    let t0 = hit_t(g0.w);
    return pow(max(dot(g0.xyz, gq.xyz), 0.0), 64.0) * exp(-abs(t0 - hit_t(gq.w)) / (0.01 * t0 * dist + 0.02));
}

// Colour and the variance of its colour at pixel `i`, from `src`.
fn filt_in(src: u32, i: u32) -> vec4<f32> {
    if src == 0u {
        return pixel(i);
    }
    return filt[(src - 1u) * pt.size.x * pt.size.y + i];
}

@compute @workgroup_size(8, 8)
fn cs_atrous(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= pt.size.x || gid.y >= pt.size.y {
        return;
    }
    let size = vec2<i32>(pt.size.xy);
    let p = vec2<i32>(gid.xy);
    let idx = gid.y * pt.size.x + gid.x;
    let c0 = filt_in(at.src, idx);
    let g0 = guide_at(idx);
    let out = (at.dst - 1u) * pt.size.x * pt.size.y + idx;
    // The pixel's noise, from the variance blurred over 3×3 (one pixel's estimate is itself noisy).
    // Under 8 samples that estimate is unreliable (one sample has none at all): the first pass also
    // takes the spread of the 3×3 colours, fading out as the history grows.
    // Only neighbours on the same surface count, so a lit face does not raise the noise or the
    // reference of the dark face next to it.
    var v = 0.0;
    var vw = 0.0;
    var m1 = vec3<f32>(0.0);
    var m2 = 0.0;
    var cnt = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let q = clamp(p + vec2<i32>(x, y), vec2<i32>(0), size - 1);
            let i = u32(q.y) * pt.size.x + u32(q.x);
            let a = alike(g0, guide_at(i), 1.0);
            let cq = filt_in(at.src, i);
            let k = a * select(0.0625, 0.125, x == 0 || y == 0) * select(1.0, 2.0, x == 0 && y == 0);
            v += cq.w * k;
            vw += k;
            m1 += cq.xyz * a;
            m2 += dot(cq.xyz, cq.xyz) * a;
            cnt += a;
        }
    }
    // The centre is always alike itself.
    v /= vw;
    let mean = m1 / cnt;
    let n = samples_at(idx);
    if at.src == 0u && n < 8.0 {
        let spread = max(m2 / cnt - dot(mean, mean), 0.0);
        v = max(v, spread * (8.0 - n) / 8.0);
    }
    let sigma = 3.0 * sqrt(v) + 1e-4;
    // Neighbours are compared with the local mean colour, not this pixel's own noisy value:
    // otherwise a dark pixel would keep only dark neighbours and the sparse bright samples of
    // bounce light would be averaged away, darkening the picture. Comparing colours (not only
    // brightness) keeps a red beam from bleeding into a green one as bright.
    let ref_c = mean;
    let h = array<f32, 3>(0.375, 0.25, 0.0625);
    var sum = vec4<f32>(0.0);
    var wsum = 0.0;
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            let q = p + vec2<i32>(x, y) * i32(at.step);
            if any(q < vec2<i32>(0)) || any(q >= size) {
                continue;
            }
            let i = u32(q.y) * pt.size.x + u32(q.x);
            let dist = length(vec2<f32>(vec2<i32>(x, y))) * f32(at.step);
            var w = h[abs(x)] * h[abs(y)] * alike(g0, guide_at(i), max(dist, 1.0));
            if w <= 0.0 {
                continue;
            }
            let cq = filt_in(at.src, i);
            w *= exp(-length(cq.xyz - ref_c) / sigma);
            sum += vec4<f32>(cq.xyz * w, cq.w * w * w);
            wsum += w;
        }
    }
    if wsum < 1e-6 {
        filt[out] = c0; // nothing alike around (a lone firefly far from its neighbours)
        return;
    }
    filt[out] = vec4<f32>(sum.xyz / wsum, sum.w / (wsum * wsum));
}

@fragment
fn fs_resolve(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let idx = u32(frag.y) * pt.size.x + u32(frag.x);
    let raw = pixel(idx).xyz;
    if pt.denoise.x == 0u {
        return vec4<f32>(raw, 1.0);
    }
    // denoise.z: the filt half the last à-trous pass wrote.
    let f = filt[(pt.denoise.z - 1u) * pt.size.x * pt.size.y + idx].xyz;
    // Lenses keep their exact HDR value (the bloom spreads it); past ~90 % of white a filtered
    // value would only blur their shape.
    if kind(guide_at(idx).w) == 2 && luma(squash(raw)) > 0.9 {
        return vec4<f32>(raw, 1.0);
    }
    return vec4<f32>(f, 1.0);
}
