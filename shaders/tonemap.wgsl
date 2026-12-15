// HDR → display: exposure, ACES filmic fit (Narkowicz 2015). Output target is sRGB-encoded.

@group(1) @binding(0) var hdr_tex: texture_2d<f32>;

@fragment
fn fs_tonemap(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let x = textureLoad(hdr_tex, vec2<i32>(frag.xy), 0).rgb * g.params.y;
    let mapped = (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14);
    return vec4<f32>(clamp(mapped, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
