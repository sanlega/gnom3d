use glam::camera::rh::{proj::directx as proj, view};
use glam::{Mat4, Vec2, Vec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Camera {
    pub eye: Vec3,
    pub target: Vec3,
    /// Vertical field of view for perspective cameras.
    #[serde(default = "default_fov")]
    pub fov_y_deg: f32,
    /// When set, the camera is orthographic and this is the visible height in metres.
    #[serde(default)]
    pub ortho_height: Option<f32>,
}

fn default_fov() -> f32 {
    50.0
}

impl Default for Camera {
    fn default() -> Self {
        Self { eye: Vec3::new(0.0, 6.0, 22.0), target: Vec3::new(0.0, 3.0, 0.0), fov_y_deg: 50.0, ortho_height: None }
    }
}

impl Camera {
    /// Camera of a scene camera object (looks along its local -Z, in world space).
    pub fn from_object(scene: &crate::Scene, o: &crate::SceneObject) -> Option<Camera> {
        let crate::ObjectKind::Camera { fov_y_deg } = o.kind else { return None };
        let world = scene.world_transform(o.id).unwrap_or(o.transform);
        let forward = world.rotation() * Vec3::NEG_Z;
        Some(Camera { eye: world.position, target: world.position + forward * 10.0, fov_y_deg, ortho_height: None })
    }

    /// Transform that places a camera object at `eye` looking at `target` (yaw, pitch, no roll).
    pub fn object_transform(&self) -> crate::Transform {
        let d = (self.target - self.eye).normalize_or(Vec3::NEG_Z);
        let pitch = d.y.clamp(-1.0, 1.0).asin().to_degrees();
        let yaw = (-d.x).atan2(-d.z).to_degrees();
        crate::Transform { position: self.eye, rotation_deg: Vec3::new(pitch, yaw, 0.0) }
    }

    pub fn view(&self) -> Mat4 {
        let dir = (self.target - self.eye).normalize_or(Vec3::NEG_Z);
        let up = if dir.y.abs() > 0.999 { Vec3::NEG_Z } else { Vec3::Y };
        view::look_at_mat4(self.eye, self.target, up)
    }

    pub fn proj(&self, aspect: f32) -> Mat4 {
        match self.ortho_height {
            Some(h) => {
                let (hh, hw) = (h / 2.0, h / 2.0 * aspect);
                proj::orthographic(-hw, hw, -hh, hh, 0.05, 2000.0)
            }
            None => proj::perspective(self.fov_y_deg.to_radians(), aspect, 0.05, 2000.0),
        }
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.proj(aspect) * self.view()
    }

    /// World-space ray through a point in normalised device coordinates (-1..1, y up).
    pub fn ray(&self, ndc: Vec2, aspect: f32) -> (Vec3, Vec3) {
        let inv = self.view_proj(aspect).inverse();
        let near = inv.project_point3(ndc.extend(0.0));
        let far = inv.project_point3(ndc.extend(1.0));
        (near, (far - near).normalize())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_ray_points_at_target() {
        for ortho in [None, Some(10.0)] {
            let c = Camera { ortho_height: ortho, ..Default::default() };
            let (_, d) = c.ray(Vec2::ZERO, 16.0 / 9.0);
            assert!(d.abs_diff_eq((c.target - c.eye).normalize(), 1e-4));
        }
    }

    #[test]
    fn camera_object_roundtrip() {
        for target in [Vec3::new(3.0, 1.0, -4.0), Vec3::new(-2.0, 8.0, 5.0), Vec3::new(0.0, 0.0, 30.0)] {
            let c = Camera { eye: Vec3::new(1.0, 2.0, 3.0), target, fov_y_deg: 40.0, ortho_height: None };
            let o = crate::SceneObject::new("cam", c.object_transform(), crate::ObjectKind::Camera { fov_y_deg: 40.0 });
            let back = Camera::from_object(&crate::Scene::default(), &o).unwrap();
            assert!((back.target - back.eye).normalize().abs_diff_eq((target - c.eye).normalize(), 1e-5));
        }
    }
}
