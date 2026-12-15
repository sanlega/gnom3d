// Forward HDR pass: instanced primitives lit by every active luminaire.

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) m0: vec4<f32>,
    @location(3) m1: vec4<f32>,
    @location(4) m2: vec4<f32>,
    @location(5) m3: vec4<f32>,
    @location(6) color: vec4<f32>,    // rgb albedo or emission colour, a = emitted luminance (cd/m²)
    @location(7) material: vec4<f32>, // x = 0 matte, 1 metal, 2 emissive, 3 floor; y = selection
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) material: vec4<f32>,
};

@vertex
fn vs_main(v: VsIn) -> VsOut {
    let m = mat4x4<f32>(v.m0, v.m1, v.m2, v.m3);
    let world = m * vec4<f32>(v.pos, 1.0);
    // Cofactor matrix = inverse-transpose up to scale: correct normals under non-uniform scale.
    let c0 = v.m0.xyz;
    let c1 = v.m1.xyz;
    let c2 = v.m2.xyz;
    let cof = mat3x3<f32>(cross(c1, c2), cross(c2, c0), cross(c0, c1));
    var out: VsOut;
    out.clip = g.view_proj * world;
    out.world = world.xyz;
    out.normal = cof * v.normal;
    out.color = v.color;
    out.material = v.material;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let kind = u32(in.material.x + 0.5);
    let gp = in.world.xz;
    let fw = max(fwidth(gp), vec2<f32>(1e-4));
    let to_cam = g.cam_pos.xyz - in.world;
    let dist = length(to_cam);
    let v = to_cam / dist;
    // An orthographic view has no viewer distance: no extinction along the view path.
    let fog = select(exp(-g.atmos.x * dist), 1.0, g.counts.w == 1u);

    if kind == 2u {
        return vec4<f32>(in.color.rgb * in.color.a * fog, 1.0);
    }

    let n = normalize(in.normal);
    var albedo = in.color.rgb;
    var spec_k = 0.04;
    var shininess = 24.0;
    if kind == 1u {
        spec_k = 0.6;
        shininess = 80.0;
    }
    if kind == 3u {
        let minor = abs(fract(gp - 0.5) - 0.5) / fw;
        let major = abs(fract(gp / 5.0 - 0.5) - 0.5) / (fw / 5.0);
        let grid = f32(g.counts.y);
        let line = (1.0 - min(min(minor.x, minor.y), 1.0)) * 0.05 + (1.0 - min(min(major.x, major.y), 1.0)) * 0.1;
        albedo = vec3<f32>(0.06) + vec3<f32>(line * grid);
    }

    // Hemispherical work light (lux) so geometry stays readable without show lighting.
    var radiance = albedo / PI * g.params.x * (0.6 + 0.4 * n.y);
    // Faint rim from the same house light so silhouettes (truss, fixture bodies) read against the dark.
    if kind != 3u {
        radiance += vec3<f32>(g.params.x / PI * 0.15 * pow(1.0 - max(dot(n, v), 0.0), 3.0));
    }
    let tr = tile_range(in.clip.xy);
    for (var j = 0u; j < g.misc.w + tr.y; j++) {
        let i = tile_light(tr, j);
        let light = lights[i];
        let to_light = light.pos.xyz - in.world;
        let d2 = max(dot(to_light, to_light), 1e-4);
        let l = to_light * inverseSqrt(d2);
        let cos_a = dot(-l, light.dir.xyz);
        if cos_a < light.dir.w {
            continue;
        }
        let ndl = dot(n, l);
        if ndl <= 0.0 {
            continue;
        }
        // Normal offset keeps a surface from shadowing itself at grazing angles.
        let lit = shadow(i, in.world + n * 0.03);
        if lit <= 0.0 {
            continue;
        }
        let lux = light.color.rgb * profile(light, cos_a) * gobo_mask(light, -l) * ndl / d2 * lit;
        let h = normalize(l + v);
        let spec = spec_k * pow(max(dot(n, h), 0.0), shininess) * (shininess + 8.0) / (8.0 * PI);
        radiance += lux * (albedo / PI + spec);
    }
    // Selection tint, expressed relative to exposure so it is visible at any light level.
    radiance += vec3<f32>(1.0, 0.45, 0.1) * (0.25 / g.params.y) * in.material.y;
    return vec4<f32>(radiance * fog, 1.0);
}
