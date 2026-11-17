//! Кнопка «выбраться из трудного места» (`IM_CAR_GET_OUT_OF_DIFFICULT_PLACE`, №272, решение пользователя 17.11.2026).
//!
//! Оригинал (`Vehicle::_GetOutOfDifficlultPlaceInternal`) ищет место шаром машины только среди препятствий
//! `GetValidPosition` (статика, машины), до 100 м, и ставит туда лучом с 3000 м: обломков и рельефа не видит, из
//! туннеля r1m4 выбрасывает на скалу, в руинах завода r3m2 — на крышу. Здесь иначе: застряла ли машина — по настоящим
//! коллизиям корпуса (всё твёрдое рядом и рельеф), новое место — не дальше `REACH` и на опоре ниже сводов над машиной,
//! едущую машину не трогает, а стоящую, которой ничто не мешает, подбрасывает.
use super::*;

/// Дальше этого машину не переносит, м.
const REACH: f32 = 25.0;
/// Шаг колец поиска места, м.
const RING_STEP: f32 = 2.0;
/// Быстрее этого кнопка не действует: машина едет — значит, не застряла, км/ч.
const MAX_SPEED_KMH: f32 = 10.0;
/// Подброс стоящей машины, которой ничто не мешает: прирост скорости вверх, м/с (подскок на ~0,8 м).
const HOP: f32 = 4.0;
/// Подброс — не чаще, с.
const HOP_PAUSE: f64 = 2.0;
/// Запас коробок корпуса при проверке «застряла»: rapier держит тела в касании с проникновением в сантиметры.
const TOUCH: f32 = 0.05;
/// Низ коробок корпуса, который не проверяется: опора под днищем не держит (см. `Physics::car_hull_blocked`), м.
const TRIM: f32 = 0.2;
/// Зазор коробок корпуса на новом месте, чтобы не встать впритирку.
const CLEARANCE: f32 = 0.15;
/// Новое место не выше машины больше, чем на её высоту и столько метров (опора ищется лучом с этой высоты).
const RISE: f32 = 2.0;
/// И не ниже машины больше, чем на столько, м.
const DROP: f32 = 15.0;

impl Drive {
    /// Нажата «выбраться из трудного места» (см. шапку модуля).
    pub(super) fn get_out_of_difficult_place(&mut self, level: &Level) {
        let car = &self.player.car;
        let debug = std::env::var_os("EXM_DEBUG_UNSTUCK").is_some();
        let speed = self.physics.car_velocity(car).length() * 3.6;
        if speed > MAX_SPEED_KMH {
            if debug {
                eprintln!("выбраться: едет {speed:.1} км/ч — нет");
            }
            return;
        }
        let place = self.physics.car_transform(car);
        let (_, rot, my) = place.to_scale_rotation_translation();
        // Перевёрнута — как у оригинала: верх машины ниже −0,2.
        let overturned = place.y_axis.y < -0.2;
        if !overturned && !self.physics.car_hull_blocked(car, my, rot, TOUCH, TRIM) {
            // Ничто не держит, а машина стоит — висит на брюхе, зажата колёсами: подбросить.
            if debug {
                eprintln!("выбраться: ничто не держит — подброс");
            }
            self.hop(my, rot, debug);
            return;
        }
        if let Some((body, at, rot)) = self.free_place_near(level, my, place.z_axis.truncate(), overturned) {
            if debug {
                eprintln!("выбраться: из ({:.1}, {:.1}, {:.1}) в ({:.1}, {:.1}, {:.1}), {:.1} м", my.x, my.y, my.z, at.x, at.y, at.z, my.distance(at));
            }
            self.physics.place_car(body, at, rot);
        } else if overturned {
            // Места нет — перевёрнутую ставят на колёса там же, как у оригинала (`pos = myPos`).
            self.put_on_ground(level, 0, my);
        } else {
            if debug {
                eprintln!("выбраться: места в {REACH} м нет — подброс");
            }
            self.hop(my, rot, debug);
        }
    }

    /// Подброс вверх — только с опоры (колесо на земле или корпус чего-то касается, днище тоже) и не чаще `HOP_PAUSE`:
    /// в верхней точке подскока скорость ниже `MAX_SPEED_KMH`, и без этого кнопкой можно было взлетать (№273).
    fn hop(&mut self, my: Vec3, rot: Quat, debug: bool) {
        let car = &self.player.car;
        if self.clock - self.unstuck_hop_at < HOP_PAUSE {
            if debug {
                eprintln!("выбраться: подброс был {:.1} с назад — нет", self.clock - self.unstuck_hop_at);
            }
            return;
        }
        if self.physics.wheels_on_ground(car) == 0 && !self.physics.car_hull_blocked(car, my, rot, TOUCH, 0.0) {
            if debug {
                eprintln!("выбраться: в воздухе — нет");
            }
            return;
        }
        let v = self.physics.car_velocity(car);
        self.physics.set_car_linvel(car.body(), v + Vec3::Y * HOP);
        self.unstuck_hop_at = self.clock;
    }

    /// Ближайшее место машины игрока, где корпус ничего не задевает: на месте (только перевёрнутой), потом кольцами через
    /// `RING_STEP` до `REACH`, на каждом — начиная назад от курса (обычно застревают, въехав во что-то) и попеременно в
    /// стороны. Поза — как у `put_on_ground`, опора — `Physics::unstuck_ground` не выше `RISE` над машиной.
    fn free_place_near(&self, level: &Level, my: Vec3, forward: Vec3, here: bool) -> Option<(physics::RigidBodyHandle, Vec3, Option<Quat>)> {
        let car = &self.player.car;
        let top = my.y + self.player.size.y + RISE;
        let depth = top - (my.y - DROP);
        let width = self.player.size.x.min(self.player.size.z) * 0.5;
        let back = (-forward.z).atan2(-forward.x);
        let try_at = |x: f32, z: f32| {
            let ground = self.physics.unstuck_ground(car, x, z, top, depth)?;
            let (body, at, rot) = self.ground_pose(level, 0, Vec3::new(x, ground, z), ground)?;
            let turn = rot.unwrap_or_else(|| Quat::from_mat4(&self.physics.car_transform(car)));
            (!self.physics.car_hull_blocked(car, at, turn, CLEARANCE, TRIM) && !Self::pass_wall_hit(level, at, width)).then_some((body, at, rot))
        };
        if here {
            if let Some(found) = try_at(my.x, my.z) {
                return Some(found);
            }
        }
        let rings = (REACH / RING_STEP) as usize;
        (1..=rings).find_map(|k| {
            let r = k as f32 * RING_STEP;
            let n = ((TAU * r / RING_STEP).ceil() as usize).clamp(8, 80);
            let da = TAU / n as f32;
            (0..n).find_map(|i| {
                // 0, +1, −1, +2, −2… шагов от направления назад.
                let side = if i % 2 == 1 { 1.0 } else { -1.0 };
                let a = back + side * ((i + 1) / 2) as f32 * da;
                try_at(my.x + r * a.cos(), my.z + r * a.sin())
            })
        })
    }
}
