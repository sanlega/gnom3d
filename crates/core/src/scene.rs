use glam::{EulerRot, Mat4, Quat, Vec3};
use gnom3d_i18n::t;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::model::ModelMesh;

use crate::dmx::DmxAddress;

/// Stable, unique identifier of a scene object. Never reused inside a project.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ObjectId(pub u64);

impl std::fmt::Display for ObjectId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    /// Metres.
    pub position: Vec3,
    /// Euler angles in degrees, applied yaw (Y), then pitch (X), then roll (Z).
    pub rotation_deg: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self { position: Vec3::ZERO, rotation_deg: Vec3::ZERO }
    }
}

impl Transform {
    pub fn at(position: Vec3) -> Self {
        Self { position, rotation_deg: Vec3::ZERO }
    }
    pub fn rotation(&self) -> Quat {
        let r = self.rotation_deg * (std::f32::consts::PI / 180.0);
        Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z)
    }
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_rotation_translation(self.rotation(), self.position)
    }
    pub fn from_rotation_translation(rotation: Quat, position: Vec3) -> Self {
        let (yaw, pitch, roll) = rotation.normalize().to_euler(EulerRot::YXZ);
        let deg = 180.0 / std::f32::consts::PI;
        Self { position, rotation_deg: Vec3::new(pitch * deg, yaw * deg, roll * deg) }
    }
    pub fn from_matrix(m: Mat4) -> Self {
        let (_, rot, pos) = m.to_scale_rotation_translation();
        Self::from_rotation_translation(rot, pos)
    }
    /// Compose `self` (parent world) × `local` = child world.
    pub fn compose(self, local: Self) -> Self {
        if self.rotation_deg == Vec3::ZERO {
            return Self { position: self.position + local.position, rotation_deg: local.rotation_deg };
        }
        let r = self.rotation();
        Self::from_rotation_translation(r * local.rotation(), self.position + r * local.position)
    }
    /// Express `self` (a world transform) in `parent`'s local space: `parent.compose(result) == self`.
    pub fn relative_to(self, parent: Self) -> Self {
        if parent.rotation_deg == Vec3::ZERO {
            return Self { position: self.position - parent.position, rotation_deg: self.rotation_deg };
        }
        let inv_r = parent.rotation().conjugate();
        Self::from_rotation_translation(inv_r * self.rotation(), inv_r * (self.position - parent.position))
    }
    pub fn is_finite(&self) -> bool {
        self.position.is_finite() && self.rotation_deg.is_finite()
    }
}

/// Maximum pixel grid dimensions of a DMX-driven LED screen (untrusted data & bandwidth bound).
pub const MAX_LED_SCREEN_WIDTH: u16 = 64;
pub const MAX_LED_SCREEN_HEIGHT: u16 = 36;
/// Whole RGB pixels packed per 512-channel DMX universe (`512 / 3 = 170`; channels 511–512 unused).
pub const LED_SCREEN_PIXELS_PER_UNIVERSE: usize = 512 / 3;

/// Live, controllable state of a luminaire. Values are always inside the type's mechanical range.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FixtureState {
    pub pan_deg: f32,
    pub tilt_deg: f32,
    /// 0..1, linear light output.
    pub dimmer: f32,
    /// Linear emitter levels 0..1 (additive mixing). Fixed-colour fixtures ignore it.
    pub color: [f32; 3],
    /// Beam angle (full angle, 50 % of peak intensity) in degrees.
    pub zoom_deg: f32,
    pub shutter_open: bool,
    /// Flashes per second while the shutter strobes; 0 = steady light.
    pub strobe_hz: f32,
    /// Iris closure: 0 = open, 1 = smallest aperture.
    pub iris: f32,
    /// Frost 0..1: widens and softens the beam.
    pub frost: f32,
    /// Gobo slot: 0 = open, 1..=`fixtures::GOBO_COUNT`.
    pub gobo: u8,
    /// Gobo rotation in revolutions per minute (sign = direction).
    pub gobo_rpm: f32,
    /// Three-facet prism in the beam.
    pub prism: bool,
    /// Prism rotation in revolutions per minute.
    pub prism_rpm: f32,
    /// Per-cell linear RGB colours (0..1) for multi-cell pixel fixtures. Empty means every cell
    /// uses `color` (single-cell mode).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cell_colors: Vec<[f32; 3]>,
}

impl Default for FixtureState {
    fn default() -> Self {
        Self {
            pan_deg: 0.0,
            tilt_deg: 0.0,
            dimmer: 0.0,
            color: [1.0; 3],
            zoom_deg: 20.0,
            shutter_open: true,
            strobe_hz: 0.0,
            iris: 0.0,
            frost: 0.0,
            gobo: 0,
            gobo_rpm: 0.0,
            prism: false,
            prism_rpm: 0.0,
            cell_colors: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fixture {
    /// Id in the fixture library (`fixtures::find`).
    pub type_id: String,
    #[serde(default)]
    pub mode: usize,
    #[serde(default)]
    pub patch: Option<DmxAddress>,
    #[serde(default)]
    pub state: FixtureState,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ObjectKind {
    /// Rectangular deck. Origin at the centre of the floor footprint; top surface at `height`.
    Stage {
        width: f32,
        depth: f32,
        height: f32,
    },
    /// Generic truss (~290 mm class), running along local X, centred on the origin. With an
    /// `arc_radius` it bends in the local XZ plane around the origin (the centre of the circle),
    /// its middle at +Z; a `length` of 2π·radius or more closes it into a ring.
    Truss {
        length: f32,
        #[serde(default, skip_serializing_if = "TrussProfile::is_box")]
        profile: TrussProfile,
        #[serde(default, skip_serializing_if = "is_zero")]
        arc_radius: f32,
    },
    /// Generic truss junction box (~290 mm cube, `TRUSS_CORNER_SIZE`) centred on the origin: corners,
    /// T and cross joints, where a truss end meets any of its six faces.
    TrussCorner,
    /// Generic solid box, centred on the origin.
    Block {
        size: Vec3,
        color: [f32; 3],
    },
    Fixture(Fixture),
    /// Imported mesh (see `model`), referencing an embedded asset of the scene.
    Model {
        asset: String,
        color: [f32; 3],
    },
    /// Gaussian splat capture of a real venue (see `splat`), `scale` metres per unit of the file.
    Splat {
        asset: String,
        scale: f32,
        /// House light, in lux: fills the venue (and everything in it) evenly. 0 leaves it to the show.
        light_lux: f32,
        /// Brightness of the captured colours, for venues shot too dark or too bright.
        #[serde(default = "one")]
        gain: f32,
        /// Draw the collision mesh instead of the capture.
        #[serde(default)]
        show_proxy: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        cuts: Vec<crate::splat::SplatCut>,
    },
    /// Solid flight of steps rising towards local -Z, origin at the front bottom edge centre.
    /// Small steps make stairs, large ones audience risers.
    Steps {
        width: f32,
        count: u32,
        step_depth: f32,
        step_height: f32,
    },
    /// Viewpoint. Looks along local -Z (glTF convention), Y up.
    Camera {
        fov_y_deg: f32,
    },
    /// DMX-driven LED video wall centred on the origin, facing local +Z (towards the audience),
    /// with a thin dark cabinet behind it. Pixels are RGB in row-major order (top-left to
    /// bottom-right), spanning consecutive DMX universes from `patch` (`170` pixels per universe).
    LedScreen {
        width: f32,
        height: f32,
        pixels_x: u16,
        pixels_y: u16,
        #[serde(default)]
        patch: Option<DmxAddress>,
        /// Live RGBA8 pixels (sRGB, row-major top-to-bottom), decoded from DMX; not persisted.
        #[serde(skip)]
        pixels: Vec<u8>,
        /// Picture or clip shown while no DMX reaches the screen (`media`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        media: Option<crate::media::ScreenMedia>,
    },
    /// Standing audience on a `width` × `depth` floor area centred on the origin, one person every
    /// `spacing` metres (deterministic jitter), facing local -Z. Visual only: no light, no DMX.
    Audience {
        width: f32,
        depth: f32,
        spacing: f32,
    },
    /// Local haze: a `size` box centred on the origin that adds `density` (extinction, 1/m) to the
    /// scene's global haze, fading out over the outer 30 % of each half-size. Visual only; the
    /// renderer draws the first `MAX_HAZE_VOLUMES` visible ones.
    HazeVolume {
        size: Vec3,
        density: f32,
    },
    /// Ground-support tower: base plate, a vertical box-truss mast of `height` and a top section;
    /// a sleeve block rides the mast at `sleeve` (0 = none). Origin on the floor.
    Tower {
        height: f32,
        #[serde(default)]
        sleeve: f32,
    },
    /// Chain hoist. Origin at the hook (where it picks up the load); the body above it and the
    /// chain running up `chain` metres to its anchor.
    Hoist {
        chain: f32,
    },
    /// Wind-up tripod stand with a T-bar at `height`. Origin on the floor.
    Stand {
        height: f32,
    },
    /// Modular deck (2 × 1 m modules) whose top is at `height`: on legs, or with a black skirt,
    /// optionally on casters (drum risers). Origin at the centre of its floor footprint.
    Platform {
        width: f32,
        depth: f32,
        height: f32,
        #[serde(default)]
        skirt: bool,
        #[serde(default)]
        casters: bool,
    },
    /// Ramp rising towards local -Z from the floor to `height` over `length`. Origin at the front
    /// bottom edge centre, like `Steps`.
    Ramp {
        width: f32,
        length: f32,
        height: f32,
    },
    /// Handrail along local X, centred on the origin, posts on the floor.
    Railing {
        length: f32,
        height: f32,
    },
    /// Crowd barrier along local X in 1 m sections, the audience on its +Z side (standing on the
    /// base plates). Origin at the centre of its foot line.
    Barrier {
        length: f32,
    },
    /// Speaker's lectern facing +Z. Origin on the floor.
    Lectern,
    /// Table (FOH desk, catering, props) with its top at `height`. Origin on the floor.
    Table {
        width: f32,
        depth: f32,
        height: f32,
    },
    /// Open canopy (FOH tent): four posts, eaves at `height`, a pitched roof. Origin on the floor.
    Tent {
        width: f32,
        depth: f32,
        height: f32,
    },
    /// Soft goods hanging in the local XY plane, facing +Z, from the floor up to `height`.
    Drape {
        width: f32,
        height: f32,
        style: DrapeStyle,
        color: [f32; 3],
    },
    /// Flown line array of `boxes` cabinets under a bumper (the origin), facing +Z; each box
    /// tilts `splay_deg` more than the one above.
    LineArray {
        boxes: u32,
        splay_deg: f32,
    },
    /// Ground-stacked or floor speaker facing +Z. Origin on the floor.
    Speaker {
        model: SpeakerModel,
    },
    /// Round column (venue pillar). Origin on the floor.
    Column {
        height: f32,
        diameter: f32,
    },
    /// Haze machine on the floor, blowing along local +Z. `output` (0..1) is its level, or the
    /// value of its one DMX channel when patched and receiving. Visual only: GNOM3D never drives it.
    /// With `low_fog` it is a low (heavy) fog machine: a dense layer that stays near the floor and
    /// does not fill the room.
    HazeMachine {
        output: f32,
        #[serde(default)]
        patch: Option<DmxAddress>,
        #[serde(default)]
        low_fog: bool,
        /// How much haze it has put out so far (0..1), from `haze::HazeSim`; not persisted.
        #[serde(skip)]
        fill: f32,
    },
}

/// Cross-section of a generic truss.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrussProfile {
    /// Four chords (square box).
    #[default]
    Box,
    /// Three chords, apex up.
    Triangle,
    /// Two chords side by side in one plane (flat ladder truss).
    Ladder,
    /// A single 48 mm tube (scaffold bar, boom, pipe).
    Pipe,
}

impl TrussProfile {
    pub const ALL: [TrussProfile; 4] = [TrussProfile::Box, TrussProfile::Triangle, TrussProfile::Ladder, TrussProfile::Pipe];
    fn is_box(&self) -> bool {
        *self == TrussProfile::Box
    }
    pub fn label(self) -> &'static str {
        match self {
            TrussProfile::Box => t!("box"),
            TrussProfile::Triangle => t!("triangular"),
            TrussProfile::Ladder => t!("flat (ladder)"),
            TrussProfile::Pipe => t!("pipe"),
        }
    }
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DrapeStyle {
    /// Pleated curtain (blacks, legs, borders, house curtain).
    Pleated,
    /// Flat stretched cloth (cyclorama, backdrop).
    Flat,
    /// String curtain: separate vertical threads.
    Threads,
    /// Gauze / scrim: an open weave.
    Gauze,
}

impl DrapeStyle {
    pub const ALL: [DrapeStyle; 4] = [DrapeStyle::Pleated, DrapeStyle::Flat, DrapeStyle::Threads, DrapeStyle::Gauze];
    pub fn label(self) -> &'static str {
        match self {
            DrapeStyle::Pleated => t!("pleated curtain"),
            DrapeStyle::Flat => t!("flat cloth / cyclorama"),
            DrapeStyle::Threads => t!("string curtain"),
            DrapeStyle::Gauze => t!("gauze"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeakerModel {
    /// Point-source cabinet (front fill, side fill).
    PointSource,
    /// Subwoofer.
    Sub,
    /// Floor monitor wedge.
    Wedge,
}

impl SpeakerModel {
    pub const ALL: [SpeakerModel; 3] = [SpeakerModel::PointSource, SpeakerModel::Sub, SpeakerModel::Wedge];
    pub fn label(self) -> &'static str {
        match self {
            SpeakerModel::PointSource => t!("speaker"),
            SpeakerModel::Sub => t!("subwoofer"),
            SpeakerModel::Wedge => t!("floor monitor"),
        }
    }
}

/// Side of a truss corner box: the outside of the generic ~290 mm truss.
pub const TRUSS_CORNER_SIZE: f32 = 0.29;

/// Deepest parent chain allowed (the outliner shows this many levels).
pub const MAX_HIERARCHY_DEPTH: usize = 64;

/// Haze volumes the renderer can draw at once (they live in a fixed-size uniform).
pub const MAX_HAZE_VOLUMES: usize = 8;

impl ObjectKind {
    pub fn label(&self) -> &'static str {
        match self {
            ObjectKind::Stage { .. } => "stage",
            ObjectKind::Truss { .. } => "truss",
            ObjectKind::TrussCorner => "truss_corner",
            ObjectKind::Block { .. } => "block",
            ObjectKind::Fixture(_) => "fixture",
            ObjectKind::Model { .. } => "model",
            ObjectKind::Splat { .. } => "splat",
            ObjectKind::Steps { .. } => "steps",
            ObjectKind::Camera { .. } => "camera",
            ObjectKind::LedScreen { .. } => "led_screen",
            ObjectKind::Audience { .. } => "audience",
            ObjectKind::HazeVolume { .. } => "haze_volume",
            ObjectKind::HazeMachine { .. } => "haze_machine",
            ObjectKind::Tower { .. } => "tower",
            ObjectKind::Hoist { .. } => "hoist",
            ObjectKind::Stand { .. } => "stand",
            ObjectKind::Platform { .. } => "platform",
            ObjectKind::Ramp { .. } => "ramp",
            ObjectKind::Railing { .. } => "railing",
            ObjectKind::Barrier { .. } => "barrier",
            ObjectKind::Lectern => "lectern",
            ObjectKind::Table { .. } => "table",
            ObjectKind::Tent { .. } => "tent",
            ObjectKind::Drape { .. } => "drape",
            ObjectKind::LineArray { .. } => "line_array",
            ObjectKind::Speaker { .. } => "speaker",
            ObjectKind::Column { .. } => "column",
        }
    }

    /// A straight box truss of `length` metres.
    pub fn truss(length: f32) -> Self {
        ObjectKind::Truss { length, profile: TrussProfile::Box, arc_radius: 0.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneObject {
    /// 0 means "not assigned yet": the command bus assigns one on insert.
    #[serde(default)]
    pub id: ObjectId,
    pub name: String,
    /// Optional parent object whose world transform this object's `transform` is relative to.
    #[serde(default)]
    pub parent: Option<ObjectId>,
    #[serde(default)]
    pub transform: Transform,
    pub kind: ObjectKind,
    #[serde(default = "yes")]
    pub visible: bool,
    #[serde(default)]
    pub locked: bool,
    /// Layer name (as in MVR); empty for none. Layers group objects to show, hide or lock together.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub layer: String,
    /// `Some` for an object standing on the ground (see `ground`): how far each of its
    /// `geometry::feet` reaches below its origin, in metres; empty for one without feet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feet: Option<Vec<f32>>,
}

fn yes() -> bool {
    true
}

fn one() -> f32 {
    1.0
}

impl SceneObject {
    pub fn new(name: impl Into<String>, transform: Transform, kind: ObjectKind) -> Self {
        Self {
            id: ObjectId(0),
            name: name.into(),
            parent: None,
            transform,
            kind,
            visible: true,
            locked: false,
            layer: String::new(),
            feet: None,
        }
    }
    pub fn fixture(&self) -> Option<&Fixture> {
        match &self.kind {
            ObjectKind::Fixture(f) => Some(f),
            _ => None,
        }
    }
}

/// Participating media. Extinction coefficient in 1/m (Beer-Lambert), Henyey-Greenstein `g`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Atmosphere {
    pub density: f32,
    pub anisotropy: f32,
    /// Air drift in m/s (world axes). It carries the plumes of haze and fog machines downwind.
    #[serde(default)]
    pub wind: Vec3,
}

impl Default for Atmosphere {
    fn default() -> Self {
        // Estimated values for a light theatrical haze; not measured.
        Self { density: 0.03, anisotropy: 0.6, wind: Vec3::ZERO }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub objects: Vec<SceneObject>,
    #[serde(default)]
    pub atmosphere: Atmosphere,
    /// Next id to hand out; always greater than any id in `objects`.
    #[serde(default)]
    pub next_id: u64,
    /// Embedded meshes, shared by `ObjectKind::Model` objects. `Arc`: cloning a scene is cheap.
    #[serde(default)]
    pub assets: BTreeMap<String, Arc<ModelMesh>>,
    /// Venue captures, shared by `ObjectKind::Splat` objects. Saved in files of their own.
    #[serde(skip)]
    pub splats: BTreeMap<String, Arc<crate::splat::SplatCloud>>,
    /// Imported fixture types the show uses, so the file opens on any machine.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixture_types: Vec<crate::fixtures::FixtureType>,
}

impl Scene {
    pub fn get(&self, id: ObjectId) -> Option<&SceneObject> {
        self.objects.iter().find(|o| o.id == id)
    }
    pub fn get_mut(&mut self, id: ObjectId) -> Option<&mut SceneObject> {
        self.objects.iter_mut().find(|o| o.id == id)
    }
    pub fn index_of(&self, id: ObjectId) -> Option<usize> {
        self.objects.iter().position(|o| o.id == id)
    }
    pub fn alloc_id(&mut self) -> ObjectId {
        let floor = self.objects.iter().map(|o| o.id.0).max().unwrap_or(0) + 1;
        self.next_id = self.next_id.max(floor);
        let id = ObjectId(self.next_id);
        self.next_id += 1;
        id
    }
    pub fn fixtures(&self) -> impl Iterator<Item = (&SceneObject, &Fixture)> {
        self.objects.iter().filter_map(|o| o.fixture().map(|f| (o, f)))
    }

    /// Compute the world-space transform of every object (`parent_world × local`).
    ///
    /// Cycle-safe and dangling-parent-safe: any cycle or missing parent link is broken rather
    /// than looping forever. Iterative, so a deep chain cannot overflow the stack.
    pub fn world_transforms(&self) -> BTreeMap<ObjectId, Transform> {
        let n = self.objects.len();
        let index: HashMap<ObjectId, usize> = self.objects.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
        let mut resolved: Vec<Option<Transform>> = vec![None; n];
        let mut chain = Vec::new();
        for i in 0..n {
            // Walk up to the first resolved ancestor (or the root, a missing parent or a cycle)…
            chain.clear();
            let mut cur = Some(i);
            while let Some(c) = cur.filter(|&c| resolved[c].is_none() && !chain.contains(&c)) {
                chain.push(c);
                cur = self.objects[c].parent.and_then(|pid| index.get(&pid).copied());
            }
            let mut acc = cur.and_then(|c| resolved[c]);
            // …then compose back down.
            for &c in chain.iter().rev() {
                let t = self.objects[c].transform;
                let w = acc.map_or(t, |p| p.compose(t));
                resolved[c] = Some(w);
                acc = Some(w);
            }
        }
        self.objects.iter().zip(resolved).map(|(o, w)| (o.id, w.unwrap_or(o.transform))).collect()
    }

    /// Number of ancestors of `id`, walking at most `MAX_HIERARCHY_DEPTH + 1` links (so a cycle or
    /// an over-deep chain reports `MAX_HIERARCHY_DEPTH + 1`).
    pub fn depth(&self, id: ObjectId) -> usize {
        let mut d = 0;
        let mut cur = self.get(id).and_then(|o| o.parent);
        while let Some(pid) = cur {
            d += 1;
            if d > MAX_HIERARCHY_DEPTH {
                break;
            }
            cur = self.get(pid).and_then(|o| o.parent);
        }
        d
    }

    /// Levels of descendants below `id` (0 for a leaf), capped like [`Self::depth`].
    pub fn subtree_height(&self, id: ObjectId) -> usize {
        let mut level = vec![id];
        let mut h = 0;
        while h <= MAX_HIERARCHY_DEPTH {
            level = self.objects.iter().filter(|o| o.parent.is_some_and(|p| level.contains(&p))).map(|o| o.id).collect();
            if level.is_empty() {
                break;
            }
            h += 1;
        }
        h
    }

    /// World-space transform of a single object (cycle-safe).
    pub fn world_transform(&self, id: ObjectId) -> Option<Transform> {
        let mut chain = Vec::new();
        let mut cur = Some(id);
        while let Some(cid) = cur {
            if chain.contains(&cid) {
                break;
            }
            let o = self.get(cid)?;
            chain.push(cid);
            cur = o.parent.filter(|&pid| self.get(pid).is_some());
        }
        let mut acc: Option<Transform> = None;
        for cid in chain.into_iter().rev() {
            let t = self.get(cid)?.transform;
            acc = Some(match acc {
                None => t,
                Some(p) => p.compose(t),
            });
        }
        acc
    }

    /// True if setting `child.parent = Some(parent)` would form a cycle (`parent == child` or
    /// `child` is already an ancestor of `parent`). Cycle-safe even on malformed scenes.
    pub fn would_cycle(&self, child: ObjectId, parent: ObjectId) -> bool {
        let mut visited = Vec::new();
        let mut cur = Some(parent);
        while let Some(id) = cur {
            if id == child {
                return true;
            }
            if visited.contains(&id) {
                return false;
            }
            visited.push(id);
            cur = self.get(id).and_then(|o| o.parent);
        }
        false
    }

    /// Hierarchy errors in `self`: dangling parent ids, parent cycles, or chains deeper than
    /// `MAX_HIERARCHY_DEPTH`. Linear in the number of objects.
    pub fn hierarchy_issues(&self) -> Vec<String> {
        let index: HashMap<ObjectId, usize> = self.objects.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
        let mut issues = Vec::new();
        for o in &self.objects {
            let Some(pid) = o.parent else { continue };
            if !index.contains_key(&pid) {
                issues.push(format!("object {} ('{}') references missing parent {pid}", o.id, o.name));
                continue;
            }
            let mut cur = Some(pid);
            let mut steps = 0;
            while let Some(id) = cur {
                if id == o.id {
                    issues.push(format!("parent cycle involving object {} ('{}')", o.id, o.name));
                    break;
                }
                steps += 1;
                if steps > MAX_HIERARCHY_DEPTH {
                    issues.push(format!("object {} ('{}') is nested deeper than {MAX_HIERARCHY_DEPTH} levels", o.id, o.name));
                    break;
                }
                cur = index.get(&id).and_then(|&i| self.objects[i].parent);
            }
        }
        issues
    }

    pub fn validate_hierarchy(&self) -> Result<(), String> {
        let issues = self.hierarchy_issues();
        if issues.is_empty() { Ok(()) } else { Err(issues.join("; ")) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(id: u64, parent: Option<ObjectId>, transform: Transform) -> SceneObject {
        let mut o = SceneObject::new(format!("b{id}"), transform, ObjectKind::Block { size: Vec3::ONE, color: [1.0; 3] });
        o.id = ObjectId(id);
        o.parent = parent;
        o
    }

    #[test]
    fn world_transforms_compose_translation_and_rotation() {
        let mut s = Scene::default();
        // Truss at (0, 6, 0) rotated +90° around Y (local +X points to -Z).
        s.objects.push(block(1, None, Transform { position: Vec3::new(0.0, 6.0, 0.0), rotation_deg: Vec3::new(0.0, 90.0, 0.0) }));
        // Child at local (2, -0.5, 0), upside down (180° about X).
        s.objects.push(block(
            2,
            Some(ObjectId(1)),
            Transform { position: Vec3::new(2.0, -0.5, 0.0), rotation_deg: Vec3::new(180.0, 0.0, 0.0) },
        ));
        // Grandchild at local (0, 1, 0) (which is -Y in world because child is upside down).
        s.objects.push(block(3, Some(ObjectId(2)), Transform::at(Vec3::new(0.0, 1.0, 0.0))));

        let worlds = s.world_transforms();
        let w1 = worlds[&ObjectId(1)];
        let w2 = worlds[&ObjectId(2)];
        let w3 = worlds[&ObjectId(3)];
        assert!(w1.position.abs_diff_eq(Vec3::new(0.0, 6.0, 0.0), 1e-5));
        assert!(w2.position.abs_diff_eq(Vec3::new(0.0, 5.5, -2.0), 1e-4), "got {:?}", w2.position);
        assert!(w3.position.abs_diff_eq(Vec3::new(0.0, 4.5, -2.0), 1e-4), "got {:?}", w3.position);
        // Single-object world_transform agrees with world_transforms.
        for id in [ObjectId(1), ObjectId(2), ObjectId(3)] {
            let single = s.world_transform(id).unwrap();
            assert!(single.position.abs_diff_eq(worlds[&id].position, 1e-5));
            assert!(single.rotation().dot(worlds[&id].rotation()).abs() > 0.9999);
        }
        // Matrix composition matches parent_world * local.
        let m2 = w1.matrix() * s.get(ObjectId(2)).unwrap().transform.matrix();
        assert!(m2.abs_diff_eq(w2.matrix(), 1e-4));
        assert!(s.validate_hierarchy().is_ok());
    }

    #[test]
    fn world_transforms_and_validation_handle_cycles_and_dangling_parents() {
        let mut s = Scene::default();
        s.objects.push(block(1, Some(ObjectId(2)), Transform::at(Vec3::X)));
        s.objects.push(block(2, Some(ObjectId(1)), Transform::at(Vec3::Y)));
        s.objects.push(block(3, Some(ObjectId(99)), Transform::at(Vec3::Z)));

        // Must terminate without hanging and produce finite transforms for every object.
        let worlds = s.world_transforms();
        assert_eq!(worlds.len(), 3);
        assert!(worlds.values().all(|t| t.is_finite()));
        assert!(s.world_transform(ObjectId(1)).unwrap().is_finite());
        assert_eq!(s.world_transform(ObjectId(3)).unwrap().position, Vec3::Z);

        // Validation refuses both the cycle and the missing parent.
        let issues = s.hierarchy_issues();
        assert!(issues.iter().any(|m| m.contains("cycle")), "{issues:?}");
        assert!(issues.iter().any(|m| m.contains("missing parent")), "{issues:?}");
        assert!(s.validate_hierarchy().is_err());
    }

    #[test]
    fn relative_to_is_the_inverse_of_compose() {
        let parent = Transform { position: Vec3::new(3.0, 7.0, -2.0), rotation_deg: Vec3::new(15.0, 40.0, -25.0) };
        let world = Transform { position: Vec3::new(-1.0, 5.5, 4.0), rotation_deg: Vec3::new(180.0, 30.0, 10.0) };
        let local = world.relative_to(parent);
        let back = parent.compose(local);
        assert!(back.position.abs_diff_eq(world.position, 1e-4), "{:?} vs {:?}", back.position, world.position);
        assert!(back.rotation().dot(world.rotation()).abs() > 0.9999);
    }
}
