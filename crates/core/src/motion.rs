//! Mechanical motion: the physical head follows its target pan/tilt at the type's maximum speed.
//! Used for live viewing. Captures and exports use target values directly (deterministic).

use std::collections::HashMap;

use crate::fixtures;
use crate::scene::{ObjectId, ObjectKind, Scene};

#[derive(Debug, Default)]
pub struct MotionSim {
    current: HashMap<ObjectId, (f32, f32)>,
}

impl MotionSim {
    /// Moves `scene`'s fixtures from their simulated position toward their target by at most
    /// `speed × dt` and writes the simulated position back. Returns true while anything moves.
    pub fn step(&mut self, scene: &mut Scene, dt: f32) -> bool {
        let mut moving = false;
        for o in &mut scene.objects {
            let ObjectKind::Fixture(f) = &mut o.kind else { continue };
            let Some(t) = fixtures::find(&f.type_id).filter(|t| t.is_moving()) else { continue };
            let target = (f.state.pan_deg, f.state.tilt_deg);
            let cur = self.current.entry(o.id).or_insert(target);
            let toward = |c: f32, t: f32, speed: f32| c + (t - c).clamp(-speed * dt, speed * dt);
            cur.0 = toward(cur.0, target.0, t.pan_speed_deg_s);
            cur.1 = toward(cur.1, target.1, t.tilt_speed_deg_s);
            moving |= *cur != target;
            (f.state.pan_deg, f.state.tilt_deg) = *cur;
        }
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Fixture, FixtureState, SceneObject, Transform};

    #[test]
    fn head_moves_at_max_speed() {
        let mut s = Scene::default();
        let mut o = SceneObject::new(
            "s",
            Transform::default(),
            ObjectKind::Fixture(Fixture { type_id: "generic.spot".into(), mode: 0, patch: None, state: FixtureState::default() }),
        );
        o.id = s.alloc_id();
        s.objects.push(o);
        let mut sim = MotionSim::default();
        sim.step(&mut s.clone(), 0.1); // registers the initial position (pan 0)
        if let ObjectKind::Fixture(f) = &mut s.objects[0].kind {
            f.state.pan_deg = 100.0;
        }
        let mut view = s.clone();
        assert!(sim.step(&mut view, 0.1));
        assert_eq!(view.objects[0].fixture().unwrap().state.pan_deg, 20.0); // 200 °/s × 0.1 s
        let mut view = s.clone();
        sim.step(&mut view, 1.0);
        assert_eq!(view.objects[0].fixture().unwrap().state.pan_deg, 100.0);
    }
}
