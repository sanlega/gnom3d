//! Viewport camera controller: orbit / pan / zoom, plus orthographic Top/Front/Side views.

use glam::{Vec2, Vec3};
use gnom3d_core::camera::Camera;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Perspective,
    Top,
    Front,
    Side,
}

impl View {
    pub const ALL: [View; 4] = [View::Perspective, View::Top, View::Front, View::Side];
    pub fn label(self) -> &'static str {
        match self {
            View::Perspective => "Persp",
            View::Top => "Top",
            View::Front => "Front",
            View::Side => "Side",
        }
    }
}

pub struct Orbit {
    pub target: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub view: View,
}

impl Default for Orbit {
    fn default() -> Self {
        Self { target: Vec3::new(0.0, 3.0, 0.0), yaw: 0.0, pitch: 0.18, distance: 24.0, view: View::Perspective }
    }
}

impl Orbit {
    pub fn camera(&self) -> Camera {
        let (dir, ortho) = match self.view {
            View::Perspective => {
                let (sy, cy) = self.yaw.sin_cos();
                let (sp, cp) = self.pitch.sin_cos();
                (Vec3::new(sy * cp, sp, cy * cp), None)
            }
            View::Top => (Vec3::Y, Some(self.distance)),
            View::Front => (Vec3::Z, Some(self.distance)),
            View::Side => (Vec3::X, Some(self.distance)),
        };
        // Orthographic eyes sit far away so the whole scene is in front of the near plane.
        let dist = if ortho.is_some() { 500.0 } else { self.distance };
        Camera { eye: self.target + dir * dist, target: self.target, fov_y_deg: 45.0, ortho_height: ortho }
    }

    pub fn rotate(&mut self, delta: Vec2) {
        if self.view != View::Perspective {
            return;
        }
        self.yaw -= delta.x * 0.008;
        self.pitch = (self.pitch + delta.y * 0.008).clamp(-1.5, 1.5);
    }

    /// Pan by a screen delta (pixels) given the viewport height in pixels.
    pub fn pan(&mut self, delta: Vec2, viewport_h: f32) {
        let cam = self.camera();
        let fwd = (cam.target - cam.eye).normalize();
        let up_hint = if fwd.y.abs() > 0.99 { Vec3::NEG_Z } else { Vec3::Y };
        let right = fwd.cross(up_hint).normalize();
        let up = right.cross(fwd);
        let world_per_px = match cam.ortho_height {
            Some(h) => h / viewport_h,
            None => 2.0 * self.distance * (cam.fov_y_deg.to_radians() / 2.0).tan() / viewport_h,
        };
        self.target += (-right * delta.x + up * delta.y) * world_per_px;
    }

    pub fn zoom(&mut self, scroll: f32) {
        self.distance = (self.distance * (-scroll * 0.0015).exp()).clamp(0.5, 800.0);
    }
}
