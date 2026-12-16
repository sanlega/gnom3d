// Software ray traversal of the path tracer (pathtrace.wgsl), for GPUs without ray queries: a
// two-level BVH (instance TLAS over per-mesh BLAS) built on the CPU, walked with a stack.

struct Node {
    lo: vec3<f32>,
    a: u32,
    hi: vec3<f32>,
    n: u32,
};

@group(1) @binding(1) var<storage, read> nodes: array<Node>;

fn slab(lo: vec3<f32>, hi: vec3<f32>, o: vec3<f32>, inv: vec3<f32>, tmax: f32) -> f32 {
    let t0 = (lo - o) * inv;
    let t1 = (hi - o) * inv;
    let tn = min(t0, t1);
    let tf = max(t0, t1);
    let near = max(max(tn.x, tn.y), max(tn.z, 0.0));
    let far = min(min(tf.x, tf.y), min(tf.z, tmax));
    return select(FAR, near, near <= far);
}

fn safe_inv(d: vec3<f32>) -> vec3<f32> {
    return 1.0 / select(d, vec3<f32>(1e-9), abs(d) < vec3<f32>(1e-9));
}

// Two-sided Möller-Trumbore. Returns (t, u, v), t < 0 on a miss.
fn tri_hit(o: vec3<f32>, d: vec3<f32>, tri: u32) -> vec3<f32> {
    let p0 = tris[tri * 6u].xyz;
    let e1 = tris[tri * 6u + 1u].xyz - p0;
    let e2 = tris[tri * 6u + 2u].xyz - p0;
    let pv = cross(d, e2);
    let det = dot(e1, pv);
    if abs(det) < 1e-20 {
        return vec3<f32>(-1.0);
    }
    let inv = 1.0 / det;
    let tv = o - p0;
    let u = dot(tv, pv) * inv;
    let qv = cross(tv, e1);
    let v = dot(d, qv) * inv;
    if u < 0.0 || v < 0.0 || u + v > 1.0 {
        return vec3<f32>(-1.0);
    }
    return vec3<f32>(dot(e2, qv) * inv, u, v);
}

// Closest (or, with `any_hit`, any) triangle of one mesh below `hit.t`, ray in the mesh's space.
fn blas_trace(root: u32, o: vec3<f32>, d: vec3<f32>, hit: ptr<function, Hit>, any_hit: bool) -> bool {
    let inv = safe_inv(d);
    var stack: array<u32, 64>;
    var sp = 0u;
    var cur = root;
    if slab(nodes[root].lo, nodes[root].hi, o, inv, (*hit).t) >= 1e29 {
        return false;
    }
    var found = false;
    loop {
        let nd = nodes[cur];
        var next = NONE;
        if nd.n == 0u {
            let l = nodes[nd.a];
            let r = nodes[nd.a + 1u];
            let tl = slab(l.lo, l.hi, o, inv, (*hit).t);
            let tr = slab(r.lo, r.hi, o, inv, (*hit).t);
            if tl <= tr && tl < 1e29 {
                next = nd.a;
                if tr < 1e29 && sp < 63u {
                    stack[sp] = nd.a + 1u;
                    sp++;
                }
            } else if tr < 1e29 {
                next = nd.a + 1u;
                if tl < 1e29 && sp < 63u {
                    stack[sp] = nd.a;
                    sp++;
                }
            }
        } else {
            for (var k = 0u; k < nd.n; k++) {
                let h = tri_hit(o, d, nd.a + k);
                if h.x > 0.0 && h.x < (*hit).t {
                    (*hit).t = h.x;
                    (*hit).tri = nd.a + k;
                    (*hit).u = h.y;
                    (*hit).v = h.z;
                    found = true;
                    if any_hit {
                        return true;
                    }
                }
            }
        }
        if next == NONE {
            if sp == 0u {
                break;
            }
            sp--;
            next = stack[sp];
        }
        cur = next;
    }
    return found;
}

fn trace(o: vec3<f32>, d: vec3<f32>, tmax: f32, any_hit: bool) -> Hit {
    var hit = Hit(tmax, NONE, 0u, 0.0, 0.0);
    let inv = safe_inv(d);
    var stack: array<u32, 64>;
    var sp = 0u;
    var cur = 0u;
    if slab(nodes[0].lo, nodes[0].hi, o, inv, hit.t) >= 1e29 {
        return hit;
    }
    loop {
        let nd = nodes[cur];
        var next = NONE;
        if nd.n == 0u {
            let l = nodes[nd.a];
            let r = nodes[nd.a + 1u];
            let tl = slab(l.lo, l.hi, o, inv, hit.t);
            let tr = slab(r.lo, r.hi, o, inv, hit.t);
            if tl <= tr && tl < 1e29 {
                next = nd.a;
                if tr < 1e29 && sp < 63u {
                    stack[sp] = nd.a + 1u;
                    sp++;
                }
            } else if tr < 1e29 {
                next = nd.a + 1u;
                if tl < 1e29 && sp < 63u {
                    stack[sp] = nd.a;
                    sp++;
                }
            }
        } else {
            for (var k = 0u; k < nd.n; k++) {
                let i = nd.a + k;
                let inst = insts[i];
                if any_hit && inst.info.w == 0u {
                    continue;
                }
                let ol = (inst.w2o * vec4<f32>(o, 1.0)).xyz;
                let dl = (inst.w2o * vec4<f32>(d, 0.0)).xyz;
                if blas_trace(inst.info.x, ol, dl, &hit, any_hit) {
                    hit.inst = i;
                    if any_hit {
                        return hit;
                    }
                }
            }
        }
        if next == NONE {
            if sp == 0u {
                break;
            }
            sp--;
            next = stack[sp];
        }
        cur = next;
    }
    return hit;
}

