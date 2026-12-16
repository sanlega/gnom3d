// Hardware ray traversal of the path tracer (pathtrace.wgsl), on GPUs with ray queries: one BLAS
// per mesh holding its triangles in the order of the `tris` buffer, one TLAS over every instance
// (custom index = its row in `insts`; mask bit 0 = casts shadows). The source is prefixed with
// `enable wgpu_ray_query;`.

@group(1) @binding(7) var scene_as: acceleration_structure;

fn trace(o: vec3<f32>, d: vec3<f32>, tmax: f32, any_hit: bool) -> Hit {
    var hit = Hit(tmax, NONE, 0u, 0.0, 0.0);
    var rq: ray_query;
    // Shadow rays only see casters and stop at the first one.
    let flags = select(RAY_FLAG_NONE, RAY_FLAG_TERMINATE_ON_FIRST_HIT, any_hit);
    let mask = select(0xffu, 0x1u, any_hit);
    rayQueryInitialize(&rq, scene_as, RayDesc(flags, mask, 0.0, tmax, o, d));
    rayQueryProceed(&rq);
    let h = rayQueryGetCommittedIntersection(&rq);
    if h.kind == RAY_QUERY_INTERSECTION_NONE {
        return hit;
    }
    hit.t = h.t;
    hit.inst = h.instance_custom_data;
    // insts[].info.x is the mesh's first triangle in `tris`.
    hit.tri = insts[hit.inst].info.x + h.primitive_index;
    hit.u = h.barycentrics.x;
    hit.v = h.barycentrics.y;
    return hit;
}
