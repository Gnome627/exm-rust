//! Тряска от взрывной волны: `BlastWave::Update`, `CameraController::DoTouch/Update` оригинала.

use crate::{camera::Camera, combat::Rand, formats::xml, game::Game};
use glam::{Quat, Vec3};

pub struct Shake {
    radius_coeff: f32,
    duration_coeff: f32,
    max_damage: f32,
    linear: f32,
    angle: f32,
    origin: Vec3,
    radius: f32,
    power: f32,
    started: Option<u32>,
    duration: u32,
    translation: Vec3,
    roll: f32,
    pub camera_origin: Vec3,
    rand: Rand,
}

impl Shake {
    pub fn load(game: &Game) -> Self {
        let doc = xml::load(&game.root.join("data/gamedata/globalproperties.xml")).ok();
        let node = doc.as_ref().and_then(|d| d.child("CameraController"));
        let value = |name, default| node.and_then(|n| n.attr(name)).and_then(|v| v.parse().ok()).unwrap_or(default);
        Self {
            radius_coeff: value("BlastWaveCameraShakeRadiusCoeff", 2.0),
            duration_coeff: value("ShakeDamageToDurationCoeff", 2.0),
            max_damage: value("MaxShakeDamage", 100.0),
            linear: game.config_f32("g_shakeLinearAmplitude", 1.0),
            angle: game.config_f32("g_shakeAngleAmplitude", 0.3),
            origin: Vec3::ZERO, radius: 0.0, power: 0.0, started: None, duration: 0,
            translation: Vec3::ZERO, roll: 0.0, camera_origin: Vec3::ZERO, rand: Rand::start(),
        }
    }

    /// Новая близкая волна заменяет предыдущую, даже если слабее. Урон машине для этого не нужен.
    pub fn touch(&mut self, origin: Vec3, blast_radius: f32, damage: f32, now: u32) {
        let radius = blast_radius * self.radius_coeff;
        if self.camera_origin.distance(origin) <= radius && radius > 0.0 {
            self.origin = origin;
            self.radius = radius;
            self.started = Some(now);
            self.power = crate::cpp::clamp(damage, 0.0, self.max_damage) / self.max_damage;
            self.duration = (self.duration_coeff * self.power * 1000.0) as u32;
            if std::env::var_os("EXM_DEBUG_SHAKE").is_some() {
                println!("тряска {:.3} с: волна {origin:?}, камера {:?}, радиус {radius:.2}, урон {damage:.2}, сила {:.3}, длительность {} мс", now as f32 / 1000.0, self.camera_origin, self.power, self.duration);
            }
        }
    }

    /// Часы кадра, как у постэффектов: тряска заканчивается и при паузе мира.
    pub fn update(&mut self, now: u32) {
        let distance = self.origin.distance(self.camera_origin);
        if distance > self.radius { return; }
        let Some(started) = self.started else { return; };
        let elapsed = now.wrapping_sub(started);
        if elapsed > self.duration {
            self.translation = Vec3::ZERO;
            self.roll = 0.0;
            self.started = None;
            return;
        }
        let near = 1.0 - distance / self.radius;
        let effective_duration = self.duration as f32 * near;
        if elapsed as f32 <= effective_duration && effective_duration > 0.001 {
            let power = self.power * near * (1.0 - elapsed as f32 / effective_duration);
            let mut unit = || (self.rand.next() % 1000) as f32 * 0.001 - 0.5;
            self.roll = unit() * power * self.angle * 2.0;
            self.translation = Vec3::new(unit(), unit(), unit()).normalize_or_zero() * power * self.linear;
        }
        // Странность оригинала: после effectiveDuration и вне радиуса последние смещения держатся;
        // сброс — только внутри радиуса после полной duration (`CameraController::Update`).
    }

    /// Поза игры остаётся прежней; только копия для рисования получает сдвиг в мировых осях и крен.
    pub fn camera(&self, camera: &Camera) -> Camera {
        let mut shown = camera.clone();
        shown.pos += self.translation;
        shown.up = Quat::from_axis_angle(camera.forward(), self.roll) * camera.up;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn blast_shake_uses_game_data_distance_and_frame_time() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let mut shake = Shake::load(&game);
        assert_eq!((shake.radius_coeff, shake.duration_coeff, shake.max_damage), (1.0, 0.5, 50.0));
        let mut camera = Camera::new(Vec3::new(5.0, 0.0, 0.0), 25.0, -10.0);
        camera.up = Quat::from_axis_angle(camera.forward(), 0.2) * Vec3::Y;
        shake.camera_origin = camera.pos;
        // Половина радиуса: сила и эффективная длительность делятся пополам.
        shake.touch(Vec3::ZERO, 10.0, 100.0, 1000);
        shake.update(1100);
        assert!((shake.translation.length() - 0.3).abs() < 1e-5);
        assert!(shake.roll.abs() <= 0.09);
        let shown = shake.camera(&camera);
        assert_eq!(camera.pos, Vec3::new(5.0, 0.0, 0.0));
        assert_eq!(shown.forward(), camera.forward());
        assert!((shown.pos.distance(camera.pos) - 0.3).abs() < 1e-5);
        assert_ne!(shown.right(), camera.right());
        // Дальний взрыв не перезапускает эффект; полный срок истёк без шага физики.
        shake.touch(Vec3::splat(100.0), 10.0, 50.0, 1200);
        shake.update(1501);
        assert_eq!(shake.camera(&camera).pos, camera.pos);
        assert_eq!(shake.roll, 0.0);
        // Даже нулевой урон близкой волны заменяет старую тряску, как DoTouch оригинала.
        shake.touch(camera.pos, 10.0, 50.0, 1600);
        shake.update(1600);
        assert!((shake.translation.length() - 1.0).abs() < 1e-5);
        shake.touch(camera.pos, 10.0, 0.0, 1601);
        shake.update(1602);
        assert_eq!(shake.translation, Vec3::ZERO);
    }
}
