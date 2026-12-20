//! GNOM3D core: everything that defines and simulates a show, without any GPU or UI.
//!
//! Coordinate system: right-handed, Y up, metres (same as glTF).

pub mod arrange;
pub mod camera;
pub mod command;
pub mod dmx;
pub mod families;
pub mod fixtures;
pub mod geometry;
pub mod ground;
pub mod haze;
pub mod ies;
pub mod media;
pub mod model;
pub mod motion;
pub mod photometry;
pub mod project;
pub mod scene;
pub mod splat;
pub mod templates;

pub use command::{Command, CommandError, Document, Outcome};
pub use scene::{
    Atmosphere, DrapeStyle, Fixture, FixtureState, LED_SCREEN_PIXELS_PER_UNIVERSE, MAX_HAZE_VOLUMES, MAX_LED_SCREEN_HEIGHT,
    MAX_LED_SCREEN_WIDTH, ObjectId, ObjectKind, Scene, SceneObject, SpeakerModel, Transform, TrussProfile,
};
