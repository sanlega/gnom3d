// Volumetric beams: single scattering in a homogeneous medium.
// For each luminaire the view ray is intersected analytically with the beam cone, and only that
// segment is integrated: L = ∫ σs · I(θ)/d² · p_HG(cos) · e^{-σt (t + d)} dt (Beer-Lambert on
// both the light path and the view path). Jittered samples hide banding.

// The pass runs at half resolution (each fragment stands for the top-left pixel of a 2×2 block)
// and stores the view distance it integrated to in alpha; `fs_upsample` brings it back to full
// resolution, weighting the four nearest half-res texels by how well that distance matches.
@group(1) @binding(0) var depth_tex: texture_depth_2d;
@group(1) @binding(1) var vol_tex: texture_2d<f32>;

fn unproject(ndc: vec3<f32>) -> vec3<f32> {
    let p = g.inv_view_proj * vec4<f32>(ndc, 1.0);
    return p.xyz / p.w;
}

fn henyey_greenstein(cos_t: f32, k: f32) -> f32 {
    let d = 1.0 + k * k - 2.0 * k * cos_t;
    return (1.0 - k * k) / (4.0 * PI * d * sqrt(d));
}

fn ign(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

// Extinction (1/m) at world point `p`: global haze plus the local haze volumes in `mask` (bit i =
// volume i), whose density fades to zero over the outer 30 % of each half-size.
fn haze_at(p: vec3<f32>, mask: u32) -> f32 {
    var s = g.atmos.x;
    let q = vec4<f32>(p, 1.0);
    var m = mask;
    while m != 0u {
        let i = firstTrailingBit(m);
        m &= m - 1u;
        let local = vec3<f32>(dot(g.haze[i * 4u], q), dot(g.haze[i * 4u + 1u], q), dot(g.haze[i * 4u + 2u], q));
        let b = g.haze[i * 4u + 3u];
        let e = clamp((b.xyz - abs(local)) / max(b.xyz * 0.3, vec3<f32>(0.05)), vec3<f32>(0.0), vec3<f32>(1.0));
        let f = e.x * e.y * e.z;
        s += b.w * f * f * (3.0 - 2.0 * f);
    }
    return s;
}

// View ray through full-res pixel `px`: origin, unit direction, and how far to integrate.
struct ViewRay {
    o: vec3<f32>,
    d: vec3<f32>,
    tmax: f32,
};

fn view_ray(px: vec2<i32>) -> ViewRay {
    let depth = textureLoad(depth_tex, px, 0);
    let c = vec2<f32>(px) + 0.5;
    let ndc = vec2<f32>(c.x * g.viewport.z * 2.0 - 1.0, 1.0 - c.y * g.viewport.w * 2.0);
    let o = unproject(vec3<f32>(ndc, 0.0));
    let seg = unproject(vec3<f32>(ndc, depth)) - o;
    // Orthographic: the eye is at an arbitrary distance, so integrate the whole ray; perspective:
    // cap the sky at 300 m.
    let len = length(seg);
    return ViewRay(o, seg / max(len, 1e-6), select(min(len, 300.0), len, g.counts.w == 1u));
}

// 4×4 half-res texels under a tent of radius 2 texels: wide enough to average out the per-pixel
// sample jitter, while the distance weight keeps haze from bleeding across depth edges.
@fragment
fn fs_upsample(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(frag.xy);
    let here = view_ray(px).tmax;
    let size = vec2<i32>(textureDimensions(vol_tex)) - 1;
    let p = (vec2<f32>(px) + 0.5) * 0.5 - 0.5;
    let first = vec2<i32>(floor(p)) - 1;
    var sum = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var y = 0; y < 4; y++) {
        for (var x = 0; x < 4; x++) {
            let t = first + vec2<i32>(x, y);
            let v = textureLoad(vol_tex, clamp(t, vec2<i32>(0), size), 0);
            let tent = max(vec2<f32>(0.0), 1.0 - abs(vec2<f32>(t) - p) * 0.5);
            // Karis weight (1 / (1 + displayed luma)): the 1/d² spike beside a lens must not spread
            // into its neighbours, which would brighten the image once tone mapping saturates.
            let karis = 1.0 / (1.0 + dot(v.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)) * g.params.y);
            let w = tent.x * tent.y * karis / (1e-3 + abs(v.a - here) / max(here, 1e-3));
            sum += v.rgb * w;
            wsum += w;
        }
    }
    return vec4<f32>(sum / max(wsum, 1e-8), 1.0);
}

@fragment
fn fs_volume(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(frag.xy) * 2;
    let ray = view_ray(px);
    if g.atmos.x <= 0.0 && g.misc.x == 0u {
        return vec4<f32>(0.0, 0.0, 0.0, ray.tmax);
    }
    let o = ray.o;
    let d = ray.d;
    let tmax = ray.tmax;
    let ortho = g.counts.w == 1u;
    let view_k = select(1.0, 0.0, ortho);
    let samples = max(u32(g.params.z), 1u);
    let jitter = ign(frag.xy + vec2<f32>(f32(u32(g.params.w) % 64u) * 5.588238));

    // Light does not pass through the floor (y = 0): keep only the part of the ray above it.
    var ground0 = 0.0;
    var ground1 = tmax;
    if abs(d.y) > 1e-6 {
        let tg = -o.y / d.y;
        if d.y < 0.0 {
            ground1 = min(ground1, tg);
        } else {
            ground0 = max(ground0, tg);
        }
    } else if o.y < 0.0 {
        ground1 = -1.0;
    }

    // Where the view ray crosses each local haze volume (slab test in its local frame), so a
    // segment only evaluates the volumes it actually passes through.
    var haze_in: array<vec2<f32>, 8>;
    var ray_mask = 0u;
    for (var hv = 0u; hv < g.misc.x; hv++) {
        let r0 = g.haze[hv * 4u];
        let r1 = g.haze[hv * 4u + 1u];
        let r2 = g.haze[hv * 4u + 2u];
        let lo = vec3<f32>(dot(r0, vec4<f32>(o, 1.0)), dot(r1, vec4<f32>(o, 1.0)), dot(r2, vec4<f32>(o, 1.0)));
        let ld = vec3<f32>(dot(r0.xyz, d), dot(r1.xyz, d), dot(r2.xyz, d));
        let inv = 1.0 / select(ld, vec3<f32>(1e-9), abs(ld) < vec3<f32>(1e-9));
        let half = g.haze[hv * 4u + 3u].xyz;
        let ta = (-half - lo) * inv;
        let tb = (half - lo) * inv;
        let enter = max(max(min(ta.x, tb.x), min(ta.y, tb.y)), max(min(ta.z, tb.z), 0.0));
        let exit = min(min(max(ta.x, tb.x), max(ta.y, tb.y)), min(max(ta.z, tb.z), tmax));
        if enter < exit {
            haze_in[hv] = vec2<f32>(enter, exit);
            ray_mask |= 1u << hv;
        }
    }

    var acc = vec3<f32>(0.0);
    let tr = tile_range(vec2<f32>(px));
    for (var j = 0u; j < g.misc.w + tr.y; j++) {
        let i = tile_light(tr, j);
        if i >= g.counts.z {
            continue; // not a beam light (the work light does not glow in haze)
        }
        let light = lights[i];
        let p = light.pos.xyz;
        let a = light.dir.xyz;
        let c2 = light.dir.w * light.dir.w;
        // Solve the cone from the ray point closest to the lens, not from `o`: in orthographic views
        // `o` sits on the camera plane hundreds of metres away and the f32 quadratic cancels badly.
        let tc = dot(p - o, d);
        let co = o + d * tc - p;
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
            // No crossing: the ray is entirely inside or entirely outside the double cone.
            if qa > 0.0 && cv > 0.0 && qc >= 0.0 {
                t0 = -1e9;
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
        // Roots are relative to the closest point; the ground clip keeps t0 >= 0.
        t0 = max(t0 + tc, max(ground0, tc - light.pos.w));
        t1 = min(t1 + tc, min(ground1, tc + light.pos.w));
        if t1 <= t0 {
            continue;
        }
        // Samples follow how much the integrand can change along the segment: a short crossing far
        // from the lens sweeps a small angle at a near-constant distance and needs few; a view down
        // the beam or past the lens (distance changing many-fold) gets the full count.
        // `near` is the segment's closest approach to the lens, where 1/d² changes fastest.
        let near = length(o + d * clamp(tc, t0, t1) - p);
        let span = (t1 - t0) / (t1 - t0 + near);
        let n = clamp(u32(ceil(f32(samples) * span)), min(3u, samples), samples);
        let dt = (t1 - t0) / f32(n);
        var mask = 0u;
        var rm = ray_mask;
        while rm != 0u {
            let hv = firstTrailingBit(rm);
            rm &= rm - 1u;
            if haze_in[hv].x < t1 && haze_in[hv].y > t0 {
                mask |= 1u << hv;
            }
        }
        var sum = 0.0;
        for (var k = 0u; k < n; k++) {
            let t = t0 + (f32(k) + jitter) * dt;
            let v = o + d * t - p;
            let dist2 = max(dot(v, v), 0.01);
            let dist = sqrt(dist2);
            let l = v / dist;
            // Local volumes add scattering only; extinction uses the global haze, so more local
            // density always looks brighter.
            // shortcut: dense volumes do not dim what is behind them; march the density along the
            // light and view paths if that is ever needed.
            let s = haze_at(o + d * t, mask);
            sum += profile(light, dot(l, a)) * gobo_mask(light, l) / dist2 * henyey_greenstein(dot(l, -d), g.atmos.y)
                * s * exp(-g.atmos.x * (view_k * t + dist)) * shadow_point(i, o + d * t);
        }
        acc += light.color.rgb * (sum * dt);
    }
    return vec4<f32>(acc * g.atmos.z, tmax);
}
