// HDR → display: bloom from the HDR mip chain, exposure, ACES filmic fit (Narkowicz 2015).
// Output target is sRGB-encoded.

@group(1) @binding(0) var hdr_tex: texture_2d<f32>;
@group(1) @binding(1) var hdr_samp: sampler;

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
    let x = (base + bloom * g.cam_pos.w) * g.params.y;
    let mapped = (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14);
    return vec4<f32>(clamp(mapped, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

// Lux map: the HDR target already holds display colours; no exposure, bloom or filmic curve.
@fragment
fn fs_passthrough(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(clamp(textureLoad(hdr_tex, vec2<i32>(frag.xy), 0).rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
