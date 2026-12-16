// HDR → display: bloom from the HDR mip chain, exposure, camera grade (white balance, vignette,
// contrast, saturation), tone mapper (ACES filmic fit by Narkowicz
// 2015, AgX, Khronos PBR Neutral), dither. Output target is sRGB-encoded.

@group(1) @binding(0) var hdr_tex: texture_2d<f32>;
@group(1) @binding(1) var hdr_samp: sampler;
// Metered exposure (1×1, see exposure.wgsl); read only when auto exposure is on.
@group(2) @binding(0) var exposure_tex: texture_2d<f32>;

fn aces(x: vec3<f32>) -> vec3<f32> {
    return (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14);
}

// AgX (Troy Sobotka), polynomial contrast fit as in three.js: saturated highlights roll off to
// white without the hue skews of a per-channel curve.
fn agx(color: vec3<f32>) -> vec3<f32> {
    let to_rec2020 = mat3x3<f32>(vec3<f32>(0.6274, 0.0691, 0.0164), vec3<f32>(0.3293, 0.9195, 0.0880), vec3<f32>(0.0433, 0.0113, 0.8956));
    let from_rec2020 = mat3x3<f32>(vec3<f32>(1.6605, -0.1246, -0.0182), vec3<f32>(-0.5876, 1.1329, -0.1006), vec3<f32>(-0.0728, -0.0083, 1.1187));
    let inset = mat3x3<f32>(
        vec3<f32>(0.856627153315983, 0.137318972929847, 0.11189821299995),
        vec3<f32>(0.0951212405381588, 0.761241990602591, 0.0767994186031903),
        vec3<f32>(0.0482516061458583, 0.101439036467562, 0.811302368396859),
    );
    let outset = mat3x3<f32>(
        vec3<f32>(1.1271005818144368, -0.1413297634984383, -0.14132976349843826),
        vec3<f32>(-0.11060664309660323, 1.157823702216272, -0.11060664309660294),
        vec3<f32>(-0.016493938717834573, -0.016493938717834257, 1.2519364065950405),
    );
    let min_ev = -12.47393;
    let max_ev = 4.026069;
    var v = inset * (to_rec2020 * color);
    v = clamp((log2(max(v, vec3<f32>(1e-10))) - min_ev) / (max_ev - min_ev), vec3<f32>(0.0), vec3<f32>(1.0));
    let v2 = v * v;
    let v4 = v2 * v2;
    v = 15.5 * v4 * v2 - 40.14 * v4 * v + 31.96 * v4 - 6.868 * v2 * v + 0.4298 * v2 + 0.1191 * v - 0.00232;
    v = pow(max(outset * v, vec3<f32>(0.0)), vec3<f32>(2.2));
    return clamp(from_rec2020 * v, vec3<f32>(0.0), vec3<f32>(1.0));
}

// Khronos PBR Neutral: colours below the knee are untouched, only the top of the range compresses.
fn neutral(c: vec3<f32>) -> vec3<f32> {
    let start = 0.8 - 0.04;
    let x = min(c.r, min(c.g, c.b));
    let offset = select(0.04, x - 6.25 * x * x, x < 0.08);
    var v = c - offset;
    let peak = max(v.r, max(v.g, v.b));
    if peak < start {
        return v;
    }
    let d = 1.0 - start;
    let new_peak = 1.0 - d * d / (peak + d - start);
    v *= new_peak / peak;
    return mix(v, vec3<f32>(new_peak), 1.0 - 1.0 / (0.15 * (peak - new_peak) + 1.0));
}

fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}

fn from_srgb(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

fn ign(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

@fragment
fn fs_tonemap(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let base = textureLoad(hdr_tex, vec2<i32>(frag.xy), 0).rgb;
    // Lens/atmospheric glow: wide, soft halo around bright lenses and hot spots. Coarser mips
    // weigh more so the halo has a long tail, like scatter in a real lens.
    let uv = frag.xy * g.viewport.zw;
    // Bloom strength 0 (work mode) leaves the mip chain stale: do not read it.
    let mips = select(1u, textureNumLevels(hdr_tex), g.cam_pos.w > 0.0);
    var bloom = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var k = 1u; k < mips; k++) {
        let w = f32(k);
        // 4-tap tent per level hides the coarse mips' texel grid.
        let t = 1.0 / vec2<f32>(textureDimensions(hdr_tex, k));
        let lk = f32(k);
        let c = textureSampleLevel(hdr_tex, hdr_samp, uv + vec2<f32>(-t.x, -t.y) * 0.5, lk).rgb
            + textureSampleLevel(hdr_tex, hdr_samp, uv + vec2<f32>(t.x, -t.y) * 0.5, lk).rgb
            + textureSampleLevel(hdr_tex, hdr_samp, uv + vec2<f32>(-t.x, t.y) * 0.5, lk).rgb
            + textureSampleLevel(hdr_tex, hdr_samp, uv + t * 0.5, lk).rgb;
        bloom += c * 0.25 * w;
        wsum += w;
    }
    if wsum > 0.0 {
        bloom /= wsum;
    }
    let exposure = select(g.params.y, textureLoad(exposure_tex, vec2<i32>(0), 0).r, g.post.y != 0u);
    var x = (base + bloom * g.cam_pos.w) * exposure * g.grade.rgb;
    // Lens vignette: darker towards the corners, measured on the frame's diagonal.
    let r = length((uv - 0.5) * vec2<f32>(g.viewport.x * g.viewport.w, 1.0)) / length(vec2<f32>(0.5 * g.viewport.x * g.viewport.w, 0.5));
    x *= 1.0 - g.grade2.y * smoothstep(0.25, 1.0, r);
    let l2 = dot(x, vec3<f32>(0.2126, 0.7152, 0.0722));
    x = max(mix(vec3<f32>(l2), x, g.grade2.x), vec3<f32>(0.0));
    var mapped = aces(x);
    if g.post.x == 1u {
        mapped = agx(x);
    } else if g.post.x == 2u {
        mapped = neutral(x);
    }
    mapped = clamp(mapped, vec3<f32>(0.0), vec3<f32>(1.0));
    // Contrast on the displayed image: an S-curve in stops around mid grey on the luminance (hues
    // stay put). Shadows spread by the contrast factor; the stops above grey are squeezed so white
    // stays white, instead of blowing the beams out as a gain before the curve would.
    let lm = dot(mapped, vec3<f32>(0.2126, 0.7152, 0.0722));
    if lm > 1e-5 && g.grade.w != 1.0 {
        let top = log2(1.0 / 0.18);
        let s = log2(lm / 0.18);
        let t = select(s * g.grade.w, top * s * g.grade.w / (top + (g.grade.w - 1.0) * s), s > 0.0);
        mapped = clamp(mapped * (0.18 * exp2(t) / lm), vec3<f32>(0.0), vec3<f32>(1.0));
    }
    if g.post.z != 0u {
        // Triangular dither of one 8-bit step, added in the encoded domain the target quantises in,
        // so dark haze gradients do not band. Noise moves with the frame: TAA and the eye average it.
        let o = vec2<f32>(f32(u32(g.params.w) % 64u) * 5.588238);
        let n = ign(frag.xy + o) + ign(frag.xy + o + vec2<f32>(47.0, 13.0)) - 1.0;
        mapped = from_srgb(clamp(to_srgb(mapped) + n / 255.0, vec3<f32>(0.0), vec3<f32>(1.0)));
    }
    return vec4<f32>(mapped, 1.0);
}

// Lux map: the HDR target already holds display colours; no exposure, bloom or filmic curve.
@fragment
fn fs_passthrough(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(clamp(textureLoad(hdr_tex, vec2<i32>(frag.xy), 0).rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
