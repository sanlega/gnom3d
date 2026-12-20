//! Typed command bus. The UI, the CLI and the MCP server all mutate the scene through
//! `Document::execute`, so every change is validated, undoable and reported the same way.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::model::ModelMesh;

use crate::dmx::{self, DmxAddress};
use crate::fixtures;
use crate::scene::{
    Atmosphere, FixtureState, MAX_LED_SCREEN_HEIGHT, MAX_LED_SCREEN_WIDTH, ObjectId, ObjectKind, Scene, SceneObject, Transform,
};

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
    /// Attach `id` to `parent` (or detach with `None`). With `keep_world`, recomputes `id`'s local
    /// transform so its world position and orientation stay unchanged.
    SetParent {
        id: ObjectId,
        parent: Option<ObjectId>,
        #[serde(default = "yes")]
        keep_world: bool,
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
    /// Move an object to a layer (empty for none).
    SetLayer {
        id: ObjectId,
        layer: String,
    },
    /// Set how far each foot of an object reaches (see `ground::rest_commands`); `None` frees it.
    SetFeet {
        id: ObjectId,
        feet: Option<Vec<f32>>,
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
    /// Add a venue capture under `id` (see `splat::import_commands`). Its data only travels inside
    /// the program: one read from JSON is empty and refused.
    AddSplat {
        id: String,
        #[serde(skip)]
        cloud: Arc<crate::splat::SplatCloud>,
    },
    /// Remove a capture that no object shows.
    RemoveSplat {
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

fn yes() -> bool {
    true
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
        ObjectKind::Truss { length, arc_radius, .. } => {
            pos(*length, "length")?;
            if *arc_radius != 0.0 {
                pos(*arc_radius, "arc_radius")?;
                if *arc_radius < 0.5 {
                    return err("arc_radius must be 0 (straight) or at least 0.5 m");
                }
            }
        }
        ObjectKind::Tower { height, sleeve } => {
            pos(*height, "height")?;
            if !(1.0..=40.0).contains(height) {
                return err("tower height must be within 1..40 m");
            }
            if !(sleeve.is_finite() && (0.0..=*height).contains(sleeve)) {
                return err("tower sleeve must be within 0 (none) and the tower height");
            }
        }
        ObjectKind::Hoist { chain } => {
            if !(chain.is_finite() && (0.0..=100.0).contains(chain)) {
                return err("hoist chain must be within 0..100 m");
            }
        }
        ObjectKind::Stand { height } => {
            if !(height.is_finite() && (0.5..=8.0).contains(height)) {
                return err("stand height must be within 0.5..8 m");
            }
        }
        ObjectKind::Platform { width, depth, height, .. } => {
            pos(*width, "width")?;
            pos(*depth, "depth")?;
            pos(*height, "height")?;
            if *height < 0.15 {
                return err("platform height must be at least 0.15 m");
            }
            let (nx, nz) = crate::geometry::platform_modules(*width, *depth);
            if nx * nz > crate::geometry::MAX_PLATFORM_MODULES {
                return err(format!("platform too large: at most {} deck modules of 2 × 1 m", crate::geometry::MAX_PLATFORM_MODULES));
            }
        }
        ObjectKind::Ramp { width, length, height } => {
            pos(*width, "width")?;
            pos(*length, "length")?;
            pos(*height, "height")?;
        }
        ObjectKind::Railing { length, height } => {
            pos(*length, "length")?;
            pos(*height, "height")?;
        }
        ObjectKind::Barrier { length } => {
            pos(*length, "length")?;
            if *length > 1000.0 {
                return err("barrier length must be at most 1000 m");
            }
        }
        ObjectKind::Table { width, depth, height } | ObjectKind::Tent { width, depth, height } => {
            pos(*width, "width")?;
            pos(*depth, "depth")?;
            pos(*height, "height")?;
        }
        ObjectKind::Drape { width, height, color, .. } => {
            pos(*width, "width")?;
            pos(*height, "height")?;
            if !color.iter().all(|c| c.is_finite()) {
                return err("drape color must be finite");
            }
            *color = color.map(|c| c.clamp(0.0, 1.0));
        }
        ObjectKind::LineArray { boxes, splay_deg } => {
            if !(1..=32).contains(boxes) {
                return err("line array boxes must be within 1..32");
            }
            if !(splay_deg.is_finite() && (0.0..=15.0).contains(splay_deg)) {
                return err("line array splay must be within 0..15°");
            }
        }
        ObjectKind::Column { height, diameter } => {
            pos(*height, "height")?;
            pos(*diameter, "diameter")?;
        }
        ObjectKind::Lectern | ObjectKind::Speaker { .. } => {}
        ObjectKind::TrussCorner => {}
        ObjectKind::Steps { width, count, step_depth, step_height } => {
            pos(*width, "width")?;
            pos(*step_depth, "step_depth")?;
            pos(*step_height, "step_height")?;
            if !(1..=200).contains(count) {
                return err("steps count must be within 1..200");
            }
        }
        ObjectKind::Audience { width, depth, spacing } => {
            pos(*width, "width")?;
            pos(*depth, "depth")?;
            if !(0.4..=5.0).contains(spacing) {
                return err("audience spacing must be within 0.4..5 m");
            }
            if crate::geometry::audience_size(*width, *depth, *spacing) > crate::geometry::MAX_AUDIENCE {
                return err(format!("audience too large: at most {} people", crate::geometry::MAX_AUDIENCE));
            }
        }
        ObjectKind::HazeVolume { size, density } => {
            pos(size.x, "size.x")?;
            pos(size.y, "size.y")?;
            pos(size.z, "size.z")?;
            if !(density.is_finite() && (0.0..=2.0).contains(density)) {
                return err("haze density must be within 0..2 (1/m)");
            }
        }
        ObjectKind::HazeMachine { output, patch, fill, .. } => {
            if !(output.is_finite() && (0.0..=1.0).contains(output)) {
                return err("haze machine output must be within 0..1");
            }
            if let Some(p) = patch {
                p.validate()?;
            }
            *fill = fill.clamp(0.0, 1.0);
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
            let before = f.state.clone();
            t.clamp_state(&mut f.state);
            if t.mode_cell_count(f.mode) == 0 {
                f.state.cell_colors.clear(); // a single-cell mode shows (and sends) one colour
            }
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
        ObjectKind::Splat { asset, scale, light_lux, gain, cuts, .. } => {
            if !crate::splat::valid_id(asset) {
                return err(format!("invalid capture id '{asset}'"));
            }
            if !scene.splats.contains_key(asset) {
                warnings.push(format!("the capture '{asset}' is not loaded: its file is missing"));
            }
            if !(1e-4..=1e4).contains(scale) {
                return err("capture scale must be within 0.0001..10000");
            }
            if !(0.0..=100_000.0).contains(light_lux) || !(0.01..=100.0).contains(gain) {
                return err("capture light_lux must be within 0..100000 and gain within 0.01..100");
            }
            if cuts.len() > crate::splat::MAX_CUTS {
                return err(format!("at most {} cuts per capture", crate::splat::MAX_CUTS));
            }
            if cuts.iter().any(|c| !(c.min.is_finite() && c.max.is_finite() && c.min.cmple(c.max).all())) {
                return err("capture cuts need finite corners with min <= max");
            }
        }
        ObjectKind::Camera { fov_y_deg } => {
            if !(fov_y_deg.is_finite() && (1.0..=170.0).contains(fov_y_deg)) {
                return err("camera fov_y_deg must be within 1..170");
            }
        }
        ObjectKind::LedScreen { width, height, pixels_x, pixels_y, patch, pixels, media } => {
            pos(*width, "width")?;
            pos(*height, "height")?;
            if !(1..=MAX_LED_SCREEN_WIDTH).contains(pixels_x) {
                return err(format!("pixels_x must be within 1..={MAX_LED_SCREEN_WIDTH}, got {pixels_x}"));
            }
            if !(1..=MAX_LED_SCREEN_HEIGHT).contains(pixels_y) {
                return err(format!("pixels_y must be within 1..={MAX_LED_SCREEN_HEIGHT}, got {pixels_y}"));
            }
            if let Some(p) = *patch {
                dmx::validate_led_screen_patch(p, *pixels_x, *pixels_y)?;
            }
            let expected = *pixels_x as usize * *pixels_y as usize * 4;
            if !pixels.is_empty() && pixels.len() != expected {
                pixels.clear();
            }
            if let Some(m) = media {
                if m.frames(*pixels_x, *pixels_y) == 0 {
                    // A new pixel grid no longer fits the clip: drop it rather than refuse the resize.
                    *media = None;
                    warnings.push("the screen's picture or clip was removed: it was made for another pixel grid".into());
                } else {
                    m.validate(*pixels_x, *pixels_y).map_err(CommandError)?;
                }
            }
        }
    }
    Ok(warnings)
}

/// Checks every object of a scene read from a file (untrusted) with the same rules as the
/// commands, clamping what commands clamp. Fixtures of an unknown type keep loading (the type may
/// come back), but their patch is still checked.
pub(crate) fn validate_loaded(scene: &mut Scene) -> Result<(), String> {
    check_atmosphere(&scene.atmosphere).map_err(|e| e.0)?;
    for i in 0..scene.objects.len() {
        // Older versions saved control characters in layers (e.g. a tab from MVR): drop them, keep the file.
        scene.objects[i].layer.retain(|c| !c.is_control());
        let o = &scene.objects[i];
        if !o.transform.is_finite() {
            return Err(format!("object {} ('{}') has a non-finite transform", o.id, o.name));
        }
        if let Err(e) = check_layer(&o.layer) {
            return Err(format!("object {} ('{}'): {}", o.id, o.name, e.0));
        }
        let mut kind = o.kind.clone();
        let checked = match &kind {
            ObjectKind::Fixture(f) if fixtures::find(&f.type_id).is_none() => f.patch.map_or(Ok(()), |p| p.validate()).map(|_| ()),
            _ => validate_kind(scene, &mut kind).map(|_| ()),
        };
        checked.map_err(|e| format!("object {} ('{}'): {e}", o.id, o.name))?;
        let o = &mut scene.objects[i];
        check_feet(&kind, &mut o.feet).map_err(|e| format!("object {} ('{}'): {e}", o.id, o.name))?;
        o.kind = kind;
    }
    Ok(())
}

/// Foot lengths are sane and there is one for each foot; those of another shape are dropped.
fn check_feet(kind: &ObjectKind, feet: &mut Option<Vec<f32>>) -> Result<(), CommandError> {
    let Some(f) = feet.as_mut().filter(|f| !f.is_empty()) else { return Ok(()) };
    if f.iter().any(|f| !f.is_finite() || f.abs() >= 1000.0) {
        return err("feet must be within 1000 m of the object");
    }
    if f.len() != crate::geometry::feet(kind).len() {
        f.clear();
    }
    Ok(())
}

/// Strongest wind accepted (m/s): a strong gale; indoors a fan or an open door is 1–3 m/s.
pub const MAX_WIND: f32 = 20.0;

/// Longest layer name accepted.
pub const MAX_LAYER_NAME: usize = 100;

fn check_atmosphere(a: &Atmosphere) -> Result<(), CommandError> {
    if !(a.density.is_finite() && (0.0..=2.0).contains(&a.density)) {
        return err("atmosphere density must be within 0..2 (1/m)");
    }
    if !(a.wind.is_finite() && a.wind.length() <= MAX_WIND) {
        return err(format!("wind must be at most {MAX_WIND} m/s"));
    }
    if !(a.anisotropy.is_finite() && (-0.99..=0.99).contains(&a.anisotropy)) {
        return err("atmosphere anisotropy must be within -0.99..0.99");
    }
    Ok(())
}

/// A layer name fits and has no control characters (they do not survive MVR's XML).
fn check_layer(layer: &str) -> Result<(), CommandError> {
    if layer.chars().count() > MAX_LAYER_NAME {
        return err(format!("layer name longer than {MAX_LAYER_NAME} characters"));
    }
    if layer.chars().any(char::is_control) {
        return err("layer name has control characters");
    }
    Ok(())
}

/// Apply one command. Returns the inverse command (for undo) and what changed.
pub fn apply(scene: &mut Scene, cmd: Command) -> Result<(Command, Outcome), CommandError> {
    let one = |id: ObjectId| Outcome { affected: vec![id], warnings: vec![] };
    Ok(match cmd {
        Command::Insert { mut object, index } => {
            if !object.transform.is_finite() {
                return err("transform contains non-finite values");
            }
            check_layer(&object.layer)?;
            let warnings = validate_kind(scene, &mut object.kind)?;
            check_feet(&object.kind, &mut object.feet)?;
            if object.id.0 == 0 {
                object.id = scene.alloc_id();
            } else if scene.get(object.id).is_some() {
                return err(format!("object id {} already exists", object.id));
            } else {
                scene.next_id = scene.next_id.max(object.id.0 + 1);
            }
            if let Some(pid) = object.parent {
                if scene.get(pid).is_none() {
                    return err(format!("parent object {pid} not found"));
                }
                if pid == object.id || scene.would_cycle(object.id, pid) {
                    return err(format!("parent {pid} of {} would create a cycle", object.id));
                }
                if scene.depth(pid) + 1 + scene.subtree_height(object.id) > crate::scene::MAX_HIERARCHY_DEPTH {
                    return err(format!("hierarchy deeper than {} levels", crate::scene::MAX_HIERARCHY_DEPTH));
                }
            }
            let id = object.id;
            let at = index.unwrap_or(scene.objects.len()).min(scene.objects.len());
            scene.objects.insert(at, object);
            (Command::Delete { id }, Outcome { affected: vec![id], warnings })
        }
        Command::Delete { id } => {
            let Some(index) = scene.index_of(id) else { return err(format!("object {id} not found")) };
            let children: Vec<(ObjectId, Transform, Transform)> = scene
                .objects
                .iter()
                .filter(|o| o.parent == Some(id))
                .map(|o| (o.id, o.transform, scene.world_transform(o.id).unwrap_or(o.transform)))
                .collect();
            let mut affected = vec![id];
            for &(cid, _, world) in &children {
                let c = scene.get_mut(cid).expect("child exists");
                c.parent = None;
                c.transform = world;
                affected.push(cid);
            }
            let object = scene.objects.remove(index);
            let inv = if children.is_empty() {
                Command::Insert { object, index: Some(index) }
            } else {
                let mut commands = Vec::with_capacity(1 + children.len() * 2);
                commands.push(Command::Insert { object, index: Some(index) });
                for (cid, old_local, _) in children {
                    commands.push(Command::SetParent { id: cid, parent: Some(id), keep_world: false });
                    commands.push(Command::SetTransform { id: cid, transform: old_local });
                }
                Command::Batch { commands }
            };
            (inv, Outcome { affected, warnings: vec![] })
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
        Command::SetParent { id, parent, keep_world } => {
            let Some(o) = scene.get(id) else { return err(format!("object {id} not found")) };
            let (old_parent, old_transform) = (o.parent, o.transform);
            if let Some(pid) = parent {
                if scene.get(pid).is_none() {
                    return err(format!("parent object {pid} not found"));
                }
                if scene.would_cycle(id, pid) {
                    return err(format!("setting parent of {id} to {pid} would create a cycle"));
                }
                if scene.depth(pid) + 1 + scene.subtree_height(id) > crate::scene::MAX_HIERARCHY_DEPTH {
                    return err(format!("hierarchy deeper than {} levels", crate::scene::MAX_HIERARCHY_DEPTH));
                }
            }
            let new_transform = if keep_world && old_parent != parent {
                let old_world = scene.world_transform(id).unwrap_or(old_transform);
                match parent.and_then(|pid| scene.world_transform(pid)) {
                    Some(pw) => old_world.relative_to(pw),
                    None => old_world,
                }
            } else {
                old_transform
            };
            let o = find_mut(scene, id)?;
            o.parent = parent;
            o.transform = new_transform;
            let inv = if keep_world && old_parent != parent {
                Command::Batch {
                    commands: vec![
                        Command::SetParent { id, parent: old_parent, keep_world: false },
                        Command::SetTransform { id, transform: old_transform },
                    ],
                }
            } else {
                Command::SetParent { id, parent: old_parent, keep_world: false }
            };
            (inv, one(id))
        }
        Command::SetKind { id, mut kind } => {
            let warnings = validate_kind(scene, &mut kind)?;
            let o = find_mut(scene, id)?;
            // The feet are elsewhere in the new shape: their lengths no longer mean anything.
            let moved = o.feet.as_ref().is_some_and(|f| !f.is_empty()) && crate::geometry::feet(&o.kind) != crate::geometry::feet(&kind);
            let mut inverse = Command::SetKind { id, kind: std::mem::replace(&mut o.kind, kind) };
            if moved {
                let feet = o.feet.replace(Vec::new());
                inverse = Command::Batch { commands: vec![inverse, Command::SetFeet { id, feet }] };
            }
            (inverse, Outcome { affected: vec![id], warnings })
        }
        Command::SetFixtureState { id, state } => {
            let o = find_mut(scene, id)?;
            let ObjectKind::Fixture(f) = &mut o.kind else { return err(format!("object {id} is not a fixture")) };
            let mut state = state;
            let t = fixtures::find(&f.type_id).ok_or_else(|| CommandError(format!("unknown fixture type '{}'", f.type_id)))?;
            t.clamp_state(&mut state);
            if t.mode_cell_count(f.mode) == 0 {
                state.cell_colors.clear(); // a single-cell mode shows (and sends) one colour
            }
            let old = std::mem::replace(&mut f.state, state);
            (Command::SetFixtureState { id, state: old }, one(id))
        }
        Command::SetPatch { id, patch } => {
            let o = find_mut(scene, id)?;
            let old = match &mut o.kind {
                ObjectKind::Fixture(f) => {
                    if let Some(p) = patch {
                        p.validate()?;
                    }
                    std::mem::replace(&mut f.patch, patch)
                }
                ObjectKind::HazeMachine { patch: machine_patch, .. } => {
                    if let Some(p) = patch {
                        p.validate()?;
                    }
                    std::mem::replace(machine_patch, patch)
                }
                ObjectKind::LedScreen { pixels_x, pixels_y, patch: screen_patch, .. } => {
                    if let Some(p) = patch {
                        dmx::validate_led_screen_patch(p, *pixels_x, *pixels_y)?;
                    }
                    std::mem::replace(screen_patch, patch)
                }
                _ => return err(format!("object {id} cannot be patched")),
            };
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
        Command::SetLayer { id, layer } => {
            check_layer(&layer)?;
            let o = find_mut(scene, id)?;
            let old = std::mem::replace(&mut o.layer, layer);
            (Command::SetLayer { id, layer: old }, one(id))
        }
        Command::SetFeet { id, mut feet } => {
            let o = find_mut(scene, id)?;
            check_feet(&o.kind, &mut feet)?;
            let old = std::mem::replace(&mut o.feet, feet);
            (Command::SetFeet { id, feet: old }, one(id))
        }
        Command::SetAtmosphere { atmosphere } => {
            check_atmosphere(&atmosphere)?;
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
        Command::AddSplat { id, cloud } => {
            if !crate::splat::valid_id(&id) || cloud.splats.is_empty() {
                return err("a capture needs a valid id and data: import it from its file");
            }
            if scene.splats.contains_key(&id) {
                return err(format!("capture '{id}' already exists"));
            }
            scene.splats.insert(id.clone(), cloud);
            (Command::RemoveSplat { id }, Outcome::default())
        }
        Command::RemoveSplat { id } => {
            if scene.objects.iter().any(|o| matches!(&o.kind, ObjectKind::Splat { asset, .. } if *asset == id)) {
                return err(format!("capture '{id}' is still used"));
            }
            let Some(cloud) = scene.splats.remove(&id) else { return err(format!("capture '{id}' not found")) };
            (Command::AddSplat { id, cloud }, Outcome::default())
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
    /// Increments on every change; lets views and autosave detect modifications cheaply. Each
    /// document starts in its own range, so opening another show never repeats a revision.
    pub revision: u64,
}

impl Document {
    pub fn new(scene: Scene) -> Self {
        static EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let revision = EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed) << 32;
        Self { scene, revision, ..Default::default() }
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

    /// Like `execute_gesture`, for a different command that ends the interaction: one undo step
    /// takes back both, also what only this one changed.
    pub fn execute_joined(&mut self, key: &str, cmd: Command) -> Result<Outcome, CommandError> {
        let before = (self.gesture.as_deref() == Some(key)).then(|| self.undo.pop()).flatten();
        let done = self.push(cmd, false);
        if let Some(before) = before {
            let last = if done.is_ok() { self.undo.pop() } else { None };
            let mut commands = Vec::new();
            for c in last.into_iter().chain([before]) {
                match c {
                    Command::Batch { commands: more } => commands.extend(more),
                    c => commands.push(c),
                }
            }
            self.undo.push(Command::Batch { commands });
        }
        let out = done?;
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

    #[test]
    fn set_parent_keeps_world_refuses_cycles_and_undoes() {
        let mut d = Document::default();
        let truss = d
            .execute(Command::Insert {
                object: SceneObject::new(
                    "Truss",
                    Transform { position: Vec3::new(0.0, 7.0, -1.0), rotation_deg: Vec3::new(0.0, 90.0, 0.0) },
                    ObjectKind::truss(10.0),
                ),
                index: None,
            })
            .unwrap()
            .affected[0];
        let child = d
            .execute(Command::Insert {
                object: SceneObject::new(
                    "Spot",
                    Transform { position: Vec3::new(0.0, 6.82, -3.0), rotation_deg: Vec3::new(180.0, 0.0, 0.0) },
                    ObjectKind::Fixture(Fixture { type_id: "generic.spot".into(), mode: 0, patch: None, state: Default::default() }),
                ),
                index: None,
            })
            .unwrap()
            .affected[0];

        let before = d.scene.clone();
        let before_world = d.scene.world_transform(child).unwrap();
        d.execute(Command::SetParent { id: child, parent: Some(truss), keep_world: true }).unwrap();
        assert_eq!(d.scene.get(child).unwrap().parent, Some(truss));
        let after_world = d.scene.world_transform(child).unwrap();
        assert!(after_world.position.abs_diff_eq(before_world.position, 1e-4));
        assert!(after_world.rotation().dot(before_world.rotation()).abs() > 0.9999);

        // Moving the truss moves the child in world space.
        d.execute(Command::SetTransform {
            id: truss,
            transform: Transform { position: Vec3::new(2.0, 8.0, -1.0), rotation_deg: Vec3::new(0.0, 90.0, 0.0) },
        })
        .unwrap();
        let moved_world = d.scene.world_transform(child).unwrap();
        assert!(moved_world.position.abs_diff_eq(Vec3::new(2.0, 7.82, -3.0), 1e-4));

        // Cycles are refused: self-parent and ancestor-to-descendant.
        assert!(d.execute(Command::SetParent { id: child, parent: Some(child), keep_world: true }).is_err());
        assert!(d.execute(Command::SetParent { id: truss, parent: Some(child), keep_world: true }).is_err());
        assert!(d.execute(Command::SetParent { id: child, parent: Some(ObjectId(999)), keep_world: true }).is_err());

        // Undo truss move, then undo SetParent -> exact restoration.
        d.undo().unwrap();
        d.undo().unwrap();
        assert_eq!(d.scene, before);
        d.redo().unwrap();
        assert_eq!(d.scene.get(child).unwrap().parent, Some(truss));
    }

    #[test]
    fn deleting_parent_reparents_children_keeping_world_and_undo_restores() {
        let mut d = Document::default();
        let truss = d
            .execute(Command::Insert {
                object: SceneObject::new(
                    "Truss",
                    Transform { position: Vec3::new(1.0, 7.0, 2.0), rotation_deg: Vec3::new(0.0, 45.0, 0.0) },
                    ObjectKind::truss(8.0),
                ),
                index: None,
            })
            .unwrap()
            .affected[0];
        let mut fx = SceneObject::new(
            "Spot",
            Transform { position: Vec3::new(2.0, -0.18, 0.0), rotation_deg: Vec3::new(180.0, 0.0, 0.0) },
            ObjectKind::Fixture(Fixture { type_id: "generic.spot".into(), mode: 0, patch: None, state: Default::default() }),
        );
        fx.parent = Some(truss);
        let child = d.execute(Command::Insert { object: fx, index: None }).unwrap().affected[0];

        let before = d.scene.clone();
        let world_before = d.scene.world_transform(child).unwrap();

        let out = d.execute(Command::Delete { id: truss }).unwrap();
        assert!(out.affected.contains(&truss) && out.affected.contains(&child));
        assert!(d.scene.get(truss).is_none());
        let detached = d.scene.get(child).unwrap();
        assert_eq!(detached.parent, None);
        assert!(detached.transform.position.abs_diff_eq(world_before.position, 1e-4));
        assert!(detached.transform.rotation().dot(world_before.rotation()).abs() > 0.9999);
        assert!(d.scene.validate_hierarchy().is_ok());

        // Undo restores the parent, the child's parent link, and its exact local transform.
        d.undo().unwrap();
        assert_eq!(d.scene, before);

        // Redo deletes the parent again cleanly.
        d.redo().unwrap();
        assert!(d.scene.get(truss).is_none());
        assert_eq!(d.scene.get(child).unwrap().parent, None);
        assert!(d.scene.get(child).unwrap().transform.position.abs_diff_eq(world_before.position, 1e-4));
    }

    #[test]
    fn led_screen_validation_enforces_size_resolution_and_patch_bounds() {
        let mut d = Document::default();
        let make = |w, h, px, py, patch| {
            SceneObject::new(
                "LED",
                Transform::default(),
                ObjectKind::LedScreen { width: w, height: h, pixels_x: px, pixels_y: py, patch, pixels: Vec::new(), media: None },
            )
        };
        assert!(d.execute(Command::Insert { object: make(0.0, 2.0, 16, 9, None), index: None }).is_err());
        assert!(d.execute(Command::Insert { object: make(4.0, -1.0, 16, 9, None), index: None }).is_err());
        assert!(d.execute(Command::Insert { object: make(4.0, 2.0, 0, 9, None), index: None }).is_err());
        assert!(d.execute(Command::Insert { object: make(4.0, 2.0, MAX_LED_SCREEN_WIDTH + 1, 9, None), index: None }).is_err());
        assert!(d.execute(Command::Insert { object: make(4.0, 2.0, 16, MAX_LED_SCREEN_HEIGHT + 1, None), index: None }).is_err());
        assert!(
            d.execute(Command::Insert { object: make(4.0, 2.0, 16, 9, Some(DmxAddress { universe: 1, address: 511 })), index: None })
                .is_err()
        );
        let id = d
            .execute(Command::Insert { object: make(4.0, 2.25, 16, 9, Some(DmxAddress { universe: 1, address: 1 })), index: None })
            .unwrap()
            .affected[0];
        // SetPatch works on LED screens and validates bounds too.
        assert!(d.execute(Command::SetPatch { id, patch: Some(DmxAddress { universe: 1, address: 512 }) }).is_err());
        d.execute(Command::SetPatch { id, patch: Some(DmxAddress { universe: 3, address: 1 }) }).unwrap();
        d.undo().unwrap();
        let ObjectKind::LedScreen { patch, .. } = d.scene.get(id).unwrap().kind else { unreachable!() };
        assert_eq!(patch, Some(DmxAddress { universe: 1, address: 1 }));
    }

    #[test]
    fn layers_are_set_undone_and_bounded() {
        let mut d = Document::default();
        let o = SceneObject::new("T", crate::Transform::default(), ObjectKind::truss(4.0));
        let id = d.execute(Command::Insert { object: o, index: None }).unwrap().affected[0];
        d.execute(Command::SetLayer { id, layer: "Rig".into() }).unwrap();
        assert_eq!(d.scene.get(id).unwrap().layer, "Rig");
        d.undo().unwrap();
        assert_eq!(d.scene.get(id).unwrap().layer, "");
        assert!(d.execute(Command::SetLayer { id, layer: "x".repeat(MAX_LAYER_NAME + 1) }).is_err());
        assert!(d.execute(Command::SetLayer { id, layer: "Foo\nBar".into() }).is_err(), "control characters");
        // A file saved before that rule still opens, without the control characters.
        d.scene.objects[0].layer = "Truss\tFOH".into();
        validate_loaded(&mut d.scene).unwrap();
        assert_eq!(d.scene.objects[0].layer, "TrussFOH");
    }
}
