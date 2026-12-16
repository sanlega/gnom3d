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

// G-buffer written by the depth prepass (Realistic mode, see screen_space.wgsl): normal + material
// kind in one target, albedo + roughness in the other. All zero where nothing lit is drawn (emitters).
struct GbufOut {
    @location(0) normal: vec4<f32>, // rgb = normal * 0.5 + 0.5, a = 1 dielectric, 0.5 metal
    @location(1) surface: vec4<f32>, // rgb = albedo, a = roughness
};

@fragment
fn fs_gbuf(in: VsOut) -> GbufOut {
    let kind = u32(in.material.x + 0.5);
    var out: GbufOut;
    out.normal = vec4<f32>(0.0);
    out.surface = vec4<f32>(0.0);
    if kind == 2u {
        return out;
    }
    // Instance.material z / w = roughness / metalness when set; else a glossy floor, shiny metal, matte rest.
    var rough = 0.8;
    var metal = 0.0;
    var albedo = in.color.rgb;
    if kind == 1u {
        rough = 0.35;
        metal = 1.0;
    }
    if kind == 3u {
        rough = 0.3;
        albedo = vec3<f32>(0.06);
    }
    // shortcut: parts carry no roughness yet, so dark horizontal matte surfaces (stage decks) read as
    // glossy; drop this once Instance.material.z is filled from the part's material.
    let n = normalize(in.normal);
    if kind == 0u && n.y > 0.97 && max(albedo.r, max(albedo.g, albedo.b)) < 0.15 {
        rough = 0.3;
    }
    if in.material.z > 0.0 {
        rough = in.material.z;
    }
    if in.material.w > 0.0 {
        metal = in.material.w;
    }
    out.normal = vec4<f32>(n * 0.5 + 0.5, 1.0 - 0.5 * metal);
    out.surface = vec4<f32>(albedo, rough);
    return out;
}

// Work mode: studio shading for editing, no show lights. A fixed key, a camera headlight and a
// sky/ground fill keep every face readable from any angle. Output is divided by the exposure so the
// look does not change when the exposure slider moves.
@fragment
fn fs_work(in: VsOut) -> @location(0) vec4<f32> {
    let kind = u32(in.material.x + 0.5);
    let exposure = g.params.y;
    let sel = vec3<f32>(1.0, 0.45, 0.1) * 0.35 * in.material.y;
    if kind == 2u {
        // Lens / emitter: its colour, bright when lit, a dark glass when off.
        let on = clamp(in.color.a * exposure, 0.0, 1.0);
        return vec4<f32>((in.color.rgb * mix(0.04, 1.2, on) + sel) / exposure, 1.0);
    }
    let n = normalize(in.normal);
    let v = normalize(g.cam_pos.xyz - in.world);
    var albedo = in.color.rgb;
    if kind == 3u {
        let gp = in.world.xz;
        let fw = max(fwidth(gp), vec2<f32>(1e-4));
        let minor = abs(fract(gp - 0.5) - 0.5) / fw;
        let major = abs(fract(gp / 5.0 - 0.5) - 0.5) / (fw / 5.0);
        let line = (1.0 - min(min(minor.x, minor.y), 1.0)) * 0.12 + (1.0 - min(min(major.x, major.y), 1.0)) * 0.25;
        albedo = vec3<f32>(0.10) + vec3<f32>(line * f32(g.counts.y));
    }
    let key = normalize(vec3<f32>(0.45, 0.8, 0.35));
    let sky = mix(vec3<f32>(0.20, 0.19, 0.18), vec3<f32>(0.42, 0.45, 0.50), n.y * 0.5 + 0.5);
    var light = sky + vec3<f32>(0.75, 0.72, 0.68) * max(dot(n, key), 0.0) + vec3<f32>(0.30) * max(dot(n, v), 0.0);
    var spec = 0.0;
    if kind == 1u {
        spec = 0.35 * pow(max(dot(n, normalize(key + v)), 0.0), 40.0);
    }
    let c = albedo * light * 1.15 + vec3<f32>(spec) + sel;
    return vec4<f32>(c / exposure, 1.0);
}

// Work-mode beam: the unit cylinder (y in [-0.5, 0.5], radius 0.5) bent into the light's cone,
// apex at the lens. One instance per show light.
struct BeamOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) t: f32,
    @location(2) edge: f32,
};

@vertex
fn vs_beam(@location(0) pos: vec3<f32>, @location(1) normal: vec3<f32>, @builtin(instance_index) i: u32) -> BeamOut {
    let light = lights[i];
    let a = light.dir.xyz;
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(a.y) > 0.99);
    let u = normalize(cross(up, a));
    let w = cross(a, u);
    let len = clamp(light.pos.w * 0.6, 3.0, 40.0);
    let t = 0.5 - pos.y; // 0 at the lens, 1 at the far end
    let r = tan(min(light.cone.x, 1.2)) * len * t;
    let p = light.pos.xyz + a * (t * len) + (u * pos.x + w * pos.z) * 2.0 * r;
    // Brightness on a log scale of the peak candela: 100 cd barely shows, 1 Mcd is full.
    let peak = max(max(light.color.r, light.color.g), max(light.color.g, light.color.b));
    let level = clamp((log2(max(peak, 1.0)) * 0.30103 - 2.0) / 4.0, 0.0, 1.0);
    let n = normalize(u * normal.x + w * normal.z);
    var out: BeamOut;
    out.clip = g.view_proj * vec4<f32>(p, 1.0);
    out.color = light.color.rgb / max(peak, 1e-6) * level;
    out.t = t;
    // Facing ratio: 1 through the middle of the cone, 0 at its silhouette.
    out.edge = abs(dot(n, normalize(g.cam_pos.xyz - p)));
    return out;
}

@fragment
fn fs_beam(in: BeamOut) -> @location(0) vec4<f32> {
    let fade = (1.0 - in.t) * (1.0 - in.t) * smoothstep(0.0, 0.6, in.edge);
    return vec4<f32>(in.color * fade * 0.06 / g.params.y, 1.0);
}
