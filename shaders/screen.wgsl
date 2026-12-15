// Emissive textured LED screen face: draws a unit quad on local z = 0 facing +Z, sampled
// with nearest-neighbour filtering from an sRGB RGBA8 pixel texture uploaded from DMX.

struct ScreenUniform {
    model: mat4x4<f32>,
    // x = emitted white luminance (cd/m²), y = selection tint (0 or 1), z = pixels_x, w = pixels_y
    params: vec4<f32>,
};

@group(1) @binding(0) var screen_tex: texture_2d<f32>;
@group(1) @binding(1) var screen_sampler: sampler;
@group(1) @binding(2) var<uniform> screen: ScreenUniform;

struct ScreenVsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) uv: vec2<f32>,
};

@vertex
fn vs_screen(@builtin(vertex_index) i: u32) -> ScreenVsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-0.5, -0.5),
        vec2<f32>(0.5, -0.5),
        vec2<f32>(0.5, 0.5),
        vec2<f32>(-0.5, -0.5),
        vec2<f32>(0.5, 0.5),
        vec2<f32>(-0.5, 0.5),
    );
    var uvs = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 0.0),
    );
    let p = corners[i];
    let world = screen.model * vec4<f32>(p.x, p.y, 0.0, 1.0);
    var out: ScreenVsOut;
    out.clip = g.view_proj * world;
    out.world = world.xyz;
    out.uv = uvs[i];
    return out;
}

@fragment
fn fs_screen(in: ScreenVsOut) -> @location(0) vec4<f32> {
    let to_cam = g.cam_pos.xyz - in.world;
    let dist = length(to_cam);
    let fog = select(exp(-g.atmos.x * dist), 1.0, g.counts.w == 1u);

    let tex = textureSample(screen_tex, screen_sampler, in.uv).rgb;
    // Emitted LED radiance plus faint dark-face ambient fill so an unlit screen reads under work light.
    var radiance = tex * screen.params.x + vec3<f32>(0.025) / PI * g.params.x * 0.6;
    radiance += vec3<f32>(1.0, 0.45, 0.1) * (0.25 / g.params.y) * screen.params.y;
    return vec4<f32>(radiance * fog, 1.0);
}
