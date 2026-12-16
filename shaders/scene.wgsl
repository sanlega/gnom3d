// Forward HDR pass: instanced primitives lit by every active luminaire.

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) m0: vec4<f32>,
    @location(3) m1: vec4<f32>,
    @location(4) m2: vec4<f32>,
    @location(5) m3: vec4<f32>,
    @location(6) color: vec4<f32>,    // rgb albedo or emission colour, a = emitted luminance (cd/m²)
    @location(7) material: vec4<f32>, // x = 0 matte, 1 metal, 2 emissive, 3 floor; y = selection, z = roughness, w = metalness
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

// GGX normal distribution, height-correlated Smith visibility (already divided by 4 n·l n·v) and
// Schlick Fresnel.
fn d_ggx(ndh: f32, a: f32) -> f32 {
    let a2 = a * a;
    let d = ndh * ndh * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}

fn v_smith(ndl: f32, ndv: f32, a: f32) -> f32 {
    let a2 = a * a;
    let gv = ndl * sqrt(ndv * ndv * (1.0 - a2) + a2);
    let gl = ndv * sqrt(ndl * ndl * (1.0 - a2) + a2);
    return 0.5 / max(gv + gl, 1e-5);
}

fn fresnel(f0: vec3<f32>, vdh: f32) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - vdh, 5.0);
}

// Sky/ground radiance (cd/m²) of the ambient fill along `d`; its cosine-weighted mean over the
// hemisphere around up gives the old `ambient × (0.6 + 0.4 n.y)` lux.
fn ambient_radiance(d: vec3<f32>) -> f32 {
    return g.params.x / PI * (0.6 + 0.4 * d.y);
}

// Split-sum environment BRDF scale and bias (Karis, mobile approximation).
fn env_brdf(f0: vec3<f32>, rough: f32, ndv: f32) -> vec3<f32> {
    let r = rough * vec4<f32>(-1.0, -0.0275, -0.572, 0.022) + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let a004 = min(r.x * r.x, exp2(-9.28 * ndv)) * r.x + r.y;
    let ab = vec2<f32>(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + vec3<f32>(ab.y);
}

// Radiance leaving a point towards `v` from rectangular emitter `s` (uniform radiance): exact
// Lambert irradiance of the rectangle (Arvo) for the diffuse part, representative point on the
// rectangle for the specular lobe. shortcut: no horizon clipping or shadow; upgrade with LTC.
fn screen_light(s: u32, p: vec3<f32>, n: vec3<f32>, v: vec3<f32>, diffuse: vec3<f32>, f0: vec3<f32>, rough: f32) -> vec3<f32> {
    let c0 = g.screens[s * 4u];
    let c1 = g.screens[s * 4u + 1u];
    let sn = g.screens[s * 4u + 2u].xyz;
    let le = g.screens[s * 4u + 3u].rgb;
    if dot(p - c0.xyz, sn) <= 0.0 {
        return vec3<f32>(0.0);
    }
    let ax = c1.xyz * c0.w;
    let ay = cross(sn, c1.xyz) * c1.w;
    var q = array<vec3<f32>, 4>(
        normalize(c0.xyz - ax - ay - p),
        normalize(c0.xyz + ax - ay - p),
        normalize(c0.xyz + ax + ay - p),
        normalize(c0.xyz - ax + ay - p),
    );
    var e = 0.0;
    for (var k = 0u; k < 4u; k++) {
        let a = q[k];
        let b = q[(k + 1u) % 4u];
        let cr = cross(a, b);
        let len = length(cr);
        if len > 1e-6 {
            e += acos(clamp(dot(a, b), -1.0, 1.0)) * dot(cr / len, n);
        }
    }
    let irradiance = max(e, 0.0) * 0.5; // times the radiance below
    // Specular: the point of the rectangle nearest the mirror ray.
    let r = reflect(-v, n);
    let denom = dot(r, sn);
    var hit = c0.xyz;
    if abs(denom) > 1e-5 {
        hit = p + r * max(dot(c0.xyz - p, sn) / denom, 0.0);
    }
    let rel = hit - c0.xyz;
    let hp = c0.xyz + ax * clamp(dot(rel, c1.xyz) / max(c0.w, 1e-4), -1.0, 1.0) + ay * clamp(dot(rel, cross(sn, c1.xyz)) / max(c1.w, 1e-4), -1.0, 1.0);
    let to = hp - p;
    let dist = max(length(to), 1e-3);
    let l = to / dist;
    let ndl = max(dot(n, l), 0.0);
    let ndv = max(dot(n, v), 1e-3);
    let h = normalize(l + v);
    let a = max(rough * rough, 0.03);
    // Widen the lobe by the emitter's angular size and renormalise its energy (Karis).
    let ap = clamp(a + min(c0.w, c1.w) / (2.0 * dist), 0.0, 1.0);
    let norm = (a / ap) * (a / ap);
    let spec = fresnel(f0, max(dot(v, h), 0.0)) * d_ggx(max(dot(n, h), 0.0), ap) * norm * v_smith(ndl, ndv, ap) * ndl
        * min(4.0 * c0.w * c1.w * max(dot(-l, sn), 0.0) / (dist * dist), 2.0 * PI);
    return le * (diffuse / PI * irradiance + spec);
}

// shortcut: parts carry no roughness yet, so dark horizontal matte surfaces (stage decks) read as
// glossy, in the lighting and the reflections alike; drop this once Instance.material.z is filled
// from the part's material.
fn deck_roughness(kind: u32, n: vec3<f32>, albedo: vec3<f32>, rough: f32) -> f32 {
    if kind == 0u && n.y > 0.97 && max(albedo.r, max(albedo.g, albedo.b)) < 0.15 {
        return 0.3;
    }
    return rough;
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
    let rough = deck_roughness(kind, n, albedo, clamp(in.material.z, 0.05, 1.0));
    let metal = in.material.w;
    if kind == 3u {
        let minor = abs(fract(gp - 0.5) - 0.5) / fw;
        let major = abs(fract(gp / 5.0 - 0.5) - 0.5) / (fw / 5.0);
        let grid = f32(g.counts.y);
        let line = (1.0 - min(min(minor.x, minor.y), 1.0)) * 0.05 + (1.0 - min(min(major.x, major.y), 1.0)) * 0.1;
        albedo = vec3<f32>(0.06) + vec3<f32>(line * grid);
    }
    let f0 = mix(vec3<f32>(0.04), albedo, metal);
    let diffuse = albedo * (1.0 - metal);
    let a = max(rough * rough, 0.03);
    let ndv = max(dot(n, v), 1e-3);

    // Ambient: cosine-weighted sky/ground irradiance for the diffuse part, and the split-sum
    // specular of the same sky along the (roughness-flattened) reflection so metals do not go black.
    let spec_dir = normalize(mix(reflect(-v, n), n, rough * rough));
    var radiance = diffuse / PI * g.params.x * (0.6 + 0.4 * n.y) * (1.0 - env_brdf(f0, rough, ndv));
    radiance += env_brdf(f0, rough, ndv) * ambient_radiance(spec_dir);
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
        let lit = shadow_surface(i, in.world, n, ndl, in.clip.xy);
        if lit <= 0.0 {
            continue;
        }
        let lux = light.color.rgb * profile(light, cos_a) * gobo_mask(light, -l) * ndl / d2 * lit;
        let h = normalize(l + v);
        let vdh = max(dot(v, h), 0.0);
        let fr = fresnel(f0, vdh);
        let spec = fr * d_ggx(max(dot(n, h), 0.0), a) * v_smith(ndl, ndv, a);
        radiance += lux * (diffuse / PI * (vec3<f32>(1.0) - fr) + spec);
    }
    for (var s = 0u; s < g.screen_count.x; s++) {
        radiance += screen_light(s, in.world + n * 0.02, n, v, diffuse, f0, rough);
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
    if in.material.z > 0.0 {
        rough = in.material.z;
    }
    let n = normalize(in.normal);
    rough = deck_roughness(kind, n, albedo, rough);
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

// ---- Extra render modes (fs_lux, fs_clay, fs_beams_only, fs_wire_fill, fs_wire) ----

// Irradiance-style sum over the show lights at `world` with unit normal `n`: Σ I·cosθ/d² × gobo ×
// shadow, per colour channel (rgb = colour × candela, so its luminance is lux).
fn show_illuminance(world: vec3<f32>, n: vec3<f32>, frag: vec2<f32>) -> vec3<f32> {
    var e = vec3<f32>(0.0);
    let tr = tile_range(frag);
    for (var j = 0u; j < g.misc.w + tr.y; j++) {
        let i = tile_light(tr, j);
        let light = lights[i];
        let to_light = light.pos.xyz - world;
        let d2 = max(dot(to_light, to_light), 1e-4);
        let l = to_light * inverseSqrt(d2);
        if dot(-l, light.dir.xyz) < light.dir.w {
            continue;
        }
        let ndl = dot(n, l);
        if ndl <= 0.0 {
            continue;
        }
        let lit = shadow_surface(i, world, n, ndl, frag);
        if lit <= 0.0 {
            continue;
        }
        e += light.color.rgb * profile(light, dot(-l, light.dir.xyz)) * gobo_mask(light, -l) * ndl / d2 * lit;
    }
    return e;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

// False-colour ramp for lux, log-interpolated between fixed stops. Keep in sync with LUX_STOPS in
// the renderer (the desktop legend draws the same stops). Below 10 lx it fades to black.
fn lux_colour(lux: f32) -> vec3<f32> {
    var stops = array<f32, 8>(10.0, 50.0, 100.0, 300.0, 500.0, 1000.0, 3000.0, 10000.0);
    var cols = array<vec3<f32>, 8>(
        vec3<f32>(40.0, 20.0, 110.0), vec3<f32>(30.0, 80.0, 200.0), vec3<f32>(20.0, 170.0, 210.0),
        vec3<f32>(40.0, 190.0, 90.0), vec3<f32>(170.0, 210.0, 40.0), vec3<f32>(250.0, 200.0, 30.0),
        vec3<f32>(240.0, 110.0, 30.0), vec3<f32>(230.0, 30.0, 50.0),
    );
    var c = cols[0] * clamp(lux / 10.0, 0.0, 1.0);
    for (var k = 1u; k < 8u; k++) {
        if lux >= stops[k] {
            c = cols[k];
        } else if lux >= stops[k - 1u] {
            c = mix(cols[k - 1u], cols[k], log2(lux / stops[k - 1u]) / log2(stops[k] / stops[k - 1u]));
            break;
        }
    }
    return srgb_to_linear(c / 255.0);
}

// Lux map: illuminance on each surface from the show lights only, shadows included. The colour is
// the final display value (the tonemap is bypassed), so it does not move with exposure.
@fragment
fn fs_lux(in: VsOut) -> @location(0) vec4<f32> {
    let e = show_illuminance(in.world, normalize(in.normal), in.clip.xy);
    return vec4<f32>(lux_colour(dot(e, vec3<f32>(0.2126, 0.7152, 0.0722))), 1.0);
}

// Clay: show lighting and shadows on a neutral grey matte for every surface, no haze.
@fragment
fn fs_clay(in: VsOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);
    let e = show_illuminance(in.world, n, in.clip.xy) + vec3<f32>(g.params.x * (0.6 + 0.4 * n.y));
    return vec4<f32>(vec3<f32>(0.5) / PI * e, 1.0);
}

// Beams only: lenses and emitters are drawn; every other surface was in the depth prepass (so it
// still hides and ends beams) but leaves black.
@fragment
fn fs_beams_only(in: VsOut) -> @location(0) vec4<f32> {
    if u32(in.material.x + 0.5) != 2u {
        discard;
    }
    return vec4<f32>(in.color.rgb * in.color.a, 1.0);
}

// Wireframe: a dark fill hides the lines behind it, then `fs_wire` draws the edges over it. Both
// are in work-mode units (divided by exposure).
@fragment
fn fs_wire_fill(in: VsOut) -> @location(0) vec4<f32> {
    let facing = max(dot(normalize(in.normal), normalize(g.cam_pos.xyz - in.world)), 0.0);
    return vec4<f32>(vec3<f32>(0.035 + 0.05 * facing) / g.params.y, 1.0);
}

@fragment
fn fs_wire(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(vec3<f32>(0.55, 0.8, 1.0) * 0.8 / g.params.y, 1.0);
}
