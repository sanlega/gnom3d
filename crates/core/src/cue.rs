//! Cues: recorded fixture looks, recalled with a fade.

use serde::{Deserialize, Serialize};

use crate::command::Command;
use crate::scene::{FixtureState, ObjectId, ObjectKind, Scene};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cue {
    pub name: String,
    /// Crossfade time in seconds when the cue is recalled.
    pub fade_s: f32,
    /// Fixtures the cue owns; others keep their state when it is recalled.
    pub states: Vec<(ObjectId, FixtureState)>,
}

pub const MAX_FADE_S: f32 = 600.0;

/// Snapshot of the given fixtures (every fixture when `ids` is empty).
pub fn record(scene: &Scene, name: &str, fade_s: f32, ids: &[ObjectId]) -> Cue {
    let states = scene
        .objects
        .iter()
        .filter(|o| ids.is_empty() || ids.contains(&o.id))
        .filter_map(|o| match &o.kind {
            ObjectKind::Fixture(f) => Some((o.id, f.state)),
            _ => None,
        })
        .collect();
    Cue { name: name.to_owned(), fade_s, states }
}

/// State `t` (0..1) of the way from `a` to `b`. A shutter that opens does so at the start, one that
/// closes at the end, so the dimmer fade stays visible either way.
pub fn blend(a: &FixtureState, b: &FixtureState, t: f32) -> FixtureState {
    let t = t.clamp(0.0, 1.0);
    let l = |x: f32, y: f32| x + (y - x) * t;
    FixtureState {
        pan_deg: l(a.pan_deg, b.pan_deg),
        tilt_deg: l(a.tilt_deg, b.tilt_deg),
        dimmer: l(a.dimmer, b.dimmer),
        color: [l(a.color[0], b.color[0]), l(a.color[1], b.color[1]), l(a.color[2], b.color[2])],
        zoom_deg: l(a.zoom_deg, b.zoom_deg),
        shutter_open: if t >= 1.0 { b.shutter_open } else { a.shutter_open || b.shutter_open },
    }
}

/// Commands that put the scene `t` of the way from `from` (states at GO) to `cue`. Fixtures that
/// no longer exist are skipped.
pub fn fade_commands(scene: &Scene, from: &[(ObjectId, FixtureState)], cue: &Cue, t: f32) -> Command {
    let commands = cue
        .states
        .iter()
        .filter(|(id, _)| matches!(scene.get(*id).map(|o| &o.kind), Some(ObjectKind::Fixture(_))))
        .map(|(id, to)| {
            let start = from.iter().find(|(f, _)| f == id).map_or(to, |(_, s)| s);
            Command::SetFixtureState { id: *id, state: blend(start, to, t) }
        })
        .collect();
    Command::Batch { commands }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Document, templates};

    #[test]
    fn blend_interpolates_and_switches_shutter_at_the_right_end() {
        let a = FixtureState { dimmer: 0.0, pan_deg: -90.0, shutter_open: false, ..Default::default() };
        let b = FixtureState { dimmer: 1.0, pan_deg: 90.0, ..Default::default() };
        let m = blend(&a, &b, 0.5);
        assert_eq!((m.dimmer, m.pan_deg, m.shutter_open), (0.5, 0.0, true));
        assert!(!blend(&b, &a, 0.99).dimmer.is_nan() && blend(&b, &a, 0.99).shutter_open);
        assert!(!blend(&b, &a, 1.0).shutter_open);
    }

    #[test]
    fn recorded_cue_recalls_the_look_and_undoes_in_one_step() {
        let mut doc = Document::new(templates::concert(4));
        let look = record(&doc.scene, "look", 2.0, &[]);
        assert!(look.states.len() >= 4);
        doc.execute(Command::SetCues { cues: vec![look.clone()] }).unwrap();
        // Blackout, then recall the cue through a fade.
        let off: Vec<_> =
            look.states.iter().map(|(id, s)| Command::SetFixtureState { id: *id, state: FixtureState { dimmer: 0.0, ..*s } }).collect();
        doc.execute(Command::Batch { commands: off }).unwrap();
        let from = record(&doc.scene, "", 0.0, &[]).states;
        for t in [0.25, 0.5, 1.0] {
            doc.execute_gesture("go", fade_commands(&doc.scene, &from, &doc.scene.cues[0], t)).unwrap();
        }
        assert_eq!(record(&doc.scene, "look", 2.0, &[]), look);
        doc.undo().unwrap();
        assert_eq!(record(&doc.scene, "", 0.0, &[]).states, from);
        doc.undo().unwrap();
        doc.undo().unwrap();
        assert!(doc.scene.cues.is_empty());
    }
}
