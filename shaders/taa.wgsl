// Temporal anti-aliasing for the realistic render: the scene is drawn with a sub-pixel jitter and
// resolved against the reprojected previous result. Static geometry reprojects from depth; moving
// lights and heads are thin, so history is clipped to the colour box of the 3×3 neighbourhood
// (YCoCg, Karis-compressed so a lens of millions of cd/m² cannot dominate) instead of tracked.

@group(1) @binding(0) var cur_tex: texture_2d<f32>;
@group(1) @binding(1) var hist_tex: texture_2d<f32>;
@group(1) @binding(2) var depth_tex: texture_depth_2d;
@group(1) @binding(3) var hist_samp: sampler;

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn compress(c: vec3<f32>) -> vec3<f32> {
    return c / (1.0 + luma(c) * g.params.y);
}

fn expand(c: vec3<f32>) -> vec3<f32> {
    return c / max(1.0 - luma(c) * g.params.y, 1e-4);
}

fn to_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(0.25 * c.r + 0.5 * c.g + 0.25 * c.b, 0.5 * c.r - 0.5 * c.b, -0.25 * c.r + 0.5 * c.g - 0.25 * c.b);
}

fn from_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(c.x + c.y - c.z, c.x + c.z, c.x - c.y - c.z);
}

@fragment
fn fs_taa(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(frag.xy);
    let size = vec2<i32>(textureDimensions(cur_tex));
    let cur = textureLoad(cur_tex, px, 0).rgb;
    if g.taa.z <= 0.0 {
        return vec4<f32>(cur, 1.0);
    }
    var m1 = vec3<f32>(0.0);
    var m2 = vec3<f32>(0.0);
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let c = to_ycocg(compress(textureLoad(cur_tex, clamp(px + vec2<i32>(dx, dy), vec2<i32>(0), size - 1), 0).rgb));
            m1 += c;
            m2 += c * c;
        }
    }
    let mu = m1 / 9.0;
    let ext = sqrt(max(m2 / 9.0 - mu * mu, vec3<f32>(0.0))) * 1.25 + 1e-3 + 0.005 * abs(mu);

    // Where this pixel's surface was last frame. The jitter is added back to land on the world
    // point of the unjittered pixel centre, so a still camera reprojects to exactly its own texel.
    let depth = textureLoad(depth_tex, px, 0);
    let ndc = vec2<f32>((f32(px.x) + 0.5) * g.viewport.z * 2.0 - 1.0, 1.0 - (f32(px.y) + 0.5) * g.viewport.w * 2.0) + g.taa.xy;
    let wp = g.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
    let pc = g.prev_view_proj * vec4<f32>(wp.xyz / wp.w, 1.0);
    let puv = vec2<f32>(pc.x / pc.w * 0.5 + 0.5, 0.5 - pc.y / pc.w * 0.5);
    if pc.w <= 0.0 || any(puv < vec2<f32>(0.0)) || any(puv > vec2<f32>(1.0)) {
        return vec4<f32>(cur, 1.0);
    }
    // shortcut: bilinear history fetch softens a moving camera slightly; Catmull-Rom if that shows.
    var hist = to_ycocg(compress(textureSampleLevel(hist_tex, hist_samp, puv, 0.0).rgb));
    let dv = hist - mu;
    let k = max(abs(dv.x / ext.x), max(abs(dv.y / ext.y), abs(dv.z / ext.z)));
    if k > 1.0 {
        hist = mu + dv / k;
    }
    let out = mix(hist, to_ycocg(compress(cur)), g.taa.z);
    return vec4<f32>(min(expand(from_ycocg(out)), vec3<f32>(60000.0)), 1.0);
}
