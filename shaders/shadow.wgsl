// Shadow pass: depth of the casters inside one luminaire's frustum (one layer per light).
// Standalone (does not include common.wgsl): its group 0 is the light matrix, the instances and the
// per-light list of instances that survived CPU culling (`instance_index` walks that list).

@group(0) @binding(0) var<uniform> light_view_proj: mat4x4<f32>;

struct Instance {
    model: mat4x4<f32>,
    color: vec4<f32>,
    material: vec4<f32>,
};

@group(0) @binding(1) var<storage, read> instances: array<Instance>;
@group(0) @binding(2) var<storage, read> caster_ids: array<u32>;

@vertex
fn vs_shadow(@location(0) pos: vec3<f32>, @builtin(instance_index) k: u32) -> @builtin(position) vec4<f32> {
    return light_view_proj * instances[caster_ids[k]].model * vec4<f32>(pos, 1.0);
}
