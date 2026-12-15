// Volumetric beams: single scattering in a homogeneous medium.
// For each luminaire the view ray is intersected analytically with the beam cone, and only that
// segment is integrated: L = ∫ σs · I(θ)/d² · p_HG(cos) · e^{-σt (t + d)} dt (Beer-Lambert on
// both the light path and the view path). Jittered samples hide banding.

@group(1) @binding(0) var depth_tex: texture_depth_2d;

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

// Extinction (1/m) at world point `p`: global haze plus every local haze volume, whose density
// fades to zero over the outer 30 % of each half-size.
fn haze_at(p: vec3<f32>) -> f32 {
    var s = g.atmos.x;
    let q = vec4<f32>(p, 1.0);
    for (var i = 0u; i < g.misc.x; i++) {
        let local = vec3<f32>(dot(g.haze[i * 4u], q), dot(g.haze[i * 4u + 1u], q), dot(g.haze[i * 4u + 2u], q));
        let b = g.haze[i * 4u + 3u];
        let m = clamp((b.xyz - abs(local)) / max(b.xyz * 0.3, vec3<f32>(0.05)), vec3<f32>(0.0), vec3<f32>(1.0));
        let f = m.x * m.y * m.z;
        s += b.w * f * f * (3.0 - 2.0 * f);
    }
    return s;
}

@fragment
fn fs_volume(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    if g.atmos.x <= 0.0 && g.misc.x == 0u {
        return vec4<f32>(0.0);
    }
    let depth = textureLoad(depth_tex, vec2<i32>(frag.xy), 0);
    let ndc = vec2<f32>(frag.x * g.viewport.z * 2.0 - 1.0, 1.0 - frag.y * g.viewport.w * 2.0);
    let o = unproject(vec3<f32>(ndc, 0.0));
    let seg = unproject(vec3<f32>(ndc, depth)) - o;
    // Orthographic: the eye is at an arbitrary distance, so integrate the whole ray and skip
    // view-path extinction; perspective: cap the sky at 300 m.
    let ortho = g.counts.w == 1u;
    let tmax = select(min(length(seg), 300.0), length(seg), ortho);
    let view_k = select(1.0, 0.0, ortho);
    let d = normalize(seg);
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

    var acc = vec3<f32>(0.0);
    let tr = tile_range(frag.xy);
    for (var j = 0u; j < g.misc.w + tr.y; j++) {
        let i = tile_light(tr, j);
        if i >= g.counts.z {
            continue; // not a beam light (the work light does not glow in haze)
        }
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
            // No crossing: the ray is entirely inside or entirely outside the double cone.
            if qa > 0.0 && cv > 0.0 && qc >= 0.0 {
                t0 = 0.0;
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
        t0 = max(t0, max(ground0, tc - light.pos.w));
        t1 = min(t1, min(ground1, tc + light.pos.w));
        if t1 <= t0 {
            continue;
        }
        let dt = (t1 - t0) / f32(samples);
        var sum = 0.0;
        for (var k = 0u; k < samples; k++) {
            let t = t0 + (f32(k) + jitter) * dt;
            let v = o + d * t - p;
            let dist2 = max(dot(v, v), 0.01);
            let dist = sqrt(dist2);
            let l = v / dist;
            // Local volumes add scattering only; extinction uses the global haze, so more local
            // density always looks brighter.
            // shortcut: dense volumes do not dim what is behind them; march the density along the
            // light and view paths if that is ever needed.
            let s = haze_at(o + d * t);
            sum += profile(light, dot(l, a)) * gobo_mask(light, l) / dist2 * henyey_greenstein(dot(l, -d), g.atmos.y)
                * s * exp(-g.atmos.x * (view_k * t + dist)) * shadow(i, o + d * t);
        }
        acc += light.color.rgb * (sum * dt);
    }
    return vec4<f32>(acc * g.atmos.z, 1.0);
}
