//! Procedural geometry of scene objects as instanced primitives, articulated fixture
//! kinematics (pan → yoke, tilt → head) and ray picking. Used by the renderer and the editor.

use glam::{Mat4, Quat, Vec3};

use crate::families::{self, Family};
use crate::fixtures::{self, Body, ColorSystem, EmitterLayout, Emitters, FixtureType};
use crate::photometry;
use crate::scene::{ObjectId, ObjectKind, Scene, SceneObject};

/// Unit primitives: cube spans [-0.5, 0.5]³; cylinder has radius 0.5 and height 1 along Y.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Primitive {
    Cube,
    Cylinder,
    /// Bounding box of an imported model; the renderer draws the model's own mesh instead.
    Model,
    /// Bounding box of a family model mesh (`families::mesh`); the renderer draws the mesh with
    /// `mesh_frame`.
    Mesh(u32),
}

/// The frame a `Primitive::Mesh` part's mesh is drawn in (its matrix is the mesh's bounding box in
/// that frame, for picking and plots).
pub fn mesh_frame(p: &Part) -> Mat4 {
    match p.primitive {
        Primitive::Mesh(i) => {
            let m = families::mesh(i);
            p.matrix * box_at((m.min + m.max) / 2.0, (m.max - m.min).max(Vec3::splat(1e-4))).inverse()
        }
        _ => p.matrix,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Matte,
    Metal,
    /// `Part::emission` is the luminance (cd/m²) of the surface for unit `color`.
    Emissive,
}

#[derive(Clone, Copy, Debug)]
pub struct Part {
    pub primitive: Primitive,
    pub matrix: Mat4,
    pub color: Vec3,
    pub surface: Surface,
    pub emission: f32,
}

const BODY: Vec3 = Vec3::new(0.035, 0.035, 0.038);
const DECK: Vec3 = Vec3::new(0.09, 0.085, 0.08);
const ALU: Vec3 = Vec3::new(0.62, 0.63, 0.65);
const SKIN: Vec3 = Vec3::new(0.35, 0.24, 0.18);

/// Most people one audience object may hold (two draw instances each).
pub const MAX_AUDIENCE: usize = 2000;

/// Columns and rows of an audience area.
pub fn audience_grid(width: f32, depth: f32, spacing: f32) -> (u32, u32) {
    let n = |len: f32| if len.is_finite() && spacing > 0.0 { (len / spacing).floor().clamp(1.0, 10_000.0) as u32 } else { 1 };
    (n(width), n(depth))
}

/// How many people an audience area holds.
pub fn audience_size(width: f32, depth: f32, spacing: f32) -> usize {
    let (c, r) = audience_grid(width, depth, spacing);
    c as usize * r as usize
}

fn box_at(center: Vec3, size: Vec3) -> Mat4 {
    Mat4::from_scale_rotation_translation(size, Quat::IDENTITY, center)
}

/// Where a fixture drawn with its family model puts each part.
struct FamilyFrames {
    /// Pieces with the (scaled) frame they are drawn in.
    parts: Vec<(&'static [families::Piece], Mat4)>,
    /// Unscaled frame of the emitter face and the face (min, max) at this fixture's size.
    emitter: (Mat4, Vec3, Vec3),
}

/// Stretches `fam` to the size of `t` (its body) and poses it with the fixture's pan and tilt.
fn family_frames(obj: &SceneObject, world: Mat4, t: &FixtureType, fam: &'static Family) -> FamilyFrames {
    let (lo, hi) = fam.emitter;
    match (&fam.moving, t.body) {
        (Some(mv), Body::MovingHead { base, head_radius, head_length }) => {
            let (pan, tilt) = obj.fixture().map(|f| (f.state.pan_deg, f.state.tilt_deg)).unwrap_or_default();
            // A head wider than long (moving bar) takes its length along X, and the yoke spans it.
            let (head_scale, yoke_scale) = if mv.head_size.x > mv.head_size.y {
                let k = 2.0 * head_radius / mv.head_size.z;
                let s = Vec3::new(head_length / mv.head_size.x, k, k);
                (s, s)
            } else {
                let k = 2.0 * head_radius / mv.head_size.x;
                (Vec3::new(k, head_length / mv.head_size.y, k), Vec3::splat(k))
            };
            let yoke = world * Mat4::from_translation(Vec3::Y * base[1]) * Mat4::from_rotation_y(pan.to_radians());
            let head = yoke * Mat4::from_translation(mv.head_at * yoke_scale.y) * Mat4::from_rotation_x(tilt.to_radians());
            FamilyFrames {
                parts: vec![
                    (&fam.base, world * Mat4::from_scale(Vec3::from(base) / fam.base_size)),
                    (&mv.yoke, yoke * Mat4::from_scale(yoke_scale)),
                    (&mv.head, head * Mat4::from_scale(head_scale)),
                ],
                emitter: (head, lo * head_scale, hi * head_scale),
            }
        }
        _ => {
            let size = match t.body {
                Body::Can { radius, length } => Vec3::new(2.0 * radius, length, 2.0 * radius),
                Body::Bar { length, width, height, .. } => Vec3::new(length, height, width),
                Body::MovingHead { base, .. } => Vec3::from(base),
            };
            let scale = size / fam.base_size;
            FamilyFrames { parts: vec![(&fam.base, world * Mat4::from_scale(scale))], emitter: (world, lo * scale, hi * scale) }
        }
    }
}

/// The family model of a fixture type, when it has one that is bundled.
fn family_of(t: &FixtureType) -> Option<&'static Family> {
    families::get(t.family.as_deref()?)
}

/// Visible LED cells of a type: its own, or one per pixel of an LED bar.
fn emitters_of(t: &FixtureType) -> Option<Emitters> {
    t.emitters.or(match t.body {
        // One cell is a whole lit face, not a single LED.
        Body::Bar { cells, .. } if cells > 1 => {
            Some(Emitters { count: cells.clamp(1, u32::from(fixtures::MAX_EMITTERS)) as u16, layout: EmitterLayout::Line })
        }
        _ => None,
    })
}

/// The bounding-box part of a model mesh drawn in `frame`.
fn mesh_part(mesh: u32, frame: Mat4, color: Vec3, surface: Surface, emission: f32) -> Part {
    let m = families::mesh(mesh);
    let bbox = box_at((m.min + m.max) / 2.0, (m.max - m.min).max(Vec3::splat(1e-4)));
    Part { primitive: Primitive::Mesh(mesh), matrix: frame * bbox, color, surface, emission }
}

struct Head {
    /// Frame of the yoke (after pan) and of the head (after tilt), in world space.
    yoke: Mat4,
    head: Mat4,
}

fn moving_head_frames(obj: &SceneObject, world: Mat4, base: [f32; 3], head_radius: f32) -> Head {
    let (pan, tilt) = obj.fixture().map(|f| (f.state.pan_deg, f.state.tilt_deg)).unwrap_or_default();
    let pivot = head_radius + 0.08;
    let yoke = world * Mat4::from_translation(Vec3::Y * base[1]) * Mat4::from_rotation_y(pan.to_radians());
    let head = yoke * Mat4::from_translation(Vec3::Y * pivot) * Mat4::from_rotation_x(tilt.to_radians());
    Head { yoke, head }
}

#[derive(Clone, Copy, Debug)]
pub struct Beam {
    pub origin: Vec3,
    pub direction: Vec3,
}

/// World-space beam origin and direction of a fixture placed at `world` (beam leaves along local +Y at rest).
pub fn fixture_beam_at(obj: &SceneObject, world: Mat4) -> Option<Beam> {
    let f = obj.fixture()?;
    let t = fixtures::find(&f.type_id)?;
    if let Some(fam) = family_of(t) {
        let (frame, lo, hi) = family_frames(obj, world, t, fam).emitter;
        let center = Vec3::new((lo.x + hi.x) / 2.0, hi.y + 0.005, (lo.z + hi.z) / 2.0);
        return Some(Beam { origin: frame.transform_point3(center), direction: frame.transform_vector3(Vec3::Y).normalize() });
    }
    let (frame, front) = match t.body {
        Body::MovingHead { base, head_radius, head_length } => {
            let h = moving_head_frames(obj, world, base, head_radius);
            (h.head, head_length / 2.0)
        }
        Body::Can { length, .. } => (world, length),
        Body::Bar { height, .. } => (world, height),
    };
    Some(Beam { origin: frame.transform_point3(Vec3::Y * (front + 0.005)), direction: frame.transform_vector3(Vec3::Y).normalize() })
}

/// World-space beam origin and direction of a fixture in `scene` (resolves parenting).
pub fn fixture_beam(scene: &Scene, obj: &SceneObject) -> Option<Beam> {
    let world = scene.world_transform(obj.id).unwrap_or(obj.transform).matrix();
    fixture_beam_at(obj, world)
}

/// Append the world-space parts of `obj` (`scene` supplies model assets and resolves parenting).
pub fn parts(scene: &Scene, obj: &SceneObject, out: &mut Vec<Part>) {
    let world = scene.world_transform(obj.id).unwrap_or(obj.transform).matrix();
    parts_at(scene, obj, world, out);
}

/// Append the world-space parts of `obj` using a precomputed world matrix `m`.
pub fn parts_at(scene: &Scene, obj: &SceneObject, m: Mat4, out: &mut Vec<Part>) {
    let mut push = |primitive, matrix, color, surface, emission| out.push(Part { primitive, matrix, color, surface, emission });
    match &obj.kind {
        ObjectKind::Stage { width, depth, height } => {
            push(Primitive::Cube, m * box_at(Vec3::Y * height / 2.0, Vec3::new(*width, *height, *depth)), DECK, Surface::Matte, 0.0);
        }
        ObjectKind::Steps { width, count, step_depth: d, step_height: h } => {
            for i in 0..*count {
                let top = h * (i + 1) as f32;
                let centre = Vec3::new(0.0, top / 2.0, -d * (i as f32 + 0.5));
                push(Primitive::Cube, m * box_at(centre, Vec3::new(*width, top, *d)), DECK, Surface::Matte, 0.0);
            }
        }
        ObjectKind::Block { size, color } => {
            push(Primitive::Cube, m * box_at(Vec3::ZERO, *size), Vec3::from(*color), Surface::Matte, 0.0);
        }
        ObjectKind::Audience { width, depth, spacing } => {
            let (cols, rows) = audience_grid(*width, *depth, *spacing);
            for r in 0..rows {
                for c in 0..cols {
                    // Deterministic jitter, height and clothing per person (splitmix-style hash).
                    let mut h = (r as u64) << 32 | c as u64;
                    h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                    h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                    let u = |k: u32| ((h >> (k * 8)) & 0xff) as f32 / 255.0;
                    let x = -width / 2.0 + (c as f32 + 0.5 + (u(0) - 0.5) * 0.5) * width / cols as f32;
                    let z = -depth / 2.0 + (r as f32 + 0.5 + (u(1) - 0.5) * 0.5) * depth / rows as f32;
                    let tall = 1.55 + 0.3 * u(2);
                    let body = tall - 0.24;
                    let cloth = Vec3::new(0.08 + 0.2 * u(3), 0.08 + 0.15 * u(4), 0.1 + 0.2 * u(5));
                    push(
                        Primitive::Cylinder,
                        m * Mat4::from_translation(Vec3::new(x, body / 2.0, z)) * Mat4::from_scale(Vec3::new(0.42, body, 0.28)),
                        cloth,
                        Surface::Matte,
                        0.0,
                    );
                    push(Primitive::Cube, m * box_at(Vec3::new(x, body + 0.12, z), Vec3::splat(0.2)), SKIN, Surface::Matte, 0.0);
                }
            }
        }
        ObjectKind::Model { asset, color } => {
            if let Some(a) = scene.assets.get(asset) {
                let size = (a.max - a.min).max(Vec3::splat(1e-3));
                push(Primitive::Model, m * box_at((a.min + a.max) / 2.0, size), Vec3::from(*color), Surface::Matte, 0.0);
            }
        }
        // Drawn by the renderer's volume pass, not as surfaces.
        ObjectKind::HazeVolume { .. } => {}
        ObjectKind::HazeMachine { .. } => {
            push(Primitive::Cube, m * box_at(Vec3::new(0.0, 0.15, 0.0), Vec3::new(0.45, 0.3, 0.6)), BODY, Surface::Matte, 0.0);
            let nozzle = Mat4::from_translation(Vec3::new(0.0, 0.18, 0.33))
                * Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
                * Mat4::from_scale(Vec3::new(0.08, 0.08, 0.08));
            push(Primitive::Cylinder, m * nozzle, Vec3::splat(0.25), Surface::Metal, 0.0);
        }
        ObjectKind::Camera { .. } => {
            let body = Vec3::new(0.12, 0.14, 0.22);
            push(Primitive::Cube, m * box_at(Vec3::Z * 0.16, body), Vec3::new(0.15, 0.15, 0.17), Surface::Metal, 0.0);
            let lens = Mat4::from_translation(Vec3::Z * 0.02)
                * Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
                * Mat4::from_scale(Vec3::new(0.08, 0.08, 0.08));
            push(Primitive::Cylinder, m * lens, Vec3::new(0.1, 0.5, 0.9), Surface::Metal, 0.0);
        }
        ObjectKind::LedScreen { width, height, .. } => {
            // Thin dark matte cabinet sitting behind z = 0; the renderer draws the emissive
            // textured LED face just in front of it at z = +0.003 facing +Z.
            push(Primitive::Cube, m * box_at(Vec3::new(0.0, 0.0, -0.05), Vec3::new(*width, *height, 0.10)), BODY, Surface::Matte, 0.0);
        }
        ObjectKind::Truss { length } => {
            let (l, h) = (*length, 0.125); // chord centres at ±125 mm, 48 mm tube
            let along_x = Mat4::from_rotation_z(std::f32::consts::FRAC_PI_2);
            for (y, z) in [(h, h), (h, -h), (-h, h), (-h, -h)] {
                let chord = Mat4::from_translation(Vec3::new(0.0, y, z)) * along_x * Mat4::from_scale(Vec3::new(0.048, l, 0.048));
                push(Primitive::Cylinder, m * chord, ALU, Surface::Metal, 0.0);
            }
            // Zig-zag diagonals on the four faces, ~one bay every 0.5 m.
            let bays = (l / 0.5).round().max(1.0) as i32;
            let bay = l / bays as f32;
            let diag_len = (bay * bay + 4.0 * h * h).sqrt();
            let angle = (bay / (2.0 * h)).atan();
            for i in 0..bays {
                let x = -l / 2.0 + (i as f32 + 0.5) * bay;
                let s = if i % 2 == 0 { 1.0 } else { -1.0 };
                let scale = Mat4::from_scale(Vec3::new(0.02, diag_len, 0.02));
                for side in [-h, h] {
                    // vertical faces (z = ±h): rotate around Z
                    let v = Mat4::from_translation(Vec3::new(x, 0.0, side)) * Mat4::from_rotation_z(s * angle) * scale;
                    // horizontal faces (y = ±h): lie along X/Z
                    let hz = Mat4::from_translation(Vec3::new(x, side, 0.0))
                        * Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
                        * Mat4::from_rotation_z(s * angle)
                        * scale;
                    push(Primitive::Cylinder, m * v, ALU, Surface::Metal, 0.0);
                    push(Primitive::Cylinder, m * hz, ALU, Surface::Metal, 0.0);
                }
            }
        }
        ObjectKind::TrussCorner => {
            // The twelve edges of the box: the four chords along each axis, with the truss's tube.
            let (h, l) = (0.125, crate::scene::TRUSS_CORNER_SIZE);
            let axes =
                [Mat4::from_rotation_z(std::f32::consts::FRAC_PI_2), Mat4::IDENTITY, Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)];
            for (axis, turn) in axes.iter().enumerate() {
                for (a, b) in [(h, h), (h, -h), (-h, h), (-h, -h)] {
                    let mut offset = Vec3::ZERO;
                    offset[(axis + 1) % 3] = a;
                    offset[(axis + 2) % 3] = b;
                    let edge = Mat4::from_translation(offset) * *turn * Mat4::from_scale(Vec3::new(0.048, l, 0.048));
                    push(Primitive::Cylinder, m * edge, ALU, Surface::Metal, 0.0);
                }
            }
        }
        ObjectKind::Fixture(f) => {
            let Some(t) = fixtures::find(&f.type_id) else { return };
            let light = match t.color {
                ColorSystem::FixedCct { kelvin } => Vec3::from(photometry::cct_to_rgb(kelvin)),
                _ => Vec3::from(f.state.color),
            };
            let on = if f.state.shutter_open { f.state.dimmer } else { 0.0 };
            let cd = photometry::peak_candela(t.luminous_flux_lm, f.state.zoom_deg) * on;
            if let Some(fam) = family_of(t) {
                let frames = family_frames(obj, m, t, fam);
                for (list, frame) in &frames.parts {
                    for p in *list {
                        out.push(mesh_part(p.mesh, *frame, p.color, if p.metal { Surface::Metal } else { Surface::Matte }, 0.0));
                    }
                }
                let (ef, lo, hi) = frames.emitter;
                let (w, d) = (hi.x - lo.x, hi.z - lo.z);
                let center = Vec3::new((lo.x + hi.x) / 2.0, hi.y + 0.002, (lo.z + hi.z) / 2.0);
                let em = emitters_of(t);
                let cells = families::cell_layout(em.map(|e| e.layout), em.map_or(1, |e| e.count), w, d);
                let pixels = &f.state.cell_colors;
                if em.is_none() && !fam.round {
                    // One rectangular face (panels, strobes): light it whole.
                    let face = ef * box_at(center, Vec3::new(w * 0.94, 0.004, d * 0.94));
                    out.push(Part {
                        primitive: Primitive::Cube,
                        matrix: face,
                        color: light,
                        surface: Surface::Emissive,
                        emission: cd / (w * d * 0.88).max(1e-4),
                    });
                } else {
                    let area: f32 = cells.iter().map(|(_, size)| std::f32::consts::FRAC_PI_4 * size * size).sum::<f32>().max(1e-5);
                    for (i, (c, size)) in cells.iter().enumerate() {
                        let color = if pixels.is_empty() {
                            light
                        } else {
                            pixels.get(i * pixels.len() / cells.len()).map_or(Vec3::ZERO, |&rgb| Vec3::from(rgb))
                        };
                        let cell = ef * box_at(center + Vec3::new(c.x, 0.0, c.y), Vec3::new(*size, 0.004, *size));
                        out.push(Part {
                            primitive: Primitive::Cylinder,
                            matrix: cell,
                            color,
                            surface: Surface::Emissive,
                            emission: cd / area,
                        });
                    }
                }
                return;
            }
            match t.body {
                Body::MovingHead { base, head_radius: r, head_length: hl } => {
                    let h = moving_head_frames(obj, m, base, r);
                    push(Primitive::Cube, m * box_at(Vec3::Y * base[1] / 2.0, Vec3::from(base)), BODY, Surface::Matte, 0.0);
                    let pivot = r + 0.08;
                    for side in [-1.0, 1.0] {
                        let arm = box_at(Vec3::new(side * (r + 0.04), (pivot + 0.05) / 2.0, 0.0), Vec3::new(0.04, pivot + 0.05, 0.1));
                        push(Primitive::Cube, h.yoke * arm, BODY, Surface::Matte, 0.0);
                    }
                    push(Primitive::Cube, h.yoke * box_at(Vec3::Y * 0.02, Vec3::new(2.0 * r + 0.12, 0.04, 0.1)), BODY, Surface::Matte, 0.0);
                    push(Primitive::Cylinder, h.head * Mat4::from_scale(Vec3::new(2.0 * r, hl, 2.0 * r)), BODY, Surface::Matte, 0.0);
                    let lens_r = 0.85 * r;
                    let lens = Mat4::from_translation(Vec3::Y * hl / 2.0) * Mat4::from_scale(Vec3::new(2.0 * lens_r, 0.01, 2.0 * lens_r));
                    let area = std::f32::consts::PI * lens_r * lens_r;
                    push(Primitive::Cylinder, h.head * lens, light, Surface::Emissive, cd / area);
                }
                Body::Can { radius, length } => {
                    push(
                        Primitive::Cylinder,
                        m * box_at(Vec3::Y * length / 2.0, Vec3::new(2.0 * radius, length, 2.0 * radius)),
                        BODY,
                        Surface::Matte,
                        0.0,
                    );
                    let lr = 0.9 * radius;
                    let lens = box_at(Vec3::Y * length, Vec3::new(2.0 * lr, 0.01, 2.0 * lr));
                    push(Primitive::Cylinder, m * lens, light, Surface::Emissive, cd / (std::f32::consts::PI * lr * lr));
                }
                Body::Bar { length, width, height, cells } => {
                    let cells = cells.max(1);
                    push(Primitive::Cube, m * box_at(Vec3::Y * height / 2.0, Vec3::new(length, height, width)), BODY, Surface::Matte, 0.0);
                    let cell = length / cells as f32;
                    let area = cell * 0.8 * width * 0.7 * cells as f32;
                    let pixel_mode = !f.state.cell_colors.is_empty();
                    for i in 0..cells {
                        let x = -length / 2.0 + (i as f32 + 0.5) * cell;
                        let c = box_at(Vec3::new(x, height, 0.0), Vec3::new(cell * 0.8, 0.01, width * 0.7));
                        let cell_color =
                            if pixel_mode { f.state.cell_colors.get(i as usize).map_or(Vec3::ZERO, |&rgb| Vec3::from(rgb)) } else { light };
                        push(Primitive::Cube, m * c, cell_color, Surface::Emissive, cd / area);
                    }
                }
            }
        }
    }
}

/// Nearest visible object hit by the ray (origin, unit direction), with hit distance.
pub fn pick(scene: &Scene, origin: Vec3, dir: Vec3) -> Option<(ObjectId, f32)> {
    let worlds = scene.world_transforms();
    let mut best: Option<(ObjectId, f32)> = None;
    let mut buf = Vec::new();
    for o in scene.objects.iter().filter(|o| o.visible) {
        buf.clear();
        let m = worlds.get(&o.id).copied().unwrap_or(o.transform).matrix();
        parts_at(scene, o, m, &mut buf);
        for p in &buf {
            if let Some(t) = ray_unit_box(p.matrix, origin, dir)
                && best.is_none_or(|(_, b)| t < b)
            {
                best = Some((o.id, t));
            }
        }
    }
    best
}

/// Parameter `s` of the point on the line `axis_o + s·axis_d` closest to the ray. Used by the
/// translate gizmo. None when the ray is (nearly) parallel to the axis.
pub fn closest_on_axis(ray_o: Vec3, ray_d: Vec3, axis_o: Vec3, axis_d: Vec3) -> Option<f32> {
    let w = axis_o - ray_o;
    let (a, b, c) = (axis_d.dot(axis_d), axis_d.dot(ray_d), ray_d.dot(ray_d));
    let (d, e) = (axis_d.dot(w), ray_d.dot(w));
    let denom = a * c - b * b;
    (denom.abs() > 1e-6).then(|| (b * e - c * d) / denom)
}

/// Visible, unlocked objects whose world origin projects inside the NDC rectangle (box selection).
pub fn select_in_rect(scene: &Scene, view_proj: Mat4, min: glam::Vec2, max: glam::Vec2) -> Vec<ObjectId> {
    let worlds = scene.world_transforms();
    scene
        .objects
        .iter()
        .filter(|o| o.visible && !o.locked)
        .filter(|o| {
            let pos = worlds.get(&o.id).copied().unwrap_or(o.transform).position;
            let c = view_proj * pos.extend(1.0);
            if c.w <= 0.0 {
                return false;
            }
            let p = c.truncate() / c.w;
            p.x >= min.x && p.x <= max.x && p.y >= min.y && p.y <= max.y && (0.0..=1.0).contains(&p.z)
        })
        .map(|o| o.id)
        .collect()
}

/// Ray vs the unit box transformed by `m` (cylinders are approximated by their box).
fn ray_unit_box(m: Mat4, origin: Vec3, dir: Vec3) -> Option<f32> {
    if m.determinant().abs() < 1e-12 {
        return None;
    }
    let inv = m.inverse();
    let o = inv.transform_point3(origin);
    let d = inv.transform_vector3(dir);
    let (mut t0, mut t1) = (f32::NEG_INFINITY, f32::INFINITY);
    for a in 0..3 {
        if d[a].abs() < 1e-9 {
            if o[a].abs() > 0.5 {
                return None;
            }
            continue;
        }
        let (n, f) = ((-0.5 - o[a]) / d[a], (0.5 - o[a]) / d[a]);
        t0 = t0.max(n.min(f));
        t1 = t1.min(n.max(f));
    }
    // `d` is not unit length in local space, but t is the same parameter along the world ray.
    (t1 >= t0.max(0.0)).then_some(t0.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Fixture, FixtureState, Transform};

    fn spot(pan: f32, tilt: f32) -> SceneObject {
        let mut o = SceneObject::new(
            "s",
            Transform::default(),
            ObjectKind::Fixture(Fixture {
                type_id: "generic.spot".into(),
                mode: 0,
                patch: None,
                state: FixtureState { pan_deg: pan, tilt_deg: tilt, ..Default::default() },
            }),
        );
        o.id = crate::ObjectId(1);
        o
    }

    #[test]
    fn audience_fills_its_area_and_is_bounded() {
        let crowd = SceneObject::new("Público", Transform::default(), ObjectKind::Audience { width: 4.0, depth: 2.0, spacing: 1.0 });
        let mut parts = Vec::new();
        parts_at(&Scene::default(), &crowd, Mat4::IDENTITY, &mut parts);
        assert_eq!(parts.len(), 2 * 8, "4 × 2 people, body and head each");
        for p in &parts {
            let c = p.matrix.w_axis.truncate();
            assert!(c.x.abs() < 2.0 && c.z.abs() < 1.0 && c.y > 0.0 && c.y < 2.0, "person outside its area: {c}");
        }
        // Commands refuse areas past the limit and silly spacings.
        let mut doc = crate::Document::new(Scene::default());
        let insert = |kind| crate::Command::Insert { object: SceneObject::new("p", Transform::default(), kind), index: None };
        assert!(doc.execute(insert(ObjectKind::Audience { width: 40.0, depth: 30.0, spacing: 0.8 })).is_ok(), "1850 people fit");
        assert!(doc.execute(insert(ObjectKind::Audience { width: 100.0, depth: 100.0, spacing: 0.5 })).is_err(), "40 000 do not");
        assert!(doc.execute(insert(ObjectKind::Audience { width: 4.0, depth: 4.0, spacing: 0.1 })).is_err(), "spacing too small");
    }

    #[test]
    fn pan_and_tilt_aim_the_beam() {
        let empty = Scene::default();
        assert!(fixture_beam(&empty, &spot(0.0, 0.0)).unwrap().direction.abs_diff_eq(Vec3::Y, 1e-5));
        // tilt +90° about X turns +Y towards +Z; pan +90° about Y turns +Z towards +X
        assert!(fixture_beam(&empty, &spot(0.0, 90.0)).unwrap().direction.abs_diff_eq(Vec3::Z, 1e-5));
        assert!(fixture_beam(&empty, &spot(90.0, 90.0)).unwrap().direction.abs_diff_eq(Vec3::X, 1e-5));
        // hung upside down, beam points at the floor
        let mut hung = spot(0.0, 0.0);
        hung.transform.rotation_deg.x = 180.0;
        assert!(fixture_beam(&empty, &hung).unwrap().direction.abs_diff_eq(-Vec3::Y, 1e-5));
    }

    #[test]
    fn axis_drag_and_box_selection() {
        // Ray from (5, 2, 10) straight down -Z crosses the X axis line nearest at x = 5.
        let s = closest_on_axis(Vec3::new(5.0, 2.0, 10.0), -Vec3::Z, Vec3::ZERO, Vec3::X).unwrap();
        assert!((s - 5.0).abs() < 1e-5);
        assert!(closest_on_axis(Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::X).is_none());

        let mut scene = Scene::default();
        for (i, x) in [(1u64, -2.0f32), (2, 0.0), (3, 6.0)] {
            let mut o =
                SceneObject::new("b", Transform::at(Vec3::new(x, 0.0, 0.0)), ObjectKind::Block { size: Vec3::ONE, color: [1.0; 3] });
            o.id = ObjectId(i);
            scene.objects.push(o);
        }
        scene.objects[0].locked = true;
        let cam = crate::camera::Camera { eye: Vec3::new(0.0, 0.0, 10.0), target: Vec3::ZERO, ..Default::default() };
        let vp = cam.view_proj(1.0);
        let got = select_in_rect(&scene, vp, glam::Vec2::splat(-0.5), glam::Vec2::splat(0.5));
        assert_eq!(got, vec![ObjectId(2)], "locked and out-of-rect objects are excluded");
    }

    #[test]
    fn picking_hits_nearest_object() {
        let mut s = Scene::default();
        for (i, z) in [(1u64, 0.0f32), (2, -5.0)] {
            let mut o =
                SceneObject::new("b", Transform::at(Vec3::new(0.0, 0.0, z)), ObjectKind::Block { size: Vec3::ONE, color: [1.0; 3] });
            o.id = ObjectId(i);
            s.objects.push(o);
        }
        let (id, t) = pick(&s, Vec3::new(0.0, 0.0, 10.0), -Vec3::Z).unwrap();
        assert_eq!(id, ObjectId(1));
        assert!((t - 9.5).abs() < 1e-4);
        assert!(pick(&s, Vec3::new(3.0, 0.0, 10.0), -Vec3::Z).is_none());
    }
}
