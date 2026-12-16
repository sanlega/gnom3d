// Screen-space indirect light for Realistic mode, from the depth prepass, the G-buffer it wrote
// (scene.wgsl fs_gbuf) and the direct-lit HDR frame. Four fullscreen passes:
//   fs_trace      half res: GTAO + one-bounce SSGI gather + SSR ray, one noisy sample per pixel
//   fs_blur_h/_v  half res: depth/normal-aware blur that removes the noise
//   fs_composite  full res: bilateral upsample, then adds indirect + reflection to the HDR and
//                 takes the occluded part of the ambient (work-light) term back out
// Direct spotlight light is never occluded: AO only touches the ambient term.
// Keep the layout in sync with crates/renderer/src/screen_space.rs.

struct Ss {
    ao: vec4<f32>, // x radius (m), y power, z AO on, w SSR on
    gi: vec4<f32>, // x gather radius (m), y strength, z GI on, w radiance clamp
    rf: vec4<f32>, // x SSR max distance (m), y strength
};

@group(1) @binding(0) var depth_tex: texture_depth_2d;
@group(1) @binding(1) var gbuf0: texture_2d<f32>; // rgb = normal * 0.5 + 0.5, a = 1 dielectric .. 0.5 metal, 0 no surface
@group(1) @binding(2) var gbuf1: texture_2d<f32>; // rgb = albedo, a = roughness
@group(1) @binding(3) var tex_gi: texture_2d<f32>;   // rgb = bounce radiance, a = AO visibility
@group(1) @binding(4) var tex_refl: texture_2d<f32>; // rgb = reflected radiance (confidence applied)
@group(1) @binding(5) var hdr_tex: texture_2d<f32>;
@group(1) @binding(6) var hdr_samp: sampler;
@group(1) @binding(7) var<uniform> ss: Ss;

struct TwoOut {
    @location(0) gi: vec4<f32>,
    @location(1) refl: vec4<f32>,
};

fn dims() -> vec2<i32> {
    return vec2<i32>(g.viewport.xy);
}

fn load_depth(p: vec2<i32>) -> f32 {
    return textureLoad(depth_tex, clamp(p, vec2<i32>(0), dims() - 1), 0);
}

fn uv_world(uv: vec2<f32>, z: f32) -> vec3<f32> {
    let p = g.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, z, 1.0);
    return p.xyz / p.w;
}

// (uv, ndc z, 1) or w = 0 when the point is behind the camera.
fn world_uv(p: vec3<f32>) -> vec4<f32> {
    let c = g.view_proj * vec4<f32>(p, 1.0);
    if c.w <= 1e-4 {
        return vec4<f32>(0.0);
    }
    let n = c.xyz / c.w;
    return vec4<f32>(n.x * 0.5 + 0.5, 0.5 - n.y * 0.5, n.z, 1.0);
}

fn pixel_uv(p: vec2<i32>) -> vec2<f32> {
    return (vec2<f32>(p) + 0.5) * g.viewport.zw;
}

fn view_dir(p: vec3<f32>) -> vec3<f32> {
    if g.counts.w == 1u {
        return normalize(uv_world(vec2<f32>(0.5), 0.0) - uv_world(vec2<f32>(0.5), 1.0));
    }
    return normalize(g.cam_pos.xyz - p);
}

fn normal_at(p: vec2<i32>) -> vec3<f32> {
    return normalize(textureLoad(gbuf0, clamp(p, vec2<i32>(0), dims() - 1), 0).xyz * 2.0 - 1.0);
}

// Interleaved gradient noise: cheap, evenly spread, and a blur of a few pixels removes it.
fn ign(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

// Cosine of the horizon seen from `p` along one screen direction (`low` when nothing rises above).
fn horizon(uv: vec2<f32>, p: vec3<f32>, v: vec3<f32>, low: f32, f_mul: f32, f_add: f32) -> f32 {
    if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) {
        return low;
    }
    let px = vec2<i32>(uv * vec2<f32>(dims()));
    let z = load_depth(px);
    if z >= 1.0 {
        return low;
    }
    let delta = uv_world(pixel_uv(px), z) - p;
    let len = length(delta);
    if len < 1e-4 {
        return low;
    }
    return mix(low, dot(delta / len, v), clamp(len * f_mul + f_add, 0.0, 1.0));
}

// Ground-truth AO (Jimenez 2016): two slices, six taps per side, cosine-weighted visibility.
fn gtao(uv: vec2<f32>, d: f32, p: vec3<f32>, n: vec3<f32>, v: vec3<f32>, noise: vec2<f32>) -> f32 {
    let radius = ss.ao.x;
    let fall = radius * 0.615;
    let f_mul = -1.0 / fall;
    let f_add = (radius - fall) / fall + 1.0;
    var vis = 0.0;
    for (var s = 0; s < 2; s++) {
        let phi = (f32(s) + noise.x) * (PI * 0.5);
        let om = vec2<f32>(cos(phi), sin(phi));
        let q = uv_world(uv + om * 8.0 * g.viewport.zw, d);
        let dir_w = normalize(q - p);
        let ortho = normalize(dir_w - v * dot(dir_w, v));
        let axis = normalize(cross(ortho, v));
        let pn = n - axis * dot(n, axis);
        let pl = length(pn);
        if pl < 1e-3 {
            vis += 1.0;
            continue;
        }
        let na = select(-1.0, 1.0, dot(ortho, pn) >= 0.0) * acos(clamp(dot(pn, v) / pl, -1.0, 1.0));
        let cn = cos(na);
        let low0 = cos(na + PI * 0.5);
        let low1 = cos(na - PI * 0.5);
        var hc0 = low0;
        var hc1 = low1;
        let rpx = clamp(radius / max(length(q - p) / 8.0, 1e-5), 4.0, 128.0);
        for (var i = 1; i <= 6; i++) {
            let t = (f32(i) - 1.0 + noise.y) / 6.0;
            let off = om * max(t * t * rpx, f32(i) * 1.5) * g.viewport.zw;
            hc0 = max(hc0, horizon(uv + off, p, v, low0, f_mul, f_add));
            hc1 = max(hc1, horizon(uv - off, p, v, low1, f_mul, f_add));
        }
        let h0 = na + clamp(-acos(clamp(hc1, -1.0, 1.0)) - na, -PI * 0.5, PI * 0.5);
        let h1 = na + clamp(acos(clamp(hc0, -1.0, 1.0)) - na, -PI * 0.5, PI * 0.5);
        let sn = sin(na);
        vis += pl * 0.25 * ((cn + 2.0 * h0 * sn - cos(2.0 * h0 - na)) + (cn + 2.0 * h1 * sn - cos(2.0 * h1 - na)));
    }
    return clamp(vis * 0.5, 0.0, 1.0);
}

fn clamp_radiance(l: vec3<f32>) -> vec3<f32> {
    return l * min(1.0, ss.gi.w / max(max(l.r, max(l.g, l.b)), 1e-6));
}

// One-bounce diffuse gather: twelve cosine-distributed points around `p`; each that lies just behind
// the visible surface counts as a hit and brings that pixel's lit colour, so a hot floor spot
// bleeds onto the performers and set pieces near it.
fn gather_gi(p: vec3<f32>, n: vec3<f32>, noise: vec3<f32>) -> vec3<f32> {
    let radius = ss.gi.x;
    let cam = g.cam_pos.xyz;
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) > 0.99);
    let tx = normalize(cross(up, n));
    let ty = cross(n, tx);
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < 12; i++) {
        let u1 = (f32(i) + noise.x) / 12.0;
        let ph = 2.0 * PI * fract(f32(i) * 0.7548776662 + noise.y);
        let r = sqrt(u1);
        let dir = tx * (r * cos(ph)) + ty * (r * sin(ph)) + n * sqrt(1.0 - u1);
        let s = fract(f32(i) * 0.618034 + noise.z);
        let dist = max(0.12, radius * s * s);
        let sp = p + n * 0.03 + dir * dist;
        let w = world_uv(sp);
        if w.w < 0.5 || any(w.xy < vec2<f32>(0.0)) || any(w.xy > vec2<f32>(1.0)) {
            continue;
        }
        let px = vec2<i32>(w.xy * vec2<f32>(dims()));
        let z = load_depth(px);
        if z >= 1.0 {
            continue;
        }
        let q = uv_world(pixel_uv(px), z);
        let gap = length(sp - cam) - length(q - cam);
        if gap < 0.02 || gap > max(0.4, dist * 0.5) {
            continue;
        }
        let gb = textureLoad(gbuf0, px, 0);
        let to_p = normalize(p - q);
        var cosq = 1.0; // emitters (LED walls, lenses) count as facing the receiver
        if gb.a > 0.25 {
            cosq = max(dot(normalize(gb.xyz * 2.0 - 1.0), to_p), 0.0);
        }
        let fall = 1.0 - dist / radius;
        let wgt = cosq * fall * fall * smoothstep(0.0, 0.2, dot(n, -to_p));
        sum += clamp_radiance(textureLoad(hdr_tex, px, 0).rgb) * wgt;
    }
    return sum / 12.0;
}

// Signed gap (m, along the eye ray) between a ray point and the visible surface behind its pixel;
// positive = the point is behind the surface. xy = pixel uv, -1e3 when off screen or on sky.
fn ray_gap(sp: vec3<f32>) -> vec3<f32> {
    let w = world_uv(sp);
    if w.w < 0.5 || any(w.xy < vec2<f32>(0.0)) || any(w.xy > vec2<f32>(1.0)) {
        return vec3<f32>(-1e3, w.xy);
    }
    let px = vec2<i32>(w.xy * vec2<f32>(dims()));
    let z = load_depth(px);
    if z >= 1.0 {
        return vec3<f32>(-1e3, w.xy);
    }
    let cam = g.cam_pos.xyz;
    return vec3<f32>(length(sp - cam) - length(uv_world(pixel_uv(px), z) - cam), w.xy);
}

// Reflection: roughness-jittered ray marched through the depth buffer with growing steps, refined
// by bisection. rgb = radiance already weighted by edge / distance / roughness confidence.
fn trace_ssr(p: vec3<f32>, n: vec3<f32>, v: vec3<f32>, rough: f32, noise: vec3<f32>) -> vec3<f32> {
    let mirror = reflect(-v, n);
    let a = noise.x * 2.0 * PI;
    let zz = noise.y * 2.0 - 1.0;
    let rr = sqrt(1.0 - zz * zz);
    var rd = normalize(mirror + vec3<f32>(rr * cos(a), rr * sin(a), zz) * rough);
    if dot(rd, n) < 0.05 {
        rd = mirror;
    }
    let o = p + n * 0.02;
    let max_d = ss.rf.x;
    var t = 0.1 + noise.z * 0.1;
    var t_prev = 0.0;
    var step = 0.12;
    for (var i = 0; i < 32; i++) {
        let gp = ray_gap(o + rd * t);
        if gp.x > 0.0 && gp.x < step * 2.0 + 0.1 {
            var lo = t_prev;
            var hi = t;
            for (var k = 0; k < 5; k++) {
                let mid = 0.5 * (lo + hi);
                if ray_gap(o + rd * mid).x > 0.0 {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            let fin = ray_gap(o + rd * hi);
            // A true hit converges onto the surface; a ray slipping behind an edge does not.
            if fin.x > step * 0.25 + 0.05 {
                return vec3<f32>(0.0);
            }
            let px = vec2<i32>(fin.yz * vec2<f32>(dims()));
            let gb = textureLoad(gbuf0, px, 0);
            if gb.a > 0.25 && dot(normalize(gb.xyz * 2.0 - 1.0), rd) > 0.3 {
                return vec3<f32>(0.0); // back side of something
            }
            let edge = min(min(fin.y, 1.0 - fin.y), min(fin.z, 1.0 - fin.z));
            let conf = smoothstep(0.0, 0.08, edge) * (1.0 - smoothstep(0.6 * max_d, max_d, hi)) * (1.0 - smoothstep(0.3, 0.6, rough));
            let l = textureSampleLevel(hdr_tex, hdr_samp, fin.yz, 0.0).rgb;
            return clamp_radiance(l) * conf;
        }
        if gp.x < -900.0 && t > max_d {
            break;
        }
        t_prev = t;
        t += step;
        step *= 1.12;
        if t > max_d {
            break;
        }
    }
    return vec3<f32>(0.0);
}

@fragment
fn fs_trace(@builtin(position) frag: vec4<f32>) -> TwoOut {
    var out: TwoOut;
    out.gi = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    out.refl = vec4<f32>(0.0);
    let hp = vec2<i32>(frag.xy);
    let fp = min(hp * 2, dims() - 1);
    let d = load_depth(fp);
    let gb0 = textureLoad(gbuf0, fp, 0);
    if d >= 1.0 || gb0.a < 0.25 {
        return out;
    }
    let n = normalize(gb0.xyz * 2.0 - 1.0);
    let rough = textureLoad(gbuf1, fp, 0).a;
    let uv = pixel_uv(fp);
    let p = uv_world(uv, d);
    let v = view_dir(p);
    let hf = vec2<f32>(hp);
    let noise = vec3<f32>(ign(hf), ign(hf + vec2<f32>(5.3, 17.1)), ign(hf + vec2<f32>(31.7, 9.9)));
    if ss.ao.z > 0.5 {
        out.gi.a = pow(gtao(uv, d, p, n, v, noise.xy), ss.ao.y);
    }
    if ss.gi.z > 0.5 {
        out.gi = vec4<f32>(gather_gi(p, n, noise) * ss.gi.y, out.gi.a);
    }
    if ss.ao.w > 0.5 && rough < 0.6 {
        out.refl = vec4<f32>(trace_ssr(p, n, v, rough, noise), 1.0);
    }
    return out;
}

fn blur(frag: vec4<f32>, dir: vec2<i32>) -> TwoOut {
    let hp = vec2<i32>(frag.xy);
    let hd = vec2<i32>(textureDimensions(tex_gi));
    let fp = min(hp * 2, dims() - 1);
    var out: TwoOut;
    out.gi = textureLoad(tex_gi, hp, 0);
    out.refl = textureLoad(tex_refl, hp, 0);
    let d0 = load_depth(fp);
    if d0 >= 1.0 {
        return out;
    }
    let cam = g.cam_pos.xyz;
    let dist0 = length(uv_world(pixel_uv(fp), d0) - cam);
    let n0 = normal_at(fp);
    var gi = vec4<f32>(0.0);
    var refl = vec4<f32>(0.0);
    var wsum = 0.0;
    for (var k = -4; k <= 4; k++) {
        let hs = clamp(hp + dir * k, vec2<i32>(0), hd - 1);
        let fs = min(hs * 2, dims() - 1);
        let ds = load_depth(fs);
        if ds >= 1.0 {
            continue;
        }
        let dist = length(uv_world(pixel_uv(fs), ds) - cam);
        let w = exp(-abs(dist - dist0) / (0.04 * dist0 + 0.05)) * pow(max(dot(n0, normal_at(fs)), 0.0), 6.0);
        gi += textureLoad(tex_gi, hs, 0) * w;
        refl += textureLoad(tex_refl, hs, 0) * w;
        wsum += w;
    }
    if wsum > 1e-4 {
        out.gi = gi / wsum;
        out.refl = refl / wsum;
    }
    return out;
}

@fragment
fn fs_blur_h(@builtin(position) frag: vec4<f32>) -> TwoOut {
    return blur(frag, vec2<i32>(1, 0));
}

@fragment
fn fs_blur_v(@builtin(position) frag: vec4<f32>) -> TwoOut {
    return blur(frag, vec2<i32>(0, 1));
}

@fragment
fn fs_composite(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let fp = vec2<i32>(frag.xy);
    let d = load_depth(fp);
    let gb0 = textureLoad(gbuf0, fp, 0);
    if d >= 1.0 || gb0.a < 0.25 {
        return vec4<f32>(0.0);
    }
    let gb1 = textureLoad(gbuf1, fp, 0);
    let n = normalize(gb0.xyz * 2.0 - 1.0);
    let albedo = gb1.rgb;
    let metal = clamp((1.0 - gb0.a) * 2.0, 0.0, 1.0);
    let p = uv_world(pixel_uv(fp), d);
    let cam = g.cam_pos.xyz;
    let dist = length(p - cam);
    let v = view_dir(p);
    let fog = select(exp(-g.atmos.x * dist), 1.0, g.counts.w == 1u);

    // Bilateral upsample of the half-res result over the four nearest half-res pixels.
    let ho = vec2<f32>(fp) * 0.5;
    let i0 = vec2<i32>(floor(ho));
    let fr = ho - floor(ho);
    let hd = vec2<i32>(textureDimensions(tex_gi));
    var gi = vec4<f32>(0.0);
    var refl = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var y = 0; y < 2; y++) {
        for (var x = 0; x < 2; x++) {
            let hs = clamp(i0 + vec2<i32>(x, y), vec2<i32>(0), hd - 1);
            let fs = min(hs * 2, dims() - 1);
            let ds = load_depth(fs);
            if ds >= 1.0 {
                continue;
            }
            let dsd = length(uv_world(pixel_uv(fs), ds) - cam);
            let bil = select(1.0 - fr.x, fr.x, x == 1) * select(1.0 - fr.y, fr.y, y == 1) + 0.05;
            let w = bil * exp(-abs(dsd - dist) / (0.03 * dist + 0.03)) * pow(max(dot(n, normal_at(fs)), 0.0), 4.0);
            gi += textureLoad(tex_gi, hs, 0) * w;
            refl += textureLoad(tex_refl, hs, 0).rgb * w;
            wsum += w;
        }
    }
    if wsum < 1e-5 {
        let hs = clamp(i0, vec2<i32>(0), hd - 1);
        gi = textureLoad(tex_gi, hs, 0);
        refl = textureLoad(tex_refl, hs, 0).rgb;
        wsum = 1.0;
    }
    gi /= wsum;
    refl /= wsum;

    // Indirect bounce, minus the occluded share of the ambient term (same formula as fs_main).
    let ambient = albedo / PI * g.params.x * (0.6 + 0.4 * n.y);
    var delta = (albedo * gi.rgb - ambient * (1.0 - gi.a)) * fog;
    // Reflection weighted by Schlick Fresnel: dielectrics 4 %, metals tinted by albedo.
    let f0 = mix(vec3<f32>(0.04), albedo, metal);
    let fres = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - max(dot(n, v), 0.0), 5.0);
    delta += refl * fres * ss.rf.y * fog;
    return vec4<f32>(delta, 0.0);
}
