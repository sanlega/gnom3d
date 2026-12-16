//! Starter scenes. Built through the command bus so they obey the same validation as user edits.

use glam::Vec3;

use crate::command::{Command, Document};
use crate::dmx::{self, DmxAddress};
use crate::scene::{Atmosphere, DrapeStyle, Fixture, FixtureState, ObjectId, ObjectKind, Scene, SceneObject, SpeakerModel, Transform};

pub fn empty() -> Scene {
    Scene::default()
}

const PALETTE: [[f32; 3]; 6] = [[0.1, 0.3, 1.0], [1.0, 0.1, 0.6], [1.0, 1.0, 1.0], [0.0, 0.8, 1.0], [1.0, 0.45, 0.05], [0.6, 0.1, 1.0]];

/// A 12 × 8 m stage with overhead truss rows carrying `moving_heads` hung moving lights,
/// six LED PARs uplighting the back, two front-light PAR 64s, all auto-patched from 1.001.
pub fn concert(moving_heads: usize) -> Scene {
    let mut b = Builder::new();
    b.insert("Stage", Transform::default(), ObjectKind::Stage { width: 12.0, depth: 8.0, height: 1.2 });
    let rows = moving_heads.div_ceil(12).clamp(1, 6);
    let per_row = moving_heads.div_ceil(rows).max(1);
    let length = (per_row as f32 * 0.6).max(12.0);
    let spacing = length / per_row as f32;
    let types = ["generic.spot", "generic.wash", "generic.beam"];
    let mut placed = 0;
    for r in 0..rows {
        let z = if rows == 1 { 0.0 } else { -3.5 + 7.0 * r as f32 / (rows - 1) as f32 };
        let y = 7.5;
        let truss = b.insert(format!("Truss {}", r + 1), Transform::at(Vec3::new(0.0, y, z)), ObjectKind::truss(length));
        for i in 0..per_row {
            if placed == moving_heads {
                break;
            }
            let x = -length / 2.0 + (i as f32 + 0.5) * spacing;
            let fan = (i as f32 / (per_row.max(2) - 1) as f32 - 0.5) * 50.0;
            // Hung upside down: negative tilt aims downstage (+Z, towards the audience).
            let state = FixtureState {
                pan_deg: fan,
                tilt_deg: -25.0 - 10.0 * (r % 2) as f32,
                dimmer: 1.0,
                color: PALETTE[(r + i / 4) % PALETTE.len()],
                zoom_deg: 14.0,
                shutter_open: true,
                ..Default::default()
            };
            let t = Transform { position: Vec3::new(x, y - 0.18, z), rotation_deg: Vec3::new(180.0, 0.0, 0.0) };
            b.insert_child(format!("MH {}", placed + 1), truss, t, fixture(types[(r + i) % 3], state));
            placed += 1;
        }
    }
    for i in 0..6 {
        let x = -5.0 + 2.0 * i as f32;
        let state = FixtureState { dimmer: 0.8, color: PALETTE[i % 2], ..Default::default() };
        let t = Transform { position: Vec3::new(x, 1.2, -3.7), rotation_deg: Vec3::new(-15.0, 0.0, 0.0) };
        b.insert(format!("Uplight {}", i + 1), t, fixture("generic.ledpar", state));
    }
    for (i, x) in [-3.0f32, 3.0].into_iter().enumerate() {
        let t = Transform { position: Vec3::new(x, 6.0, 12.0), rotation_deg: Vec3::new(-115.0, x.signum() * 8.0, 0.0) };
        let state = FixtureState { dimmer: 0.7, ..Default::default() };
        b.insert(format!("Front PAR {}", i + 1), t, fixture("generic.par64", state));
    }
    b.finish()
}

/// Small theatre: 10 × 7 m stage, stairs on both sides, raked audience risers, side walls,
/// a front-of-house lighting bar and an onstage wash truss. Everything patched from 1.001.
pub fn theatre() -> Scene {
    let mut b = Builder::new();
    let wall = |b: &mut Builder, name: &str, x: f32, z: f32, len: f32, yaw: f32| {
        let t = Transform { position: Vec3::new(x, 4.0, z), rotation_deg: Vec3::new(0.0, yaw, 0.0) };
        b.insert(name, t, ObjectKind::Block { size: Vec3::new(len, 8.0, 0.25), color: [0.18, 0.17, 0.2] });
    };
    b.insert("Stage", Transform::default(), ObjectKind::Stage { width: 10.0, depth: 7.0, height: 1.0 });
    // Stairs come down towards the audience (+Z): steps rise towards local -Z.
    b.insert(
        "Stairs L",
        Transform::at(Vec3::new(-4.2, 0.0, 4.6)),
        ObjectKind::Steps { width: 1.2, count: 5, step_depth: 0.3, step_height: 0.2 },
    );
    b.insert(
        "Stairs R",
        Transform::at(Vec3::new(4.2, 0.0, 4.6)),
        ObjectKind::Steps { width: 1.2, count: 5, step_depth: 0.3, step_height: 0.2 },
    );
    // Risers rise away from the stage (yaw 180°: local -Z points to +Z).
    b.insert(
        "Audience risers",
        Transform { position: Vec3::new(0.0, 0.0, 9.0), rotation_deg: Vec3::new(0.0, 180.0, 0.0) },
        ObjectKind::Steps { width: 14.0, count: 8, step_depth: 0.9, step_height: 0.35 },
    );
    wall(&mut b, "Wall L", -8.0, 6.0, 20.0, 90.0);
    wall(&mut b, "Wall R", 8.0, 6.0, 20.0, 90.0);
    wall(&mut b, "Back wall", 0.0, -4.0, 16.0, 0.0);
    // Soft goods on the 1 m deck: cyclorama upstage, black legs and a border masking the wings and
    // the grid, the red house curtain gathered open at the proscenium.
    let deck = |x: f32, y: f32, z: f32| Transform::at(Vec3::new(x, y, z));
    b.insert("Cyclorama", deck(0.0, 1.0, -3.3), drape(10.0, 7.0, DrapeStyle::Flat, [0.85, 0.85, 0.85]));
    for (i, z) in [-1.8f32, 0.6].into_iter().enumerate() {
        for (side, x) in [("L", -4.3f32), ("R", 4.3)] {
            b.insert(format!("Leg {}{side}", i + 1), deck(x, 1.0, z), drape(1.4, 6.0, DrapeStyle::Pleated, BLACK));
        }
    }
    b.insert("Border", deck(0.0, 5.4, 0.6), drape(10.0, 1.6, DrapeStyle::Pleated, BLACK));
    for (side, x) in [("L", -4.4f32), ("R", 4.4)] {
        b.insert(format!("House curtain {side}"), deck(x, 1.0, 3.2), drape(1.2, 6.5, DrapeStyle::Pleated, [0.35, 0.02, 0.03]));
    }
    b.insert("Lectern", deck(3.0, 1.0, 2.4), ObjectKind::Lectern);
    let foh_bar = b.insert("FOH bar", Transform::at(Vec3::new(0.0, 7.0, 10.0)), ObjectKind::truss(10.0));
    let wash_truss = b.insert("Wash truss", Transform::at(Vec3::new(0.0, 6.5, -1.0)), ObjectKind::truss(10.0));
    for i in 0..6 {
        let x = -4.5 + 1.8 * i as f32;
        let t = Transform { position: Vec3::new(x, 6.82, 10.0), rotation_deg: Vec3::new(-125.0, 0.0, 0.0) };
        b.insert_child(format!("FOH {}", i + 1), foh_bar, t, fixture("generic.par64", FixtureState { dimmer: 0.8, ..Default::default() }));
        let t = Transform { position: Vec3::new(x, 6.32, -1.0), rotation_deg: Vec3::new(180.0, 0.0, 0.0) };
        let state = FixtureState { dimmer: 0.9, color: PALETTE[i % 2], zoom_deg: 30.0, tilt_deg: -10.0, ..Default::default() };
        b.insert_child(format!("Wash {}", i + 1), wash_truss, t, fixture("generic.wash", state));
    }
    b.finish()
}

/// Club: 6 × 4 m stage with a DJ booth, a front truss on two towers, beams and washes overhead,
/// LED battens along the stage lip, in a 16 × 12 × 5 m room.
pub fn club() -> Scene {
    let mut b = Builder::new();
    b.insert("Stage", Transform::default(), ObjectKind::Stage { width: 6.0, depth: 4.0, height: 0.6 });
    b.insert(
        "DJ booth",
        Transform::at(Vec3::new(0.0, 1.0, -0.6)),
        ObjectKind::Block { size: Vec3::new(2.0, 0.8, 0.8), color: [0.08, 0.08, 0.09] },
    );
    room(&mut b, 16.0, 12.0, 5.0, -3.0);
    b.insert("Backdrop", Transform::at(Vec3::new(0.0, 0.6, -1.9)), drape(6.0, 4.4, DrapeStyle::Threads, [0.7, 0.7, 0.75]));
    for (side, x) in [("L", -3.9f32), ("R", 3.9)] {
        b.insert(format!("Sub {side}"), Transform::at(Vec3::new(x, 0.0, 1.4)), ObjectKind::Speaker { model: SpeakerModel::Sub });
        b.insert(format!("Top {side}"), Transform::at(Vec3::new(x, 0.62, 1.4)), ObjectKind::Speaker { model: SpeakerModel::PointSource });
        b.insert(format!("Column {side}"), Transform::at(Vec3::new(x * 1.6, 0.0, 6.0)), ObjectKind::Column { height: 5.0, diameter: 0.45 });
    }
    // DJ monitor facing the booth (yaw 180°: its front, local +Z, looks upstage).
    let t = Transform { position: Vec3::new(1.4, 0.6, 0.4), rotation_deg: Vec3::new(0.0, 180.0, 0.0) };
    b.insert("DJ monitor", t, ObjectKind::Speaker { model: SpeakerModel::Wedge });
    b.insert("Bar", Transform::at(Vec3::new(0.0, 0.0, 8.2)), ObjectKind::Table { width: 6.0, depth: 0.7, height: 1.1 });
    let front = ground_support(&mut b, "Front", 8.0, 4.5, 1.8);
    hang(&mut b, front, "Beam", 4, 6.0, 4.5, 1.8, &["generic.beam"], -30.0, 6.0);
    hang(&mut b, front, "Wash", 4, 6.0, 4.5, 1.8, &["generic.wash"], -50.0, 25.0);
    for i in 0..4 {
        let t = Transform { position: Vec3::new(-2.25 + 1.5 * i as f32, 0.65, 1.9), rotation_deg: Vec3::new(-60.0, 0.0, 0.0) };
        let state = FixtureState { dimmer: 0.8, color: PALETTE[(i + 3) % PALETTE.len()], ..Default::default() };
        b.insert(format!("Batten {}", i + 1), t, fixture("generic.ledbar", state));
    }
    b.finish()
}

/// Sports hall (pabellón): 16 × 10 m stage under a ground-support roof (four 9 m towers, front and
/// back trusses), side washes on towers and a FOH truss, in a 40 × 30 × 12 m hall.
pub fn arena() -> Scene {
    let mut b = Builder::new();
    b.insert("Stage", Transform::default(), ObjectKind::Stage { width: 16.0, depth: 10.0, height: 1.5 });
    room(&mut b, 40.0, 30.0, 12.0, -8.0);
    let front = ground_support(&mut b, "Front", 18.0, 9.0, 4.0);
    let back = ground_support(&mut b, "Back", 18.0, 9.0, -4.0);
    hang(&mut b, front, "Front", 12, 16.0, 9.0, 4.0, &["generic.spot", "generic.wash"], -35.0, 14.0);
    hang(&mut b, back, "Back", 12, 16.0, 9.0, -4.0, &["generic.beam", "generic.spot"], -20.0, 8.0);
    side_towers(&mut b, 10.5, 6.0, 3);
    b.insert("Backdrop", Transform::at(Vec3::new(0.0, 1.5, -4.8)), drape(16.0, 7.0, DrapeStyle::Pleated, BLACK));
    let riser = ObjectKind::Platform { width: 3.0, depth: 2.0, height: 0.4, skirt: true, casters: true };
    b.insert("Drum riser", Transform::at(Vec3::new(0.0, 1.5, -2.0)), riser);
    pa(&mut b, 10.0, 10.0, 4.5, 12.0, 12, 2.0);
    for i in 0..6 {
        let t = Transform::at(Vec3::new(-6.25 + 2.5 * i as f32, 0.0, 5.45));
        b.insert(format!("Sub {}", i + 1), t, ObjectKind::Speaker { model: SpeakerModel::Sub });
    }
    for i in 0..4 {
        // Wedges at the lip look upstage at the band (yaw 180°).
        let t = Transform { position: Vec3::new(-4.5 + 3.0 * i as f32, 1.5, 4.4), rotation_deg: Vec3::new(0.0, 180.0, 0.0) };
        b.insert(format!("Monitor {}", i + 1), t, ObjectKind::Speaker { model: SpeakerModel::Wedge });
    }
    b.insert("Barrier", Transform::at(Vec3::new(0.0, 0.0, 6.3)), ObjectKind::Barrier { length: 20.0 });
    foh_position(&mut b, 22.0);
    let foh = b.insert("FOH truss", Transform::at(Vec3::new(0.0, 8.0, 16.0)), ObjectKind::truss(12.0));
    for x in [-4.0f32, 4.0] {
        // Flown from the roof (12 m): hook on top of the truss, chain up to the steel.
        b.insert("FOH hoist", Transform::at(Vec3::new(x, 8.15, 16.0)), ObjectKind::Hoist { chain: 12.0 - 8.15 - 0.52 });
    }
    for i in 0..6 {
        let t = Transform { position: Vec3::new(-5.0 + 2.0 * i as f32, 7.82, 16.0), rotation_deg: Vec3::new(-120.0, 0.0, 0.0) };
        b.insert_child(format!("FOH {}", i + 1), foh, t, fixture("generic.par64", FixtureState { dimmer: 0.7, ..Default::default() }));
    }
    b.finish()
}

/// Outdoor festival stage: 18 × 12 m deck, a 12 m ground-support roof with three trusses, side
/// wing towers and thinner haze (the wind takes it).
pub fn outdoor() -> Scene {
    let mut b = Builder::new();
    b.insert("Stage", Transform::default(), ObjectKind::Stage { width: 18.0, depth: 12.0, height: 1.8 });
    b.exec(Command::SetAtmosphere { atmosphere: Atmosphere { density: 0.012, ..Default::default() } });
    let front = ground_support(&mut b, "Front", 20.0, 12.0, 5.0);
    let mid = ground_support(&mut b, "Mid", 20.0, 12.0, 0.0);
    let back = ground_support(&mut b, "Back", 20.0, 12.0, -5.0);
    hang(&mut b, front, "Front", 12, 18.0, 12.0, 5.0, &["generic.wash", "generic.spot"], -40.0, 16.0);
    hang(&mut b, mid, "Mid", 14, 18.0, 12.0, 0.0, &["generic.beam"], -15.0, 4.0);
    hang(&mut b, back, "Back", 12, 18.0, 12.0, -5.0, &["generic.spot", "generic.beam"], -10.0, 10.0);
    side_towers(&mut b, 11.5, 8.0, 4);
    b.insert("Backdrop", Transform::at(Vec3::new(0.0, 1.8, -5.9)), drape(18.0, 9.0, DrapeStyle::Pleated, BLACK));
    let riser = ObjectKind::Platform { width: 3.0, depth: 2.0, height: 0.6, skirt: true, casters: true };
    b.insert("Drum riser", Transform::at(Vec3::new(0.0, 1.8, -2.5)), riser);
    for (side, x) in [("L", -1.0f32), ("R", 1.0)] {
        // PA wings: a ground-support tower each side carrying the hang.
        b.insert(format!("PA tower {side}"), Transform::at(Vec3::new(x * 13.5, 0.0, 5.0)), ObjectKind::Tower { height: 13.0, sleeve: 0.0 });
    }
    pa(&mut b, 13.5, 11.5, 5.6, 12.6, 14, 2.5);
    for i in 0..8 {
        let t = Transform::at(Vec3::new(-8.75 + 2.5 * i as f32, 0.0, 6.45));
        b.insert(format!("Sub {}", i + 1), t, ObjectKind::Speaker { model: SpeakerModel::Sub });
    }
    b.insert("Barrier", Transform::at(Vec3::new(0.0, 0.0, 7.3)), ObjectKind::Barrier { length: 24.0 });
    // Loading ramp up to stage right, rising towards -X (yaw 90°: local -Z turns onto -X).
    let t = Transform { position: Vec3::new(9.0 + 8.0, 0.0, -3.5), rotation_deg: Vec3::new(0.0, 90.0, 0.0) };
    b.insert("Loading ramp", t, ObjectKind::Ramp { width: 2.0, length: 8.0, height: 1.8 });
    let t = Transform { position: Vec3::new(9.0, 1.8, -4.5), rotation_deg: Vec3::new(0.0, 90.0, 0.0) };
    b.insert("Stage rail", t, ObjectKind::Railing { length: 3.0, height: 1.1 });
    foh_position(&mut b, 28.0);
    for i in 0..8 {
        let t = Transform { position: Vec3::new(-7.0 + 2.0 * i as f32, 1.8, -5.6), rotation_deg: Vec3::new(-10.0, 0.0, 0.0) };
        let state = FixtureState { dimmer: 0.9, color: PALETTE[i % 3], ..Default::default() };
        b.insert(format!("Uplight {}", i + 1), t, fixture("generic.ledpar", state));
    }
    b.finish()
}

/// Two vertical truss towers carrying a header truss at `height` (to the header's centre line),
/// `span` apart (tower centres), across the stage at depth `z`. Returns the header truss id.
fn ground_support(b: &mut Builder, name: &str, span: f32, height: f32, z: f32) -> ObjectId {
    for (side, x) in [("L", -span / 2.0), ("R", span / 2.0)] {
        // The header rides the sleeve blocks; a hoist under each top section lifts it.
        let tower = ObjectKind::Tower { height: height + 1.5, sleeve: height };
        b.insert(format!("{name} tower {side}"), Transform::at(Vec3::new(x, 0.0, z)), tower);
        let hook = Vec3::new(x, height + 0.15, z);
        b.insert(
            format!("{name} hoist {side}"),
            Transform::at(hook),
            // Chain up to the underside of the 0.35 m top section.
            ObjectKind::Hoist { chain: height + 1.15 - hook.y - 0.52 },
        );
    }
    b.insert(format!("{name} truss"), Transform::at(Vec3::new(0.0, height, z)), ObjectKind::truss(span))
}

const BLACK: [f32; 3] = [0.02, 0.02, 0.025];

fn drape(width: f32, height: f32, style: DrapeStyle, color: [f32; 3]) -> ObjectKind {
    ObjectKind::Drape { width, height, style, color }
}

/// A flown line array each side at ±`x`, bumper at (`y`, `z`), each on a chain hoist up to `roof`.
fn pa(b: &mut Builder, x: f32, y: f32, z: f32, roof: f32, boxes: u32, splay_deg: f32) {
    for (side, sx) in [("L", -1.0f32), ("R", 1.0)] {
        b.insert(format!("PA {side}"), Transform::at(Vec3::new(sx * x, y, z)), ObjectKind::LineArray { boxes, splay_deg });
        let hook = y + 0.15;
        b.insert(
            format!("PA hoist {side}"),
            Transform::at(Vec3::new(sx * x, hook, z)),
            ObjectKind::Hoist { chain: (roof - hook - 0.52).max(0.05) },
        );
    }
}

/// Front-of-house mix position `z` metres out: a tent over the desk.
fn foh_position(b: &mut Builder, z: f32) {
    b.insert("FOH tent", Transform::at(Vec3::new(0.0, 0.0, z)), ObjectKind::Tent { width: 5.0, depth: 4.0, height: 2.5 });
    b.insert("FOH desk", Transform::at(Vec3::new(0.0, 0.0, z)), ObjectKind::Table { width: 3.0, depth: 1.0, height: 0.85 });
}

/// `n` fixtures hung under `truss` at (`y`, `z`), spread over `width`, aimed downstage by `tilt_deg`.
#[allow(clippy::too_many_arguments)]
fn hang(b: &mut Builder, truss: ObjectId, name: &str, n: usize, width: f32, y: f32, z: f32, types: &[&str], tilt_deg: f32, zoom_deg: f32) {
    for i in 0..n {
        let x = -width / 2.0 + (i as f32 + 0.5) * width / n as f32;
        let fan = (i as f32 / (n.max(2) - 1) as f32 - 0.5) * 40.0;
        let state = FixtureState {
            pan_deg: fan,
            tilt_deg,
            dimmer: 1.0,
            color: PALETTE[(i / 2) % PALETTE.len()],
            zoom_deg,
            shutter_open: true,
            ..Default::default()
        };
        let t = Transform { position: Vec3::new(x, y - 0.18, z), rotation_deg: Vec3::new(180.0, 0.0, 0.0) };
        b.insert_child(format!("{name} {}", i + 1), truss, t, fixture(types[i % types.len()], state));
    }
}

/// A tower on each side of the stage at ±`x`, with `n` washes stacked on it facing centre stage.
fn side_towers(b: &mut Builder, x: f32, height: f32, n: usize) {
    for (side, sx) in [("L", -1.0f32), ("R", 1.0)] {
        let t = Transform { position: Vec3::new(sx * x, height / 2.0, 0.0), rotation_deg: Vec3::new(0.0, 0.0, 90.0) };
        let tower = b.insert(format!("Side tower {side}"), t, ObjectKind::truss(height));
        for i in 0..n {
            let y = height - 0.6 - i as f32 * (height - 2.0) / n as f32;
            // At rest the beam points along local +Y: roll it onto its side, towards centre stage
            // and 15° down.
            let t = Transform { position: Vec3::new(sx * (x - 0.35), y, 0.0), rotation_deg: Vec3::new(0.0, 0.0, sx * 105.0) };
            let state = FixtureState { dimmer: 0.9, color: PALETTE[(i + 1) % PALETTE.len()], zoom_deg: 20.0, ..Default::default() };
            b.insert_child(format!("Side {side}{}", i + 1), tower, t, fixture("generic.wash", state));
        }
    }
}

/// Floor-standing walls around the room: back wall at `back_z`, side walls, no front wall.
fn room(b: &mut Builder, width: f32, depth: f32, height: f32, back_z: f32) {
    let wall = |b: &mut Builder, name: &str, pos: Vec3, len: f32, yaw: f32| {
        let t = Transform { position: pos, rotation_deg: Vec3::new(0.0, yaw, 0.0) };
        b.insert(name, t, ObjectKind::Block { size: Vec3::new(len, height, 0.25), color: [0.16, 0.16, 0.18] });
    };
    wall(b, "Back wall", Vec3::new(0.0, height / 2.0, back_z), width, 0.0);
    let mid = back_z + depth / 2.0;
    wall(b, "Wall L", Vec3::new(-width / 2.0, height / 2.0, mid), depth, 90.0);
    wall(b, "Wall R", Vec3::new(width / 2.0, height / 2.0, mid), depth, 90.0);
}

struct Builder(Document);

impl Builder {
    fn new() -> Self {
        Self(Document::default())
    }
    fn exec(&mut self, cmd: Command) -> ObjectId {
        let out = self.0.execute(cmd).expect("template is valid");
        out.affected.first().copied().unwrap_or_default()
    }
    fn insert(&mut self, name: impl Into<String>, transform: Transform, kind: ObjectKind) -> ObjectId {
        self.exec(Command::Insert { object: SceneObject::new(name, transform, kind), index: None })
    }
    fn insert_child(&mut self, name: impl Into<String>, parent: ObjectId, world: Transform, kind: ObjectKind) -> ObjectId {
        let pw = self.0.scene.world_transform(parent).expect("template parent exists");
        let mut obj = SceneObject::new(name, world.relative_to(pw), kind);
        obj.parent = Some(parent);
        self.exec(Command::Insert { object: obj, index: None })
    }
    fn finish(mut self) -> Scene {
        let plan = dmx::auto_patch(&self.0.scene, DmxAddress { universe: 1, address: 1 }, false);
        let patch = plan.into_iter().map(|(id, p)| Command::SetPatch { id, patch: Some(p) }).collect();
        self.0.execute(Command::Batch { commands: patch }).expect("auto patch is valid");
        self.0.scene
    }
}

fn fixture(type_id: &str, state: FixtureState) -> ObjectKind {
    ObjectKind::Fixture(Fixture { type_id: type_id.into(), mode: 0, patch: None, state })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concert_template_scales_and_is_conflict_free() {
        for n in [1, 24, 100, 500] {
            let s = concert(n);
            let heads = s.fixtures().filter(|(_, f)| f.type_id != "generic.ledpar" && f.type_id != "generic.par64").count();
            assert_eq!(heads, n);
            assert!(dmx::find_conflicts(&s).is_empty());
            assert!(s.fixtures().all(|(_, f)| f.patch.is_some()));
            assert!(s.validate_hierarchy().is_ok());
        }
    }

    #[test]
    fn venue_templates_are_valid_and_towers_stand_up() {
        for (s, n) in [(club(), 12), (arena(), 36), (outdoor(), 54)] {
            assert_eq!(s.fixtures().count(), n);
            assert!(dmx::find_conflicts(&s).is_empty());
            assert!(s.fixtures().all(|(_, f)| f.patch.is_some()));
            assert!(s.validate_hierarchy().is_ok());
            let towers: Vec<_> = s.objects.iter().filter(|o| o.name.contains("tower")).collect();
            assert!(!towers.is_empty());
            // Feet on the floor: a ground-support tower at y = 0, or a vertical truss of length L
            // centred at L/2.
            assert!(towers.iter().all(|o| match o.kind {
                ObjectKind::Tower { .. } => o.transform.position.y.abs() < 1e-4,
                ObjectKind::Truss { length, .. } => (o.transform.position.y - length / 2.0).abs() < 1e-4,
                _ => false,
            }));
            // Every header truss sits on its towers' sleeve blocks.
            for o in s.objects.iter().filter(|o| matches!(o.kind, ObjectKind::Tower { sleeve, .. } if sleeve > 0.0)) {
                let ObjectKind::Tower { sleeve, .. } = o.kind else { unreachable!() };
                let header = o.name.replace(" tower L", " truss").replace(" tower R", " truss");
                let h = s.objects.iter().find(|t| t.name == header).expect("header truss");
                assert!((h.transform.position.y - sleeve).abs() < 1e-4);
            }
        }
        assert!(outdoor().atmosphere.density < Atmosphere::default().density);
    }

    #[test]
    fn theatre_template_is_valid() {
        let s = theatre();
        assert_eq!(s.fixtures().count(), 12);
        assert!(dmx::find_conflicts(&s).is_empty());
        assert!(s.validate_hierarchy().is_ok());
        assert_eq!(s.objects.iter().filter(|o| matches!(o.kind, ObjectKind::Steps { .. })).count(), 3);
    }

    #[test]
    fn template_fixtures_follow_a_moved_truss() {
        for (name, scene) in
            [("concert", concert(12)), ("theatre", theatre()), ("club", club()), ("arena", arena()), ("outdoor", outdoor())]
        {
            let mut doc = Document::new(scene);
            let truss = doc
                .scene
                .objects
                .iter()
                .find(|o| matches!(o.kind, ObjectKind::Truss { .. }) && doc.scene.objects.iter().any(|c| c.parent == Some(o.id)))
                .unwrap_or_else(|| panic!("{name}: expected a truss carrying hung fixtures"));
            let truss_id = truss.id;
            let mut moved = truss.transform;
            let shift = Vec3::new(1.5, -1.0, 2.0);
            moved.position += shift;

            let children: Vec<(ObjectId, Vec3)> = doc
                .scene
                .objects
                .iter()
                .filter(|o| o.parent == Some(truss_id))
                .map(|o| (o.id, doc.scene.world_transform(o.id).unwrap().position))
                .collect();
            assert!(!children.is_empty(), "{name}: truss has children");

            doc.execute(Command::SetTransform { id: truss_id, transform: moved }).unwrap();
            let worlds = doc.scene.world_transforms();
            for (cid, before) in children {
                let after = worlds[&cid].position;
                assert!(after.abs_diff_eq(before + shift, 1e-4), "{name}: child {cid} expected {:?}, got {:?}", before + shift, after);
            }
        }
    }
}
