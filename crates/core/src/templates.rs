//! Starter scenes. Built through the command bus so they obey the same validation as user edits.

use glam::Vec3;

use crate::command::{Command, Document};
use crate::dmx::{self, DmxAddress};
use crate::scene::{Atmosphere, Fixture, FixtureState, ObjectId, ObjectKind, Scene, SceneObject, Transform};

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
        let truss = b.insert(format!("Truss {}", r + 1), Transform::at(Vec3::new(0.0, y, z)), ObjectKind::Truss { length });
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
    let foh_bar = b.insert("FOH bar", Transform::at(Vec3::new(0.0, 7.0, 10.0)), ObjectKind::Truss { length: 10.0 });
    let wash_truss = b.insert("Wash truss", Transform::at(Vec3::new(0.0, 6.5, -1.0)), ObjectKind::Truss { length: 10.0 });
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
    let foh = b.insert("FOH truss", Transform::at(Vec3::new(0.0, 8.0, 16.0)), ObjectKind::Truss { length: 12.0 });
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
        // A truss runs along local X: turned 90° about Z it stands up.
        let t = Transform { position: Vec3::new(x, height / 2.0, z), rotation_deg: Vec3::new(0.0, 0.0, 90.0) };
        b.insert(format!("{name} tower {side}"), t, ObjectKind::Truss { length: height });
    }
    b.insert(format!("{name} truss"), Transform::at(Vec3::new(0.0, height, z)), ObjectKind::Truss { length: span })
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
        let tower = b.insert(format!("Side tower {side}"), t, ObjectKind::Truss { length: height });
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
            // Feet on the floor: a vertical truss of length L centred at L/2.
            assert!(
                towers
                    .iter()
                    .all(|o| matches!(o.kind, ObjectKind::Truss { length } if (o.transform.position.y - length / 2.0).abs() < 1e-4))
            );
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
