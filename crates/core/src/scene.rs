use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
    pub fn is_finite(&self) -> bool {
        self.position.is_finite() && self.rotation_deg.is_finite()
    }
}

/// Live, controllable state of a luminaire. Values are always inside the type's mechanical range.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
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
    /// Generic square box truss (~290 mm class), running along local X, centred on the origin.
    Truss {
        length: f32,
    },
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
}

impl ObjectKind {
    pub fn label(&self) -> &'static str {
        match self {
            ObjectKind::Stage { .. } => "stage",
            ObjectKind::Truss { .. } => "truss",
            ObjectKind::Block { .. } => "block",
            ObjectKind::Fixture(_) => "fixture",
            ObjectKind::Model { .. } => "model",
            ObjectKind::Steps { .. } => "steps",
            ObjectKind::Camera { .. } => "camera",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneObject {
    /// 0 means "not assigned yet": the command bus assigns one on insert.
    #[serde(default)]
    pub id: ObjectId,
    pub name: String,
    #[serde(default)]
    pub transform: Transform,
    pub kind: ObjectKind,
    #[serde(default = "yes")]
    pub visible: bool,
    #[serde(default)]
    pub locked: bool,
}

fn yes() -> bool {
    true
}

impl SceneObject {
    pub fn new(name: impl Into<String>, transform: Transform, kind: ObjectKind) -> Self {
        Self { id: ObjectId(0), name: name.into(), transform, kind, visible: true, locked: false }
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
}

impl Default for Atmosphere {
    fn default() -> Self {
        // Estimated values for a light theatrical haze; not measured.
        Self { density: 0.03, anisotropy: 0.6 }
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
}
