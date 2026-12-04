//! Свободная камера. Левая система координат, как в игре: рыск 0 — взгляд на север (+Z).

use crate::render::look_dir;
use glam::{Mat4, Vec3};

#[derive(Clone)]
pub struct Camera {
    pub pos: Vec3,
    /// Градусы: рыск по часовой от севера, тангаж вверх.
    pub yaw: f32,
    pub pitch: f32,
    pub fov: f32,
    pub far: f32,
    /// Верх камеры (катсцена кренит камеру) и увеличение (`CCamera::SetZoom`: делит угол обзора).
    pub up: Vec3,
    pub zoom: f32,
}

impl Camera {
    pub fn new(pos: Vec3, yaw: f32, pitch: f32) -> Self {
        Self { pos, yaw, pitch, fov: 60.0, far: 8000.0, up: Vec3::Y, zoom: 1.0 }
    }

    pub fn forward(&self) -> Vec3 {
        look_dir(self.yaw, self.pitch)
    }

    pub fn right(&self) -> Vec3 {
        let r = self.up.cross(self.forward()).normalize_or_zero();
        if r == Vec3::ZERO { Vec3::Y.cross(self.forward()).normalize_or_zero() } else { r }
    }

    /// Угол по вертикали (как `fov` здесь) из угла по горизонтали (`fov` оригинала — `CCamera::SetFovX`), градусы.
    pub fn fov_y_from_x(fov_x: f32, aspect: f32) -> f32 {
        (2.0 * ((fov_x.to_radians() * 0.5).tan() / aspect.max(0.01)).atan()).to_degrees()
    }

    /// Угол обзора по вертикали с увеличением, градусы.
    pub fn fov_y(&self) -> f32 {
        self.fov / self.zoom.max(0.01)
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let view = Mat4::look_to_lh(self.pos, self.forward(), self.forward().cross(self.right()));
        self.projection(aspect) * view
    }

    pub fn projection(&self, aspect: f32) -> Mat4 {
        Mat4::perspective_lh(self.fov_y().to_radians(), aspect, 1.0, self.far)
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
