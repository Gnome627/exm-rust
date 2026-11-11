//! Ходьба игрока Source (LeakNet 2003, `game_shared/gamemovement.cpp`, `CGameMovement`): `FullWalkMove` без воды и
//! лестниц — трение, разгон на земле и в воздухе (стрейф-джампы), ступени, скольжение по плоскостям, прыжок и присед.
//! Всё в единицах и осях Source: дюймы, X вперёд, Y влево, Z вверх; коробку по миру ведёт `Trace` снаружи.
//! Своё к оригиналу — только `sv_autobunnyhopping` (просьба пользователя 26.10.2026: прыжок по зажатому пробелу).

use glam::Vec3;

/// Переменные `sv_*` (значения LeakNet по умолчанию).
#[derive(Clone, Debug)]
pub struct Cvars {
    pub gravity: f32,
    pub stopspeed: f32,
    pub maxspeed: f32,
    pub accelerate: f32,
    pub airaccelerate: f32,
    pub edgefriction: f32,
    pub friction: f32,
    pub bounce: f32,
    pub maxvelocity: f32,
    pub stepsize: f32,
    /// Своё: прыжок, пока пробел зажат (снимает `don't pogo stick` у `CheckJumpButton`).
    pub autobhop: bool,
}

impl Default for Cvars {
    fn default() -> Self {
        Cvars {
            gravity: 800.0,
            stopspeed: 100.0,
            maxspeed: 320.0,
            accelerate: 10.0,
            airaccelerate: 10.0,
            edgefriction: 2.0,
            friction: 4.0,
            bounce: 1.0,
            maxvelocity: 3500.0,
            stepsize: 18.0,
            autobhop: true,
        }
    }
}

impl Cvars {
    /// `/sv_имя значение` консоли; без значения — текущее. `None` — нет такой переменной.
    pub fn var(&mut self, name: &str) -> Option<&mut f32> {
        Some(match name {
            "sv_gravity" => &mut self.gravity,
            "sv_stopspeed" => &mut self.stopspeed,
            "sv_maxspeed" => &mut self.maxspeed,
            "sv_accelerate" => &mut self.accelerate,
            "sv_airaccelerate" => &mut self.airaccelerate,
            "sv_edgefriction" => &mut self.edgefriction,
            "sv_friction" => &mut self.friction,
            "sv_bounce" => &mut self.bounce,
            "sv_maxvelocity" => &mut self.maxvelocity,
            "sv_stepsize" => &mut self.stepsize,
            _ => return None,
        })
    }
}

/// Хулл игрока (`VEC_HULL_MIN/MAX`, `VEC_DUCK_HULL_*`): ±16 по X и Y, рост 72 и 36 в приседе.
pub const HULL_HALF: f32 = 16.0;
pub const HULL_STAND: f32 = 72.0;
pub const HULL_DUCK: f32 = 36.0;
/// Глаза над ногами (`VEC_VIEW`, `VEC_DUCK_VIEW`).
pub const VIEW_STAND: f32 = 64.0;
pub const VIEW_DUCK: f32 = 28.0;
/// `m_surfaceFriction` — у всех поверхностей карты 1 (материалов Source нет).
const SURFACE_FRICTION: f32 = 1.0;
/// `cl_forwardspeed`, `cl_sidespeed`.
pub const CL_SPEED: f32 = 400.0;

/// Итог `TracePlayerBBox`: доля пути, конец, нормаль касания, начало внутри твёрдого.
#[derive(Clone, Copy, Debug)]
pub struct Trace {
    pub fraction: f32,
    pub end: Vec3,
    pub normal: Vec3,
    pub startsolid: bool,
}

/// Коробка игрока от `from` к `to` (ноги, дюймы Source); `bool` — присед.
pub trait World {
    fn trace(&self, from: Vec3, to: Vec3, ducked: bool) -> Trace;
}

/// Команда кадра (`CUserCmd`): `forwardmove`, `sidemove` (вправо — плюс), кнопки, рыск в градусах Source.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cmd {
    pub forward: f32,
    pub side: f32,
    pub jump: bool,
    pub duck: bool,
    pub yaw: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Player {
    pub origin: Vec3,
    pub vel: Vec3,
    pub on_ground: bool,
    pub ducked: bool,
    /// `m_nOldButtons & IN_JUMP`.
    pub old_jump: bool,
    /// Прыжок в этом шаге (для анимации и звука).
    pub jumped: bool,
}

impl Player {
    pub fn height(&self) -> f32 {
        if self.ducked { HULL_DUCK } else { HULL_STAND }
    }
    pub fn view(&self) -> f32 {
        if self.ducked { VIEW_DUCK } else { VIEW_STAND }
    }

    /// `PlayerMove` → `FullWalkMove` на шаг `dt`.
    pub fn step(&mut self, cmd: &Cmd, cv: &Cvars, w: &dyn World, dt: f32) {
        self.jumped = false;
        self.duck(cmd, w);
        // Присед режет скорость (`Duck`: `forwardmove *= 0.33333`).
        let k = if self.ducked { 0.33333 } else { 1.0 };
        let (fmove, smove) = (cmd.forward * k, cmd.side * k);

        self.vel.z -= cv.gravity * 0.5 * dt; // StartGravity
        if cmd.jump {
            self.check_jump(cv, dt);
        } else {
            self.old_jump = false;
        }
        if self.on_ground {
            self.vel.z = 0.0;
            self.friction(cv, w, dt);
        }
        self.check_velocity(cv);
        if self.on_ground {
            self.walk_move(fmove, smove, cmd.yaw, cv, w, dt);
            self.stay_on_ground(cv, w);
        } else {
            self.air_move(fmove, smove, cmd.yaw, cv, w, dt);
        }
        self.categorize(w);
        self.check_velocity(cv);
        self.vel.z -= cv.gravity * 0.5 * dt; // FinishGravity
        self.check_velocity(cv);
        if self.on_ground {
            self.vel.z = 0.0;
        }
    }

    /// `Duck` без плавного опускания глаз (`TIME_TO_DUCK`): хулл меняется сразу. В воздухе присед поджимает ноги —
    /// ноги поднимаются на разницу хуллов, голова остаётся на месте; встать — только если есть место.
    fn duck(&mut self, cmd: &Cmd, w: &dyn World) {
        let diff = HULL_STAND - HULL_DUCK;
        if cmd.duck && !self.ducked {
            if !self.on_ground {
                let up = self.origin + Vec3::new(0.0, 0.0, diff);
                let t = w.trace(up, up, true);
                if t.startsolid {
                    return;
                }
                self.origin = up;
            }
            self.ducked = true;
        } else if !cmd.duck && self.ducked {
            let to = if self.on_ground { self.origin } else { self.origin - Vec3::new(0.0, 0.0, diff) };
            let t = w.trace(to, to, false);
            if t.startsolid {
                return;
            }
            self.origin = to;
            self.ducked = false;
            self.categorize(w);
        }
    }

    fn check_velocity(&mut self, cv: &Cvars) {
        for i in 0..3 {
            if !self.vel[i].is_finite() {
                self.vel[i] = 0.0;
            }
            self.vel[i] = self.vel[i].clamp(-cv.maxvelocity, cv.maxvelocity);
        }
        if !self.origin.is_finite() {
            self.origin = Vec3::ZERO;
        }
    }

    fn check_jump(&mut self, cv: &Cvars, dt: f32) {
        if !self.on_ground {
            self.old_jump = true;
            return;
        }
        if self.old_jump && !cv.autobhop {
            return; // don't pogo stick
        }
        self.on_ground = false;
        let v = (2.0 * 800.0 * 45.0f32).sqrt();
        if self.ducked {
            self.vel.z = v;
        } else {
            self.vel.z += v;
        }
        self.vel.z -= cv.gravity * 0.5 * dt; // FinishGravity самого `CheckJumpButton`
        self.old_jump = true;
        self.jumped = true;
    }

    fn friction(&mut self, cv: &Cvars, w: &dyn World, dt: f32) {
        let speed = self.vel.length();
        if speed < 0.1 {
            return;
        }
        let mut start = self.origin + self.vel / speed * 16.0;
        start.z = self.origin.z + 1.0;
        let stop = start - Vec3::new(0.0, 0.0, 49.0);
        let t = w.trace(start, stop, self.ducked);
        let friction = if t.fraction >= 1.0 { cv.friction * cv.edgefriction } else { cv.friction };
        let control = speed.max(cv.stopspeed);
        let newspeed = (speed - control * friction * dt).max(0.0);
        self.vel *= newspeed / speed;
    }

    fn accelerate(&mut self, wishdir: Vec3, wishspeed: f32, accel: f32, dt: f32) {
        let addspeed = wishspeed - self.vel.dot(wishdir);
        if addspeed <= 0.0 {
            return;
        }
        let accelspeed = (accel * dt * wishspeed).min(addspeed);
        self.vel += wishdir * accelspeed;
    }

    fn air_accelerate(&mut self, wishdir: Vec3, wishspeed: f32, accel: f32, dt: f32) {
        let wishspd = wishspeed.min(30.0);
        let addspeed = wishspd - self.vel.dot(wishdir);
        if addspeed <= 0.0 {
            return;
        }
        let accelspeed = (accel * wishspeed * dt).min(addspeed);
        self.vel += wishdir * accelspeed;
    }

    /// Желаемая скорость по рыску: `AngleVectors`, z обнулён, ограничение `maxspeed`.
    fn wish(fmove: f32, smove: f32, yaw: f32, cv: &Cvars) -> (Vec3, f32) {
        let (s, c) = yaw.to_radians().sin_cos();
        let forward = Vec3::new(c, s, 0.0);
        let right = Vec3::new(s, -c, 0.0);
        let wishvel = forward * fmove + right * smove;
        let len = wishvel.length();
        if len < 1e-6 {
            return (Vec3::ZERO, 0.0);
        }
        (wishvel / len, len.min(cv.maxspeed))
    }

    fn air_move(&mut self, fmove: f32, smove: f32, yaw: f32, cv: &Cvars, w: &dyn World, dt: f32) {
        let (wishdir, wishspeed) = Self::wish(fmove, smove, yaw, cv);
        self.air_accelerate(wishdir, wishspeed, cv.airaccelerate, dt);
        self.try_move(cv, w, dt);
    }

    fn walk_move(&mut self, fmove: f32, smove: f32, yaw: f32, cv: &Cvars, w: &dyn World, dt: f32) {
        let (wishdir, wishspeed) = Self::wish(fmove, smove, yaw, cv);
        self.vel.z = 0.0;
        self.accelerate(wishdir, wishspeed, cv.accelerate, dt);
        self.vel.z = 0.0;
        if self.vel.length() < 1.0 {
            self.vel = Vec3::ZERO;
            return;
        }
        let dest = Vec3::new(self.origin.x + self.vel.x * dt, self.origin.y + self.vel.y * dt, self.origin.z);
        let t = w.trace(self.origin, dest, self.ducked);
        if t.fraction >= 1.0 {
            self.origin = t.end;
            return;
        }
        // Ступени: «внизу» — скольжение как есть, «вверху» — то же с подъёма на `stepsize` и обратно вниз.
        let (original, originalvel) = (self.origin, self.vel);
        self.try_move(cv, w, dt);
        let (down, downvel) = (self.origin, self.vel);
        self.origin = original;
        self.vel = originalvel;
        let up = self.origin + Vec3::new(0.0, 0.0, cv.stepsize);
        let t = w.trace(self.origin, up, self.ducked);
        if !t.startsolid {
            self.origin = t.end;
        }
        self.try_move(cv, w, dt);
        let dest = self.origin - Vec3::new(0.0, 0.0, cv.stepsize);
        let t = w.trace(self.origin, dest, self.ducked);
        if !t.startsolid {
            self.origin = t.end;
        }
        if t.fraction < 1.0 && t.normal.z < 0.7 || t.startsolid {
            self.origin = down;
            self.vel = downvel;
            return;
        }
        let up = self.origin;
        let dd = (down.x - original.x).powi(2) + (down.y - original.y).powi(2);
        let du = (up.x - original.x).powi(2) + (up.y - original.y).powi(2);
        if dd > du {
            self.origin = down;
            self.vel = downvel;
        } else {
            self.vel.z = downvel.z;
        }
    }

    /// `StayOnGround`: после шага по земле прижаться к полу не дальше `stepsize` вниз — иначе на спуске человек
    /// отрывается от земли каждый шаг.
    fn stay_on_ground(&mut self, cv: &Cvars, w: &dyn World) {
        let start = self.origin + Vec3::new(0.0, 0.0, 2.0);
        let t = w.trace(self.origin, start, self.ducked);
        let start = t.end;
        let end = self.origin - Vec3::new(0.0, 0.0, cv.stepsize);
        let t = w.trace(start, end, self.ducked);
        if t.fraction > 0.0 && t.fraction < 1.0 && !t.startsolid && t.normal.z >= 0.7 && (t.end.z - self.origin.z).abs() > 0.5 {
            self.origin = t.end;
        }
    }

    fn clip(v: Vec3, n: Vec3, overbounce: f32) -> Vec3 {
        let mut out = v - n * (v.dot(n) * overbounce);
        for i in 0..3 {
            if out[i].abs() < 0.1 {
                out[i] = 0.0;
            }
        }
        out
    }

    /// `TryPlayerMove`: до 4 отскоков, скольжение по плоскостям и вдоль их ребра.
    fn try_move(&mut self, cv: &Cvars, w: &dyn World, dt: f32) {
        let primal = self.vel;
        let mut original = self.vel;
        let mut planes = [Vec3::ZERO; 5];
        let mut numplanes = 0usize;
        let mut all_fraction = 0.0;
        let mut time_left = dt;
        for _ in 0..4 {
            if self.vel.length() == 0.0 {
                break;
            }
            let end = self.origin + self.vel * time_left;
            let t = w.trace(self.origin, end, self.ducked);
            all_fraction += t.fraction;
            if t.startsolid && t.fraction == 0.0 {
                self.vel = Vec3::ZERO;
                return;
            }
            if t.fraction > 0.0 {
                self.origin = t.end;
                original = self.vel;
                numplanes = 0;
            }
            if t.fraction >= 1.0 {
                break;
            }
            time_left -= time_left * t.fraction;
            if numplanes >= planes.len() {
                self.vel = Vec3::ZERO;
                break;
            }
            planes[numplanes] = t.normal;
            numplanes += 1;
            if numplanes == 1 && !self.on_ground {
                let n = planes[0];
                let over = if n.z > 0.7 { 1.0 } else { 1.0 + cv.bounce * (1.0 - SURFACE_FRICTION) };
                let v = Self::clip(original, n, over);
                self.vel = v;
                original = v;
            } else {
                let mut i = 0;
                while i < numplanes {
                    self.vel = Self::clip(original, planes[i], 1.0);
                    if (0..numplanes).all(|j| j == i || self.vel.dot(planes[j]) >= 0.0) {
                        break;
                    }
                    i += 1;
                }
                if i == numplanes {
                    if numplanes != 2 {
                        self.vel = Vec3::ZERO;
                        break;
                    }
                    let dir = planes[0].cross(planes[1]).normalize_or_zero();
                    self.vel = dir * dir.dot(self.vel);
                }
                if self.vel.dot(primal) <= 0.0 {
                    self.vel = Vec3::ZERO;
                    break;
                }
            }
        }
        if all_fraction == 0.0 {
            self.vel = Vec3::ZERO;
        }
    }

    /// `CategorizePosition`: на земле ли (пол с `normal.z ≥ 0,7` в 2 дюймах под ногами), и прилипнуть к нему.
    pub fn categorize(&mut self, w: &dyn World) {
        if self.vel.z > 180.0 {
            self.on_ground = false;
            return;
        }
        let point = self.origin - Vec3::new(0.0, 0.0, 2.0);
        let mut t = w.trace(self.origin + Vec3::new(0.0, 0.0, 2.0), point, self.ducked);
        if t.startsolid {
            t = w.trace(self.origin, point, self.ducked);
        }
        self.on_ground = t.fraction < 1.0 && t.normal.z >= 0.7;
        if self.on_ground && !t.startsolid && t.fraction > 0.0 {
            self.origin = t.end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Пол z = 0 без стен.
    struct Flat;
    impl World for Flat {
        fn trace(&self, from: Vec3, to: Vec3, _: bool) -> Trace {
            if to.z >= 0.0 {
                return Trace { fraction: 1.0, end: to, normal: Vec3::ZERO, startsolid: from.z < 0.0 };
            }
            if from.z < 0.0 {
                return Trace { fraction: 0.0, end: from, normal: Vec3::Z, startsolid: true };
            }
            let f = from.z / (from.z - to.z);
            Trace { fraction: f, end: from + (to - from) * f, normal: Vec3::Z, startsolid: false }
        }
    }

    #[test]
    fn run_caps_at_maxspeed() {
        let cv = Cvars::default();
        let mut p = Player { on_ground: true, ..Default::default() };
        let cmd = Cmd { forward: CL_SPEED, ..Default::default() };
        for _ in 0..300 {
            p.step(&cmd, &cv, &Flat, 1.0 / 60.0);
        }
        let s = p.vel.truncate().length();
        assert!((s - 320.0).abs() < 1.0, "{s}");
        assert!(p.on_ground && p.origin.z.abs() < 0.01);
    }

    #[test]
    fn autobhop_strafe_gains_speed() {
        let cv = Cvars::default();
        let mut p = Player { on_ground: true, vel: Vec3::new(300.0, 0.0, 0.0), ..Default::default() };
        let mut yaw = 0.0f32;
        let mut jumps = 0;
        for i in 0..600 {
            // Стрейф: A/D и поворот мыши в ту же сторону, смена раз в 30 шагов.
            let dir = if (i / 30) % 2 == 0 { 1.0 } else { -1.0 };
            yaw -= dir * 3.0;
            let cmd = Cmd { side: dir * CL_SPEED, jump: true, yaw, ..Default::default() };
            p.step(&cmd, &cv, &Flat, 1.0 / 60.0);
            jumps += p.jumped as i32;
        }
        assert!(jumps > 10, "{jumps}");
        assert!(p.vel.truncate().length() > 450.0, "{}", p.vel.truncate().length());
    }

    /// Склон 60° вдоль X: твёрдое — где коробка ниже плоскости `dot(p, n) = 0` (с поправкой на углы коробки).
    struct Ramp(Vec3);
    impl World for Ramp {
        fn trace(&self, from: Vec3, to: Vec3, _: bool) -> Trace {
            let n = self.0;
            let off = HULL_HALF * (n.x.abs() + n.y.abs());
            let (a, b) = (from.dot(n) - off, to.dot(n) - off);
            if a < 0.0 {
                return Trace { fraction: 0.0, end: from, normal: n, startsolid: true };
            }
            if b >= 0.0 {
                return Trace { fraction: 1.0, end: to, normal: Vec3::ZERO, startsolid: false };
            }
            // Как `hull_trace`: останавливаемся чуть раньше касания.
            let f = ((a - 0.03) / (a - b)).max(0.0);
            Trace { fraction: f, end: from + (to - from) * f, normal: n, startsolid: false }
        }
    }

    #[test]
    fn surf_ramp_keeps_speed() {
        let cv = Cvars::default();
        let n = Vec3::new(0.0, 60f32.to_radians().sin(), 0.5);
        // Над склоном с разгоном вдоль него; стрейф «вправо» (−Y) прижимает к склону.
        let mut p = Player { origin: Vec3::new(0.0, 0.0, 100.0), vel: Vec3::new(600.0, 0.0, 0.0), ..Default::default() };
        let cmd = Cmd { side: CL_SPEED, ..Default::default() };
        let mut touched = false;
        for _ in 0..180 {
            p.step(&cmd, &cv, &Ramp(n), 1.0 / 60.0);
            assert!(!p.on_ground);
            touched |= p.origin.dot(n) - HULL_HALF * n.y < 1.0;
        }
        assert!(touched);
        // Три секунды скольжения: скорость вдоль склона не съедена, человек не залип.
        assert!(p.vel.x > 590.0, "{:?}", p.vel);
        assert!(p.origin.x > 1700.0, "{:?}", p.origin);
        assert!(p.origin.dot(n) - HULL_HALF * n.y > -0.01);
    }

    #[test]
    fn jump_height_is_45() {
        let cv = Cvars { autobhop: false, ..Default::default() };
        let mut p = Player { on_ground: true, ..Default::default() };
        let mut top = 0.0f32;
        for i in 0..120 {
            let cmd = Cmd { jump: i == 0, ..Default::default() };
            p.step(&cmd, &cv, &Flat, 1.0 / 60.0);
            top = top.max(p.origin.z);
        }
        // `StartGravity` до `CheckJumpButton` (порядок `FullWalkMove`) съедает полшага гравитации: на 60 Гц ~42,8, не 45.
        assert!((top - 45.0).abs() < 3.0, "{top}");
        assert!(p.on_ground);
    }
}
