// Progressive path tracer (RenderMode::PathTraced). common.wgsl is prepended: `profile` and
// `gobo_mask` give the same photometric spot lights as the raster passes (only bindings 1, 5, 6 and
// 7 of its group 0 are used here).
//
// Scene: two-level BVH (instance TLAS over per-mesh BLAS) built on the CPU. Each pixel runs
// `samples` paths per dispatch and adds them to `accum`; `fs_resolve` divides by the sample count
// into the HDR target, which the normal bloom + tone map turn into the picture.
//
// Lighting: next-event estimation with resampled candidates over spot lights and LED screens,
// Lambert for matte and floor, GGX for metals, Russian roulette, ambient as a uniform sky, and
// single scattering in the haze with equiangular sampling along the camera ray.

struct Params {
    inv_view_proj: mat4x4<f32>,
    eye: vec4<f32>,    // xyz, w = 1 for an orthographic camera
    size: vec4<u32>,   // width, height, index of the first sample of this dispatch, samples in it
    counts: vec4<u32>, // lights, beam (haze) lights, LED screens, samples accumulated after this dispatch
    atmos: vec4<f32>,  // extinction (1/m), Henyey-Greenstein g, scattering albedo, ambient sky radiance
    misc: vec4<f32>,   // background radiance rgb, LED screen white luminance
    denoise: vec4<u32>, // x = denoise the resolve
};

struct Node {
    lo: vec3<f32>,
    a: u32,
    hi: vec3<f32>,
    n: u32,
};

struct Inst {
    w2o: mat4x4<f32>,
    o2w: mat4x4<f32>,
    color: vec4<f32>, // rgb albedo or emission colour, a = emitted cd/m²
    info: vec4<u32>,  // BLAS root node, kind (0 matte, 1 metal, 2 emissive, 3 floor, 4 screen), screen index, casts shadows
};

@group(1) @binding(0) var<uniform> pt: Params;
@group(1) @binding(1) var<storage, read> nodes: array<Node>;
// Six vec4 per triangle: three positions, then three normals.
@group(1) @binding(2) var<storage, read> tris: array<vec4<f32>>;
@group(1) @binding(3) var<storage, read> insts: array<Inst>;
@group(1) @binding(4) var<storage, read_write> accum: array<vec4<f32>>;
// Per screen 20 words (model matrix as f32 bits, pixels x, pixels y, offset of its RGBA8 pixels), then the pixels.
@group(1) @binding(5) var<storage, read> screens: array<u32>;
// Per pixel, from the first sample: normal and distance of the first surface hit (w = -1: sky,
// w = -2: a light-emitting face, a lens or a lit LED). The denoiser only mixes pixels of one kind.
// Guides the denoiser so it never blurs across an edge.
@group(1) @binding(6) var<storage, read_write> guide: array<vec4<f32>>;

const NONE: u32 = 0xffffffffu;
const FAR: f32 = 1e30;
const MAX_DEPTH: u32 = 5u;
const RIS_CANDIDATES: u32 = 24u;
const HAZE_LIGHTS: u32 = 128u;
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

fn slab(lo: vec3<f32>, hi: vec3<f32>, o: vec3<f32>, inv: vec3<f32>, tmax: f32) -> f32 {
    let t0 = (lo - o) * inv;
    let t1 = (hi - o) * inv;
    let tn = min(t0, t1);
    let tf = max(t0, t1);
    let near = max(max(tn.x, tn.y), max(tn.z, 0.0));
    let far = min(min(tf.x, tf.y), min(tf.z, tmax));
    return select(FAR, near, near <= far);
}

fn safe_inv(d: vec3<f32>) -> vec3<f32> {
    return 1.0 / select(d, vec3<f32>(1e-9), abs(d) < vec3<f32>(1e-9));
}

// Two-sided Möller-Trumbore. Returns (t, u, v), t < 0 on a miss.
fn tri_hit(o: vec3<f32>, d: vec3<f32>, tri: u32) -> vec3<f32> {
    let p0 = tris[tri * 6u].xyz;
    let e1 = tris[tri * 6u + 1u].xyz - p0;
    let e2 = tris[tri * 6u + 2u].xyz - p0;
    let pv = cross(d, e2);
    let det = dot(e1, pv);
    if abs(det) < 1e-20 {
        return vec3<f32>(-1.0);
    }
    let inv = 1.0 / det;
    let tv = o - p0;
    let u = dot(tv, pv) * inv;
    let qv = cross(tv, e1);
    let v = dot(d, qv) * inv;
    if u < 0.0 || v < 0.0 || u + v > 1.0 {
        return vec3<f32>(-1.0);
    }
    return vec3<f32>(dot(e2, qv) * inv, u, v);
}

struct Hit {
    t: f32,
    inst: u32,
    tri: u32,
    u: f32,
    v: f32,
};

// Closest (or, with `any_hit`, any) triangle of one mesh below `hit.t`, ray in the mesh's space.
fn blas_trace(root: u32, o: vec3<f32>, d: vec3<f32>, hit: ptr<function, Hit>, any_hit: bool) -> bool {
    let inv = safe_inv(d);
    var stack: array<u32, 64>;
    var sp = 0u;
    var cur = root;
    if slab(nodes[root].lo, nodes[root].hi, o, inv, (*hit).t) >= 1e29 {
        return false;
    }
    var found = false;
    loop {
        let nd = nodes[cur];
        var next = NONE;
        if nd.n == 0u {
            let l = nodes[nd.a];
            let r = nodes[nd.a + 1u];
            let tl = slab(l.lo, l.hi, o, inv, (*hit).t);
            let tr = slab(r.lo, r.hi, o, inv, (*hit).t);
            if tl <= tr && tl < 1e29 {
                next = nd.a;
                if tr < 1e29 && sp < 63u {
                    stack[sp] = nd.a + 1u;
                    sp++;
                }
            } else if tr < 1e29 {
                next = nd.a + 1u;
                if tl < 1e29 && sp < 63u {
                    stack[sp] = nd.a;
                    sp++;
                }
            }
        } else {
            for (var k = 0u; k < nd.n; k++) {
                let h = tri_hit(o, d, nd.a + k);
                if h.x > 0.0 && h.x < (*hit).t {
                    (*hit).t = h.x;
                    (*hit).tri = nd.a + k;
                    (*hit).u = h.y;
                    (*hit).v = h.z;
                    found = true;
                    if any_hit {
                        return true;
                    }
                }
            }
        }
        if next == NONE {
            if sp == 0u {
                break;
            }
            sp--;
            next = stack[sp];
        }
        cur = next;
    }
    return found;
}

fn trace(o: vec3<f32>, d: vec3<f32>, tmax: f32, any_hit: bool) -> Hit {
    var hit = Hit(tmax, NONE, 0u, 0.0, 0.0);
    let inv = safe_inv(d);
    var stack: array<u32, 64>;
    var sp = 0u;
    var cur = 0u;
    if slab(nodes[0].lo, nodes[0].hi, o, inv, hit.t) >= 1e29 {
        return hit;
    }
    loop {
        let nd = nodes[cur];
        var next = NONE;
        if nd.n == 0u {
            let l = nodes[nd.a];
            let r = nodes[nd.a + 1u];
            let tl = slab(l.lo, l.hi, o, inv, hit.t);
            let tr = slab(r.lo, r.hi, o, inv, hit.t);
            if tl <= tr && tl < 1e29 {
                next = nd.a;
                if tr < 1e29 && sp < 63u {
                    stack[sp] = nd.a + 1u;
                    sp++;
                }
            } else if tr < 1e29 {
                next = nd.a + 1u;
                if tl < 1e29 && sp < 63u {
                    stack[sp] = nd.a;
                    sp++;
                }
            }
        } else {
            for (var k = 0u; k < nd.n; k++) {
                let i = nd.a + k;
                let inst = insts[i];
                if any_hit && inst.info.w == 0u {
                    continue;
                }
                let ol = (inst.w2o * vec4<f32>(o, 1.0)).xyz;
                let dl = (inst.w2o * vec4<f32>(d, 0.0)).xyz;
                if blas_trace(inst.info.x, ol, dl, &hit, any_hit) {
                    hit.inst = i;
                    if any_hit {
                        return hit;
                    }
                }
            }
        }
        if next == NONE {
            if sp == 0u {
                break;
            }
            sp--;
            next = stack[sp];
        }
        cur = next;
    }
    return hit;
}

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

// Direct light at `s` seen from `v`: candidate emitters are drawn uniformly, one is picked in
// proportion to its unshadowed contribution (resampled importance sampling) and gets the one shadow ray.
fn direct(s: Surf, v: vec3<f32>, rng: ptr<function, u32>) -> vec3<f32> {
    let total = pt.counts.x + pt.counts.z;
    if total == 0u {
        return vec3<f32>(0.0);
    }
    let m = min(RIS_CANDIDATES, total);
    var sum_w = 0.0;
    var sel_w = 0.0;
    var sel: Emit;
    var sel_f = vec3<f32>(0.0);
    for (var c = 0u; c < m; c++) {
        let e = min(u32(rand(rng) * f32(total)), total - 1u);
        let em = sample_emitter(e, s.p, vec2<f32>(rand(rng), rand(rng)));
        let nl = dot(s.n, em.wi);
        if nl <= 0.0 || dot(em.li, vec3<f32>(1.0)) <= 0.0 {
            continue;
        }
        let f = em.li * bsdf(s, v, em.wi) * nl;
        let w = f.x + f.y + f.z;
        if !(w > 0.0 && w < FAR) {
            continue;
        }
        sum_w += w;
        if rand(rng) * sum_w < w {
            sel = em;
            sel_f = f;
            sel_w = w;
        }
    }
    if sel_w <= 0.0 {
        return vec3<f32>(0.0);
    }
    let eps = 0.003 + 1e-5 * length(s.p - pt.eye.xyz);
    if occluded(s.p + s.ng * eps, sel.wi, sel.dist - sel.margin) {
        return vec3<f32>(0.0);
    }
    return sel_f * (sum_w / sel_w) * (f32(total) / f32(m));
}

fn henyey_greenstein(cos_t: f32, k: f32) -> f32 {
    let d = 1.0 + k * k - 2.0 * k * cos_t;
    return (1.0 - k * k) / (4.0 * PI * d * sqrt(d));
}

// Single scattering along the camera ray [0, tmax]: a few beam lights per sample, the point on the
// ray chosen by equiangular sampling inside the light's cone (same cone test as volume.wgsl).
fn haze(o: vec3<f32>, d: vec3<f32>, tmax: f32, rng: ptr<function, u32>) -> vec3<f32> {
    let sig = pt.atmos.x;
    let n = pt.counts.y;
    if sig <= 0.0 || n == 0u {
        return vec3<f32>(0.0);
    }
    let view_k = select(1.0, 0.0, pt.eye.w > 0.5);
    let all = n <= HAZE_LIGHTS;
    let k = select(HAZE_LIGHTS, n, all);
    let weight = select(f32(n) / f32(HAZE_LIGHTS), 1.0, all);
    var acc = vec3<f32>(0.0);
    for (var c = 0u; c < k; c++) {
        let i = select(min(u32(rand(rng) * f32(n)), n - 1u), c, all);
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
            let s = sqrt(disc);
            let r0 = (-qb - s) / (2.0 * qa);
            let r1 = (-qb + s) / (2.0 * qa);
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
        // Equiangular sampling around the ray's closest point to the lens, which follows 1/d².
        let h = max(length(o + d * tc - p), 0.1);
        let th0 = atan((t0 - tc) / h);
        let th1 = atan((t1 - tc) / h);
        let th = mix(th0, th1, rand(rng));
        let t = tc + h * tan(th);
        let pdf = h / ((th1 - th0) * (h * h + (t - tc) * (t - tc)));
        let x = o + d * t;
        let v = x - p;
        let dist2 = max(dot(v, v), 0.01);
        let dist = sqrt(dist2);
        let l = v / dist;
        let cos_a = dot(l, a);
        if cos_a < light.dir.w {
            continue;
        }
        let inten = profile(light, cos_a) * gobo_mask(light, l);
        if inten <= 0.0 || occluded(x, -l, dist - 0.3) {
            continue;
        }
        let scatter = sig * pt.atmos.z * henyey_greenstein(dot(l, -d), pt.atmos.y);
        acc += light.color.rgb * (inten / dist2 * scatter * exp(-sig * (view_k * t + dist)) / pdf * weight);
    }
    return acc;
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn path(o0: vec3<f32>, d0: vec3<f32>, rng: ptr<function, u32>, first: ptr<function, vec4<f32>>) -> vec3<f32> {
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
            *first = vec4<f32>(s.n, select(hit.t, -2.0, luma(s.emit) > 0.0));
            tprim = min(tprim, hit.t);
            fog = select(exp(-pt.atmos.x * hit.t), 1.0, pt.eye.w > 0.5);
        }
        var add = vec3<f32>(0.0);
        // Lenses and lit LED faces are seen directly; as light sources they are the spot lights and
        // the screen emitters sampled below.
        if depth == 0u {
            add += s.emit;
        }
        if s.kind == 2u {
            rad += thr * add;
            break;
        }
        let v = -d;
        add += direct(s, v, rng);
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
    return rad * fog + haze(o0, d0, tprim, rng);
}

@compute @workgroup_size(8, 8)
fn cs_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= pt.size.x || gid.y >= pt.size.y {
        return;
    }
    let idx = gid.y * pt.size.x + gid.x;
    var sum = vec3<f32>(0.0);
    var sum2 = 0.0;
    var first = vec4<f32>(0.0, 0.0, 0.0, -1.0);
    for (var s = 0u; s < pt.size.w; s++) {
        var rng = pcg(idx ^ pcg((pt.size.z + s) * 2654435761u + 1u));
        var jitter = vec2<f32>(rand(&rng), rand(&rng));
        if pt.size.z + s == 0u {
            jitter = vec2<f32>(0.5); // the guide's sample: the pixel centre, not a random corner
        }
        let px = (vec2<f32>(gid.xy) + jitter) / vec2<f32>(f32(pt.size.x), f32(pt.size.y));
        let ndc = vec2<f32>(px.x * 2.0 - 1.0, 1.0 - px.y * 2.0);
        let near = unproject(vec3<f32>(ndc, 0.0));
        let far = unproject(vec3<f32>(ndc, 1.0));
        // Perspective rays start at the eye; orthographic ones on the near plane.
        let o = select(pt.eye.xyz, near, pt.eye.w > 0.5);
        var f: vec4<f32>;
        let c = path(o, normalize(far - o), &rng, &f);
        if s == 0u {
            first = f;
        }
        // A NaN or infinite sample would poison the pixel for good.
        if c.x >= 0.0 && c.y >= 0.0 && c.z >= 0.0 && c.x < FAR && c.y < FAR && c.z < FAR {
            sum += c;
            let l = min(luma(c), 1e4); // a lens squared stays far from f32 overflow over 1000s of samples
            sum2 += l * l;
        }
    }
    let restart = pt.size.z == 0u;
    if restart {
        guide[idx] = first;
    }
    // xyz = sum of samples, w = sum of squared luminance (the per-pixel variance for the denoiser).
    let prev = select(accum[idx], vec4<f32>(0.0), restart);
    accum[idx] = prev + vec4<f32>(sum, sum2);
}

// Mean and variance of the mean's luminance at pixel `i` after `n` samples.
fn pixel(i: u32, n: f32) -> vec4<f32> {
    let a = accum[i];
    let m = a.xyz / n;
    let l = luma(m);
    return vec4<f32>(m, max(a.w / n - l * l, 0.0) / n);
}

// Display-like compression: colours are compared as the tone map will show them, so a lens a
// thousand times brighter than the set differs by "white vs grey", not by a thousand.
fn squash(c: vec3<f32>) -> vec3<f32> {
    let e = bitcast<f32>(pt.denoise.y);
    return c * e / (1.0 + luma(c) * e);
}

// 0 surface, 1 sky, 2 light-emitting face.
fn kind(w: f32) -> i32 {
    return select(select(1, 2, w < -1.5), 0, w >= 0.0);
}

fn unsquash(s: vec3<f32>) -> vec3<f32> {
    let e = bitcast<f32>(pt.denoise.y);
    return s / (e * max(1.0 - luma(s), 1e-3));
}

@fragment
fn fs_resolve(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(frag.xy);
    let size = vec2<i32>(pt.size.xy);
    let idx = u32(p.y) * pt.size.x + u32(p.x);
    let n = f32(max(pt.counts.w, 1u));
    let c0 = pixel(idx, n);
    let g0 = guide[idx];
    if pt.denoise.x == 0u {
        return vec4<f32>(c0.xyz, 1.0);
    }
    // Edge-aware filter: neighbours count by distance, by how alike their first surface is
    // (normal, depth), and by how much their colour differs compared to the noise around this
    // pixel. As samples add up the noise shrinks, the colour test tightens and the filter fades.
    // Noise: the variance of the mean over 3×3 (one pixel's own estimate is itself noisy), and
    // fading out by 16 samples, at least the spread of the 3×3 colours. All in the squashed
    // domain, and only over neighbours of the same kind (surface, sky, emitter).
    let e = bitcast<f32>(pt.denoise.y);
    let s0 = squash(c0.xyz);
    var var_sum = 0.0;
    var spread = 0.0;
    var local = vec3<f32>(0.0);
    var count = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let q = clamp(p + vec2<i32>(x, y), vec2<i32>(0), size - 1);
            let i = u32(q.y) * pt.size.x + u32(q.x);
            let gq = guide[i];
            if kind(gq.w) != kind(g0.w) {
                continue;
            }
            let cq = pixel(i, n);
            // d(squash)/d(luminance) turns the luminance variance into the squashed one.
            let k = e / ((1.0 + luma(cq.xyz) * e) * (1.0 + luma(cq.xyz) * e));
            var_sum += cq.w * k * k;
            local += squash(cq.xyz);
            let d = luma(squash(cq.xyz)) - luma(s0);
            spread += d * d;
            count += 1.0;
        }
    }
    local /= count; // the centre always counts
    let early = clamp((16.0 - n) / 12.0, 0.0, 1.0);
    let noise = max(var_sum / count, early * spread / max(count - 1.0, 1.0));
    let sigma = 4.0 * sqrt(noise) + 1e-3;
    // Blended squashed, as the eye will see it: one firefly cannot brighten its whole window.
    var sum = s0;
    var wsum = 1.0;
    for (var y = -3; y <= 3; y++) {
        for (var x = -3; x <= 3; x++) {
            if x == 0 && y == 0 {
                continue;
            }
            let q = clamp(p + vec2<i32>(x, y), vec2<i32>(0), size - 1);
            let i = u32(q.y) * pt.size.x + u32(q.x);
            let gq = guide[i];
            if kind(gq.w) != kind(g0.w) {
                continue; // a lens next to a wall, sky next to a surface
            }
            var w = exp(-f32(x * x + y * y) / 8.0);
            if g0.w >= 0.0 {
                w *= pow(max(dot(g0.xyz, gq.xyz), 0.0), 32.0);
                w *= exp(-abs(g0.w - gq.w) / (0.02 * g0.w * f32(abs(x) + abs(y)) + 0.05));
            }
            let sq = squash(pixel(i, n).xyz);
            // Against the 3×3 mean, not the pixel itself: a pixel's own noise would otherwise pick
            // neighbours like it (dark ones for a dark pixel) and the sparse bright samples of
            // bounce light would be lost, darkening the picture until it converges.
            let diff = abs(sq - local);
            w *= exp(-max(diff.x, max(diff.y, diff.z)) / sigma);
            sum += sq * w;
            wsum += w;
        }
    }
    return vec4<f32>(unsquash(sum / wsum), 1.0);
}
