// Shadow pass: depth of every instance as seen from one luminaire (one layer per light).
// Standalone (does not include common.wgsl): its group 0 is only the light matrix.

@group(0) @binding(0) var<uniform> light_view_proj: mat4x4<f32>;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) m0: vec4<f32>,
    @location(3) m1: vec4<f32>,
    @location(4) m2: vec4<f32>,
    @location(5) m3: vec4<f32>,
    @location(6) color: vec4<f32>,
    @location(7) material: vec4<f32>,
};

@vertex
fn vs_shadow(v: VsIn) -> @builtin(position) vec4<f32> {
    // Lenses and LED faces (emissive) do not block light: push them outside the clip volume.
    if v.material.x > 1.5 && v.material.x < 2.5 {
        return vec4<f32>(0.0, 0.0, 2.0, 1.0);
    }
    let m = mat4x4<f32>(v.m0, v.m1, v.m2, v.m3);
    return light_view_proj * m * vec4<f32>(v.pos, 1.0);
}
