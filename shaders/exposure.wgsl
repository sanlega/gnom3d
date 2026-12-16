// Auto exposure, metered like a camera's centre-weighted meter on the smallest bloom mip (already
// Karis-weighted, so a lens or a strobe cannot drag it). A log-luminance histogram drops the darkest
// 40% (the black sky around a stage would push a plain average up until the haze washes out) and the
// brightest 5% (lenses, hot spots); the rest is averaged and eased towards over time. One texel out.

@group(1) @binding(0) var ae_src: texture_2d<f32>;
@group(1) @binding(1) var ae_prev: texture_2d<f32>;

// Display value the metered luminance is exposed to; stage looks are low-key.
const AE_KEY: f32 = 0.09;
// Automatic exposure stays within this many stops of the manual exposure setting.
const AE_STOPS: f32 = 6.0;
const BINS: u32 = 48u;
const LOG_MIN: f32 = -16.0;
const LOG_MAX: f32 = 8.0;

@fragment
fn fs_exposure() -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(ae_src));
    var hist: array<f32, BINS>;
    var total = 0.0;
    for (var y = 0; y < 16; y++) {
        for (var x = 0; x < 16; x++) {
            let uv = (vec2<f32>(f32(x), f32(y)) + 0.5) / 16.0;
            let c = textureLoad(ae_src, vec2<i32>(uv * size), 0).rgb;
            let lv = clamp(log2(max(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), 1e-9)), LOG_MIN, LOG_MAX - 1e-3);
            // Centre-weighted: the middle of the frame counts three times the corners.
            let w = 1.0 + 2.0 * (1.0 - min(1.0, length(uv - 0.5) * 2.0));
            hist[u32((lv - LOG_MIN) / (LOG_MAX - LOG_MIN) * f32(BINS))] += w;
            total += w;
        }
    }
    let lo_cut = total * 0.4;
    let hi_cut = total * 0.95;
    var acc = 0.0;
    var sum = 0.0;
    var wsum = 0.0;
    for (var i = 0u; i < BINS; i++) {
        // Share of this bin between the two cuts.
        let a = clamp(lo_cut - acc, 0.0, hist[i]);
        let b = clamp(hi_cut - acc, 0.0, hist[i]);
        let w = b - a;
        sum += w * (LOG_MIN + (f32(i) + 0.5) * (LOG_MAX - LOG_MIN) / f32(BINS));
        wsum += w;
        acc += hist[i];
    }
    let avg = exp2(sum / max(wsum, 1e-6));
    let lo = g.params.y * exp2(-AE_STOPS);
    let hi = g.params.y * exp2(AE_STOPS);
    let goal = clamp(AE_KEY * g.grade2.z / avg, lo, hi);
    let prev = textureLoad(ae_prev, vec2<i32>(0), 0).r;
    let e = select(exp2(mix(log2(max(prev, 1e-6)), log2(goal), g.grade2.w)), goal, g.post.w != 0u || prev <= 0.0);
    return vec4<f32>(e, 0.0, 0.0, 1.0);
}
