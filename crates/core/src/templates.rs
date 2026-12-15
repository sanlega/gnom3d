//! Starter scenes. Built through the command bus so they obey the same validation as user edits.

use glam::Vec3;

use crate::command::{Command, Document};
use crate::dmx::{self, DmxAddress};
use crate::scene::{Fixture, FixtureState, ObjectKind, Scene, SceneObject, Transform};

pub fn empty() -> Scene {
    Scene::default()
}

const PALETTE: [[f32; 3]; 6] = [[0.1, 0.3, 1.0], [1.0, 0.1, 0.6], [1.0, 1.0, 1.0], [0.0, 0.8, 1.0], [1.0, 0.45, 0.05], [0.6, 0.1, 1.0]];

/// A 12 × 8 m stage with overhead truss rows carrying `moving_heads` hung moving lights,
/// six LED PARs uplighting the back, two front-light PAR 64s, all auto-patched from 1.001.
pub fn concert(moving_heads: usize) -> Scene {
    let mut cmds = vec![insert("Stage", Transform::default(), ObjectKind::Stage { width: 12.0, depth: 8.0, height: 1.2 })];
    let rows = moving_heads.div_ceil(12).clamp(1, 6);
    let per_row = moving_heads.div_ceil(rows).max(1);
    let length = (per_row as f32 * 0.6).max(12.0);
    let spacing = length / per_row as f32;
    let types = ["generic.spot", "generic.wash", "generic.beam"];
    let mut placed = 0;
    for r in 0..rows {
        let z = if rows == 1 { 0.0 } else { -3.5 + 7.0 * r as f32 / (rows - 1) as f32 };
        let y = 7.5;
        cmds.push(insert(format!("Truss {}", r + 1), Transform::at(Vec3::new(0.0, y, z)), ObjectKind::Truss { length }));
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
            cmds.push(insert(format!("MH {}", placed + 1), t, fixture(types[(r + i) % 3], state)));
            placed += 1;
        }
    }
    for i in 0..6 {
        let x = -5.0 + 2.0 * i as f32;
        let state = FixtureState { dimmer: 0.8, color: PALETTE[i % 2], ..Default::default() };
        let t = Transform { position: Vec3::new(x, 1.2, -3.7), rotation_deg: Vec3::new(-15.0, 0.0, 0.0) };
        cmds.push(insert(format!("Uplight {}", i + 1), t, fixture("generic.ledpar", state)));
    }
    for (i, x) in [-3.0f32, 3.0].into_iter().enumerate() {
        let t = Transform { position: Vec3::new(x, 6.0, 12.0), rotation_deg: Vec3::new(-115.0, x.signum() * 8.0, 0.0) };
        let state = FixtureState { dimmer: 0.7, ..Default::default() };
        cmds.push(insert(format!("Front PAR {}", i + 1), t, fixture("generic.par64", state)));
    }
    patched(cmds)
}

/// Small theatre: 10 × 7 m stage, stairs on both sides, raked audience risers, side walls,
/// a front-of-house lighting bar and an onstage wash truss. Everything patched from 1.001.
pub fn theatre() -> Scene {
    let wall = |name: &str, x: f32, z: f32, len: f32, yaw: f32| {
        let t = Transform { position: Vec3::new(x, 4.0, z), rotation_deg: Vec3::new(0.0, yaw, 0.0) };
        insert(name, t, ObjectKind::Block { size: Vec3::new(len, 8.0, 0.25), color: [0.18, 0.17, 0.2] })
    };
    let mut cmds = vec![
        insert("Stage", Transform::default(), ObjectKind::Stage { width: 10.0, depth: 7.0, height: 1.0 }),
        // Stairs come down towards the audience (+Z): steps rise towards local -Z.
        insert(
            "Stairs L",
            Transform::at(Vec3::new(-4.2, 0.0, 4.6)),
            ObjectKind::Steps { width: 1.2, count: 5, step_depth: 0.3, step_height: 0.2 },
        ),
        insert(
            "Stairs R",
            Transform::at(Vec3::new(4.2, 0.0, 4.6)),
            ObjectKind::Steps { width: 1.2, count: 5, step_depth: 0.3, step_height: 0.2 },
        ),
        // Risers rise away from the stage (yaw 180°: local -Z points to +Z).
        insert(
            "Audience risers",
            Transform { position: Vec3::new(0.0, 0.0, 9.0), rotation_deg: Vec3::new(0.0, 180.0, 0.0) },
            ObjectKind::Steps { width: 14.0, count: 8, step_depth: 0.9, step_height: 0.35 },
        ),
        wall("Wall L", -8.0, 6.0, 20.0, 90.0),
        wall("Wall R", 8.0, 6.0, 20.0, 90.0),
        wall("Back wall", 0.0, -4.0, 16.0, 0.0),
        insert("FOH bar", Transform::at(Vec3::new(0.0, 7.0, 10.0)), ObjectKind::Truss { length: 10.0 }),
        insert("Wash truss", Transform::at(Vec3::new(0.0, 6.5, -1.0)), ObjectKind::Truss { length: 10.0 }),
    ];
    for i in 0..6 {
        let x = -4.5 + 1.8 * i as f32;
        let t = Transform { position: Vec3::new(x, 6.82, 10.0), rotation_deg: Vec3::new(-125.0, 0.0, 0.0) };
        cmds.push(insert(format!("FOH {}", i + 1), t, fixture("generic.par64", FixtureState { dimmer: 0.8, ..Default::default() })));
        let t = Transform { position: Vec3::new(x, 6.32, -1.0), rotation_deg: Vec3::new(180.0, 0.0, 0.0) };
        let state = FixtureState { dimmer: 0.9, color: PALETTE[i % 2], zoom_deg: 30.0, tilt_deg: -10.0, ..Default::default() };
        cmds.push(insert(format!("Wash {}", i + 1), t, fixture("generic.wash", state)));
    }
    patched(cmds)
}

fn patched(cmds: Vec<Command>) -> Scene {
    let mut doc = Document::default();
    doc.execute(Command::Batch { commands: cmds }).expect("template is valid");
    let plan = dmx::auto_patch(&doc.scene, DmxAddress { universe: 1, address: 1 }, false);
    let patch = plan.into_iter().map(|(id, p)| Command::SetPatch { id, patch: Some(p) }).collect();
    doc.execute(Command::Batch { commands: patch }).expect("auto patch is valid");
    doc.scene
}

fn insert(name: impl Into<String>, transform: Transform, kind: ObjectKind) -> Command {
    Command::Insert { object: SceneObject::new(name, transform, kind), index: None }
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
        }
    }

    #[test]
    fn theatre_template_is_valid() {
        let s = theatre();
        assert_eq!(s.fixtures().count(), 12);
        assert!(dmx::find_conflicts(&s).is_empty());
        assert_eq!(s.objects.iter().filter(|o| matches!(o.kind, ObjectKind::Steps { .. })).count(), 3);
    }
}
