//! Standing objects on uneven ground: a captured venue, or the decks and steps of the show itself.
//!
//! Decks, towers, tents and other structures stay level: they rest on the highest point under them
//! and each foot reaches down to its own ground (`SceneObject::feet`). Cabinets and barriers lean
//! with the slope. Every person of an audience stands on the ground under them, stands included.

use glam::{Quat, Vec2, Vec3, Vec3Swizzles};
use gnom3d_i18n::t;

use crate::command::Command;
use crate::geometry;
use crate::scene::{ObjectId, ObjectKind, Scene, SceneObject, Transform};

/// Steepest ground a cabinet or a barrier leans with; on anything steeper it stays level.
const MAX_LEAN_DEG: f32 = 25.0;
/// Rays per sample: the median of a small cross forgives a pebble or a stray splat.
const CROSS: [Vec2; 5] = [Vec2::ZERO, Vec2::new(0.04, 0.0), Vec2::new(-0.04, 0.0), Vec2::new(0.0, 0.04), Vec2::new(0.0, -0.04)];

/// Whether an object can be stood on the ground at all (not cameras, haze, captures or flown gear).
pub fn can_rest(kind: &ObjectKind) -> bool {
    !matches!(
        kind,
        ObjectKind::Splat { .. }
            | ObjectKind::Camera { .. }
            | ObjectKind::HazeVolume { .. }
            | ObjectKind::Hoist { .. }
            | ObjectKind::LineArray { .. }
    )
}

fn leans(kind: &ObjectKind) -> bool {
    matches!(kind, ObjectKind::Speaker { .. } | ObjectKind::HazeMachine { .. } | ObjectKind::Barrier { .. } | ObjectKind::Railing { .. })
}

/// What a vertical line crosses, from the top down: height, opacity and the show object it is part of.
type Column = Vec<(f32, f32, Option<ObjectId>)>;

fn columns(scene: &Scene, points: &[Vec2]) -> Vec<Column> {
    let worlds = scene.world_transforms();
    let mut out = vec![Column::new(); points.len()];
    let mut captured = false;
    let mut parts = Vec::new();
    for o in scene.objects.iter().filter(|o| o.visible) {
        let w = worlds.get(&o.id).copied().unwrap_or(o.transform);
        match &o.kind {
            ObjectKind::Splat { asset, scale, cuts, .. } => {
                let Some(cloud) = scene.splats.get(asset) else { continue };
                captured = true;
                let inv = w.rotation().conjugate();
                let origins: Vec<Vec3> =
                    points.iter().map(|p| inv * Vec3::new(p.x - w.position.x, 0.0, p.y - w.position.z) / *scale).collect();
                let down = inv * Vec3::NEG_Y;
                for ((col, hits), from) in out.iter_mut().zip(cloud.hits(&origins, down, cuts, *scale)).zip(&origins) {
                    // Stray splats float far under a capture: below its proxy there is no ground.
                    let inside = hits.into_iter().filter(|(t, _)| (*from + down * *t).y >= cloud.min.y);
                    col.extend(inside.map(|(t, a)| (w.position.y - t * scale, a, None)));
                }
            }
            ObjectKind::Stage { .. }
            | ObjectKind::Platform { .. }
            | ObjectKind::Block { .. }
            | ObjectKind::Ramp { .. }
            | ObjectKind::Steps { .. } => {
                parts.clear();
                let deck = match o.kind {
                    // One solid top: the joints between its modules are no holes to fall through.
                    ObjectKind::Platform { width, depth, height, .. } => {
                        ObjectKind::Block { size: Vec3::new(width, height, depth), color: [0.0; 3] }
                    }
                    _ => o.kind.clone(),
                };
                let lift = if let ObjectKind::Platform { height, .. } = o.kind { height / 2.0 } else { 0.0 };
                let m = w.matrix() * glam::Mat4::from_translation(Vec3::Y * lift);
                geometry::parts_at(scene, &SceneObject { kind: deck, ..o.clone() }, m, &mut parts);
                for (col, p) in out.iter_mut().zip(points) {
                    let from = Vec3::new(p.x, 1000.0, p.y);
                    col.extend(
                        parts
                            .iter()
                            .filter_map(|b| geometry::ray_unit_box(b.matrix, from, Vec3::NEG_Y))
                            .map(|t| (1000.0 - t, 1.0, Some(o.id))),
                    );
                }
            }
            _ => {}
        }
    }
    for col in &mut out {
        if !captured {
            col.push((0.0, 1.0, None)); // the built-in floor
        }
        col.sort_by(|a, b| b.0.total_cmp(&a.0));
    }
    out
}

/// Ground under each of `points`, nearest to the first one outwards, looking down from just above
/// the ground already found next to it: a roof or a balcony over the object is never its floor.
/// Points over a hole in the capture take the height of their nearest neighbour, up to 8 m around.
fn heights(scene: &Scene, points: &[Vec2], base: f32, skip: impl Fn(ObjectId) -> bool) -> Option<Vec<(f32, Option<ObjectId>)>> {
    let look = |points: &[Vec2]| {
        let rays: Vec<Vec2> = points.iter().flat_map(|p| CROSS.map(|c| *p + c)).collect();
        let mut cols = columns(scene, &rays);
        cols.iter_mut().for_each(|c| c.retain(|h| h.2.is_none_or(|id| !skip(id))));
        cols
    };
    let surface = |c: &Column, from: f32| {
        let mut clear = 1.0;
        let hit = c.iter().filter(|h| h.0 <= from).find(|h| {
            clear *= 1.0 - h.1;
            clear < 0.5
        });
        hit.map(|h| (h.0, h.2))
    };
    let read = |cols: &[Column], i: usize, from: f32| {
        let mut found: Vec<_> = cols[i * CROSS.len()..][..CROSS.len()].iter().filter_map(|c| surface(c, from)).collect();
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        (found.len() > CROSS.len() / 2).then(|| found[found.len() / 2])
    };
    let cols = look(points);
    let mut order: Vec<usize> = (0..points.len()).collect();
    order.sort_by(|&a, &b| points[a].distance_squared(points[0]).total_cmp(&points[b].distance_squared(points[0])));
    // Where to start: under the object or, over a hole, on the capture next to it. Buried objects look
    // from higher and higher up, which comes last: over a hole that would find the ceiling.
    let start = |cols: &[Column], i: usize, mut up: std::ops::Range<i32>| up.find_map(|k| read(cols, i, base + (1 << k) as f32));
    let beside = || {
        let near: Vec<Vec2> =
            (0..40).map(|i| points[0] + Vec2::from_angle(i as f32 * std::f32::consts::FRAC_PI_4) * 0.5 * (1 << (i / 8)) as f32).collect();
        let cols = look(&near);
        (0..near.len()).find_map(|i| Some((near[i], start(&cols, i, 0..2).filter(|h| h.1.is_none())?)))
    };
    let first = start(&cols, 0, 0..2).map(|h| (points[0], h)).or_else(beside);
    let first = first.or_else(|| order.iter().find_map(|&i| Some((points[i], start(&cols, i, 2..10)?))))?;
    let mut done = vec![first];
    let nearest = |done: &[(Vec2, (f32, Option<ObjectId>))], p: Vec2| {
        *done.iter().min_by(|a, b| a.0.distance_squared(p).total_cmp(&b.0.distance_squared(p))).expect("not empty")
    };
    let mut out = vec![None; points.len()];
    for &i in &order {
        let (p, h) = nearest(&done, points[i]);
        out[i] = read(&cols, i, h.0 + 0.3 + 0.7 * p.distance(points[i]));
        done.extend(out[i].map(|h| (points[i], h)));
    }
    Some(out.into_iter().zip(points).map(|(h, &p)| h.unwrap_or_else(|| nearest(&done, p).1)).collect())
}

/// Box of the object's parts in the frame `m`.
fn bounds(scene: &Scene, o: &SceneObject, m: glam::Mat4) -> (Vec3, Vec3) {
    let mut parts = Vec::new();
    geometry::parts_at(scene, &SceneObject { feet: None, ..o.clone() }, m, &mut parts);
    let corners = parts
        .iter()
        .flat_map(|p| (0..8).map(|i| p.matrix.transform_point3(Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32) - 0.5)));
    corners.fold((Vec3::MAX, Vec3::MIN), |(lo, hi), c| (lo.min(c), hi.max(c)))
}

/// Plane `y = a·x + b·z + c` along most of the points: reweighted least squares from their median
/// height, so a hole in the capture or a bollard does not tilt it.
fn fit_plane(points: &[Vec3]) -> (f32, f32, f32) {
    let mut ys: Vec<f32> = points.iter().map(|p| p.y).collect();
    ys.sort_by(f32::total_cmp);
    let mut plane = (0.0, 0.0, ys[ys.len() / 2]);
    for _ in 0..12 {
        let weight = |p: &Vec3| 1.0 / (1.0 + ((p.y - plane.0 * p.x - plane.1 * p.z - plane.2) / 0.1).powi(2)).powi(2);
        let total: f32 = points.iter().map(weight).sum();
        let mean = points.iter().map(|p| *p * weight(p)).sum::<Vec3>() / total;
        let (mut xx, mut xz, mut zz, mut xy, mut zy) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for p in points {
            let (d, w) = (*p - mean, weight(p));
            (xx, xz, zz, xy, zy) = (xx + w * d.x * d.x, xz + w * d.x * d.z, zz + w * d.z * d.z, xy + w * d.x * d.y, zy + w * d.z * d.y);
        }
        let det = xx * zz - xz * xz;
        if det < 1e-9 {
            return plane;
        }
        let (a, b) = ((xy * zz - zy * xz) / det, (zy * xx - xy * xz) / det);
        plane = (a, b, mean.y - a * mean.x - b * mean.z);
    }
    plane
}

fn is_under(scene: &Scene, id: ObjectId, root: ObjectId) -> bool {
    let mut cur = Some(id);
    for _ in 0..=crate::scene::MAX_HIERARCHY_DEPTH {
        match cur {
            Some(c) if c == root => return true,
            Some(c) => cur = scene.get(c).and_then(|o| o.parent),
            None => return false,
        }
    }
    false
}

/// Scene being worked on and the commands that lead to it: objects settle one after the other, so a
/// monitor lands on the deck that has just been raised.
struct Job {
    scene: Scene,
    cmds: Vec<Command>,
}

impl Job {
    fn place(&mut self, id: ObjectId, world: Transform, feet: Option<Vec<f32>>) {
        let parent = self.scene.get(id).and_then(|o| o.parent).and_then(|p| self.scene.world_transform(p));
        let transform = parent.map_or(world, |p| world.relative_to(p));
        let o = self.scene.get_mut(id).expect("listed");
        (o.transform, o.feet) = (transform, feet.clone());
        self.cmds.extend([Command::SetTransform { id, transform }, Command::SetFeet { id, feet }]);
    }

    fn get(&self, id: ObjectId) -> (SceneObject, Transform, Quat) {
        let o = self.scene.get(id).expect("listed").clone();
        let w = self.scene.world_transform(id).unwrap_or(o.transform);
        let f = w.rotation() * Vec3::Z;
        (o, w, Quat::from_rotation_y(f.x.atan2(f.z)))
    }

    /// Stands `footed` level at one common height, with `riders` (the truss on the towers, what
    /// hangs from it) moving along: the highest point under any foot sets the lift.
    fn level(&mut self, footed: &[ObjectId], riders: &[ObjectId]) -> Option<()> {
        let group = |scene: &Scene, id: ObjectId| footed.iter().chain(riders).any(|&g| is_under(scene, id, g));
        let mut found = Vec::new();
        let mut lift = f32::MIN;
        for &id in footed {
            let (o, w, yaw) = self.get(id);
            // The middle first: it is where the search for the ground starts.
            let points: Vec<Vec2> = std::iter::once(Vec2::ZERO)
                .chain(geometry::feet(&o.kind))
                .map(|f| (w.position + yaw * Vec3::new(f.x, 0.0, f.y)).xz())
                .collect();
            let h = heights(&self.scene, &points, w.position.y, |other| is_under(&self.scene, other, id))?.split_off(1);
            for (y, _) in h.iter().filter(|h| !h.1.is_some_and(|by| group(&self.scene, by))) {
                lift = lift.max(y - w.position.y);
            }
            found.push((id, w, yaw, h));
        }
        let lift = if lift == f32::MIN { 0.0 } else { lift };
        let moving: Vec<_> = riders.iter().map(|&id| (id, self.get(id).1)).collect();
        let rides = |by: Option<ObjectId>| by.is_some_and(|by| group(&self.scene, by));
        let placed: Vec<_> = found
            .into_iter()
            .map(|(id, w, yaw, h)| {
                let y = w.position.y + lift;
                let drop =
                    |(g, by): (f32, Option<ObjectId>)| ((y - g - if rides(by) { lift } else { 0.0 }).max(0.0) * 1000.0).round() / 1000.0;
                (id, Transform::from_rotation_translation(yaw, w.position.with_y(y)), Some(h.into_iter().map(drop).collect()))
            })
            .collect();
        placed.into_iter().for_each(|(id, w, feet)| self.place(id, w, feet));
        for (id, mut w) in moving {
            w.position.y += lift;
            let feet = self.scene.get(id).and_then(|o| o.feet.clone());
            self.place(id, w, feet);
        }
        Some(())
    }

    /// Everyone on the ground under them; the object itself goes to the ground at its middle.
    fn crowd(&mut self, id: ObjectId) -> Option<()> {
        let (o, w, yaw) = self.get(id);
        let points: Vec<Vec2> = std::iter::once(Vec2::ZERO)
            .chain(geometry::feet(&o.kind))
            .map(|f| (w.position + yaw * Vec3::new(f.x, 0.0, f.y)).xz())
            .collect();
        let h = heights(&self.scene, &points, w.position.y, |other| is_under(&self.scene, other, id))?;
        let y = h[0].0;
        let feet = h[1..].iter().map(|h| ((y - h.0) * 1000.0).round() / 1000.0).collect();
        self.place(id, Transform::from_rotation_translation(yaw, w.position.with_y(y)), Some(feet));
        Some(())
    }

    /// Lays the bottom of the object's box on the ground, leaning with it or as it is turned now.
    /// With `near`, only if it is already close to it: a cabinet on a pole stays up there.
    fn lay(&mut self, id: ObjectId, near: bool) -> Option<()> {
        let (o, w, yaw) = self.get(id);
        let lean = leans(&o.kind);
        let own = if lean { Quat::IDENTITY } else { yaw.conjugate() * w.rotation() };
        let (lo, hi) = bounds(&self.scene, &o, glam::Mat4::from_quat(own));
        if lo.x > hi.x {
            return None; // nothing to see: its model is missing
        }
        let steps = |len: f32| (len / 0.25).ceil().clamp(2.0, 12.0) as u32;
        let (nx, nz) = (steps(hi.x - lo.x), steps(hi.z - lo.z));
        let spot = |i: u32, k: u32| Vec2::new(lo.x + (hi.x - lo.x) * i as f32 / nx as f32, lo.z + (hi.z - lo.z) * k as f32 / nz as f32);
        let local: Vec<Vec2> = std::iter::once(Vec2::new(lo.x + hi.x, lo.z + hi.z) / 2.0)
            .chain((0..=nx).flat_map(|i| (0..=nz).map(move |k| (i, k))).map(|(i, k)| spot(i, k)))
            .collect();
        let points: Vec<Vec2> = local.iter().map(|p| (w.position + yaw * Vec3::new(p.x, 0.0, p.y)).xz()).collect();
        let h = heights(&self.scene, &points, w.position.y + lo.y, |other| is_under(&self.scene, other, id))?;
        let ground: Vec<Vec3> = local.iter().zip(&h).map(|(p, h)| Vec3::new(p.x, h.0, p.y)).collect();
        let mut plane = lean.then(|| fit_plane(&ground));
        plane = plane.filter(|(a, b, _)| a.hypot(*b) <= MAX_LEAN_DEG.to_radians().tan());
        let (a, b, mid) = plane.unwrap_or_default();
        // Raised until no sample is above the plane; what sticks far out of a captured slope is no ground.
        let over = |p: &Vec3| p.y - a * p.x - b * p.z;
        let solid = |(p, h): &(&Vec3, &(f32, Option<ObjectId>))| plane.is_none() || h.1.is_some() || over(p) < mid + 0.3;
        let c = ground.iter().zip(&h).filter(solid).map(|(p, _)| over(p)).fold(f32::MIN, f32::max);
        let c = if c == f32::MIN { ground.iter().map(over).fold(c, f32::max) } else { c };
        let up = Vec3::new(-a, 1.0, -b).normalize();
        if near && w.position.y + lo.y - c > 0.5 {
            return Some(());
        }
        let turn = yaw * Quat::from_rotation_arc(Vec3::Y, up) * own;
        self.place(
            id,
            Transform { position: w.position.with_y(c - lo.y / up.y), ..Transform::from_rotation_translation(turn, w.position) },
            Some(Vec::new()),
        );
        Some(())
    }
}

/// Commands that stand `ids` on the ground under them (see the module). With `together`, the
/// structures among them keep one common height, and the trusses and fixtures of the selection move
/// with them: a roof stays level on a slope. Locked objects are left alone.
pub fn rest_commands(scene: &Scene, ids: &[ObjectId], together: bool) -> Result<Vec<Command>, String> {
    commands(scene, ids, together, |_| true)
}

/// Rests again, after a move, those of `ids` that rested on the ground. Structures that stand at one
/// height, or on a deck among them, keep the shape of the rig: the rest of `ids` goes up with them.
pub fn rest_again_commands(scene: &Scene, ids: &[ObjectId]) -> Result<Vec<Command>, String> {
    let resting: Vec<&SceneObject> = ids.iter().filter_map(|&id| scene.get(id)).filter(|o| o.feet.is_some() && !o.locked).collect();
    if resting.is_empty() {
        return Ok(Vec::new());
    }
    let placed: Vec<(f32, &ObjectKind)> =
        resting.iter().filter(|o| structure(&o.kind)).filter_map(|o| Some((scene.world_transform(o.id)?.position.y, &o.kind))).collect();
    let lowest = placed.iter().map(|p| p.0).fold(f32::MAX, f32::min);
    let on_deck = |y: f32| {
        placed.iter().any(
            |(d, k)| matches!(k, ObjectKind::Platform { height, .. } | ObjectKind::Stage { height, .. } if (d + height - y).abs() < 0.002),
        )
    };
    let together = ids.len() > 1 && !placed.is_empty() && placed.iter().all(|(y, _)| y - lowest < 0.002 || on_deck(*y));
    let resting: Vec<ObjectId> = resting.iter().map(|o| o.id).collect();
    commands(scene, if together { ids } else { &resting }, together, |o| o.feet.is_some())
}

fn crowd(kind: &ObjectKind) -> bool {
    matches!(kind, ObjectKind::Audience { .. })
}

fn structure(kind: &ObjectKind) -> bool {
    !crowd(kind) && !geometry::feet(kind).is_empty()
}

/// `rest_commands`; with `together`, what is not `rests` only goes up with the structures.
fn commands(scene: &Scene, ids: &[ObjectId], together: bool, rests: impl Fn(&SceneObject) -> bool) -> Result<Vec<Command>, String> {
    // Line arrays and hoists never stand on the ground, but go up with the roof they hang from.
    let flown = |k: &ObjectKind| matches!(k, ObjectKind::Hoist { .. } | ObjectKind::LineArray { .. });
    let objs = crate::arrange::movable(scene, ids)?;
    let pick = |f: &dyn Fn(&SceneObject) -> bool| -> Vec<ObjectId> { objs.iter().filter(|o| f(o)).map(|o| o.id).collect() };
    let footed = pick(&|o| structure(&o.kind) && rests(o));
    let riding = together && !footed.is_empty();
    let settle = [pick(&|o| leans(&o.kind) && rests(o)), pick(&|o| crowd(&o.kind) && rests(o))];
    let mut job = Job { scene: scene.clone(), cmds: Vec::new() };
    let mut ok = true;
    if riding {
        // Cabinets and people go up too, to settle from there on the raised deck.
        let riders = pick(&|o| !footed.contains(&o.id) && (can_rest(&o.kind) || flown(&o.kind)));
        ok &= job.level(&footed, &riders).is_some();
    } else {
        // From the bottom up: what stands on something settles after it.
        let worlds = scene.world_transforms();
        let mut own = pick(&|o| can_rest(&o.kind) && rests(o) && !leans(&o.kind) && !crowd(&o.kind));
        own.sort_by(|a, b| worlds[a].position.y.total_cmp(&worlds[b].position.y));
        ok &= own.iter().all(|&id| if footed.contains(&id) { job.level(&[id], &[]) } else { job.lay(id, false) }.is_some());
    }
    ok &= settle[0].iter().all(|&id| job.lay(id, riding).is_some()) && settle[1].iter().all(|&id| job.crowd(id).is_some());
    match job.cmds {
        _ if !ok => Err(t!("there is no ground below").into()),
        c if c.is_empty() => Err(t!("nothing to rest: choose unlocked objects that can stand on the ground").into()),
        c => Ok(c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use crate::scene::SpeakerModel;

    fn add(d: &mut Document, kind: ObjectKind, at: Vec3) -> ObjectId {
        let object = SceneObject::new("o", Transform::at(at), kind);
        d.execute(Command::Insert { object, index: None }).unwrap().affected[0]
    }
    fn rest(d: &mut Document, ids: &[ObjectId], together: bool) {
        let commands = rest_commands(&d.scene, ids, together).unwrap();
        d.execute(Command::Batch { commands }).unwrap();
    }
    fn deck(width: f32, height: f32) -> ObjectKind {
        ObjectKind::Platform { width, depth: 2.0, height, skirt: false, casters: false }
    }
    /// A captured 12 × 8 m room whose floor rises 1 m every 5 towards +X (11.3°).
    fn hillside() -> Document {
        let mut d = Document::default();
        let cloud = crate::splat::load(&crate::splat::sample_room(Vec3::new(12.0, 5.0, 8.0), 0.05, 1.0), "splat").unwrap();
        let tilted = Transform { rotation_deg: Vec3::new(0.0, 0.0, 0.2f32.atan().to_degrees()), ..Default::default() };
        let commands = crate::splat::import_commands(&d.scene, "sala", cloud, tilted, 1.0);
        d.execute(Command::Batch { commands }).unwrap();
        d
    }

    #[test]
    fn a_deck_on_a_slope_stays_level_and_each_leg_reaches_its_ground() {
        let mut d = hillside();
        let id = add(&mut d, deck(4.0, 0.4), Vec3::new(-3.0, 0.0, 2.0));
        rest(&mut d, &[id], false);
        let o = d.scene.get(id).unwrap().clone();
        assert_eq!(o.transform.rotation_deg, Vec3::ZERO);
        let legs = o.feet.clone().unwrap();
        assert!(legs.iter().all(|l| *l >= 0.0) && legs.iter().any(|l| *l < 0.01), "the highest leg touches: {legs:?}");
        for (p, leg) in geometry::feet(&o.kind).into_iter().zip(&legs) {
            let ground = 0.2 * (p.x - 3.0);
            assert!((o.transform.position.y - leg - ground).abs() < 0.03, "leg at {p}: {} vs {ground}", o.transform.position.y - leg);
        }
        // What is drawn ends where the legs do.
        let (lo, hi) = {
            let mut parts = Vec::new();
            geometry::parts(&d.scene, &o, &mut parts);
            let y = |s: f32| parts.iter().map(move |p| p.matrix.transform_point3(Vec3::Y * s).y);
            (y(-0.5).fold(f32::MAX, f32::min), y(0.5).fold(f32::MIN, f32::max))
        };
        let longest = legs.iter().copied().fold(0.0, f32::max);
        assert!((hi - lo - 0.4 - longest).abs() < 1e-3 && (longest - 0.78).abs() < 0.04, "{lo} {hi} {longest}");
        d.undo().unwrap();
        assert_eq!(d.scene.get(id).unwrap().feet, None);
    }

    #[test]
    fn cabinets_lean_with_the_slope_and_people_stand_on_it() {
        let mut d = hillside();
        let sub = add(&mut d, ObjectKind::Speaker { model: SpeakerModel::Sub }, Vec3::new(-3.0, 0.0, -2.0));
        let crowd = add(&mut d, ObjectKind::Audience { width: 4.0, depth: 2.0, spacing: 0.8 }, Vec3::new(-3.0, 0.0, 2.0));
        rest(&mut d, &[sub, crowd], false);
        let up = d.scene.get(sub).unwrap().transform.rotation() * Vec3::Y;
        assert!((up.angle_between(Vec3::Y).to_degrees() - 11.3).abs() < 1.0 && up.x < 0.0, "{up}");
        let o = d.scene.get(crowd).unwrap();
        for (p, f) in geometry::feet(&o.kind).into_iter().zip(o.feet.as_ref().unwrap()) {
            assert!((o.transform.position.y - f - 0.2 * (p.x - 3.0)).abs() < 0.03);
        }
    }

    #[test]
    fn a_roof_keeps_its_shape_when_its_parts_rest_together() {
        let mut d = hillside();
        let a = add(&mut d, ObjectKind::Tower { height: 3.0, sleeve: 0.0 }, Vec3::new(-5.0, 0.0, 2.0));
        let b = add(&mut d, ObjectKind::Tower { height: 3.0, sleeve: 0.0 }, Vec3::new(-1.0, 0.0, 2.0));
        let truss = add(&mut d, ObjectKind::truss(5.0), Vec3::new(-3.0, 3.1, 2.0));
        let stage = add(&mut d, deck(2.0, 0.6), Vec3::new(-3.0, 0.0, 2.0));
        let array = add(&mut d, ObjectKind::LineArray { boxes: 4, splay_deg: 3.0 }, Vec3::new(-3.0, 2.9, 2.0));
        let top = add(&mut d, ObjectKind::Speaker { model: SpeakerModel::PointSource }, Vec3::new(-5.0, 2.0, 3.0));
        let wedge = add(&mut d, ObjectKind::Speaker { model: SpeakerModel::Wedge }, Vec3::new(-3.0, 0.6, 2.0));
        let y = |d: &Document, id| d.scene.get(id).unwrap().transform.position.y;
        let all = d.scene.objects.iter().filter(|o| o.name == "o").map(|o| (o.id, o.transform)).collect::<Vec<_>>();
        for (id, t) in all {
            let transform = Transform { position: t.position - Vec3::Y * 4.0, ..t };
            d.execute(Command::SetTransform { id, transform }).unwrap();
        }
        rest(&mut d, &[a, b, truss, stage, wedge, array, top], true);
        assert!((y(&d, a) - y(&d, b)).abs() < 1e-4 && (y(&d, a) - y(&d, stage)).abs() < 1e-4);
        assert!((y(&d, truss) - y(&d, a) - 3.1).abs() < 1e-4, "the truss rides on the towers");
        assert!((y(&d, array) - y(&d, a) - 2.9).abs() < 1e-4, "and what hangs from it");
        let deck_top = y(&d, stage) + 0.6;
        assert!((y(&d, wedge) - deck_top).abs() < 0.1, "the wedge stays on the deck: {} {deck_top}", y(&d, wedge));
        let longest = |id| d.scene.get(id).unwrap().feet.iter().flatten().copied().fold(0.0, f32::max);
        assert!((y(&d, top) - y(&d, a) - 2.0).abs() < 1e-4, "the cabinet on a pole stays up");
        assert!(longest(a) > longest(b) + 0.7, "the tower downhill gets the longer jacks");
    }

    #[test]
    fn a_hole_in_the_capture_takes_the_floor_around_it_not_the_noise_below() {
        let mut d = hillside();
        let id = d.scene.objects.iter().find(|o| matches!(o.kind, ObjectKind::Splat { .. })).unwrap().id;
        let Some(ObjectKind::Splat { asset, cuts, .. }) = d.scene.get_mut(id).map(|o| &mut o.kind) else { unreachable!() };
        cuts.push(crate::splat::SplatCut { min: Vec3::new(-3.7, -1.0, -2.7), max: Vec3::new(-2.3, 1.0, -1.3), keep_inside: false });
        let asset = asset.clone();
        let mut cloud = (*d.scene.splats[&asset]).clone();
        let noise: Vec<_> = cloud
            .splats
            .iter()
            .filter(|s| s.pos().y.abs() < 0.1 && (s.pos() - Vec3::new(-3.0, 0.0, -2.0)).abs().max_element() < 0.8)
            .copied()
            .collect();
        assert!(!noise.is_empty());
        cloud.splats.extend(noise.into_iter().map(|mut s| {
            s.pos[1] -= 8.0;
            s
        }));
        d.scene.splats.insert(asset, cloud.into());
        let middle = d.scene.get(id).unwrap().transform.matrix().transform_point3(Vec3::new(-3.0, 0.0, -2.0));
        let sub = add(&mut d, ObjectKind::Speaker { model: SpeakerModel::Sub }, middle);
        rest(&mut d, &[sub], false);
        let y = d.scene.get(sub).unwrap().transform.position.y;
        assert!((y - middle.y).abs() < 0.25, "{y} {}", middle.y);
    }

    #[test]
    fn a_hole_or_a_bollard_does_not_tilt_a_barrier() {
        let ground = |x: f32| {
            if x > 3.0 {
                -6.0
            } else if (x + 2.0).abs() < 0.2 {
                1.1
            } else {
                0.05 * x
            }
        };
        let points: Vec<Vec3> = (-20..=20).flat_map(|i| [0.0, 0.4].map(|z| Vec3::new(i as f32 / 4.0, ground(i as f32 / 4.0), z))).collect();
        let (a, b, c) = fit_plane(&points);
        assert!((a - 0.05).abs() < 0.005 && b.abs() < 0.01 && c.abs() < 0.02, "{a} {b} {c}");
    }

    #[test]
    fn resting_again_keeps_the_rig_and_leaves_loose_things_alone() {
        let mut d = hillside();
        let at = |x: f32, y: f32| Vec3::new(x, y, 2.0);
        let a = add(&mut d, ObjectKind::Tower { height: 3.0, sleeve: 0.0 }, at(-5.0, 0.0));
        let b = add(&mut d, ObjectKind::Tower { height: 3.0, sleeve: 0.0 }, at(-1.0, 0.0));
        let stage = add(&mut d, deck(2.0, 0.6), at(-3.0, 0.0));
        let table = add(&mut d, deck(1.0, 0.2), at(-3.0, 0.6));
        let truss = add(&mut d, ObjectKind::truss(5.0), at(-3.0, 3.1));
        let all = [a, b, stage, table, truss];
        rest(&mut d, &all, true);
        let loose = add(&mut d, deck(1.0, 0.2), at(2.0, 4.0));
        let y = |d: &Document, id| d.scene.get(id).unwrap().transform.position.y;
        let state = |d: &Document| d.scene.objects.iter().map(|o| (o.id, o.transform, o.feet.clone())).collect::<Vec<_>>();
        let before = state(&d);
        // A drag in two steps, as the viewport does it, and the rest that ends it.
        for _ in 0..2 {
            let ids = all.iter().chain([&loose]);
            let commands = ids.map(|&id| {
                let t = d.scene.get(id).unwrap().transform;
                Command::SetTransform { id, transform: Transform { position: t.position + Vec3::X, ..t } }
            });
            let commands = commands.collect();
            d.execute_gesture("drag", Command::Batch { commands }).unwrap();
        }
        let commands = rest_again_commands(&d.scene, &[a, b, stage, table, truss, loose]).unwrap();
        d.execute_joined("drag", Command::Batch { commands }).unwrap();
        for (id, above) in [(b, 0.0), (stage, 0.0), (table, 0.6), (truss, 3.1)] {
            assert!((y(&d, id) - y(&d, a) - above).abs() < 2e-3, "{id}: {} {}", y(&d, id), y(&d, a));
        }
        assert_eq!(d.scene.get(loose).unwrap().feet, None);
        let after = state(&d);
        d.undo().unwrap();
        assert_eq!(state(&d), before);
        d.redo().unwrap();
        assert_eq!(state(&d), after);
    }

    #[test]
    fn steep_ground_and_steps_never_bury_a_cabinet() {
        let mut d = Document::default();
        add(&mut d, deck(4.0, 1.0), Vec3::ZERO);
        let sub = add(&mut d, ObjectKind::Speaker { model: SpeakerModel::Sub }, Vec3::new(2.0, 1.0, 0.0));
        let (tall, low) = (ObjectKind::Block { size: Vec3::ONE, color: [1.0; 3] }, ObjectKind::Block { size: Vec3::ONE, color: [1.0; 3] });
        let (top, under) = (add(&mut d, tall, Vec3::new(9.0, 5.0, 0.0)), add(&mut d, low, Vec3::new(9.0, 3.0, 0.0)));
        rest(&mut d, &[sub, top, under], false);
        let y = |id| d.scene.get(id).unwrap().transform.position.y;
        let up = d.scene.get(sub).unwrap().transform.rotation() * Vec3::Y;
        assert!(y(sub) > 0.99 && up.y > 0.999, "{} {up}", y(sub));
        assert!((y(under) - 0.5).abs() < 1e-3 && (y(top) - 1.5).abs() < 1e-3, "stacked: {} {}", y(under), y(top));
        let hoist = add(&mut d, ObjectKind::Hoist { chain: 1.0 }, Vec3::Y * 5.0);
        assert!(rest_commands(&d.scene, &[hoist], true).is_err());
    }

    #[test]
    fn foot_lengths_follow_the_shape_and_are_checked() {
        let mut d = Document::default();
        let id = add(&mut d, deck(4.0, 1.0), Vec3::ZERO);
        rest(&mut d, &[id], false);
        let was = d.scene.get(id).unwrap().feet.clone();
        assert!(was.as_ref().is_some_and(|f| !f.is_empty()));
        d.execute(Command::SetKind { id, kind: deck(2.0, 1.0) }).unwrap();
        assert_eq!(d.scene.get(id).unwrap().feet, Some(Vec::new()));
        d.undo().unwrap();
        assert_eq!(d.scene.get(id).unwrap().feet, was);
        let mut object = d.scene.get(id).unwrap().clone();
        (object.id, object.feet) = (ObjectId(0), Some(vec![f32::NAN]));
        assert!(d.execute(Command::Insert { object, index: None }).is_err());
        d.scene.get_mut(id).unwrap().feet = Some(vec![1e20]);
        assert!(crate::command::validate_loaded(&mut d.scene).is_err());
    }

    #[test]
    fn without_a_capture_things_stand_on_the_floor_and_on_decks() {
        let mut d = Document::default();
        let stage = add(&mut d, deck(4.0, 1.0), Vec3::new(0.0, 3.0, 0.0));
        let block = ObjectKind::Block { size: Vec3::splat(0.5), color: [1.0; 3] };
        let (on, off) = (add(&mut d, block.clone(), Vec3::new(0.0, 5.0, 0.0)), add(&mut d, block, Vec3::new(9.0, -4.0, 0.0)));
        rest(&mut d, &[stage, on, off], false);
        let y = |id| d.scene.get(id).unwrap().transform.position.y;
        assert!(y(stage).abs() < 1e-3 && (y(on) - 1.25).abs() < 1e-3 && (y(off) - 0.25).abs() < 1e-3, "{} {} {}", y(stage), y(on), y(off));
        let cam = add(&mut d, ObjectKind::Camera { fov_y_deg: 50.0 }, Vec3::Y);
        assert!(rest_commands(&d.scene, &[cam], false).is_err());
        let feet = Some(vec![f32::NAN]);
        assert!(d.execute(Command::SetFeet { id: stage, feet }).is_err());
    }
}
