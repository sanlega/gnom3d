//! Typed command bus. The UI, the CLI and the MCP server all mutate the scene through
//! `Document::execute`, so every change is validated, undoable and reported the same way.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::model::ModelMesh;

use crate::dmx::DmxAddress;
use crate::fixtures;
use crate::scene::{Atmosphere, FixtureState, ObjectId, ObjectKind, Scene, SceneObject, Transform};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Command {
    /// Insert an object. `object.id == 0` gets a fresh id. `index` defaults to the end.
    Insert {
        object: SceneObject,
        #[serde(default)]
        index: Option<usize>,
    },
    Delete {
        id: ObjectId,
    },
    SetName {
        id: ObjectId,
        name: String,
    },
    SetTransform {
        id: ObjectId,
        transform: Transform,
    },
    /// Replace the object's parametric definition (stage size, truss length, fixture...).
    SetKind {
        id: ObjectId,
        kind: ObjectKind,
    },
    SetFixtureState {
        id: ObjectId,
        state: FixtureState,
    },
    SetPatch {
        id: ObjectId,
        patch: Option<DmxAddress>,
    },
    SetVisible {
        id: ObjectId,
        visible: bool,
    },
    SetLocked {
        id: ObjectId,
        locked: bool,
    },
    SetAtmosphere {
        atmosphere: Atmosphere,
    },
    /// Embed a model mesh under `id` (see `model::import_commands`).
    AddAsset {
        id: String,
        mesh: Arc<ModelMesh>,
    },
    /// Remove an embedded mesh that no object references.
    RemoveAsset {
        id: String,
    },
    /// Add, replace or (with `None`) remove a fixture type embedded in the show (GDTF imports).
    SetFixtureType {
        id: String,
        fixture_type: Option<Box<fixtures::FixtureType>>,
    },
    /// Atomic: either every command applies or none does.
    Batch {
        commands: Vec<Command>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandError(pub String);

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for CommandError {}

fn err<T>(msg: impl Into<String>) -> Result<T, CommandError> {
    Err(CommandError(msg.into()))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Outcome {
    pub affected: Vec<ObjectId>,
    pub warnings: Vec<String>,
}

impl Outcome {
    fn merge(&mut self, other: Outcome) {
        for id in other.affected {
            if !self.affected.contains(&id) {
                self.affected.push(id);
            }
        }
        self.warnings.extend(other.warnings);
    }
}

fn find_mut(scene: &mut Scene, id: ObjectId) -> Result<&mut SceneObject, CommandError> {
    scene.get_mut(id).ok_or_else(|| CommandError(format!("object {id} not found")))
}

fn validate_kind(scene: &Scene, kind: &mut ObjectKind) -> Result<Vec<String>, CommandError> {
    let pos = |v: f32, what: &str| {
        if v.is_finite() && v > 0.0 && v < 10_000.0 { Ok(()) } else { err(format!("{what} must be > 0 m and < 10 km, got {v}")) }
    };
    let mut warnings = Vec::new();
    match kind {
        ObjectKind::Stage { width, depth, height } => {
            pos(*width, "width")?;
            pos(*depth, "depth")?;
            pos(*height, "height")?;
        }
        ObjectKind::Truss { length } => pos(*length, "length")?,
        ObjectKind::Steps { width, count, step_depth, step_height } => {
            pos(*width, "width")?;
            pos(*step_depth, "step_depth")?;
            pos(*step_height, "step_height")?;
            if !(1..=200).contains(count) {
                return err("steps count must be within 1..200");
            }
        }
        ObjectKind::Block { size, .. } => {
            pos(size.x, "size.x")?;
            pos(size.y, "size.y")?;
            pos(size.z, "size.z")?;
        }
        ObjectKind::Fixture(f) => {
            let Some(t) = fixtures::find(&f.type_id) else {
                return err(format!("unknown fixture type '{}'", f.type_id));
            };
            if t.mode(f.mode).is_none() {
                return err(format!("fixture type '{}' has no mode {}", f.type_id, f.mode));
            }
            let before = f.state;
            t.clamp_state(&mut f.state);
            if before != f.state {
                warnings.push(format!("{}: state clamped to the fixture's mechanical/optical limits", t.id));
            }
            if let Some(p) = f.patch {
                p.validate()?;
            }
        }
        ObjectKind::Model { asset, .. } => {
            if !scene.assets.contains_key(asset) {
                return err(format!("model asset '{asset}' does not exist"));
            }
        }
        ObjectKind::Camera { fov_y_deg } => {
            if !(fov_y_deg.is_finite() && (1.0..=170.0).contains(fov_y_deg)) {
                return err("camera fov_y_deg must be within 1..170");
            }
        }
    }
    Ok(warnings)
}

/// Apply one command. Returns the inverse command (for undo) and what changed.
pub fn apply(scene: &mut Scene, cmd: Command) -> Result<(Command, Outcome), CommandError> {
    let one = |id: ObjectId| Outcome { affected: vec![id], warnings: vec![] };
    Ok(match cmd {
        Command::Insert { mut object, index } => {
            if !object.transform.is_finite() {
                return err("transform contains non-finite values");
            }
            let warnings = validate_kind(scene, &mut object.kind)?;
            if object.id.0 == 0 {
                object.id = scene.alloc_id();
            } else if scene.get(object.id).is_some() {
                return err(format!("object id {} already exists", object.id));
            } else {
                scene.next_id = scene.next_id.max(object.id.0 + 1);
            }
            let id = object.id;
            let at = index.unwrap_or(scene.objects.len()).min(scene.objects.len());
            scene.objects.insert(at, object);
            (Command::Delete { id }, Outcome { affected: vec![id], warnings })
        }
        Command::Delete { id } => {
            let Some(index) = scene.index_of(id) else { return err(format!("object {id} not found")) };
            let object = scene.objects.remove(index);
            (Command::Insert { object, index: Some(index) }, one(id))
        }
        Command::SetName { id, name } => {
            let o = find_mut(scene, id)?;
            let old = std::mem::replace(&mut o.name, name);
            (Command::SetName { id, name: old }, one(id))
        }
        Command::SetTransform { id, transform } => {
            if !transform.is_finite() {
                return err("transform contains non-finite values");
            }
            let o = find_mut(scene, id)?;
            let old = std::mem::replace(&mut o.transform, transform);
            (Command::SetTransform { id, transform: old }, one(id))
        }
        Command::SetKind { id, mut kind } => {
            let warnings = validate_kind(scene, &mut kind)?;
            let o = find_mut(scene, id)?;
            let old = std::mem::replace(&mut o.kind, kind);
            (Command::SetKind { id, kind: old }, Outcome { affected: vec![id], warnings })
        }
        Command::SetFixtureState { id, state } => {
            let o = find_mut(scene, id)?;
            let ObjectKind::Fixture(f) = &mut o.kind else { return err(format!("object {id} is not a fixture")) };
            let mut state = state;
            let t = fixtures::find(&f.type_id).ok_or_else(|| CommandError(format!("unknown fixture type '{}'", f.type_id)))?;
            t.clamp_state(&mut state);
            let old = std::mem::replace(&mut f.state, state);
            (Command::SetFixtureState { id, state: old }, one(id))
        }
        Command::SetPatch { id, patch } => {
            if let Some(p) = patch {
                p.validate()?;
            }
            let o = find_mut(scene, id)?;
            let ObjectKind::Fixture(f) = &mut o.kind else { return err(format!("object {id} is not a fixture")) };
            let old = std::mem::replace(&mut f.patch, patch);
            (Command::SetPatch { id, patch: old }, one(id))
        }
        Command::SetVisible { id, visible } => {
            let o = find_mut(scene, id)?;
            let old = std::mem::replace(&mut o.visible, visible);
            (Command::SetVisible { id, visible: old }, one(id))
        }
        Command::SetLocked { id, locked } => {
            let o = find_mut(scene, id)?;
            let old = std::mem::replace(&mut o.locked, locked);
            (Command::SetLocked { id, locked: old }, one(id))
        }
        Command::SetAtmosphere { atmosphere } => {
            if !(atmosphere.density.is_finite() && (0.0..=2.0).contains(&atmosphere.density)) {
                return err("atmosphere density must be within 0..2 (1/m)");
            }
            if !(atmosphere.anisotropy.is_finite() && (-0.99..=0.99).contains(&atmosphere.anisotropy)) {
                return err("atmosphere anisotropy must be within -0.99..0.99");
            }
            let old = std::mem::replace(&mut scene.atmosphere, atmosphere);
            (Command::SetAtmosphere { atmosphere: old }, Outcome::default())
        }
        Command::AddAsset { id, mesh } => {
            if scene.assets.contains_key(&id) {
                return err(format!("asset '{id}' already exists"));
            }
            scene.assets.insert(id.clone(), mesh);
            (Command::RemoveAsset { id }, Outcome::default())
        }
        Command::RemoveAsset { id } => {
            if scene.objects.iter().any(|o| matches!(&o.kind, ObjectKind::Model { asset, .. } if *asset == id)) {
                return err(format!("asset '{id}' is still used"));
            }
            let Some(mesh) = scene.assets.remove(&id) else { return err(format!("asset '{id}' not found")) };
            (Command::AddAsset { id, mesh }, Outcome::default())
        }
        Command::SetFixtureType { id, fixture_type } => {
            let in_use = || scene.fixtures().any(|(_, f)| f.type_id == id);
            match &fixture_type {
                Some(t) if t.id != id => return err(format!("fixture type id '{}' does not match '{id}'", t.id)),
                Some(t) => {
                    fixtures::register((**t).clone()).map_err(CommandError)?;
                }
                None if in_use() => return err(format!("fixture type '{id}' is still used")),
                None => {}
            }
            let old = scene.fixture_types.iter().position(|t| t.id == id).map(|i| scene.fixture_types.remove(i));
            if let Some(t) = fixture_type {
                scene.fixture_types.push(*t);
            }
            (Command::SetFixtureType { id, fixture_type: old.map(Box::new) }, Outcome::default())
        }
        Command::Batch { commands } => {
            let mut inverses = Vec::with_capacity(commands.len());
            let mut outcome = Outcome::default();
            for (i, c) in commands.into_iter().enumerate() {
                match apply(scene, c) {
                    Ok((inv, o)) => {
                        inverses.push(inv);
                        outcome.merge(o);
                    }
                    Err(e) => {
                        for inv in inverses.into_iter().rev() {
                            apply(scene, inv).expect("inverse of an applied command must apply");
                        }
                        return err(format!("batch command #{i} failed, batch rolled back: {e}"));
                    }
                }
            }
            inverses.reverse();
            (Command::Batch { commands: inverses }, outcome)
        }
    })
}

const HISTORY_LIMIT: usize = 1000;

/// A scene plus its undo/redo history.
#[derive(Debug, Default)]
pub struct Document {
    pub scene: Scene,
    undo: Vec<Command>,
    redo: Vec<Command>,
    gesture: Option<String>,
    /// Increments on every change; lets views and autosave detect modifications cheaply.
    pub revision: u64,
}

impl Document {
    pub fn new(scene: Scene) -> Self {
        Self { scene, ..Default::default() }
    }

    pub fn execute(&mut self, cmd: Command) -> Result<Outcome, CommandError> {
        self.gesture = None;
        self.push(cmd, false)
    }

    /// Like `execute`, but consecutive calls with the same `key` collapse into one undo step
    /// (slider drags, viewport drags). Call `end_gesture` when the interaction finishes.
    pub fn execute_gesture(&mut self, key: &str, cmd: Command) -> Result<Outcome, CommandError> {
        let merge = self.gesture.as_deref() == Some(key) && !self.undo.is_empty();
        let out = self.push(cmd, merge)?;
        self.gesture = Some(key.to_owned());
        Ok(out)
    }

    pub fn end_gesture(&mut self) {
        self.gesture = None;
    }

    fn push(&mut self, cmd: Command, merge: bool) -> Result<Outcome, CommandError> {
        let (inverse, outcome) = apply(&mut self.scene, cmd)?;
        if !merge {
            self.undo.push(inverse);
            if self.undo.len() > HISTORY_LIMIT {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.revision += 1;
        Ok(outcome)
    }

    pub fn undo(&mut self) -> Result<Outcome, CommandError> {
        self.gesture = None;
        let Some(cmd) = self.undo.pop() else { return err("nothing to undo") };
        let (inverse, outcome) = apply(&mut self.scene, cmd)?;
        self.redo.push(inverse);
        self.revision += 1;
        Ok(outcome)
    }

    pub fn redo(&mut self) -> Result<Outcome, CommandError> {
        self.gesture = None;
        let Some(cmd) = self.redo.pop() else { return err("nothing to redo") };
        let (inverse, outcome) = apply(&mut self.scene, cmd)?;
        self.undo.push(inverse);
        self.revision += 1;
        Ok(outcome)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn history_len(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Fixture;
    use glam::Vec3;

    fn stage() -> SceneObject {
        SceneObject::new("Stage", Transform::default(), ObjectKind::Stage { width: 12.0, depth: 8.0, height: 1.2 })
    }

    #[test]
    fn insert_undo_redo_keeps_stable_ids() {
        let mut d = Document::default();
        let id = d.execute(Command::Insert { object: stage(), index: None }).unwrap().affected[0];
        d.execute(Command::SetTransform { id, transform: Transform::at(Vec3::new(1.0, 0.0, 2.0)) }).unwrap();
        d.undo().unwrap();
        assert_eq!(d.scene.get(id).unwrap().transform.position, Vec3::ZERO);
        d.undo().unwrap();
        assert!(d.scene.objects.is_empty());
        d.redo().unwrap();
        assert_eq!(d.scene.objects[0].id, id, "redo must restore the same id");
        d.redo().unwrap();
        assert_eq!(d.scene.get(id).unwrap().transform.position, Vec3::new(1.0, 0.0, 2.0));
        assert!(!d.can_redo());
        // a fresh insert never reuses the id
        let id2 = d.execute(Command::Insert { object: stage(), index: None }).unwrap().affected[0];
        assert_ne!(id, id2);
    }

    #[test]
    fn failed_batch_rolls_back_everything() {
        let mut d = Document::default();
        let before = d.scene.clone();
        let bad =
            Command::Batch { commands: vec![Command::Insert { object: stage(), index: None }, Command::Delete { id: ObjectId(999) }] };
        assert!(d.execute(bad).is_err());
        assert_eq!(d.scene.objects, before.objects); // ids handed out stay burnt: never reused

        assert!(!d.can_undo());
    }

    #[test]
    fn invalid_values_are_rejected_or_clamped() {
        let mut d = Document::default();
        let s = SceneObject::new("bad", Transform::default(), ObjectKind::Stage { width: -1.0, depth: 1.0, height: 1.0 });
        assert!(d.execute(Command::Insert { object: s, index: None }).is_err());
        let f = SceneObject::new(
            "f",
            Transform::default(),
            ObjectKind::Fixture(Fixture {
                type_id: "generic.spot".into(),
                mode: 0,
                patch: None,
                state: FixtureState { dimmer: 5.0, ..Default::default() },
            }),
        );
        let out = d.execute(Command::Insert { object: f, index: None }).unwrap();
        assert_eq!(out.warnings.len(), 1);
        assert_eq!(d.scene.objects[0].fixture().unwrap().state.dimmer, 1.0);
    }

    #[test]
    fn gestures_collapse_into_one_undo_step() {
        let mut d = Document::default();
        let id = d.execute(Command::Insert { object: stage(), index: None }).unwrap().affected[0];
        for x in 1..=10 {
            d.execute_gesture("drag", Command::SetTransform { id, transform: Transform::at(Vec3::X * x as f32) }).unwrap();
        }
        d.end_gesture();
        assert_eq!(d.history_len().0, 2);
        d.undo().unwrap();
        assert_eq!(d.scene.get(id).unwrap().transform.position, Vec3::ZERO);
    }

    #[test]
    fn commands_roundtrip_as_json() {
        let c = Command::Batch { commands: vec![Command::Insert { object: stage(), index: None }] };
        let j = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<Command>(&j).unwrap(), c);
    }

    #[test]
    fn imported_fixture_types_are_embedded_validated_and_undoable() {
        let mut t = fixtures::find("generic.ledpar").unwrap().clone();
        t.id = "test.imported-par".into();
        t.model = "Imported PAR".into();
        let mut d = Document::default();
        let set = |t: &fixtures::FixtureType| Command::SetFixtureType { id: t.id.clone(), fixture_type: Some(Box::new(t.clone())) };
        d.execute(set(&t)).unwrap();
        assert_eq!(fixtures::find(&t.id).unwrap().model, "Imported PAR");
        let f = SceneObject::new(
            "p",
            Transform::default(),
            ObjectKind::Fixture(Fixture { type_id: t.id.clone(), mode: 0, patch: None, state: Default::default() }),
        );
        d.execute(Command::Insert { object: f, index: None }).unwrap();
        assert!(d.execute(Command::SetFixtureType { id: t.id.clone(), fixture_type: None }).is_err(), "in use");
        // The show file carries the type.
        let json = serde_json::to_string(&d.scene).unwrap();
        let back: Scene = serde_json::from_str(&json).unwrap();
        assert_eq!(back.fixture_types, vec![t.clone()]);
        d.undo().unwrap();
        d.undo().unwrap();
        assert!(d.scene.fixture_types.is_empty());
        // Untrusted data is refused; built-in ids cannot be replaced.
        let mut bad = t.clone();
        bad.beam_angle_deg = (f32::NAN, 10.0);
        assert!(d.execute(set(&bad)).is_err());
        let mut builtin = t.clone();
        builtin.id = "generic.spot".into();
        assert!(d.execute(set(&builtin)).is_err());
    }
}
