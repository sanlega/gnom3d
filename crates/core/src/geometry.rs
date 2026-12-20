//! Procedural geometry of scene objects as instanced primitives, articulated fixture
//! kinematics (pan → yoke, tilt → head) and ray picking. Used by the renderer and the editor.

use glam::{Mat4, Quat, Vec2, Vec3};

use crate::families::{self, Family};
use crate::fixtures::{self, Body, ColorSystem, EmitterLayout, Emitters, FixtureType};
use crate::photometry;
use crate::scene::{DrapeStyle, ObjectId, ObjectKind, Scene, SceneObject, SpeakerModel, TrussProfile};
use std::f32::consts::FRAC_PI_2;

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
const STEEL: Vec3 = Vec3::new(0.3, 0.31, 0.33);
const CLOTH: Vec3 = Vec3::new(0.02, 0.02, 0.022);
const WOOD: Vec3 = Vec3::new(0.22, 0.13, 0.07);
const DARK: Vec3 = Vec3::new(0.08, 0.08, 0.085);
const CANVAS: Vec3 = Vec3::new(0.8, 0.8, 0.78);
const GRILLE: Vec3 = Vec3::new(0.06, 0.06, 0.065);
const CONCRETE: Vec3 = Vec3::new(0.42, 0.41, 0.39);

/// Most deck modules one platform may have, threads one drape may draw.
pub const MAX_PLATFORM_MODULES: u32 = 2000;
const MAX_THREADS: f32 = 600.0;
/// Caps on repeated parts so a huge (but valid) size cannot explode the part count: past these the
/// bays, folds and posts just get longer.
const MAX_BAYS: f32 = 1000.0;

/// Columns (along X) and rows (along Z) of a platform's 2 × 1 m deck modules.
pub fn platform_modules(width: f32, depth: f32) -> (u32, u32) {
    let n = |len: f32, module: f32| if len.is_finite() { (len / module - 0.01).ceil().clamp(1.0, 10_000.0) as u32 } else { 1 };
    (n(width, 2.0), n(depth, 1.0))
}

/// Corners of a `width` × `depth` rectangle, `inset` from its edges.
fn corners(width: f32, depth: f32, inset: f32) -> [Vec2; 4] {
    [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)].map(|(x, z)| Vec2::new(x * (width / 2.0 - inset), z * (depth / 2.0 - inset)))
}

/// Legs of a platform, one per corner of its modules, 4 cm in from the edges (max/min, not clamp: a
/// tiny deck has min > max).
fn platform_legs(width: f32, depth: f32) -> impl Iterator<Item = Vec2> {
    let (nx, nz) = platform_modules(width, depth);
    let at = |i: u32, n: u32, len: f32| (len * (i as f32 / n as f32 - 0.5)).max(-len / 2.0 + 0.04).min(len / 2.0 - 0.04);
    (0..=nx).flat_map(move |i| (0..=nz).map(move |k| Vec2::new(at(i, nx, width), at(k, nz, depth))))
}

/// Where everyone of an audience stands, with a number of their own (splitmix-style hash) that
/// gives their place, height and clothing.
fn people(width: f32, depth: f32, spacing: f32) -> impl Iterator<Item = (Vec2, u64)> {
    let (cols, rows) = audience_grid(width, depth, spacing);
    (0..rows).flat_map(move |r| {
        (0..cols).map(move |c| {
            let mut h = (r as u64) << 32 | c as u64;
            h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            let u = |k: u32| ((h >> (k * 8)) & 0xff) as f32 / 255.0;
            let x = -width / 2.0 + (c as f32 + 0.5 + (u(0) - 0.5) * 0.5) * width / cols as f32;
            let z = -depth / 2.0 + (r as f32 + 0.5 + (u(1) - 0.5) * 0.5) * depth / rows as f32;
            (Vec2::new(x, z), h)
        })
    })
}

/// Feet (x, z) of an object that stands level whatever the ground, in the order of
/// `SceneObject::feet`. Empty for the rest.
pub fn feet(kind: &ObjectKind) -> Vec<Vec2> {
    match kind {
        ObjectKind::Platform { width, depth, .. } => platform_legs(*width, *depth).collect(),
        ObjectKind::Stage { width, depth, .. } => {
            let n = |len: f32| len.ceil().clamp(1.0, 24.0) as u32;
            let (nx, nz) = (n(*width), n(*depth));
            let at = |i: u32, n: u32, len: f32| len * (i as f32 / n as f32 - 0.5);
            (0..=nx).flat_map(|i| (0..=nz).map(move |k| Vec2::new(at(i, nx, *width), at(k, nz, *depth)))).collect()
        }
        ObjectKind::Tower { .. } => corners(1.2, 1.2, 0.08).to_vec(),
        ObjectKind::Table { width, depth, .. } => corners(*width, *depth, 0.05).to_vec(),
        ObjectKind::Tent { width, depth, .. } => corners(*width, *depth, 0.0).to_vec(),
        ObjectKind::Stand { .. } => (0..3).map(|k| Vec2::from_angle(k as f32 * std::f32::consts::TAU / 3.0) * 0.6).collect(),
        ObjectKind::Audience { width, depth, spacing } => people(*width, *depth, *spacing).map(|p| p.0).collect(),
        _ => Vec::new(),
    }
}

/// The unit cylinder stretched into a rod of diameter `d` from `a` to `b`.
fn rod(a: Vec3, b: Vec3, d: f32) -> Mat4 {
    let v = b - a;
    let len = v.length();
    // from_rotation_arc needs a unit vector: a degenerate rod just stands up.
    let dir = if len > 1e-6 { v / len } else { Vec3::Y };
    Mat4::from_scale_rotation_translation(Vec3::new(d, len.max(1e-5), d), Quat::from_rotation_arc(Vec3::Y, dir), (a + b) / 2.0)
}

/// Chord centres (y, z) of a truss profile, and whether the last chord closes back to the first.
fn chords(profile: TrussProfile) -> (&'static [(f32, f32)], bool) {
    const H: f32 = 0.125; // chord centres of the ~290 mm class, 48 mm tube
    match profile {
        TrussProfile::Box => (&[(H, H), (H, -H), (-H, -H), (-H, H)], true),
        TrussProfile::Triangle => (&[(H, 0.0), (-0.09, -H), (-0.09, H)], true),
        TrussProfile::Ladder => (&[(H, 0.0), (-H, 0.0)], false),
        TrussProfile::Pipe => (&[(0.0, 0.0)], false),
    }
}

/// Where a point of a straight truss (x along it, y/z across) lands once bent on `arc_radius`
/// around the origin (0 = straight). The middle of the arc is at +Z.
pub fn truss_point(arc_radius: f32, p: Vec3) -> Vec3 {
    if arc_radius <= 0.0 {
        return p;
    }
    let (a, r) = (p.x / arc_radius, arc_radius + p.z);
    Vec3::new(r * a.sin(), p.y, r * a.cos())
}

/// Length a truss really has: an arc cannot be longer than its full circle.
pub fn truss_length(length: f32, arc_radius: f32) -> f32 {
    if arc_radius > 0.0 { length.min(std::f32::consts::TAU * arc_radius) } else { length }
}

/// Chords and lacing of a generic truss (`ObjectKind::Truss`) in the frame `m`.
fn truss_parts(m: Mat4, length: f32, profile: TrussProfile, arc_radius: f32, out: &mut Vec<Part>) {
    let l = truss_length(length, arc_radius);
    let (chord_list, closed) = chords(profile);
    let mut push = |a: Vec3, b: Vec3, d: f32| {
        let (a, b) = (truss_point(arc_radius, a), truss_point(arc_radius, b));
        out.push(Part { primitive: Primitive::Cylinder, matrix: m * rod(a, b, d), color: ALU, surface: Surface::Metal, emission: 0.0 });
    };
    // About one bay every 0.5 m; an arc also needs short enough chord pieces to look round.
    let bays = (l / 0.5).round().clamp(1.0, MAX_BAYS) as u32;
    let bays = if arc_radius > 0.0 { bays.max((l / arc_radius / 5f32.to_radians()).ceil() as u32) } else { bays };
    let x = |i: u32| -l / 2.0 + l * i as f32 / bays as f32;
    for &(y, z) in chord_list {
        if arc_radius > 0.0 {
            for i in 0..bays {
                push(Vec3::new(x(i), y, z), Vec3::new(x(i + 1), y, z), 0.048);
            }
        } else {
            push(Vec3::new(-l / 2.0, y, z), Vec3::new(l / 2.0, y, z), 0.048);
        }
    }
    let faces = if closed { chord_list.len() } else { chord_list.len() - 1 };
    for f in 0..faces {
        let (a, b) = (chord_list[f], chord_list[(f + 1) % chord_list.len()]);
        let (pa, pb) = (|x: f32| Vec3::new(x, a.0, a.1), |x: f32| Vec3::new(x, b.0, b.1));
        for i in 0..bays {
            if profile == TrussProfile::Ladder {
                push(pa(x(i)), pb(x(i)), 0.02); // rungs
            } else if i % 2 == 0 {
                push(pa(x(i)), pb(x(i + 1)), 0.02);
            } else {
                push(pb(x(i)), pa(x(i + 1)), 0.02);
            }
        }
        if profile == TrussProfile::Ladder {
            push(pa(x(bays)), pb(x(bays)), 0.02);
        }
    }
}

/// Soft goods in the XY plane from the floor up to `height`, centred on x = 0.
fn drape_parts(m: Mat4, width: f32, height: f32, style: DrapeStyle, color: Vec3, out: &mut Vec<Part>) {
    let mut push = |primitive, matrix| out.push(Part { primitive, matrix: m * matrix, color, surface: Surface::Matte, emission: 0.0 });
    match style {
        DrapeStyle::Flat => push(Primitive::Cube, box_at(Vec3::Y * height / 2.0, Vec3::new(width, height, 0.02))),
        DrapeStyle::Pleated => {
            // Folds: narrow panels turned alternately left and right, like 50 % fullness.
            let n = (width / 0.2).ceil().clamp(1.0, MAX_THREADS) as u32;
            let w = width / n as f32;
            for i in 0..n {
                let s = if i % 2 == 0 { 1.0 } else { -1.0 };
                let panel = Mat4::from_translation(Vec3::new(-width / 2.0 + (i as f32 + 0.5) * w, height / 2.0, 0.0))
                    * Mat4::from_rotation_y(s * 0.35)
                    * Mat4::from_scale(Vec3::new(w * 1.07, height, 0.012));
                push(Primitive::Cube, panel);
            }
        }
        DrapeStyle::Threads | DrapeStyle::Gauze => {
            let gap = if style == DrapeStyle::Threads { 0.03 } else { 0.08 };
            let d = if style == DrapeStyle::Threads { 0.008 } else { 0.006 };
            let cols = (width / gap).clamp(1.0, MAX_THREADS) as u32;
            for i in 0..=cols {
                let x = -width / 2.0 + width * i as f32 / cols as f32;
                push(Primitive::Cylinder, rod(Vec3::new(x, 0.0, 0.0), Vec3::new(x, height, 0.0), d));
            }
            if style == DrapeStyle::Gauze {
                let rows = (height / gap).clamp(1.0, MAX_THREADS) as u32;
                for j in 0..=rows {
                    let y = height * j as f32 / rows as f32;
                    push(Primitive::Cylinder, rod(Vec3::new(-width / 2.0, y, 0.0), Vec3::new(width / 2.0, y, 0.0), d));
                }
            }
            push(Primitive::Cube, box_at(Vec3::Y * (height - 0.025), Vec3::new(width, 0.05, 0.03)));
        }
    }
}

/// Most people one audience object may hold (four draw instances each).
pub const MAX_AUDIENCE: usize = 2000;
/// Family models of the audience (`tools/fixture_models/people.py`): mostly standing quietly.
const PEOPLE: [&str; 8] = ["person_0", "person_0", "person_0", "person_1", "person_2", "person_3", "person_3", "person_4"];
/// What people wear to a concert, mostly dark.
const CLOTHES: [Vec3; 8] = [
    Vec3::splat(0.012),
    Vec3::splat(0.02),
    Vec3::new(0.02, 0.03, 0.06),
    Vec3::splat(0.07),
    Vec3::new(0.12, 0.018, 0.018),
    Vec3::new(0.04, 0.06, 0.035),
    Vec3::splat(0.4),
    Vec3::new(0.09, 0.06, 0.04),
];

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
    // Height of the ground under each foot, and under the lowest one.
    let legs = obj.feet.as_deref().unwrap_or_default();
    let foot = |i: usize| -legs.get(i).copied().unwrap_or(0.0);
    let lowest = -legs.iter().copied().fold(0.0, f32::max);
    match &obj.kind {
        ObjectKind::Stage { width, depth, height } => {
            let size = Vec3::new(*width, height - lowest, *depth);
            push(Primitive::Cube, m * box_at(Vec3::Y * (height + lowest) / 2.0, size), DECK, Surface::Matte, 0.0);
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
            for (i, (p, h)) in people(*width, *depth, *spacing).enumerate() {
                let u = |k: u32| ((h >> (k * 8)) & 0xff) as f32 / 255.0;
                let at = Vec3::new(p.x, foot(i), p.y);
                // 1.55 to 1.88 m tall, not all facing exactly the same way.
                let size = (1.55 + 0.33 * u(2)) / 1.725;
                let turn = Quat::from_rotation_y((u(6) - 0.5) * 0.7);
                let frame = m * Mat4::from_scale_rotation_translation(Vec3::splat(size), turn, at);
                let Some(person) = PEOPLE.get((h >> 56) as usize % PEOPLE.len()).and_then(|f| families::get(f)) else { continue };
                let cloth = CLOTHES[(h >> 24) as usize % CLOTHES.len()];
                let legs = [Vec3::new(0.012, 0.016, 0.03), Vec3::splat(0.012), Vec3::new(0.05, 0.045, 0.035)][(h >> 32) as usize % 3];
                let (skin, hair) = (SKIN * (0.35 + 0.75 * u(5)), Vec3::new(0.03, 0.018, 0.01) * (0.3 + 2.5 * u(4) * u(4)));
                for (piece, color) in person.base.iter().zip([cloth, legs, skin, hair]) {
                    out.push(mesh_part(piece.mesh, frame, color, Surface::Matte, 0.0));
                }
            }
        }
        ObjectKind::Model { asset, color } => {
            if let Some(a) = scene.assets.get(asset) {
                let size = (a.max - a.min).max(Vec3::splat(1e-3));
                push(Primitive::Model, m * box_at((a.min + a.max) / 2.0, size), Vec3::from(*color), Surface::Matte, 0.0);
            }
        }
        // Drawn by the renderer's splat pass; picked by `splat::pick`.
        ObjectKind::Splat { .. } => {}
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
            // Thin dark matte cabinet recessed 6 cm behind the emissive face the renderer draws at
            // z = +0.003: closer, the two z-fight (striped screens) once the camera is past ~50 m.
            // shortcut: a fixed gap holds to ~250 m with near 0.05 / Depth32Float; reversed-Z if views go farther.
            push(Primitive::Cube, m * box_at(Vec3::new(0.0, 0.0, -0.11), Vec3::new(*width, *height, 0.10)), BODY, Surface::Matte, 0.0);
        }
        ObjectKind::Truss { length, profile, arc_radius } => truss_parts(m, *length, *profile, *arc_radius, out),
        ObjectKind::Tower { height, sleeve } => {
            let h = height.max(0.6);
            for (i, c) in corners(1.2, 1.2, 0.08).into_iter().enumerate().filter(|&(i, _)| foot(i) < -0.005) {
                let jack = rod(Vec3::new(c.x, 0.05, c.y), Vec3::new(c.x, foot(i), c.y), 0.06);
                push(Primitive::Cylinder, m * jack, STEEL, Surface::Metal, 0.0);
            }
            push(Primitive::Cube, m * box_at(Vec3::Y * 0.025, Vec3::new(1.2, 0.05, 1.2)), STEEL, Surface::Metal, 0.0);
            // The mast is a box truss stood up (local X turned onto Y) between the plate and the top.
            let mast = h - 0.4;
            let up = Mat4::from_translation(Vec3::Y * (0.05 + mast / 2.0)) * Mat4::from_rotation_z(FRAC_PI_2);
            truss_parts(m * up, mast - 0.05, TrussProfile::Box, 0.0, out);
            let mut push = |primitive, matrix, color, surface| out.push(Part { primitive, matrix, color, surface, emission: 0.0 });
            push(Primitive::Cube, m * box_at(Vec3::Y * (h - 0.175), Vec3::new(0.42, 0.35, 0.42)), ALU, Surface::Metal);
            if *sleeve > 0.0 {
                let y = sleeve.max(0.5).min(h - 0.6); // not clamp: a short tower has min > max
                push(Primitive::Cube, m * box_at(Vec3::Y * y, Vec3::new(0.5, 0.55, 0.5)), STEEL, Surface::Metal);
            }
        }
        ObjectKind::Hoist { chain } => {
            push(Primitive::Cube, m * box_at(Vec3::Y * 0.05, Vec3::new(0.05, 0.1, 0.05)), STEEL, Surface::Metal, 0.0);
            push(Primitive::Cube, m * box_at(Vec3::Y * 0.31, Vec3::new(0.24, 0.42, 0.28)), BODY, Surface::Matte, 0.0);
            push(Primitive::Cylinder, m * rod(Vec3::Y * 0.52, Vec3::Y * (0.52 + chain.max(0.05)), 0.014), STEEL, Surface::Metal, 0.0);
        }
        ObjectKind::Stand { height } => {
            let collar = Vec3::Y * (height * 0.35).min(0.9);
            for k in 0..3 {
                let a = k as f32 * std::f32::consts::TAU / 3.0;
                push(
                    Primitive::Cylinder,
                    m * rod(collar, Vec3::new(0.6 * a.cos(), foot(k), 0.6 * a.sin()), 0.03),
                    BODY,
                    Surface::Metal,
                    0.0,
                );
            }
            push(Primitive::Cylinder, m * rod(Vec3::ZERO.with_y(0.2), Vec3::Y * *height, 0.05), BODY, Surface::Metal, 0.0);
            push(
                Primitive::Cylinder,
                m * rod(Vec3::new(-0.6, *height, 0.0), Vec3::new(0.6, *height, 0.0), 0.04),
                BODY,
                Surface::Metal,
                0.0,
            );
        }
        ObjectKind::Platform { width, depth, height, skirt, casters } => {
            let (nx, nz) = platform_modules(*width, *depth);
            let (mw, md) = (width / nx as f32, depth / nz as f32);
            let top = 0.08;
            for i in 0..nx {
                for k in 0..nz {
                    let c = Vec3::new(-width / 2.0 + (i as f32 + 0.5) * mw, height - top / 2.0, -depth / 2.0 + (k as f32 + 0.5) * md);
                    push(Primitive::Cube, m * box_at(c, Vec3::new(mw - 0.012, top, md - 0.012)), DECK, Surface::Matte, 0.0);
                }
            }
            let wheel: f32 = if *casters { 0.12 } else { 0.0 };
            let under = height - top;
            if *skirt {
                let h = under - wheel.min(under * 0.5) - lowest;
                let c = Vec3::Y * (under - h / 2.0);
                push(Primitive::Cube, m * box_at(c, Vec3::new(width - 0.01, h, depth - 0.01)), CLOTH, Surface::Matte, 0.0);
            }
            for (n, leg) in platform_legs(*width, *depth).enumerate() {
                let (i, k) = (n as u32 / (nz + 1), n as u32 % (nz + 1));
                if *skirt && !(*casters && (i == 0 || i == nx) && (k == 0 || k == nz)) {
                    continue; // a skirted deck shows only the casters at its corners
                }
                let at = |y: f32| Vec3::new(leg.x, y, leg.y);
                if !*skirt {
                    push(Primitive::Cylinder, m * rod(at(wheel.min(under) + foot(n)), at(under), 0.05), STEEL, Surface::Metal, 0.0);
                }
                if *casters {
                    let w = Mat4::from_translation(at(0.05 + foot(n)))
                        * Mat4::from_rotation_z(FRAC_PI_2)
                        * Mat4::from_scale(Vec3::new(0.1, 0.04, 0.1));
                    push(Primitive::Cylinder, m * w, BODY, Surface::Matte, 0.0);
                }
            }
        }
        ObjectKind::Ramp { width, length, height } => {
            let slope = height.atan2(*length);
            let hyp = (length * length + height * height).sqrt();
            let deck = Mat4::from_translation(Vec3::new(0.0, height / 2.0 - 0.02, -length / 2.0))
                * Mat4::from_rotation_x(slope)
                * Mat4::from_scale(Vec3::new(*width, 0.05, hyp));
            push(Primitive::Cube, m * deck, DECK, Surface::Matte, 0.0);
            push(
                Primitive::Cube,
                m * box_at(Vec3::new(0.0, height / 2.0, -length + 0.05), Vec3::new(*width, *height, 0.1)),
                STEEL,
                Surface::Metal,
                0.0,
            );
        }
        ObjectKind::Railing { length, height } => {
            let posts = (length / 1.5).ceil().clamp(1.0, MAX_THREADS) as u32;
            for i in 0..=posts {
                let x = -length / 2.0 + length * i as f32 / posts as f32;
                push(Primitive::Cylinder, m * rod(Vec3::new(x, 0.0, 0.0), Vec3::new(x, *height, 0.0), 0.04), ALU, Surface::Metal, 0.0);
            }
            for (y, d) in [(*height, 0.045), (height * 0.5, 0.03)] {
                push(
                    Primitive::Cylinder,
                    m * rod(Vec3::new(-length / 2.0, y, 0.0), Vec3::new(length / 2.0, y, 0.0), d),
                    ALU,
                    Surface::Metal,
                    0.0,
                );
            }
        }
        ObjectKind::Barrier { length } => {
            let n = length.round().max(1.0) as u32;
            let sec = length / n as f32;
            for i in 0..n {
                let x = -length / 2.0 + (i as f32 + 0.5) * sec;
                push(Primitive::Cube, m * box_at(Vec3::new(x, 0.62, 0.0), Vec3::new(sec - 0.02, 1.2, 0.04)), STEEL, Surface::Metal, 0.0);
                push(Primitive::Cube, m * box_at(Vec3::new(x, 0.01, 0.47), Vec3::new(sec - 0.02, 0.02, 0.9)), STEEL, Surface::Metal, 0.0);
                push(Primitive::Cube, m * box_at(Vec3::new(x, 0.32, -0.3), Vec3::new(sec - 0.02, 0.03, 0.3)), STEEL, Surface::Metal, 0.0);
                for s in [-0.35, 0.35] {
                    let bx = x + s * sec;
                    push(
                        Primitive::Cylinder,
                        m * rod(Vec3::new(bx, 1.1, -0.03), Vec3::new(bx, 0.0, -0.75), 0.04),
                        STEEL,
                        Surface::Metal,
                        0.0,
                    );
                }
            }
        }
        ObjectKind::Lectern => {
            push(Primitive::Cube, m * box_at(Vec3::Y * 0.025, Vec3::new(0.55, 0.05, 0.45)), WOOD, Surface::Matte, 0.0);
            push(Primitive::Cube, m * box_at(Vec3::Y * 0.56, Vec3::new(0.45, 1.02, 0.35)), WOOD, Surface::Matte, 0.0);
            let top = Mat4::from_translation(Vec3::Y * 1.12) * Mat4::from_rotation_x(-0.26) * Mat4::from_scale(Vec3::new(0.62, 0.04, 0.48));
            push(Primitive::Cube, m * top, WOOD, Surface::Matte, 0.0);
        }
        ObjectKind::Table { width, depth, height } => {
            push(Primitive::Cube, m * box_at(Vec3::Y * (height - 0.02), Vec3::new(*width, 0.04, *depth)), DARK, Surface::Matte, 0.0);
            for (i, c) in corners(*width, *depth, 0.05).into_iter().enumerate() {
                let leg = rod(Vec3::new(c.x, foot(i), c.y), Vec3::new(c.x, (height - 0.04).max(0.0), c.y), 0.04);
                push(Primitive::Cylinder, m * leg, STEEL, Surface::Metal, 0.0);
            }
        }
        ObjectKind::Tent { width, depth, height } => {
            for (i, c) in corners(*width, *depth, 0.0).into_iter().enumerate() {
                let post = rod(Vec3::new(c.x, foot(i), c.y), Vec3::new(c.x, *height, c.y), 0.06);
                push(Primitive::Cylinder, m * post, ALU, Surface::Metal, 0.0);
            }
            // Ridge along X: two roof planes, each from an eave up to the ridge.
            let rise = 0.25 * width.min(*depth);
            let (half, slope) = (depth / 2.0, rise.atan2(depth / 2.0));
            let hyp = (half * half + rise * rise).sqrt();
            for s in [-1.0f32, 1.0] {
                let plane = Mat4::from_translation(Vec3::new(0.0, height + rise / 2.0, s * half / 2.0))
                    * Mat4::from_rotation_x(s * slope)
                    * Mat4::from_scale(Vec3::new(width + 0.2, 0.02, hyp + 0.1));
                push(Primitive::Cube, m * plane, CANVAS, Surface::Matte, 0.0);
            }
        }
        ObjectKind::Drape { width, height, style, color } => drape_parts(m, *width, *height, *style, Vec3::from(*color), out),
        ObjectKind::LineArray { boxes, splay_deg } => {
            push(Primitive::Cube, m * box_at(Vec3::new(0.0, -0.04, -0.25), Vec3::new(1.1, 0.08, 0.6)), STEEL, Surface::Metal, 0.0);
            // Each cabinet hangs from its front top edge (the pivot), tilted a little more than the last.
            let mut pivot = m * Mat4::from_translation(Vec3::Y * -0.08);
            let mut tilt = 0.0f32;
            for _ in 0..*boxes {
                let frame = pivot * Mat4::from_rotation_x(tilt.to_radians());
                push(Primitive::Cube, frame * box_at(Vec3::new(0.0, -0.16, -0.25), Vec3::new(1.0, 0.31, 0.5)), BODY, Surface::Matte, 0.0);
                push(Primitive::Cube, frame * box_at(Vec3::new(0.0, -0.16, 0.0), Vec3::new(0.96, 0.27, 0.01)), GRILLE, Surface::Matte, 0.0);
                pivot = frame * Mat4::from_translation(Vec3::Y * -0.32) * Mat4::from_rotation_x(-tilt.to_radians());
                tilt += splay_deg;
            }
        }
        ObjectKind::Speaker { model } => {
            let (size, tilt) = match model {
                SpeakerModel::PointSource => (Vec3::new(0.45, 0.7, 0.4), 0.0),
                SpeakerModel::Sub => (Vec3::new(1.1, 0.55, 0.75), 0.0),
                SpeakerModel::Wedge => (Vec3::new(0.6, 0.35, 0.5), -35f32.to_radians()),
            };
            // A wedge lies on its back so its face looks up at the performer.
            let frame =
                m * Mat4::from_translation(Vec3::Y * (size.y / 2.0 + if tilt != 0.0 { 0.05 } else { 0.0 })) * Mat4::from_rotation_x(tilt);
            push(Primitive::Cube, frame * Mat4::from_scale(size), BODY, Surface::Matte, 0.0);
            let grille = box_at(Vec3::Z * (size.z / 2.0 + 0.004), Vec3::new(size.x * 0.92, size.y * 0.88, 0.01));
            push(Primitive::Cube, frame * grille, GRILLE, Surface::Matte, 0.0);
        }
        ObjectKind::Column { height, diameter } => {
            push(Primitive::Cylinder, m * rod(Vec3::ZERO, Vec3::Y * *height, *diameter), CONCRETE, Surface::Matte, 0.0);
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
pub(crate) fn ray_unit_box(m: Mat4, origin: Vec3, dir: Vec3) -> Option<f32> {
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
        assert_eq!(parts.len(), 4 * 8, "4 × 2 people: top, trousers, skin and hair each");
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

    /// World-space box of all parts (unit primitives span ±0.5 on each axis).
    fn bounds(kind: ObjectKind) -> (Vec3, Vec3, usize) {
        let obj = SceneObject::new("o", Transform::default(), kind);
        let mut parts = Vec::new();
        parts_at(&Scene::default(), &obj, Mat4::IDENTITY, &mut parts);
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for p in &parts {
            for i in 0..8 {
                let c = Vec3::new([-0.5, 0.5][i & 1], [-0.5, 0.5][(i >> 1) & 1], [-0.5, 0.5][(i >> 2) & 1]);
                let w = p.matrix.transform_point3(c);
                assert!(w.is_finite());
                (lo, hi) = (lo.min(w), hi.max(w));
            }
        }
        (lo, hi, parts.len())
    }

    #[test]
    fn set_pieces_have_their_stated_size() {
        let near = |a: f32, b: f32, tol: f32| (a - b).abs() < tol;
        // Floor pieces stand on the floor and reach their height.
        for (kind, top) in [
            (ObjectKind::Tower { height: 7.0, sleeve: 6.0 }, 7.0),
            (ObjectKind::Stand { height: 3.0 }, 3.0),
            (ObjectKind::Platform { width: 2.0, depth: 1.0, height: 0.4, skirt: false, casters: false }, 0.4),
            (ObjectKind::Platform { width: 4.0, depth: 2.0, height: 0.6, skirt: true, casters: true }, 0.6),
            (ObjectKind::Ramp { width: 1.2, length: 4.0, height: 0.6 }, 0.6),
            (ObjectKind::Railing { length: 3.0, height: 1.1 }, 1.1),
            (ObjectKind::Table { width: 2.0, depth: 0.8, height: 0.75 }, 0.75),
            (ObjectKind::Column { height: 6.0, diameter: 0.5 }, 6.0),
            (ObjectKind::Drape { width: 8.0, height: 6.0, style: DrapeStyle::Flat, color: [0.5; 3] }, 6.0),
        ] {
            let (lo, hi, _) = bounds(kind.clone());
            // The tilted ramp deck tucks its front corner a few cm under the floor.
            assert!(lo.y > -0.06 && near(hi.y, top, 0.08), "{}: y {lo} .. {hi}", kind.label());
        }
        let (lo, hi, _) = bounds(ObjectKind::Platform { width: 4.0, depth: 2.0, height: 0.4, skirt: true, casters: false });
        assert!(near(hi.x - lo.x, 4.0, 0.02) && near(hi.z - lo.z, 2.0, 0.02));
        let (lo, hi, _) = bounds(ObjectKind::Barrier { length: 10.0 });
        assert!(near(hi.x - lo.x, 10.0, 0.05) && hi.z > 0.3, "plates on the audience (+Z) side");
        // A line array hangs below its bumper and grows with the box count.
        let (_, hi, n4) = bounds(ObjectKind::LineArray { boxes: 4, splay_deg: 3.0 });
        let (lo12, _, n12) = bounds(ObjectKind::LineArray { boxes: 12, splay_deg: 3.0 });
        assert!(hi.y < 0.3 && lo12.y < -3.0 && n12 > n4);
        // Every style of drape and every speaker builds something finite.
        for style in DrapeStyle::ALL {
            assert!(bounds(ObjectKind::Drape { width: 3.0, height: 2.0, style, color: [0.5; 3] }).2 > 0);
        }
        for model in SpeakerModel::ALL {
            assert!(bounds(ObjectKind::Speaker { model }).2 > 0);
        }
    }

    #[test]
    fn truss_profiles_and_arcs() {
        for profile in TrussProfile::ALL {
            let (lo, hi, _) = bounds(ObjectKind::Truss { length: 6.0, profile, arc_radius: 0.0 });
            assert!((hi.x - lo.x - 6.0).abs() < 0.06, "{profile:?} spans its length");
        }
        // An arc bends around the origin: both ends on the circle, the middle at +Z.
        let r = 4.0;
        let len = r * std::f32::consts::FRAC_PI_2;
        for x in [-len / 2.0, 0.0, len / 2.0] {
            assert!((truss_point(r, Vec3::X * x).length() - r).abs() < 1e-4);
        }
        assert!(truss_point(r, Vec3::ZERO).abs_diff_eq(Vec3::Z * r, 1e-5));
        // A full ring stays within its radius and is clamped to one turn.
        assert_eq!(truss_length(100.0, 2.0), std::f32::consts::TAU * 2.0);
        let (lo, hi, _) = bounds(ObjectKind::Truss { length: 100.0, profile: TrussProfile::Box, arc_radius: 2.0 });
        assert!(lo.x > -2.3 && hi.x < 2.3 && lo.z > -2.3 && hi.z < 2.3, "{lo} .. {hi}");
    }

    #[test]
    fn new_kinds_round_trip_and_old_trusses_still_load() {
        let old: ObjectKind = serde_json::from_str(r#"{"type":"truss","length":6.0}"#).unwrap();
        assert_eq!(old, ObjectKind::truss(6.0));
        assert_eq!(serde_json::to_string(&old).unwrap(), r#"{"type":"truss","length":6.0}"#, "defaults are not written");
        for kind in [
            ObjectKind::Truss { length: 12.0, profile: TrussProfile::Triangle, arc_radius: 3.0 },
            ObjectKind::Tower { height: 7.0, sleeve: 6.0 },
            ObjectKind::Hoist { chain: 2.0 },
            ObjectKind::Platform { width: 2.0, depth: 1.0, height: 0.4, skirt: true, casters: true },
            ObjectKind::Lectern,
            ObjectKind::Drape { width: 8.0, height: 6.0, style: DrapeStyle::Gauze, color: [0.1, 0.2, 0.3] },
            ObjectKind::LineArray { boxes: 12, splay_deg: 3.0 },
            ObjectKind::Speaker { model: SpeakerModel::Wedge },
        ] {
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(serde_json::from_str::<ObjectKind>(&json).unwrap(), kind, "{json}");
        }
        let tower: ObjectKind = serde_json::from_str(r#"{"type":"tower","height":6}"#).unwrap();
        assert_eq!(tower, ObjectKind::Tower { height: 6.0, sleeve: 0.0 });
    }

    #[test]
    fn commands_refuse_impossible_set_pieces() {
        let mut doc = crate::Document::new(Scene::default());
        let mut insert =
            |kind| doc.execute(crate::Command::Insert { object: SceneObject::new("p", Transform::default(), kind), index: None });
        assert!(insert(ObjectKind::Tower { height: 7.0, sleeve: 6.0 }).is_ok());
        assert!(insert(ObjectKind::Tower { height: 100.0, sleeve: 0.0 }).is_err());
        assert!(insert(ObjectKind::Tower { height: 5.0, sleeve: 6.0 }).is_err(), "sleeve above the top");
        assert!(insert(ObjectKind::Truss { length: 6.0, profile: TrussProfile::Box, arc_radius: 0.1 }).is_err(), "radius too tight");
        assert!(insert(ObjectKind::Platform { width: 200.0, depth: 200.0, height: 1.0, skirt: false, casters: false }).is_err());
        assert!(insert(ObjectKind::LineArray { boxes: 0, splay_deg: 2.0 }).is_err());
        assert!(insert(ObjectKind::LineArray { boxes: 8, splay_deg: 40.0 }).is_err());
        assert!(insert(ObjectKind::Column { height: -1.0, diameter: 0.5 }).is_err());
    }

    #[test]
    fn edge_sizes_build_without_panics_and_huge_ones_stay_bounded() {
        // Valid but extreme values: these used to hit clamp(min > max) or a zero-length rod.
        for kind in [
            ObjectKind::Tower { height: 1.0, sleeve: 0.5 },
            ObjectKind::Platform { width: 0.05, depth: 1.0, height: 0.4, skirt: true, casters: true },
            ObjectKind::Platform { width: 0.05, depth: 0.05, height: 0.4, skirt: false, casters: false },
            ObjectKind::Platform { width: 2.0, depth: 1.0, height: 0.2, skirt: false, casters: true },
            ObjectKind::Platform { width: 2.0, depth: 1.0, height: 0.15, skirt: false, casters: true },
            ObjectKind::Table { width: 1.0, depth: 1.0, height: 0.04 },
            ObjectKind::Column { height: 1e-7, diameter: 0.5 },
        ] {
            let (lo, hi, n) = bounds(kind.clone());
            assert!(n > 0 && lo.is_finite() && hi.is_finite(), "{}", kind.label());
        }
        for kind in [
            ObjectKind::Truss { length: 9999.0, profile: TrussProfile::Box, arc_radius: 0.0 },
            ObjectKind::Truss { length: 9999.0, profile: TrussProfile::Box, arc_radius: 9999.0 },
            ObjectKind::Drape { width: 9999.0, height: 5.0, style: DrapeStyle::Pleated, color: [0.0; 3] },
            ObjectKind::Railing { length: 9999.0, height: 1.0 },
        ] {
            let (_, _, n) = bounds(kind.clone());
            assert!(n < 10_000, "{}: {n} parts", kind.label());
        }
    }
}
