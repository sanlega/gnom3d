// Bloom chain: halve the previous HDR mip with four bilinear taps (a 4×4 texel box). Taps are
// Karis-weighted (1 / (1 + displayed luma)) so a lens of millions of cd/m² cannot flood the halo.

@group(1) @binding(0) var src: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

fn tap(uv: vec2<f32>) -> vec4<f32> {
    let c = textureSampleLevel(src, samp, uv, 0.0).rgb;
    let w = 1.0 / (1.0 + dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)) * g.params.y);
    return vec4<f32>(c * w, w);
}

@fragment
fn fs_down(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(src));
    let uv = frag.xy * 2.0 / size;
    let t = 1.0 / size;
    let s = tap(uv + vec2<f32>(-t.x, -t.y)) + tap(uv + vec2<f32>(t.x, -t.y)) + tap(uv + vec2<f32>(-t.x, t.y)) + tap(uv + t);
    return vec4<f32>(s.rgb / s.w, 1.0);
}
