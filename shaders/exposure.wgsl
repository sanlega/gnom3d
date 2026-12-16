// Auto exposure: log-average luminance of the smallest bloom mip (already Karis-weighted, so a
// lens or a strobe cannot drag it), eased towards the target a little each frame. One texel out.

@group(1) @binding(0) var ae_src: texture_2d<f32>;
@group(1) @binding(1) var ae_prev: texture_2d<f32>;

// Display value the average scene luminance is metered to; stage looks are low-key.
const AE_KEY: f32 = 0.06;
// Automatic exposure stays within this many stops of the manual exposure setting.
const AE_STOPS: f32 = 3.0;
// Share of the gap closed per frame.
const AE_SPEED: f32 = 0.06;

@fragment
fn fs_exposure() -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(ae_src));
    var sum = 0.0;
    for (var y = 0; y < 16; y++) {
        for (var x = 0; x < 16; x++) {
            let c = textureLoad(ae_src, vec2<i32>((vec2<f32>(f32(x), f32(y)) + 0.5) * size / 16.0), 0).rgb;
            sum += log2(max(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), 1e-4));
        }
    }
    let avg = exp2(sum / 256.0);
    let lo = g.params.y * exp2(-AE_STOPS);
    let hi = g.params.y * exp2(AE_STOPS);
    let goal = clamp(AE_KEY / avg, lo, hi);
    let prev = textureLoad(ae_prev, vec2<i32>(0), 0).r;
    let e = select(exp2(mix(log2(max(prev, 1e-6)), log2(goal), AE_SPEED)), goal, g.post.w != 0u || prev <= 0.0);
    return vec4<f32>(e, 0.0, 0.0, 1.0);
}
