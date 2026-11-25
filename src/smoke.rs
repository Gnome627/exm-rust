//! Дымовая завеса: спецоружие `LocationPusher` со снарядом `SmokeScreenLocation` (`Smoke` в `smallguns.xml`).
//!
//! У оригинала (`LocationPusher::_LaunchShells`, `TemporaryLocation`, `SmokeScreenLocation::OnObjectIn/OnObjectOut`)
//! выстрел ставит позади машины локацию радиуса `LookRadius` (10 м) с эффектом `ET_PS_SPECIAL01_FIRE` — пятно дыма
//! метров в 25; через `ActivateTime` она включается и живёт ещё `TTL` секунд. Машина внутри
//! (`Vehicle::IncInSmokeScreenMode`), если ею правит не игрок, не стреляет (`WeaponFirer::FireFromWeaponsIfPossible`) и
//! не рулит (`_DriveBySteeringForce` пропускается — едет с прежними педалями). Завеса почти бесполезна: облако мало, а
//! погоня проскакивает его за секунду.
//!
//! Переделано по решению пользователя 26.10.2026 — образец того, как можно переделывать спецоружие: облако за
//! `GROWTH` секунд вырастает до `RADIUS`; машины ИИ и турели в нём не замечают врагов, не наводятся, не стреляют, а
//! машины ещё и тормозят до `CRAWL`. Место выпуска, `ActivateTime`, `TTL` и эффект выпуска — из прототипа, как у
//! оригинала; само облако рисуется клубами (`Cloud::puffs`) текстурой и светом системы `PUFF_SYSTEM`.

use glam::{Vec2, Vec3};

/// Радиус облака в полном росте, м (диаметр 80 — просьба пользователя «50–100 м»).
pub const RADIUS: f32 = 40.0;
/// За столько секунд облако дорастает от радиуса прототипа до `RADIUS`.
const GROWTH: f32 = 2.5;
/// Клубы проявляются после выпуска и рассеиваются после конца `TTL`, с.
const FADE_IN: f32 = 0.4;
const FADE_OUT: f32 = 3.5;
/// Скорость, до которой тормозит машина ИИ в облаке, м/с (~5 км/ч).
pub const CRAWL: f32 = 1.5;
/// Клубы поднимаются не выше этого, м (продлённое облако иначе уплывало бы вверх).
const MAX_RISE: f32 = 5.0;
/// Облако накрывает то, что не дальше этого выше или ниже его середины, м.
const HEIGHT: f32 = 30.0;
/// Клубов в облаке. Изнутри облака каждый ближний клуб — слой на весь экран: при 110 клубах и наложении облаков
/// частицы стоили видеокарте 4,6 мс на 2K.
const PUFFS: usize = 60;
/// Система, чьими текстурой, смешиванием и светом рисуются клубы: серый дым ракеты (`smoke1_t.tga`, альфа, пыль с
/// освещением), из общего `commonservers.xml`. У эффекта завесы оригинала текстура взрывная (`exp14.tga`) — облако в
/// 80 м выходит рыжим.
pub const PUFF_SYSTEM: &str = "PS_ROCKET_BIG_SMOKE";

/// Клуб дыма: направление и доля радиуса от середины, земля под ним в полном росте облака, размер, подъём.
struct Puff {
    dir: Vec2,
    ground: f32,
    size: f32,
    lift: f32,
    rise: f32,
    alpha: f32,
    shade: u8,
}

/// Облако завесы (`SmokeScreenLocation`): стоит на месте, растёт, накрывает машины, потом рассеивается.
pub struct Cloud {
    /// Группировка стрелка.
    pub belong: i32,
    /// Середина на земле.
    center: Vec3,
    /// Радиус при выпуске (`LookRadius` прототипа).
    start: f32,
    age: f32,
    activate: f32,
    ttl: f32,
    puffs: Vec<Puff>,
}

/// Плавный рост: быстро в начале, мягко к концу.
fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

impl Cloud {
    /// Облако в `center` (на земле); `ground` — высота земли в точке, `rnd` — случайное от 0 до 1.
    pub fn new(center: Vec3, belong: i32, start: f32, activate: f32, ttl: f32, ground: impl Fn(f32, f32) -> f32, rnd: &mut impl FnMut() -> f32) -> Cloud {
        let puffs = (0..PUFFS)
            .map(|_| {
                // Гуще к середине: доля радиуса — корень с меньшим показателем, чем у равномерного круга.
                let (angle, part) = (rnd() * std::f32::consts::TAU, rnd().powf(0.6));
                let dir = Vec2::new(angle.cos(), angle.sin()) * part;
                let far = center + Vec3::new(dir.x, 0.0, dir.y) * RADIUS;
                Puff {
                    dir,
                    ground: ground(far.x, far.z),
                    size: 13.0 + rnd() * 8.0,
                    lift: rnd() * 8.0,
                    rise: 0.15 + rnd() * 0.25,
                    // Край облака реже середины.
                    alpha: if part > 0.85 { 0.35 } else { 0.55 } + rnd() * 0.1,
                    shade: 135 + (rnd() * 45.0) as u8,
                }
            })
            .collect();
        Cloud { belong, center, start: start.min(RADIUS), age: 0.0, activate, ttl, puffs }
    }

    pub fn update(&mut self, dt: f32) {
        self.age += dt;
    }

    /// Новый выпуск у этого облака (середина ближе половины `RADIUS`): облако не множится, а живёт ещё `ttl` секунд с
    /// этого мига — наложенные облака втрое дороже видеокарте и ничего не добавляют.
    pub fn renew(&mut self, center: Vec3, ttl: f32) -> bool {
        if Vec2::new(center.x - self.center.x, center.z - self.center.z).length() > RADIUS * 0.5 || self.age >= self.activate + self.ttl {
            return false;
        }
        self.ttl = self.ttl.max(self.age - self.activate + ttl);
        true
    }

    /// Ещё видно (`TemporaryLocation::Update`: `Remove` после `TTL` от включения; у нас — после рассеивания).
    pub fn alive(&self) -> bool {
        self.age < self.activate + self.ttl + FADE_OUT
    }

    /// Включено (`tlsWaiting`: после `ActivateTime`, до конца `TTL`).
    fn active(&self) -> bool {
        self.age >= self.activate && self.age < self.activate + self.ttl
    }

    /// Радиус сейчас.
    pub fn radius(&self) -> f32 {
        self.start + (RADIUS - self.start) * ease_out(self.age / GROWTH)
    }

    /// Точка в облаке (`OnObjectIn`): по земле — в радиусе, по высоте — недалеко от середины.
    pub fn covers(&self, p: Vec3, size: f32) -> bool {
        self.active() && Vec2::new(p.x - self.center.x, p.z - self.center.z).length() < self.radius() + size && (p.y - self.center.y).abs() < HEIGHT
    }

    /// Клубы для рендера: середина, половина стороны и цвет D3DCOLOR (`0xAARRGGBB`).
    pub fn puffs(&self, out: &mut Vec<(Vec3, f32, u32)>) {
        let end = self.activate + self.ttl;
        let fade = (self.age / FADE_IN).min(1.0) * (1.0 - ((self.age - end) / FADE_OUT).clamp(0.0, 1.0));
        if fade <= 0.0 {
            return;
        }
        let (radius, grown) = (self.radius(), ease_out(self.age / GROWTH));
        for p in &self.puffs {
            let flat = p.dir * radius;
            let ground = self.center.y + (p.ground - self.center.y) * (radius / RADIUS);
            let size = p.size * (0.35 + 0.65 * grown);
            let y = ground + size * 0.45 + p.lift + (p.rise * self.age).min(MAX_RISE);
            let a = (p.alpha * fade * 255.0) as u32;
            let s = p.shade as u32;
            out.push((Vec3::new(self.center.x + flat.x, y, self.center.z + flat.y), size, a << 24 | s << 16 | s << 8 | s));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cloud() -> Cloud {
        let mut seed = 1u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(214_013).wrapping_add(2_531_011);
            ((seed >> 16) & 0x7fff) as f32 / 32767.0
        };
        Cloud::new(Vec3::new(100.0, 50.0, 100.0), 1100, 10.0, 0.5, 10.0, |_, _| 50.0, &mut rnd)
    }

    #[test]
    fn grows_fast_to_full_size() {
        let mut c = cloud();
        assert_eq!(c.radius(), 10.0);
        c.update(1.0);
        assert!(c.radius() > 30.0, "за секунду {}", c.radius());
        c.update(2.0);
        assert_eq!(c.radius(), RADIUS);
    }

    #[test]
    fn covers_only_while_active() {
        let mut c = cloud();
        let inside = Vec3::new(130.0, 52.0, 100.0);
        assert!(!c.covers(inside, 2.0), "до ActivateTime облако не действует");
        c.update(3.0);
        assert!(c.covers(inside, 2.0));
        assert!(!c.covers(Vec3::new(150.0, 52.0, 100.0), 2.0), "за краем");
        assert!(!c.covers(Vec3::new(130.0, 120.0, 100.0), 2.0), "высоко над облаком");
        c.update(8.0);
        assert!(!c.covers(inside, 2.0), "TTL кончился");
        assert!(c.alive(), "клубы ещё рассеиваются");
        let mut puffs = Vec::new();
        c.puffs(&mut puffs);
        assert_eq!(puffs.len(), PUFFS);
        c.update(FADE_OUT);
        assert!(!c.alive());
    }

    #[test]
    fn launch_nearby_renews_instead_of_stacking() {
        let mut c = cloud();
        c.update(6.0);
        assert!(!c.renew(Vec3::new(100.0 + RADIUS, 50.0, 100.0), 10.0), "далеко — своё облако");
        assert!(c.renew(Vec3::new(110.0, 50.0, 100.0), 10.0));
        c.update(9.0);
        assert!(c.covers(Vec3::new(100.0, 50.0, 100.0), 2.0), "продлено на 10 с от выпуска");
        c.update(2.0);
        assert!(!c.covers(Vec3::new(100.0, 50.0, 100.0), 2.0));
    }
}
