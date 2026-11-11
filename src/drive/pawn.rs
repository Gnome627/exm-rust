//! Source-режим (`/source`, просьба пользователя 26.10.2026): игрок выходит из машины человеком Source — ходьба
//! `CGameMovement` (`crate::source::movement`) коробкой по миру rapier, Семпер (`player.mdl`) и монтировка
//! (`v_crowbar`/`w_crowbar`) и гравипушка (`v_physcannon`, `physcannon.rs`) из пакета в exe. Человек и машина — раздельно:
//! машина стоит на ручнике, где её оставили; сесть и выйти — `+use` (E) у машины. Бой, скрипты и мир идут как шли.
//! Своё, не из оригинала HTA: это вторая игра поверх той же карты.

use super::{Agent, Drive, Who};
use crate::game::Game;
use crate::level::Level;
use crate::physics::{self, Hit, Physics};
use crate::render::{self, Renderer};
use crate::source::movement::{self, Cmd, Cvars, Player, Trace, World};
use crate::source::{self, INCH};
use glam::{Mat4, Vec3};

/// Монтировка (`weapon_crowbar.cpp` LeakNet): дальность 75 дюймов, удар раз в 0,4 с, урон 10.
const CROWBAR_RANGE: f32 = 75.0;
const CROWBAR_REFIRE: f32 = 0.4;
const CROWBAR_DAMAGE: f32 = 10.0;
/// Вьюмодель крупнее и дальше от глаз во столько же раз: на экране та же, а ближняя плоскость её не режет.
const VIEWMODEL_SCALE: f32 = 2.5;
/// Камера от третьего лица — на 100 дюймов за головой (`cam_idealdist`).
const THIRD_DIST: f32 = 100.0;
/// `PLAYER_USE_RADIUS`: луч `+use` из глаз, дюймы.
const USE_RADIUS: f32 = 80.0;
/// Запасной путь к машине: середина машины ближе стольких метров и взгляд на неё (`FindUseEntity` берёт и объекты
/// рядом с лучом; у машины HTA корпус не всегда под лучом с высоты глаз).
const USE_NEAR: f32 = 3.5;
/// Падение (`CGameMovement::CheckFalling`): безопасная скорость, смертельная, ед/с.
const MAX_SAFE_FALL: f32 = 580.0;
const FATAL_FALL: f32 = 1024.0;

/// Оружие человека (`scripts/weapon_*.txt` беты): ячейка выбора (`bucket`) и место в ней, имя, модели, значок.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Weapon {
    Crowbar,
    Cannon,
}

impl Weapon {
    pub const ALL: [Weapon; 2] = [Weapon::Crowbar, Weapon::Cannon];

    /// `bucket` и `bucket_position`: у беты гравипушка — в пятой ячейке (клавиша 5), монтировка — в первой.
    pub fn bucket(self) -> (usize, usize) {
        match self {
            Weapon::Crowbar => (0, 0),
            Weapon::Cannon => (4, 2),
        }
    }

    /// `printname`.
    pub fn title(self) -> &'static str {
        match self {
            Weapon::Crowbar => "Crowbar",
            Weapon::Cannon => "Zero-Point Gun",
        }
    }

    pub(super) fn view(self) -> &'static str {
        match self {
            Weapon::Crowbar => "v_crowbar",
            Weapon::Cannon => "v_physcannon",
        }
    }

    fn idle(self) -> &'static str {
        match self {
            Weapon::Crowbar => "idle01",
            Weapon::Cannon => "idle",
        }
    }

    /// `TextureData`: значок `weapon` (выбор) — картинка пакета и прямоугольник в ней; выбранный — та же картинка с `b`.
    pub fn icon(self) -> (&'static str, [f32; 4]) {
        match self {
            Weapon::Crowbar => ("w_icons1", [0.0, 0.0, 128.0, 64.0]),
            Weapon::Cannon => ("w_icons2", [128.0, 192.0, 128.0, 64.0]),
        }
    }
}

/// Что рисует интерфейс Source (`ui/vgui.rs`): здоровье, оружие, выбор оружия, сообщение.
pub struct SourceHud {
    pub health: i32,
    pub weapon: Weapon,
    /// Сколько ещё виден выбор оружия, с.
    pub select: f32,
    /// Сообщение по центру (`HudHintDisplay`) и сколько ему осталось.
    pub notice: Option<(String, f32)>,
    pub third: bool,
}

pub struct Pawn {
    pub mv: Player,
    pub cv: Cvars,
    /// Взгляд в градусах игры: рыск по часовой от севера, тангаж вверх — плюс.
    pub yaw: f32,
    pub pitch: f32,
    pub third: bool,
    /// Кнопки: присед (Ctrl), прыжок из консоли (`+jump`), педали дают своё в `input`.
    pub duck: bool,
    pub jump: bool,
    /// Пробел в окне (`+jump`), ставит окно каждый кадр.
    pub space: bool,
    /// Присед из консоли (`/+duck`, `/-duck`).
    pub duck_con: bool,
    /// Человек в машине: не ходит и не виден, камера и ввод — машины.
    pub driving: bool,
    /// `m_iHealth`.
    pub health: f32,
    /// `+use` (E) и `+attack2` (ПКМ) — окно ставит каждый кадр; `/+use`, `/+attack2` консоли — так же.
    pub use_key: bool,
    use_was: bool,
    pub attack2: bool,
    /// Выбор оружия: ячейки 1–6 нажаты (окно каждый кадр), колесо — шагов с прошлого раза (вверх — назад, `invprev`).
    pub slot_keys: [bool; 6],
    slot_was: [bool; 6],
    pub wheel: f32,
    pub weapon: Weapon,
    select_until: f32,
    notice: Option<(String, f32)>,
    pub(super) cannon: super::physcannon::Cannon,
    cmd: Cmd,
    pub(super) attack: bool,
    pub(super) time: f32,
    next_attack: f32,
    swing: u32,
    body: (usize, f32),
    pub(super) vm: (usize, f32),
    models: Option<[usize; 5]>,
    /// Шаги (`CGameMovement::UpdateStepSound`): до следующего, мс; какая нога; скорость падения (`m_flFallVelocity`).
    step_time: f32,
    step_left: bool,
    fall: f32,
    rng: u32,
    /// Звуки шага для окна: файл пакета, громкость, частота множителем (`Drive::take_source_sounds`).
    pub sounds: Vec<(&'static str, f32, f32)>,
}

/// Поверхность под ногами (`CategorizeGroundSurface` → `gameMaterial`) и её шаги левой и правой (`sounds.txt`).
#[derive(Clone, Copy, PartialEq)]
enum Ground {
    Dirt,
    Concrete,
    Metal,
}

impl Ground {
    fn steps(self, left: bool) -> [&'static str; 2] {
        match (self, left) {
            (Ground::Dirt, true) => ["player/footsteps/dirt1.wav", "player/footsteps/dirt3.wav"],
            (Ground::Dirt, false) => ["player/footsteps/dirt2.wav", "player/footsteps/dirt4.wav"],
            (Ground::Concrete, true) => ["player/footsteps/concrete1.wav", "player/footsteps/concrete3.wav"],
            (Ground::Concrete, false) => ["player/footsteps/concrete2.wav", "player/footsteps/concrete4.wav"],
            (Ground::Metal, true) => ["player/footsteps/metal1.wav", "player/footsteps/metal3.wav"],
            (Ground::Metal, false) => ["player/footsteps/metal2.wav", "player/footsteps/metal4.wav"],
        }
    }
}

/// Коробка игрока по миру rapier: ноги в дюймах Source → середина коробки в метрах игры.
struct Hull<'a>(&'a Physics);


/// Зазор коробки от поверхности после касания, дюймы.
const SKIN: f32 = 0.2;

impl World for Hull<'_> {
    fn trace(&self, from: Vec3, to: Vec3, ducked: bool) -> Trace {
        let h = if ducked { movement::HULL_DUCK } else { movement::HULL_STAND };
        let lift = Vec3::new(0.0, 0.0, h / 2.0);
        let half = Vec3::new(movement::HULL_HALF, h / 2.0, movement::HULL_HALF) * INCH;
        let d = to - from;
        let cast = |start: Vec3| {
            let (f, n, inside) = self.0.hull_trace(source::to_game(start + lift), source::to_game(start + d + lift), half);
            (f, source::dir_to_source(n).normalize_or_zero(), inside)
        };
        let (mut f, mut n, inside) = cast(from);
        if inside {
            return Trace { fraction: 0.0, end: from, normal: Vec3::ZERO, startsolid: true };
        }
        let mut start = from;
        // Касание вплотную, а путь — вдоль плоскости или прочь от неё: точности f32 на координатах карты (~3 км, шаг
        // 0,25 мм) не хватает, и каст вдоль склона давал `fraction 0` — человек залипал на крутом склоне, сёрфа не было.
        // Повтор — от точки, отодвинутой на зазор по нормали.
        if f == 0.0 && d.dot(n) >= -1e-3 * d.length() {
            let from2 = from + n * SKIN;
            let (f2, n2, inside2) = cast(from2);
            if !inside2 {
                (start, f, n) = (from2, f2, n2);
            }
        }
        let mut end = start + d * f;
        // Конец — с зазором от плоскости касания (`DIST_EPSILON` Source, крупнее под точность f32 в метрах).
        if f < 1.0 && f > 0.0 {
            let lifted = end + n * SKIN;
            if !self.0.hull_trace(source::to_game(lifted + lift), source::to_game(lifted + lift), half).2 {
                end = lifted;
            }
        }
        Trace { fraction: f, end, normal: n, startsolid: false }
    }
}

impl Pawn {
    pub(super) fn eye(&self) -> Vec3 {
        source::to_game(self.mv.origin + Vec3::new(0.0, 0.0, self.mv.view()))
    }

    pub(super) fn look(&self) -> Vec3 {
        render::look_dir(self.yaw, self.pitch)
    }

    fn seq(name: &str, which: &str) -> usize {
        source::pack().and_then(|p| p.model(name)).and_then(|m| m.sequence(which)).unwrap_or(0)
    }

    pub(super) fn set_vm(&mut self, which: &str) {
        self.vm = (Self::seq(self.weapon.view(), which), 0.0);
    }

    /// Покой рук: у гравипушки с предметом — `hold_idle`.
    fn vm_idle(&self) -> usize {
        let name = if self.cannon.holding() { "hold_idle" } else { self.weapon.idle() };
        Self::seq(self.weapon.view(), name)
    }

    /// Сообщение по центру экрана на 4 с.
    pub(super) fn notify(&mut self, text: &str) {
        println!("source: {text}");
        self.notice = Some((text.to_string(), 4.0));
    }

    /// `random->RandomInt(lo, hi)`.
    fn random(&mut self, lo: u32, hi: u32) -> u32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        lo + self.rng % (hi - lo + 1)
    }

    /// Звук из `rndwave` с разбросом частоты `pitch` (в процентах, `"95,100"`).
    pub(super) fn sound(&mut self, waves: &[&'static str], volume: f32, pitch: (u32, u32)) {
        let k = self.random(0, waves.len() as u32 - 1) as usize;
        let f = self.random(pitch.0, pitch.1) as f32 / 100.0;
        if std::env::var_os("EXM_DEBUG_SOURCE").is_some() {
            println!("source: звук {} ×{volume:.2}, частота {f:.2}, t={:.2}", waves[k], self.time);
        }
        // Без окна их никто не забирает (прогон `--shot`) — держать только последние.
        if self.sounds.len() >= 64 {
            self.sounds.remove(0);
        }
        self.sounds.push((waves[k], volume, f));
    }

    /// `PlayStepSound`: нога чередуется на каждом шаге.
    fn play_step(&mut self, ground: Ground, volume: f32) {
        let waves = ground.steps(self.step_left);
        self.step_left = !self.step_left;
        self.sound(&waves, volume, (100, 100));
    }

    /// `UpdateStepSound`: на земле и в движении — шаг раз в 400 мс медленнее 220 ед/с и 300 быстрее; вприсядку
    /// порог 80, на 100 мс дольше и на 35% громкости. Порог `velwalk` у LeakNet не действует: таймер к этому месту
    /// всегда 0 (`ReduceTimers` обрезает его до нуля), а условие — `speed >= velwalk || !m_flStepSoundTime`.
    fn update_step(&mut self, ground: Ground) {
        if self.step_time > 0.0 || !self.mv.on_ground || self.mv.vel.length() <= 0.0 {
            return;
        }
        let speed = self.mv.vel.length();
        let (run, duck) = if self.mv.ducked { (80.0, 100.0) } else { (220.0, 0.0) };
        let walking = speed < run;
        self.step_time = if walking { 400.0 } else { 300.0 } + duck;
        let mut volume = match (ground, walking) {
            (Ground::Dirt, true) => 0.25,
            (Ground::Dirt, false) => 0.55,
            (_, true) => 0.2,
            (_, false) => 0.5,
        };
        if self.mv.ducked {
            volume *= 0.35;
        }
        self.play_step(ground, volume);
    }
}

impl Drive {
    /// `/source`: выйти человеком рядом с машиной или вернуться в неё. Ответ — для консоли.
    pub fn source_toggle(&mut self) -> String {
        if let Some(p) = self.source.take() {
            self.source_left = p.models;
            return "source: обратно в машину".into();
        }
        if source::pack().is_none() {
            return "source: exe собран без source.pack — моделей нет".into();
        }
        let place = self.physics.car_transform(&self.player.car);
        let car = place.w_axis.truncate();
        let side = place.x_axis.truncate().normalize_or_zero();
        let ahead = place.z_axis.truncate().normalize_or_zero();
        let yaw = self.orbit_yaw;
        // Слева от машины, справа, сзади, спереди — первое место, где коробка свободна, и с него вниз до земли.
        let hull = Hull(&self.physics);
        let mut mv = Player::default();
        for off in [-side * 4.0, side * 4.0, -ahead * 7.0, ahead * 7.0, -side * 8.0, side * 8.0, Vec3::ZERO] {
            let mut at = source::to_source(car + off + Vec3::Y * 4.0);
            at.z -= movement::HULL_STAND / 2.0;
            mv.origin = at;
            let down = hull.trace(at, at - Vec3::new(0.0, 0.0, 800.0), false);
            if !down.startsolid && down.fraction < 1.0 {
                mv.origin = down.end;
                break;
            }
        }
        mv.categorize(&hull);
        let mut p = Pawn {
            mv,
            cv: Cvars::default(),
            yaw,
            pitch: 0.0,
            third: false,
            duck: false,
            jump: false,
            cmd: Cmd::default(),
            attack: false,
            space: false,
            duck_con: false,
            time: 0.0,
            next_attack: 0.0,
            swing: 0,
            body: (Pawn::seq("player", "Idle01"), 0.0),
            vm: (0, 0.0),
            models: self.source_left.take(),
            step_time: 0.0,
            step_left: false,
            fall: 0.0,
            rng: 0x2545_f491,
            sounds: Vec::new(),
        };
        p.set_vm("draw");
        p.next_attack = 0.5;
        self.source = Some(Box::new(p));
        "source: пешком (WASD, пробел — прыжок, Ctrl — присед, ЛКМ — монтировка; /source — назад)".into()
    }

    /// Педали окна и прогона → команда человека (`CUserCmd`): газ — вперёд, руль — вбок, ручник — прыжок.
    pub fn source_input(&mut self, pedals: physics::Input, firing: bool) {
        let Some(p) = self.source.as_mut() else { return };
        p.cmd = Cmd {
            forward: pedals.throttle.clamp(-1.0, 1.0) * movement::CL_SPEED,
            side: pedals.steer.clamp(-1.0, 1.0) * movement::CL_SPEED,
            jump: p.space || p.jump,
            duck: p.duck || p.duck_con,
            yaw: -p.yaw,
        };
        p.attack = firing;
    }

    /// Шаг человека: ходьба, анимации, удар монтировкой.
    pub fn source_step(&mut self, game: &Game, level: &Level) {
        let Some(mut p) = self.source.take() else { return };
        let dt = physics::STEP;
        let was_ground = p.mv.on_ground;
        // Шаги (`PlayerMove`): таймер, скорость падения, шаг до хода, прыжок — шаг громкостью 1, приземление.
        let ground = self.source_ground(p.mv.origin);
        p.step_time = (p.step_time - dt * 1000.0).max(0.0);
        if !p.mv.on_ground {
            p.fall = -p.mv.vel.z;
        }
        p.update_step(ground);
        p.mv.step(&p.cmd, &p.cv, &Hull(&self.physics), dt);
        if p.mv.jumped {
            p.play_step(ground, 1.0);
        }
        // `CheckFalling`: от 350 ед/с — звук по скорости (580 — `PLAYER_MAX_SAFE_FALL_SPEED`).
        if p.mv.on_ground {
            if p.fall >= 350.0 {
                let volume = if p.fall > 580.0 { 1.0 } else if p.fall > 290.0 { 0.85 } else { 0.5 };
                let ground = self.source_ground(p.mv.origin);
                p.step_time = 0.0;
                p.update_step(ground);
                p.play_step(ground, volume);
            }
            p.fall = 0.0;
        }
        p.time += dt;
        if std::env::var_os("EXM_DEBUG_SOURCE").is_some() && (p.time / 0.25).floor() != ((p.time - dt) / 0.25).floor() {
            let (o, v) = (p.mv.origin, p.mv.vel);
            println!("source: t={:.2} место {:.0} {:.0} {:.0}, скорость {:.0} {:.0} {:.0}, на земле {}", p.time, o.x, o.y, o.z, v.x, v.y, v.z, p.mv.on_ground);
        }
        if p.mv.jumped && std::env::var_os("EXM_DEBUG_SOURCE").is_some() {
            let v = p.mv.vel;
            println!("source: прыжок, скорость {:.0} ед/с (по земле {}), t={:.2}", (v.x * v.x + v.y * v.y).sqrt(), was_ground, p.time);
        }
        // Тело: стоит, идёт или бежит по скорости над землёй; вприсядку — присед или ходьба вприсядку (своих у
        // Семпера беты нет, `crouch_idle` и `crouch_walk` перенесены с солдата Combine пакетом).
        let speed = (p.mv.vel.x * p.mv.vel.x + p.mv.vel.y * p.mv.vel.y).sqrt();
        let name = if p.mv.ducked {
            if speed < 10.0 { "crouch_idle" } else { "crouch_walk" }
        } else if speed < 10.0 {
            "Idle01"
        } else if speed < 150.0 {
            "walk"
        } else {
            "run"
        };
        let want = Pawn::seq("player", name);
        if p.body.0 != want {
            p.body = (want, 0.0);
        } else {
            p.body.1 += dt;
        }
        // Руки: удар держит секвенцию до конца, потом покой.
        p.vm.1 += dt;
        let pack = source::pack();
        let vm_len = pack.and_then(|k| k.model("v_crowbar")).map_or(0.0, |m| m.duration(p.vm.0));
        let idle = Pawn::seq("v_crowbar", "idle01");
        if p.vm.0 != idle && p.vm.1 >= vm_len {
            p.vm = (idle, 0.0);
        }
        if p.attack && p.time >= p.next_attack {
            p.next_attack = p.time + CROWBAR_REFIRE;
            let (eye, dir) = (p.eye(), p.look());
            let hit = self.physics.bullet_ray(None, &[], eye, dir, CROWBAR_RANGE * INCH);
            // `ImpactSound`: по миру (`worldspawn`) — звон монтировки, по любому объекту — `Melee_Hit`, у беты это
            // звуки по плоти и для машин; взмах (`Weapon_Crowbar.Single`) — при каждом ударе.
            match hit {
                Some((_, Hit::World(_))) => p.sound(&["weapons/crowbar/crowbar_impact1.wav", "weapons/crowbar/crowbar_impact2.wav"], 1.0, (98, 102)),
                Some(_) => p.sound(&["impact/bullets/flesh/flesh1.wav", "impact/bullets/flesh/flesh2.wav", "impact/bullets/flesh/flesh3.wav"], 1.0, (98, 102)),
                None => {}
            }
            p.sound(&["weapons/iceaxe/iceaxe_swing1.wav"], 1.0, (95, 100));
            if let Some((dist, hit)) = hit {
                p.swing = (p.swing + 1) % 3;
                p.set_vm(["hitcenter1", "hitcenter2", "hitcenter3"][p.swing as usize]);
                if let Hit::Car(col) = hit {
                    if let Some((who, part)) = self.owner_of(col) {
                        let at = eye + dir * dist;
                        if std::env::var_os("EXM_DEBUG_SOURCE").is_some() {
                            println!("source: монтировка по {who:?}, часть {part}, {dist:.2} м");
                        }
                        self.hurt_unit(game, level, who, part, CROWBAR_DAMAGE, 0, Some(Who::Player), Agent::Shell, false, Some((at, dir, -dir)));
                    }
                }
            } else {
                p.set_vm("misscenter");
            }
        }
        self.source = Some(p);
    }

    /// Поверхность под ногами: луч вниз на 64 дюйма (`CategorizeGroundSurface`); рельеф — земля, машина — металл,
    /// дороги и постройки — бетон.
    fn source_ground(&self, feet: Vec3) -> Ground {
        let at = source::to_game(feet) + Vec3::Y * 0.1;
        match self.physics.bullet_ray(None, &[], at, -Vec3::Y, 0.1 + 64.0 * INCH) {
            Some((_, Hit::World(physics::Surface::Land))) | None => Ground::Dirt,
            Some((_, Hit::Car(_))) => Ground::Metal,
            Some(_) => Ground::Concrete,
        }
    }

    /// Звуки человека за шаги с прошлого раза (окно играет их у ушей).
    pub fn take_source_sounds(&mut self) -> Vec<(&'static str, f32, f32)> {
        self.source.as_mut().map(|p| std::mem::take(&mut p.sounds)).unwrap_or_default()
    }

    /// Камера человека для `chase`: глаза или за головой.
    pub(super) fn source_camera(&mut self) -> Option<(Vec3, Vec3)> {
        let p = self.source.as_ref()?;
        let (eye, dir) = (p.eye(), p.look());
        self.camera_up = Vec3::Y;
        self.camera_zoom = 1.0;
        if !p.third {
            return Some(self.camera_at(eye, dir));
        }
        let back = THIRD_DIST * INCH;
        let (f, _, inside) = self.physics.hull_trace(eye, eye - dir * back, Vec3::splat(0.1));
        let pos = if inside { eye } else { eye - dir * back * f };
        let aim = self.physics.ray_distance(&self.player.car, eye, dir, super::AIM_REACH).unwrap_or(super::AIM_REACH);
        self.aim = eye + dir * aim;
        (self.look_from, self.look_dir) = (pos, dir);
        self.camera_pos = pos;
        Some((pos, pos + dir))
    }

    /// Мышь в Source-режиме вращает взгляд человека; `false` — режима нет.
    pub(super) fn source_turn(&mut self, dx: f32, dy: f32) -> bool {
        let Some(p) = self.source.as_mut() else { return false };
        p.yaw = (p.yaw + dx * super::MOUSE_SENSITIVITY).rem_euclid(360.0);
        p.pitch = (p.pitch - dy * super::MOUSE_SENSITIVITY).clamp(-89.0, 89.0);
        true
    }

    /// Модели человека в рендер (из `sync`): Семпер, монтировка в руке, руки у глаз.
    pub(super) fn source_sync(&mut self, game: &Game, renderer: &mut Renderer) {
        if let Some(left) = self.source_left.take() {
            for h in left {
                renderer.release_dynamic(h);
            }
        }
        let Some(pack) = source::pack() else { return };
        let Some(p) = self.source.as_mut() else { return };
        if p.models.is_none() {
            let body = renderer.add_dynamic_look(game, "source:player", 0, 0);
            let world = renderer.add_dynamic_look(game, "source:w_crowbar", 0, 0);
            let view = renderer.add_dynamic_look(game, "source:v_crowbar", 0, 0);
            match (body, world, view) {
                (Some(b), Some(w), Some(v)) => {
                    renderer.set_dynamic_shadow(v, false);
                    renderer.set_dynamic_overlay(v, true);
                    p.models = Some([b, w, v]);
                }
                _ => {
                    eprintln!("source: модели пакета не собрались");
                    return;
                }
            }
        }
        let [body, world, view] = p.models.unwrap();
        let hide = Mat4::from_scale(Vec3::ZERO);
        let yaw = p.yaw.to_radians();
        let feet = source::to_game(p.mv.origin);
        let (Some(semper), Some(w_bar), Some(v_bar)) = (pack.model("player"), pack.model("w_crowbar"), pack.model("v_crowbar")) else { return };
        // Тело и монтировка в руке видны только со стороны (своя тень в первом лице — тоже от тела, его нет).
        if p.third {
            let place = Mat4::from_translation(feet) * Mat4::from_rotation_y(yaw);
            let pose = semper.pose(p.body.0, p.body.1);
            let hand = semper.bone("Bip01 R Hand").and_then(|i| pose.get(i).copied()).unwrap_or(Mat4::IDENTITY);
            renderer.set_dynamic(body, place);
            renderer.set_dynamic_pose(body, pose);
            // `w_crowbar` слит костями с рукой (bonemerge): кость 0 — рука, кость 1 — от неё по позе покоя.
            let rest = w_bar.rest_pose();
            let mut bar = vec![hand; rest.len()];
            for i in 1..rest.len() {
                bar[i] = hand * rest[0].inverse() * rest[i];
            }
            renderer.set_dynamic(world, place);
            renderer.set_dynamic_pose(world, bar);
            renderer.set_dynamic(view, hide);
        } else {
            renderer.set_dynamic(body, hide);
            renderer.set_dynamic(world, hide);
            let place = Mat4::from_translation(p.eye())
                * Mat4::from_rotation_y(yaw)
                * Mat4::from_rotation_x(-p.pitch.to_radians())
                * Mat4::from_scale(Vec3::splat(VIEWMODEL_SCALE));
            renderer.set_dynamic(view, place);
            renderer.set_dynamic_pose(view, v_bar.pose(p.vm.0, p.vm.1));
        }
    }

    /// Строка состояния для консоли и лога прогона.
    pub fn source_status(&self) -> Option<String> {
        let p = self.source.as_ref()?;
        let at = source::to_game(p.mv.origin);
        let v = p.mv.vel;
        Some(format!(
            "source: ноги ({:.1}, {:.1}, {:.1}), скорость {:.0} ед/с, на земле {}, присед {}, рыск {:.0}",
            at.x,
            at.y,
            at.z,
            (v.x * v.x + v.y * v.y).sqrt(),
            p.mv.on_ground,
            p.mv.ducked,
            p.yaw
        ))
    }
}
