//! Свободная камера. Левая система координат, как в игре: рыск 0 — взгляд на север (+Z).

use crate::render::look_dir;
use glam::{Mat4, Vec2, Vec3};

/// Часть поворота мышью, которую игровая камера ещё не показала, в градусах.
#[derive(Default)]
pub struct MouseTurn(Vec2);

impl MouseTurn {
    pub fn push(&mut self, delta: Vec2, pitch: f32, pitch_limit: f32) {
        self.0.x += delta.x;
        // У края отбрасываем лишний ход сразу, чтобы обратное движение отзывалось сразу.
        self.0.y = (pitch + self.0.y + delta.y).clamp(-pitch_limit, pitch_limit) - pitch;
    }

    pub fn advance(&mut self, dt: f32) -> Vec2 {
        if self.0 == Vec2::ZERO || dt <= 0.0 {
            return Vec2::ZERO;
        }
        // Короткое сглаживание отсчётов мыши (решение пользователя 09.12.2026).
        // За 8 мс остаток уменьшается в e раз при любой частоте кадров.
        let mut remaining = self.0 * (-dt / 0.008).exp();
        if remaining.abs().max_element() < 0.001 {
            remaining = Vec2::ZERO;
        }
        std::mem::replace(&mut self.0, remaining) - remaining
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_turn_reaches_the_same_angle_with_different_frame_intervals() {
        let requested = Vec2::new(11.0, -5.0);
        let mut two_frames = MouseTurn::default();
        let mut one_frame = MouseTurn::default();
        two_frames.push(requested, 0.0, 80.0);
        one_frame.push(requested, 0.0, 80.0);
        let first = two_frames.advance(0.005);
        assert!(first.x > 0.0 && first.x < requested.x);
        let combined = first + two_frames.advance(0.009);
        assert!(combined.abs_diff_eq(one_frame.advance(0.014), 0.00001));
        assert!((combined + two_frames.advance(0.080)).abs_diff_eq(requested, 0.00001));
        assert_eq!(two_frames.advance(0.005), Vec2::ZERO);
    }

    #[test]
    fn mouse_turn_does_not_bank_input_at_the_pitch_limit() {
        let mut turn = MouseTurn::default();
        turn.push(Vec2::new(0.0, 30.0), 79.0, 80.0);
        let pitch = 79.0 + turn.advance(0.005).y;
        assert!(pitch > 79.0 && pitch < 80.0);
        turn.push(Vec2::new(0.0, -2.0), pitch, 80.0);
        let back = turn.advance(0.005).y;
        assert!(back < 0.0);
        assert!((pitch + back + turn.advance(0.080).y - 78.0).abs() < 0.00001);
    }

    #[test]
    fn mouse_turn_smooths_125_hz_reports_at_180_fps() {
        let mut turn = MouseTurn::default();
        let ideal = 125.0 / 180.0;
        let mut raw_error = 0.0;
        let mut smoothed_error = 0.0;
        for frame in 1..=180 {
            let raw = (frame * 125 / 180 - (frame - 1) * 125 / 180) as f32;
            turn.push(Vec2::new(raw, 0.0), 0.0, 80.0);
            let smoothed = turn.advance(1.0 / 180.0).x;
            if frame > 18 {
                raw_error += (raw - ideal).powi(2);
                smoothed_error += (smoothed - ideal).powi(2);
            }
        }
        assert!(smoothed_error < raw_error * 0.25);
    }
}
