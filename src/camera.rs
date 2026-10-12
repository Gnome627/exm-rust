//! Свободная камера. Левая система координат, как в игре: рыск 0 — взгляд на север (+Z).

use crate::render::look_dir;
use glam::{Mat4, Vec3};

pub struct Camera {
    pub pos: Vec3,
    /// Градусы: рыск по часовой от севера, тангаж вверх.
    pub yaw: f32,
    pub pitch: f32,
    pub fov: f32,
    pub far: f32,
}

impl Camera {
    pub fn new(pos: Vec3, yaw: f32, pitch: f32) -> Self {
        Self { pos, yaw, pitch, fov: 60.0, far: 8000.0 }
    }

    pub fn forward(&self) -> Vec3 {
        look_dir(self.yaw, self.pitch)
    }

    pub fn right(&self) -> Vec3 {
        Vec3::Y.cross(self.forward()).normalize_or_zero()
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let view = Mat4::look_to_lh(self.pos, self.forward(), Vec3::Y);
        Mat4::perspective_lh(self.fov.to_radians(), aspect, 1.0, self.far) * view
    }

    /// Направить камеру из её позиции в точку.
    pub fn look_at(&mut self, target: Vec3) {
        let d = (target - self.pos).normalize_or_zero();
        if d != Vec3::ZERO {
            self.yaw = d.x.atan2(d.z).to_degrees();
            self.pitch = d.y.clamp(-1.0, 1.0).asin().to_degrees();
        }
    }

    pub fn turn(&mut self, dyaw: f32, dpitch: f32) {
        self.yaw = (self.yaw + dyaw).rem_euclid(360.0);
        self.pitch = (self.pitch + dpitch).clamp(-89.0, 89.0);
    }
}
