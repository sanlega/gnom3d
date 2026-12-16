//! Haze machines over time: how much haze each one has put out (its `fill`), and the plume and
//! room haze that fill gives. All rates are estimates for a typical touring hazer in a medium
//! venue, not measured data.

use std::collections::HashMap;

use glam::Vec3;

use crate::scene::{ObjectId, ObjectKind, Scene};

/// Seconds for a machine at full output to get to about 63 % of its fill.
pub const FILL_TIME_S: f32 = 60.0;
/// Seconds for haze to fall to about 37 % once the machine stops (it settles and drifts away).
pub const DECAY_TIME_S: f32 = 300.0;
/// Extinction (1/m) a full machine adds to the whole room.
pub const ROOM_DENSITY_PER_MACHINE: f32 = 0.02;
/// Extinction (1/m) at the heart of a full machine's plume.
pub const PLUME_DENSITY: f32 = 0.15;
/// Extinction (1/m) of a full low-fog layer: thick enough to hide feet.
pub const LOW_FOG_DENSITY: f32 = 0.8;
/// Speed (m/s) a plume leaves the machine at; wind drifts it while it travels.
pub const PLUME_SPEED: f32 = 3.0;

/// Keeps each machine's fill between frames (the scene shown is rebuilt every frame).
#[derive(Default)]
pub struct HazeSim {
    fill: HashMap<ObjectId, f32>,
}

impl HazeSim {
    /// Advances every machine by `dt` seconds at its current output and writes its fill into
    /// `scene`. Returns true while any fill is still changing.
    pub fn step(&mut self, scene: &mut Scene, dt: f32) -> bool {
        let mut changing = false;
        let dt = dt.clamp(0.0, 1.0);
        for o in &mut scene.objects {
            let ObjectKind::HazeMachine { output, fill, .. } = &mut o.kind else { continue };
            let f = self.fill.entry(o.id).or_insert(0.0);
            let out = output.clamp(0.0, 1.0);
            // df/dt = output·(1 − f)/fill_time − f/decay_time
            let mut next = (*f + (out * (1.0 - *f) / FILL_TIME_S - *f / DECAY_TIME_S) * dt).clamp(0.0, 1.0);
            // Against where it is heading, not this frame's step: tiny steps at high frame rates add
            // up. The last percent of an exponential approach takes as long as the rest and cannot
            // be seen: land on it, so the views stop redrawing.
            let steady = steady_fill(out);
            if (steady - next).abs() < 0.01 {
                next = steady;
            }
            changing |= next != *f;
            *f = next;
            *fill = next;
        }
        changing
    }
}

/// The fill a machine settles at if left at `output` (for still renders that have no clock).
pub fn steady_fill(output: f32) -> f32 {
    let o = output.clamp(0.0, 1.0);
    let rate = o / FILL_TIME_S;
    if rate <= 0.0 { 0.0 } else { rate / (rate + 1.0 / DECAY_TIME_S) }
}

/// Sets every machine of `scene` to its steady fill.
pub fn settle(scene: &mut Scene) {
    for o in &mut scene.objects {
        if let ObjectKind::HazeMachine { output, fill, .. } = &mut o.kind {
            *fill = steady_fill(*output);
        }
    }
}

/// Plume of a machine with `fill` in its local frame: box centre, full size and density. It
/// grows away from the nozzle (+Z) and spreads as the machine keeps running; low fog spreads as
/// a thin layer on the floor instead.
pub fn plume(fill: f32, low_fog: bool) -> (Vec3, Vec3, f32) {
    let f = fill.clamp(0.0, 1.0);
    if low_fog {
        let (spread, height) = (2.0 + 8.0 * f, 0.4 + 0.2 * f);
        return (Vec3::new(0.0, height / 2.0, spread / 2.0), Vec3::new(spread, height, spread), LOW_FOG_DENSITY * f);
    }
    let length = 2.0 + 10.0 * f;
    (Vec3::new(0.0, 1.0 + f, length / 2.0), Vec3::new(2.0 + 6.0 * f, 2.0 + 2.0 * f, length), PLUME_DENSITY * f)
}

/// World offset of a plume `length` metres long in `wind` (m/s): how far the air carries it while
/// it travels half its length at `PLUME_SPEED`. Low fog is heavy and stays on the floor.
pub fn drift(wind: Vec3, length: f32, low_fog: bool) -> Vec3 {
    let w = if low_fog { Vec3::new(wind.x, 0.0, wind.z) } else { wind };
    w * (length / 2.0 / PLUME_SPEED)
}

/// Extinction (1/m) the machines of `scene` add to the whole room.
pub fn room_density(scene: &Scene) -> f32 {
    scene
        .objects
        .iter()
        .filter(|o| o.visible)
        .map(|o| match o.kind {
            ObjectKind::HazeMachine { fill, low_fog: false, .. } => ROOM_DENSITY_PER_MACHINE * fill,
            _ => 0.0,
        })
        .sum::<f32>()
        .min(0.5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{SceneObject, Transform};

    #[test]
    fn a_machine_fills_while_on_and_clears_when_off() {
        let mut scene = Scene::default();
        let mut o = SceneObject::new(
            "Hazer",
            Transform::default(),
            ObjectKind::HazeMachine { output: 1.0, patch: None, low_fog: false, fill: 0.0 },
        );
        o.id = ObjectId(1);
        scene.objects.push(o);
        let fill = |s: &Scene| match s.objects[0].kind {
            ObjectKind::HazeMachine { fill, .. } => fill,
            _ => unreachable!(),
        };
        let mut sim = HazeSim::default();
        for _ in 0..600 {
            sim.step(&mut scene, 0.1); // one minute
        }
        let after_a_minute = fill(&scene);
        assert!((0.4..0.7).contains(&after_a_minute), "{after_a_minute}");
        assert!(room_density(&scene) > 0.0);
        if let ObjectKind::HazeMachine { output, .. } = &mut scene.objects[0].kind {
            *output = 0.0;
        }
        for _ in 0..3000 {
            sim.step(&mut scene, 0.1); // five minutes off
        }
        assert!(fill(&scene) < after_a_minute * 0.4, "haze clears slowly once the machine stops");
        assert!((steady_fill(1.0) - 300.0 / 360.0).abs() < 1e-4);
        assert_eq!(steady_fill(0.0), 0.0);
    }

    #[test]
    fn low_fog_hugs_the_floor_and_wind_carries_plumes() {
        let (centre, size, density) = plume(1.0, true);
        assert!(centre.y - size.y / 2.0 == 0.0 && size.y <= 0.6, "a layer on the floor: {centre:?} {size:?}");
        assert!(density > plume(1.0, false).2, "denser than haze");
        let mut scene = Scene::default();
        let kind = ObjectKind::HazeMachine { output: 1.0, patch: None, low_fog: true, fill: 1.0 };
        scene.objects.push(SceneObject::new("Fog", Transform::default(), kind));
        assert_eq!(room_density(&scene), 0.0, "low fog does not fill the room");
        let wind = Vec3::new(1.5, 1.0, 0.0);
        assert_eq!(drift(wind, 12.0, false), Vec3::new(3.0, 2.0, 0.0), "6 m at 3 m/s: 2 s of 1.5 m/s");
        assert_eq!(drift(wind, 12.0, true).y, 0.0, "fog stays down");
        assert_eq!(drift(Vec3::ZERO, 12.0, false), Vec3::ZERO);
    }

    #[test]
    fn a_machine_keeps_changing_until_it_settles_even_at_144_hz() {
        let mut scene = Scene::default();
        let mut o = SceneObject::new(
            "Hazer",
            Transform::default(),
            ObjectKind::HazeMachine { output: 0.0, patch: None, low_fog: false, fill: 0.0 },
        );
        o.id = ObjectId(1);
        scene.objects.push(o);
        let mut sim = HazeSim::default();
        sim.fill.insert(ObjectId(1), 1.0);
        let mut frames = 0;
        while sim.step(&mut scene, 1.0 / 144.0) {
            frames += 1;
            assert!(frames < 144 * 3600, "never settles");
        }
        assert!(sim.fill[&ObjectId(1)] < 2e-3, "stopped at {}", sim.fill[&ObjectId(1)]);
        if let ObjectKind::HazeMachine { output, .. } = &mut scene.objects[0].kind {
            *output = 8.0 / 255.0; // a low DMX value still starts it
        }
        assert!(sim.step(&mut scene, 1.0 / 144.0));
    }
}
