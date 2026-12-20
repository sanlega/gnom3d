//! Editor layout operations (align, distribute, arrays). Each returns commands for one atomic
//! batch, so the result is a single undo step. Locked objects are left where they are.

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::command::Command;
use crate::scene::{ObjectId, ObjectKind, Scene, SceneObject, Transform};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub const ALL: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
    pub fn index(self) -> usize {
        self as usize
    }
}

/// Unlocked objects of `ids`, without those whose ancestor is also in `ids`: they ride along with
/// it, and moving both would move the child twice.
pub(crate) fn movable<'a>(scene: &'a Scene, ids: &[ObjectId]) -> Result<Vec<&'a SceneObject>, String> {
    let picked: Vec<&SceneObject> = ids
        .iter()
        .map(|&id| scene.get(id).ok_or_else(|| format!("object {id} not found")))
        .filter(|o| o.as_ref().map_or(true, |o| !o.locked))
        .collect::<Result<_, _>>()?;
    // A locked parent stays put, so its children still move on their own.
    let moving: Vec<ObjectId> = picked.iter().map(|o| o.id).collect();
    let has_picked_ancestor = |o: &SceneObject| {
        let mut cur = o.parent;
        for _ in 0..crate::scene::MAX_HIERARCHY_DEPTH {
            let Some(pid) = cur else { return false };
            if moving.contains(&pid) {
                return true;
            }
            cur = scene.get(pid).and_then(|p| p.parent);
        }
        false
    };
    Ok(picked.into_iter().filter(|o| !has_picked_ancestor(o)).collect())
}

fn to_local(o: &SceneObject, world: Transform, worlds: &std::collections::BTreeMap<ObjectId, Transform>) -> Transform {
    match o.parent.and_then(|pid| worlds.get(&pid).copied()) {
        Some(pw) => world.relative_to(pw),
        None => world,
    }
}

/// Put every object at the first one's world coordinate on `axis`.
pub fn align(scene: &Scene, ids: &[ObjectId], axis: Axis) -> Result<Vec<Command>, String> {
    let objs = movable(scene, ids)?;
    let Some(reference) = objs.first() else { return Err("nothing to align".into()) };
    let worlds = scene.world_transforms();
    let v = worlds[&reference.id].position[axis.index()];
    Ok(objs
        .iter()
        .map(|o| {
            let mut w = worlds[&o.id];
            w.position[axis.index()] = v;
            Command::SetTransform { id: o.id, transform: to_local(o, w, &worlds) }
        })
        .collect())
}

/// Space objects evenly on `axis` in world space between the two outermost ones, keeping their order.
pub fn distribute(scene: &Scene, ids: &[ObjectId], axis: Axis) -> Result<Vec<Command>, String> {
    let mut objs = movable(scene, ids)?;
    if objs.len() < 3 {
        return Err("distribute needs at least 3 unlocked objects".into());
    }
    let worlds = scene.world_transforms();
    let k = axis.index();
    objs.sort_by(|a, b| worlds[&a.id].position[k].total_cmp(&worlds[&b.id].position[k]));
    let (lo, hi) = (worlds[&objs[0].id].position[k], worlds[&objs[objs.len() - 1].id].position[k]);
    let step = (hi - lo) / (objs.len() - 1) as f32;
    Ok(objs
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let mut w = worlds[&o.id];
            w.position[k] = lo + step * i as f32;
            Command::SetTransform { id: o.id, transform: to_local(o, w, &worlds) }
        })
        .collect())
}

/// `count - 1` copies of each object: copy k is turned k·`rotate_deg` about the vertical axis
/// through `center`, then moved by k·`offset`. Linear array: rotate 0. Circular: offset 0 and
/// rotate 360/count. Copied fixtures are left unpatched so addresses never collide.
pub fn array(scene: &Scene, ids: &[ObjectId], count: usize, offset: Vec3, rotate_deg: f32, center: Vec3) -> Result<Vec<Command>, String> {
    if !(2..=1000).contains(&count) {
        return Err("array count must be within 2..1000 (including the original)".into());
    }
    if !(offset.is_finite() && rotate_deg.is_finite() && center.is_finite()) {
        return Err("array parameters must be finite".into());
    }
    let worlds = scene.world_transforms();
    let mut cmds = Vec::new();
    for src in ids.iter().map(|&id| scene.get(id).ok_or_else(|| format!("object {id} not found"))) {
        let src = src?;
        let src_world = worlds[&src.id];
        for k in 1..count {
            let q = Quat::from_rotation_y((rotate_deg * k as f32).to_radians());
            let mut o = src.clone();
            o.id = ObjectId(0);
            o.name = format!("{} ({})", src.name, k + 1);
            if src.parent.is_some() {
                let pos = center + q * (src_world.position - center) + offset * k as f32;
                let rot = q * src_world.rotation();
                o.transform = to_local(src, Transform::from_rotation_translation(rot, pos), &worlds);
            } else {
                o.transform.position = center + q * (src.transform.position - center) + offset * k as f32;
                o.transform.rotation_deg.y += rotate_deg * k as f32;
            }
            match &mut o.kind {
                ObjectKind::Fixture(f) => f.patch = None,
                ObjectKind::LedScreen { patch, .. } | ObjectKind::HazeMachine { patch, .. } => *patch = None,
                _ => {}
            }
            cmds.push(Command::Insert { object: o, index: None });
        }
    }
    Ok(cmds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Document, Transform};

    fn doc_with(xs: &[f32]) -> (Document, Vec<ObjectId>) {
        let mut d = Document::default();
        let cmds = xs
            .iter()
            .map(|&x| {
                let kind = ObjectKind::Block { size: Vec3::ONE, color: [1.0; 3] };
                Command::Insert { object: SceneObject::new("b", Transform::at(Vec3::new(x, x, 0.0)), kind), index: None }
            })
            .collect();
        let ids = d.execute(Command::Batch { commands: cmds }).unwrap().affected;
        (d, ids)
    }

    #[test]
    fn align_and_distribute() {
        let (mut d, ids) = doc_with(&[0.0, 7.0, 1.0, 10.0]);
        d.execute(Command::Batch { commands: distribute(&d.scene, &ids, Axis::X).unwrap() }).unwrap();
        let xs: Vec<f32> = ids.iter().map(|&id| d.scene.get(id).unwrap().transform.position.x).collect();
        assert_eq!(xs, [0.0, 20.0 / 3.0, 10.0 / 3.0, 10.0], "order kept, even spacing");
        d.execute(Command::Batch { commands: align(&d.scene, &ids[1..], Axis::Y).unwrap() }).unwrap();
        assert!(ids[1..].iter().all(|&id| d.scene.get(id).unwrap().transform.position.y == 7.0));
        assert_eq!(d.scene.get(ids[0]).unwrap().transform.position.y, 0.0);
        assert!(distribute(&d.scene, &ids[..2], Axis::X).is_err());
    }

    #[test]
    fn circular_array_places_copies_on_the_circle() {
        let (mut d, ids) = doc_with(&[0.0]);
        let cmds = array(&d.scene, &ids, 4, Vec3::ZERO, 90.0, Vec3::new(0.0, 0.0, -5.0)).unwrap();
        let new = d.execute(Command::Batch { commands: cmds }).unwrap().affected;
        let p: Vec<Vec3> = new.iter().map(|&id| d.scene.get(id).unwrap().transform.position).collect();
        assert!(p[0].abs_diff_eq(Vec3::new(5.0, 0.0, -5.0), 1e-4), "+90° about Y turns +Z into +X: {p:?}");
        assert!(p[1].abs_diff_eq(Vec3::new(0.0, 0.0, -10.0), 1e-4), "{p:?}");
        assert_eq!(d.scene.get(new[2]).unwrap().transform.rotation_deg.y, 270.0);
        assert!(array(&d.scene, &ids, 1, Vec3::X, 0.0, Vec3::ZERO).is_err());
    }

    #[test]
    fn array_copies_of_a_haze_machine_are_unpatched() {
        let mut d = crate::Document::default();
        let patch = Some(crate::dmx::DmxAddress { universe: 1, address: 10 });
        let kind = ObjectKind::HazeMachine { output: 0.5, patch, low_fog: false, fill: 0.0 };
        let id = d.execute(Command::Insert { object: SceneObject::new("h", Transform::default(), kind), index: None }).unwrap().affected[0];
        let new = d.execute(Command::Batch { commands: array(&d.scene, &[id], 3, Vec3::X, 0.0, Vec3::ZERO).unwrap() }).unwrap().affected;
        assert!(new.iter().all(|&id| matches!(d.scene.get(id).unwrap().kind, ObjectKind::HazeMachine { patch: None, .. })));
    }

    #[test]
    fn aligning_a_parent_and_its_child_moves_the_child_once() {
        let (mut d, ids) = doc_with(&[5.0, 0.0, 1.0]);
        // ids[2] hangs from ids[1] at local x = 1.
        d.execute(Command::SetParent { id: ids[2], parent: Some(ids[1]), keep_world: true }).unwrap();
        d.execute(Command::Batch { commands: align(&d.scene, &ids, Axis::X).unwrap() }).unwrap();
        let x = |id| d.scene.world_transform(id).unwrap().position.x;
        assert_eq!((x(ids[1]), x(ids[2])), (5.0, 6.0), "the child rides along with its parent");
    }

    #[test]
    fn children_of_a_locked_parent_still_align() {
        let (mut d, ids) = doc_with(&[5.0, 0.0, 1.0]);
        d.execute(Command::SetParent { id: ids[2], parent: Some(ids[1]), keep_world: true }).unwrap();
        d.execute(Command::SetLocked { id: ids[1], locked: true }).unwrap();
        d.execute(Command::Batch { commands: align(&d.scene, &ids, Axis::X).unwrap() }).unwrap();
        let x = |id| d.scene.world_transform(id).unwrap().position.x;
        assert_eq!((x(ids[1]), x(ids[2])), (0.0, 5.0), "the locked truss stays, its fixture aligns");
    }
}
