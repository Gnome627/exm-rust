//! Езда и бой: машина игрока, чужие машины, турели, выстрелы и урон.
//!
//! Правила взяты из оригинала (retruxxextra): наведение и стрельба — `guns/gun.cpp` и его
//! наследники, попадание снаряда — `DynamicScene::ProcessShellAndBody`, урон —
//! `Vehicle::InflictDamage` и `StaticAutoGun::InflictDamage`, взрывная волна — `blastwave.cpp`,
//! удары — `colliders/vehiclecolliders.cpp`, гибель машины — `Vehicle::_EvaluateToDead`,
//! поведение турелей — `StaticAutoGun::Update`, камера следования — `view32.cpp`.

use crate::game::{self, Blast, Game};
use crate::level::Level;
use crate::render::{self, Renderer};
use crate::vehicle::{self, GunKind, GunSpec, Role, BLAST, ENERGY, PIERCING, WATER};
use crate::physics;
use crate::pilot::{self, passed_point, Pilot};
use crate::combat::{self, Order};
use crate::companions;
use crate::generator;
use crate::wanderers;
use crate::weather;
use crate::zones;
use crate::script::{Message, MsgParam, Notice, Script, Shared};
use crate::world::{self, Command, Kind};
use std::collections::HashSet;
use glam::{Mat3, Mat4, Quat, Vec2, Vec3};
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

mod ghosts;
mod netask;
mod netpass;
mod netplace;
mod netpassable;
mod netrespawn;
mod netops;
mod netturrets;
mod netkeys;
mod nodes;
mod refit;
mod distance;
mod unstuck;
pub use ghosts::{Ghost, NetRole};

/// Состояния боя игрока (`Player::PlayerFightState`) и пауза после боя (`m_timeOfNoBattle`, 7 с).
const FIGHT_CLEAR: u8 = 0;
const FIGHT_ALARM: u8 = 1;
const FIGHT_BATTLE: u8 = 2;
const FIGHT_JUST_FINISHED: u8 = 3;
const FIGHT_NONE: u8 = 4;
const NO_BATTLE_TIME: f32 = 7.0;

/// Дальность луча прицела.
const AIM_REACH: f32 = 600.0;
/// Предел наклона камеры следования вверх и вниз, градусы (`CM_FOLLOWMODE`: `clamp(m_rotPitch, ±0.44879895)` — π/7).
const FOLLOW_PITCH_LIMIT: f32 = 180.0 / 7.0;
/// Сколько секунд видна молния (отрезок `tracer.wgsl`).
const TRACER_LIFE: f32 = 0.06;
/// Сколько секунд узел трассера-эффекта едет за стволом: дольше живущих частиц (`ParticleAgeMin` трассеров — 0,25 с).
const TRACER_FX_LIFE: f32 = 0.5;

/// Трассер пули: узел эффекта `TracerEffect` — ребёнок ствола (`barrelNode->AddChild(tracerNode)`) в 20 м впереди
/// пули; две частицы — у дула и в точке попадания (`PROP_PS_ADD_PARTICLES` + `SpecifyTracer`).
struct TracerFx {
    effect: String,
    /// Чей ствол (стрелок и номер орудия): узел едет с ним — ствол доворачивает на цель, и в повороте машины трассер не
    /// мотается за корпусом; место узла — в осях ствола.
    gun: (Who, usize),
    local: Mat4,
    /// Начало пули (в осях ствола, как `local`), конец её луча на дальности и точка попадания — в мире.
    from: Vec3,
    end: Vec3,
    at: Vec3,
    key: Option<u64>,
    life: f32,
}
/// Молния Зевса (`Thunderbolt::Render`): узел эффекта снаряда (`ET_PS_ZEUS01_FIRE`) в точке выстрела, частицы —
/// ломаная от дула до середины цели; каждый кадр те же частицы переставляются в новую ломаную
/// (`PROP_THUNDERBOLT_POINTS_UPDATE`), живёт молния `FlyTime` снаряда.
struct Bolt {
    effect: String,
    /// Чьё дуло (начало следует за ним, как `getThunderboltPoint` у `m_Origin` — `GetMatrixForShot`), в осях ствола.
    gun: (Who, usize),
    from: Vec3,
    /// Последние мировые начало и конец; конец следует за серединой цели, цель пропала — остаётся последняя
    /// точка (`getThunderboltPoint` без объекта отдаёт запомненное).
    head: Vec3,
    target: Who,
    at: Vec3,
    /// Число звеньев ломаной — по расстоянию на выстреле (`m_nSteps = дистанция / AverageSegmentLength`).
    steps: usize,
    life: f32,
    key: Option<u64>,
}

/// Ломаная молнии (`ThunderboltSegment::SegmentFinding`): точки равномерно от `a` до `b`, каждая сдвинута до
/// длины звена по каждой оси; концы без сдвига.
fn bolt_points(a: Vec3, b: Vec3, steps: usize, seed: &mut u32) -> Vec<Vec3> {
    if steps == 0 {
        return vec![a, b];
    }
    let d = b - a;
    let step = d.length() / steps as f32;
    let mut points = Vec::with_capacity(steps + 1);
    points.push(a);
    for i in 1..steps {
        let k = i as f32 / steps as f32;
        points.push(a + d * k + Vec3::new(random(seed), random(seed), random(seed)) * step);
    }
    points.push(b);
    points
}
/// Обломки и отлетевшие колёса исчезают через минуту (`SetDeadTimer(60000)`).
const DEBRIS_LIFE: f32 = 60.0;
/// Ящик из убитой машины лежит две минуты (`LifeTime` прототипа `vanishingChest`).
const CHEST_PROTOTYPE: &str = "vanishingChest";
/// Полуразмеры коробки ящика (модель `cargo`).
const CHEST_HALF: Vec3 = Vec3::new(0.6, 0.6, 0.6);
/// Ракета, у которой кончилось топливо, падает не дольше этого (`SetDeadTimer(100000)`).
const SHELL_LIFE: f32 = 100.0;
/// Захват цели ракетами срывается, когда цель уходит от прицела дальше этого угла. В оригинале
/// это область экрана `UnlockRegion` (422 из 1024 точек) — здесь её угловой размер.
const UNLOCK_ANGLE: f32 = 0.6;

/// Дистанция камеры по умолчанию и скорость, с которой она меняется (как в оригинале).
const CAMERA_DISTANCE: f32 = 25.0;
const CAMERA_DISTANCE_SPEED: f32 = 20.0;
/// Градусов поворота камеры на единицу движения мыши (0.003 рад в оригинале).
pub const MOUSE_SENSITIVITY: f32 = 0.172;

/// Случайное число в [-1, 1): свой простой генератор, чтобы прогоны повторялись.
fn random(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    (*seed >> 8) as f32 / 16_777_216.0 * 2.0 - 1.0
}

/// Случайное число в [0, 1).
fn uniform(seed: &mut u32) -> f32 {
    random(seed) * 0.5 + 0.5
}

/// Орёл или решка — `2 * rand() / 0x8000 == 1` оригинала.
fn coin(seed: &mut u32) -> bool {
    random(seed) >= 0.0
}

/// Сколько секунд остов стоит наверняка, прежде чем уйти из мира вне кадра (`_DeadActions`).
const WRECK_LIFE: f32 = 60.0;

/// Одна из двух анимаций гибели (`2 * rand() / 0x8000 == 1 ? DEATH1 : DEATH2`).
fn death_action(seed: &mut u32) -> usize {
    if coin(seed) {
        crate::anim::DEATH1
    } else {
        crate::anim::DEATH2
    }
}

/// Случайное направление не дальше `max_angle` от оси (`GetRandomDeviatedVector`): угол
/// отклонения и поворот вокруг оси равномерны.
fn deviate(axis: Vec3, max_angle: f32, seed: &mut u32) -> Vec3 {
    let (angle, roll) = (uniform(seed) * max_angle, uniform(seed) * TAU);
    let across = axis.any_orthonormal_vector();
    let side = across * roll.cos() + axis.cross(across) * roll.sin();
    (axis * angle.cos() + side * angle.sin()).normalize_or(axis)
}

/// То же, что `deviate`, но на `rand()` оригинала: угол отклонения, потом поворот вокруг оси.
fn deviate_rand(axis: Vec3, max_angle: f32, rand: &mut combat::Rand) -> Vec3 {
    let angle = rand.unit() * max_angle;
    let roll = rand.next() as f32 * 0.000_191_753_45;
    let across = axis.any_orthonormal_vector();
    let side = across * roll.cos() + axis.cross(across) * roll.sin();
    (axis * angle.cos() + side * angle.sin()).normalize_or(axis)
}

/// Кто стреляет или в кого попали.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Who {
    Player,
    /// Чужая машина: номер в `Drive::others`.
    Other(usize),
    /// Турель: номер в `Level::targets`.
    Turret(usize),
}

/// Чем нанесён урон: от этого зависит коэффициент (`Vehicle::InflictDamage`).
#[derive(Clone, Copy, PartialEq)]
enum Agent {
    Shell,
    Wave,
    Ram,
    World,
}

/// Орудие на носителе: основание крутится по горизонту, ствол качается по вертикали.
struct Gun {
    spec: GunSpec,
    /// Номера частей носителя — основания и ствола (у турели это номера расстановок уровня).
    base: usize,
    barrel: usize,
    /// Текущие углы: поворот основания и подъём ствола, радианы.
    alpha: f32,
    beta: f32,
    /// Цель лежит в секторе орудия (`CanLookAtTarget`).
    reachable: bool,
    /// Секунд с прошлого выстрела, патронов в обойме, запас, идёт ли перезарядка и сколько уже.
    since_shot: f32,
    shells: u32,
    pool: Option<u32>,
    charging: Option<f32>,
    /// SetChargeState допускает любое целое; таймер сохраняется и при выключенной перезарядке.
    charge_state_override: Option<i32>,
    saved_charge_time: f32,
    /// Перезарядка началась выстрелом (`Gun::BeginReCharge` из `_DoFire`) — для звука `PlaySoundOnRechargeWeapon`;
    /// забирает шаг боя. Подсчёт «перезаряжающихся стало больше» её не видит: при зажатом огне прежняя перезарядка
    /// кончается и новая начинается в одном шаге (№253).
    recharge_began: bool,
    /// Из какого дула следующий выстрел; счётчик пуль до трассера; сколько ракет залпа осталось.
    muzzle: usize,
    tracer: u32,
    volley: u32,
    /// Очередь целей залповой ракетной установки (`RocketVolleyLauncher::m_hadToLaunch`): ставится в начале залпа —
    /// по ракете на дуло, пока хватает обоймы, — и достреливается по темпу до конца, что бы ни было со спуском и
    /// врагами; пока она не пуста, идёт залп (`m_bIsVolleyFiring`) и узел держит `MOVE1`.
    volley_targets: Vec<Who>,
    /// Модели орудия уже сказано «после `MOVE1` — `STAND1`» (`GunPrototypeInfo::RefreshFromXml`, медленные орудия).
    slow_next_set: bool,
    /// Анимация узла орудия (`_UpdateNodeFiringAction`): действие узла, жмут ли спуск (`m_bIsFiring`), был ли
    /// выстрел только что и вообще (`m_bJustShot`, `m_bWasShot`); новые действия ждут рендера. За выстрел их бывает
    /// два подряд (`STAND1`, затем `MOVE1`): оригинал ставит оба в одном `Update`, и второй идёт без смеси с прежней
    /// позой — иначе барабан миномёта omega01 пятится к началу анимации на каждый выстрел.
    node_action: usize,
    is_firing: bool,
    just_shot: bool,
    was_shot: bool,
    pending_action: Vec<usize>,
    /// Сколько сыграно анимации, назначенной с `pending_action` (сейв).
    pending_elapsed: Option<i32>,
    /// Сдвиг гнезда в осях машины: точка крепления на мятой части (`deform.rs`).
    shift: Vec3,
    /// Множитель износа по прочности (`gunwear::factor`, №238): ставит `work_guns` каждый шаг, 1 — целое.
    wear: f32,
}

impl Gun {
    fn charge_state(&self) -> i32 { self.charge_state_override.unwrap_or(self.charging.is_some() as i32) }

    /// Темп с износом, выстрелов в минуту (№238).
    fn firing_rate(&self) -> f32 { self.spec.firing_rate * self.wear }

    /// Перезарядка с износом, секунды (№238).
    fn recharging_time(&self) -> f32 { self.spec.recharging_time / self.wear.max(0.01) }

    fn set_script_state(&mut self, prop: world::GunProperty, value: i32) {
        match prop {
            world::GunProperty::Charge => self.shells = (value as u32).min(self.spec.charge_size),
            world::GunProperty::Pool => if self.pool.is_some() { self.pool = Some(value as u32); },
            world::GunProperty::State => {
                self.saved_charge_time = self.charging.unwrap_or(self.saved_charge_time);
                self.charge_state_override = (!matches!(value, 0 | 1)).then_some(value);
                self.charging = (value == 1).then_some(self.saved_charge_time);
            }
        }
    }
    fn new(g: &GunSpec, base: usize, barrel: usize) -> Self {
        Gun { spec: g.clone(), base, barrel, alpha: 0.0, beta: 0.0, reachable: true, since_shot: 1e6, shells: g.charge_size, pool: g.pool, charging: None, charge_state_override: None, saved_charge_time: 0.0, recharge_began: false, muzzle: 0, tracer: 0, volley: 0, volley_targets: Vec::new(), slow_next_set: false, node_action: crate::anim::STAND1, is_firing: false, just_shot: false, was_shot: false, pending_action: Vec::new(), pending_elapsed: None, shift: Vec3::ZERO, wear: 1.0 }
    }

    /// `SetNodeAction(action, true)` узла орудия и его ствола.
    fn set_node_action(&mut self, action: usize) {
        self.node_action = action;
        self.pending_action.push(action);
    }

    /// `Gun::_UpdateNodeFiringAction`: залповая — `MOVE1`, пока идёт залп; прочие — `MOVE1` с каждым выстрелом
    /// (медленные — с начала), назад в `STAND1` — когда спуск отпущен и прошёл промежуток между выстрелами
    /// или идёт перезарядка.
    fn update_node_action(&mut self) {
        let action = self.node_action;
        let rapid = self.spec.firing_rate > 299.899_99;
        if matches!(self.spec.kind, GunKind::Rocket { volley: true }) {
            if !self.volley_targets.is_empty() {
                if action != crate::anim::MOVE1 {
                    self.set_node_action(crate::anim::MOVE1);
                }
                return;
            }
            if action != crate::anim::STAND1 {
                self.set_node_action(crate::anim::STAND1);
            }
        } else if self.is_firing {
            if self.just_shot {
                self.just_shot = false;
                if !rapid {
                    self.set_node_action(crate::anim::STAND1);
                }
                if action != crate::anim::MOVE1 || !rapid {
                    self.set_node_action(crate::anim::MOVE1);
                }
            }
        } else if self.was_shot && (self.since_shot >= 60.0 / self.firing_rate().max(1e-3) || self.charging.is_some()) {
            self.was_shot = false;
            self.set_node_action(crate::anim::STAND1);
        }
    }

    /// Довернуть орудие к точке мира со своей скоростью; `owner` — положение носителя
    /// (`Gun::_GetOffsetAngles`). Миномёт целится по навесной траектории.
    fn aim_at(&mut self, owner: Mat4, point: Vec3, gravity: f32) {
        let g = &self.spec;
        let (left, right, low, high) = (g.left_stop, g.right_stop, g.low_stop, g.high_stop);
        let mut point = point;
        if g.kind == GunKind::Mortar && g.initial_velocity > 0.0 {
            let from = self.barrel(owner).w_axis.truncate();
            let dir = mortar_direction(self.fire_dir(owner), from, point, g.initial_velocity, low, high, gravity);
            point = from + dir * 1000.0;
        }
        let to = ((owner * Mat4::from_translation(self.shift) * g.mount).inverse().transform_point3(point) - g.barrel_at).normalize_or(Vec3::Z);
        let rate = g.turning_speed * physics::STEP;
        let wished_alpha = to.x.atan2(to.z);
        let wished_beta = to.y.clamp(-1.0, 1.0).asin();
        let full_circle = right - left > 6.283_184_5;
        // `Gun::CanLookAtTarget`: только по горизонтали и с запасом 0,1 рад; тангаж стрельбе не мешает (дрон тарелки
        // с нулевыми упорами бьёт всем корпусом).
        self.reachable = full_circle || (right + 0.1 > wished_alpha && wished_alpha > left - 0.1);
        if full_circle {
            // Кратчайшей дугой.
            let turn = (wished_alpha - self.alpha + PI).rem_euclid(TAU) - PI;
            self.alpha += crate::cpp::clamp(turn, -rate, rate);
        } else {
            let alpha = wished_alpha.clamp(left, right);
            self.alpha = crate::cpp::clamp(self.alpha + crate::cpp::clamp(alpha - self.alpha, -rate, rate), left, right);
        }
        // Упоры и скорость поворота — из прототипа как есть (`LowStop`/`HighStop`, `TurningSpeed`), №328.
        let beta = crate::cpp::clamp(wished_beta, low, high);
        self.beta = crate::cpp::clamp(self.beta + crate::cpp::clamp(beta - self.beta, -rate, rate), low, high);
    }

    /// Положение основания и ствола в мире.
    fn base_matrix(&self, owner: Mat4) -> Mat4 {
        owner * Mat4::from_translation(self.shift) * self.spec.mount * Mat4::from_rotation_y(self.alpha)
    }

    fn barrel(&self, owner: Mat4) -> Mat4 {
        self.base_matrix(owner) * Mat4::from_translation(self.spec.barrel_at) * Mat4::from_rotation_x(-self.beta)
    }

    /// Дуло следующего выстрела в мире: точка и направление.
    fn fire_point(&self, owner: Mat4) -> Vec3 {
        self.barrel(owner).transform_point3(self.spec.muzzles[self.muzzle].0)
    }

    fn fire_dir(&self, owner: Mat4) -> Vec3 {
        self.barrel(owner).transform_vector3(self.spec.muzzles[self.muzzle].1).normalize_or(Vec3::Z)
    }

    /// Направление отдачи (`Gun::DoRecoil`). Оригинал берёт не направление выстрела, а ось
    /// поворота кватерниона дула (`ToAxisAngle`): у орудия, повёрнутого по курсу, она почти
    /// вертикальна, и отдача давит вниз, а не назад. Повторено как есть — от этого зависит, как
    /// стрельба качает машину.
    fn recoil_axis(&self, owner: Mat4) -> Vec3 {
        let barrel = Quat::from_mat4(&self.barrel(owner)).normalize();
        let muzzle = Quat::from_rotation_arc(Vec3::Z, self.spec.muzzles[self.muzzle].1.normalize_or(Vec3::Z));
        let q = quat_from_matrix(Mat3::from_quat(barrel * muzzle));
        let axis = Vec3::new(q[0], q[1], q[2]);
        if axis.length_squared() <= 0.0 { Vec3::X } else { axis.normalize() }
    }

    /// Течение времени: темп и перезарядка (`Gun::Update`).
    fn step(&mut self) {
        self.since_shot += physics::STEP;
        let Some(time) = self.charging.as_mut() else { return };
        *time += physics::STEP;
        self.saved_charge_time = *time;
        if *time > self.recharging_time() {
            match self.pool.as_mut() {
                Some(pool) => {
                    let n = (self.spec.charge_size - self.shells).min(*pool);
                    *pool -= n;
                    self.shells += n;
                }
                None => self.shells = self.spec.charge_size,
            }
            self.charging = None;
            // Отступление от оригинала (решение пользователя 04.11.2026): первый выстрел перезаряженной обоймы темпа
            // не ждёт. У однозарядных (Шторм: `FiringRate` 20 — 3 с, `RechargingTime` 3) темп и перезарядка отсчитываются
            // от одного выстрела и равны, и у оригинала гаджет на перезарядку их не ускорял — упирался в темп.
            self.since_shot = self.since_shot.max(60.0 / self.firing_rate().max(1e-3));
        }
    }

    /// `Gun::Recharge`: неполная обойма и есть чем дозарядить (`getShellsForRecharge`) — перезарядка, если ещё не идёт
    /// (`BeginReCharge`: только у орудий с перезарядкой и, при запасе, с непустым запасом). `true` — началась.
    fn recharge(&mut self) -> bool {
        let need = self.spec.charge_size.saturating_sub(self.shells);
        let can = self.pool.map_or(need, |p| need.min(p));
        if can == 0 || self.charging.is_some() || !self.spec.with_charging || self.pool == Some(0) {
            return false;
        }
        self.charging = Some(0.0);
        self.charge_state_override = None;
        self.saved_charge_time = 0.0;
        true
    }

    /// Медленное орудие (`GunPrototypeInfo::RefreshFromXml`: `m_firingRate <= 299.9`): его модель и ствол играют
    /// `MOVE1` один раз и встают в `STAND1` (`SetNextForAnimation(AT_MOVE1, 0)`), а не повторяют его по кругу. На этом
    /// держится залп «Града»: створки открываются, ракеты, створки закрываются — одна анимация на залп.
    fn slow_anim(&self) -> bool {
        self.spec.firing_rate <= 299.899_99
    }

    /// Можно ли стрелять (`Gun::CanFire`); `durable` — прочность орудия не на нуле.
    fn can_fire(&self, durable: bool) -> bool {
        self.charge_state() == 0 && self.shells > 0 && (self.spec.ignore_stops || self.reachable) && durable
    }

    /// Выстрел, если подошёл темп (`Gun::_DoFire`): расход обоймы и переход к следующему дулу.
    /// Возвращает дуло, из которого вылетает снаряд: точку и направление.
    fn fire(&mut self, owner: Mat4) -> Option<(Vec3, Vec3)> {
        if 60.0 / self.firing_rate() > self.since_shot {
            return None;
        }
        let shot = (self.fire_point(owner), self.fire_dir(owner));
        self.shells -= 1;
        if self.shells == 0 {
            if !self.spec.with_charging {
                self.shells = self.spec.charge_size;
            } else if self.pool.is_none_or(|p| p > 0) {
                self.charging = Some(0.0);
                self.saved_charge_time = 0.0;
                self.recharge_began = true;
            }
        }
        self.since_shot = 0.0;
        self.muzzle = (self.muzzle + 1) % self.spec.muzzles.len();
        Some(shot)
    }
}

/// Кватернион (x, y, z, w) из матрицы поворота так, как его считает `Quaternion::FromMatrix`
/// оригинала: знак результата зависит от ветки, и от него — направление отдачи.
fn quat_from_matrix(m: Mat3) -> [f32; 4] {
    // Элемент `_rc` оригинала: строка r — r-я ось базиса.
    let e = |r: usize, c: usize| m.col(r)[c];
    let trace = e(0, 0) + e(1, 1) + e(2, 2);
    let mut q = [0.0f32; 4];
    if trace <= 0.0 {
        let mut i = if e(1, 1) > e(0, 0) { 1 } else { 0 };
        if e(2, 2) > e(i, i) {
            i = 2;
        }
        let next = [1, 2, 0];
        let (j, k) = (next[i], next[next[i]]);
        let s = (e(i, i) - (e(k, k) + e(j, j)) + 1.0).sqrt();
        q[i] = s * 0.5;
        q[3] = (e(j, k) - e(k, j)) * (0.5 / s);
        q[j] = (e(j, i) + e(i, j)) * (0.5 / s);
        q[k] = (e(k, i) + e(i, k)) * (0.5 / s);
    } else {
        let s = (trace + 1.0).sqrt();
        q[3] = s * 0.5;
        q[0] = (e(1, 2) - e(2, 1)) * (0.5 / s);
        q[1] = (e(2, 0) - e(0, 2)) * (0.5 / s);
        q[2] = (e(0, 1) - e(1, 0)) * (0.5 / s);
    }
    q
}

/// Куда смотреть миномёту, чтобы мина со скоростью `speed` упала в `to`
/// (`Mortar::GetMortarDirection`): из настильной и навесной траекторий берётся более пологая,
/// до которой ствол достаёт; без решения орудие остаётся как было.
fn mortar_direction(current: Vec3, from: Vec3, to: Vec3, speed: f32, low: f32, high: f32, gravity: f32) -> Vec3 {
    let d = to - from;
    let flat = d.x.hypot(d.z);
    let phi = d.x.atan2(d.z);
    let b = d.y * gravity - speed * speed;
    let disc = b * b - d.length_squared() * gravity * gravity;
    if disc < 0.0 {
        return current;
    }
    let dir = |theta: f32| Vec3::new(phi.sin() * theta.cos(), theta.sin(), phi.cos() * theta.cos());
    let miss = |theta: f32, time: f32| {
        let v = dir(theta) * speed;
        (Vec3::new(v.x * time, (v.y - time * gravity * 0.5) * time, v.z * time) - d).length()
    };
    let solve = |time_sq: f32| {
        let time = (time_sq >= 0.0).then(|| time_sq.sqrt())?;
        let cos = flat / (speed * time);
        let mut theta = (cos.abs() <= 1.0).then(|| cos.acos())?;
        if miss(theta, time) > 3.0 {
            theta = -theta;
        }
        (miss(theta, time) <= 5.0).then_some(theta)
    };
    let k = 2.0 / (gravity * gravity);
    let mut angles: Vec<f32> = [solve((disc.sqrt() - b) * k), solve((-b - disc.sqrt()) * k)].into_iter().flatten().collect();
    angles.sort_by(f32::total_cmp);
    match angles.iter().find(|a| (low..=high).contains(*a)).or(angles.first()) {
        Some(theta) => dir(*theta),
        None => current,
    }
}

/// Что стало с частью или колесом машины.
#[derive(Clone, Copy)]
enum Fate {
    /// На своём месте на корпусе.
    Attached,
    /// Оторвалось и летит своим телом; матрица — место модели относительно этого тела, число —
    /// сколько секунд обломку осталось.
    Flying(physics::RigidBodyHandle, Mat4, f32),
    /// Взорвалось, его больше нет.
    Gone,
}

/// Попадание в машину (`DamageInfo`): точка, направление и нормаль в мире и вид декали (`decalId`: у снаряда — орудия,
/// у удара машин — `DC_CLASH`, у волн и воды — нет).
pub type HitAt = (Vec3, Vec3, Vec3, Option<u16>);

/// Модель части машины или колеса в рендере.
/// Заготовки дыма разрушенной группы части (`JADED_EFFECT_NAMES`, выбор — `IntRandom(3)`).
const JADED_EFFECTS: [&str; 3] = ["ET_PS_VEH_PART_JADED_FIRE", "ET_PS_VEH_PART_JADED_SMOKE", "ET_PS_VEH_PART_JADED_SPARKLE"];

struct Piece {
    model: String,
    prototype: String,
    handle: Option<usize>,
    /// Место на корпусе (для колёс не используется — их ставит подвеска).
    local: Mat4,
    parent: Option<usize>,
    role: Role,
    /// Прочность части сейчас и наибольшая; коэффициенты против видов урона.
    durability: f32,
    max_durability: f32,
    coeffs: [f32; 4],
    mass: f32,
    droppable: bool,
    /// Гнездо части (`m_vehicleParts`); у деталей и колёс — пусто.
    slot: String,
    /// Составное орудие гнезда, если часть — его половинка (`vehicle::Part::compound`).
    compound: String,
    /// Середина (в осях части: у кабины начало модели — внизу, а не в середине) и полуразмеры коробки для обломка.
    center: Vec3,
    half: Vec3,
    /// Эффект взрыва (`BlowEffect` прототипа части или колеса, по умолчанию `ET_PS_HARD_BLOW`).
    blow: String,
    fate: Fate,
    /// Действие анимации, ждущее рендера (`SetNodeAction`).
    action: Option<usize>,
    /// Список действий эффектов, ждущий рендера (`SetEffectActions`, `SetNodeEffectAction`), и одна анимация без
    /// эффектов (`SetNodeAnimAction`).
    effects: Option<Vec<usize>>,
    anim: Option<usize>,
    /// `m_animAction` и `m_effectAction` тела (`PhysicBody`): их ставит гибель (`SetNodeAnimAction`,
    /// `SetNodeEffectAction`, `SetNodeAction`), сейв пишет `AnimAction`/`EffectAction` — огонь остова (№338, #124).
    saved_actions: (usize, usize),
    /// `SetAnimationStopped`, ждущий рендера.
    stop: Option<bool>,
    /// Здоровье групп мешей и их варианты (`m_modelParts`; `None` — ещё не заведены или групп нет).
    groups: Option<crate::breakage::Groups>,
    /// Узлы рендера дыма разрушенных групп (`jadedEffect`): группа и номер узла.
    jaded_keys: Vec<(usize, u64)>,
    /// Дырки и вмятины по видам (`m_decals`: узел `SgDecalsNode` на вид).
    decals: Vec<crate::decals::List>,
    /// Журнал декалей для сети: у своей машины — что ушло в износ, у призрака — что принято от владельца.
    decal_log: crate::decals::Log,
    /// Вмятины (`deform.rs`, в осях модели части; мнутся кабина и кузов) и ждут ли они рендера; сдвиг части в осях
    /// машины — её точка крепления на мятом родителе.
    dents: crate::deform::Dents,
    dents_dirty: bool,
    /// Точки модели (кабина, кузов): середина вмятины садится на ближайшую — коробка корпуса шире модели.
    surface: Option<std::sync::Arc<crate::deform::Surface>>,
    shift: Vec3,
}

impl Piece {
    /// Прототип того, что стоит в гнезде: у половинки составного орудия — оно само (`hailSideGun`), а не половинка.
    fn slot_prototype(&self) -> &str {
        if self.compound.is_empty() { &self.prototype } else { &self.compound }
    }

    fn attached(&self) -> bool {
        matches!(self.fate, Fate::Attached)
    }
}

/// Машина в мире: тело, модели, орудия, здоровье. Игрок и чужие машины устроены одинаково.
pub struct Unit {
    /// Прототип машины.
    pub prototype: String,
    /// Камера за машиной (`CameraHeight`, `Vehicle::GetCameraMaxDist`): у каждой машины своя — пересев, игрок берёт
    /// числа новой (№63: на r3m2 Урал ездил с камерой Scout'а и наоборот).
    pub camera: (f32, f32),
    pub car: physics::Car,
    /// Точки сцепки `LP_TRAIL01` (`_AttachExistingTrailer`): на кузове (тягач) и на шасси (прицеп).
    pub hitch: (Option<Vec3>, Option<Vec3>),
    /// Спрятана (`Vehicle::ShowVehicle(false)`: команда замерла) — не рисуется, тело выключено, в бою её нет.
    pub hidden: bool,
    script_hidden: bool,
    frozen: bool,
    script_horn: bool,
    /// Скорость и момент кабины, с которыми машина собрана (м/с, Н·м), и крейсерская скорость (`m_cruisingSpeed`).
    base_speed: f32,
    base_torque: f32,
    pub cruising: f32,
    parts: Vec<Piece>,
    wheels: Vec<Piece>,
    /// Удары, ждущие разбора по мешам в `sync` (`BreakModel`): часть, попадание, износ прочности (`None` — только
    /// декаль: попадание в призрака сети, меши ему ломает владелец).
    breaks: Vec<(usize, HitAt, Option<f32>)>,
    /// Подвеска каждого колеса: номер детали в `parts`, `SuspensionRange` и исходная матрица `LP_SSP`.
    suspensions: Vec<Option<(usize, f32, Mat4)>>,
    guns: Vec<Gun>,
    /// Здоровье машины — `MaxHealth` шасси.
    pub health: f32,
    pub max_health: f32,
    pub belong: i32,
    pub dead: bool,
    /// Часть, в которую пришлось последнее попадание, и вид урона: от них зависит, как машина гибнет.
    last_hit_part: usize,
    last_damage: usize,
    /// Скин машины (`m_skinNumber`) и тот, что надо надеть частям и колёсам в `sync` (`SetSkin`; гибель —
    /// остов); надетый уходит в реестр (`skin_applied`), `skin_seen` — номер реестра, который машина уже взяла
    /// (`None` — ещё ни одного: первый проходит `CheckSkin`).
    skin: i32,
    skin_pending: Option<i32>,
    skin_applied: bool,
    skin_seen: Option<i32>,
    /// Секунд после гибели и после того, как от остова в последний раз что-то отгорело; сколько
    /// частей уже отгорело (гибель от энергии).
    since_death: f32,
    since_blow: f32,
    blown: usize,
    /// `HealthRegeneration` и `DurabilityRegeneration` прототипа машины в секунду (`Vehicle::Update`; №339, #123: у
    /// прицепов мода nekto — 500, у ванили — `LisaCar`).
    regen: (f32, f32),
    /// Звук мотора — заготовка `EngineHighSound` кабины (`m_engineHighSoundNode` на шасси).
    engine_sound: Option<String>,
    /// Щелчок передачи — заготовка `GearShiftSound` шасси (`Chassis::m_gearShiftSoundName`; оригинал не играет, №135).
    gear_sound: Option<String>,
    /// Когда был последний эффект удара (`m_timeFromLastCollisionEffect`), секунды прогона.
    last_fx: f64,
    /// Часть сменила вариант разбитости (`GE_PART_BROKEN`) — для радио.
    part_broken: bool,
    /// Вид частей для окон с моделью (`VehicleLook`): собирается заново в `sync`, когда сменились вмятины или
    /// варианты групп.
    look: std::sync::Arc<VehicleLook>,
    look_dirty: bool,
    /// Разовые эффекты частей (`ET_PS_VEH_PART_BROKEN`) с поворотом — бой забирает их в `Drive::effects`.
    part_effects: Vec<(String, Mat4)>,
    /// Остова нет: машину разнесло взрывом.
    gone: bool,
    /// Убрана из мира без гибели (`vanish`, `Obj::Remove`): в отличие от разнесённой взрывом, гостям сети её гибель не
    /// шлётся (№224).
    vanished: bool,
    /// Действия эффектов кабины и кузова (`Vehicle::m_effectActions`): езда (`STAND1`, `MOVE1`, `MOVE2`) и фары
    /// (`RESERVED1`, `RESERVED2`).
    effect_actions: [usize; 2],
    /// Водитель ИИ: разворот, застревание; радиусы препятствия и обзора (`IntersectionRadius`, `LookRadius`).
    pilot: Pilot,
    radius: f32,
    look_radius: f32,
    /// Габариты корпуса; взрывная волна при гибели; число настоящих частей (без стволов и подвески).
    size: Vec3,
    /// Точка бамперной камеры: передний край машины.
    bumper: Vec3,
    blast: Option<Blast>,
    real_parts: usize,
    /// Предел скорости кабины, м/с (`GetMaxSpeed`: оригинал переводит `MaxSpeed` из км/ч при
    /// загрузке); где машина была недавно — по этому целятся
    /// враги (`VehicleRecollection`); стрелок ИИ.
    max_speed: f32,
    recollection: combat::Recollection,
    gunner: Gunner,
    /// Логика босса (`Boss03`): тело — кинематическое, место ставит она; действие, которое играет отсек выпуска
    /// (`GetNodeRealAnimAction`, с рендера), и велела ли она на этом шаге стрелять по игроку.
    boss: Option<Box<crate::bosses::Boss03>>,
    boss_anim: Option<usize>,
    boss_aim: bool,
    /// Тарелка, её станция или дрон (`Boss04`, `Boss04Station`, `Boss04Drone`); у дрона `boss_aim` — бьёт ли он по
    /// игроку.
    ufo: Option<Box<UfoRole>>,
    /// Машина другого игрока или ИИ хоста по сети (`ghosts.rs`): её ведут позы владельца, ИИ и урон её не трогают.
    remote: bool,
    /// Сеть: спуск орудий по маске владельца (бит на орудие).
    net_fire: Option<u16>,
    /// Куда навели орудия на этом шаге (для позы).
    aimed: Option<Vec3>,
    /// Коробки корпуса без вмятин (`Physics::car_boxes`, берутся при первой) и ждут ли они вмятин (`reshape_hull`).
    hull0: Vec<(physics::ColliderHandle, usize, Vec3, Vec3)>,
    hull_dirty: bool,
    bent_suspension: bool,
}

/// Роль в бою с тарелкой пришельцев.
enum UfoRole {
    /// Корпус: логика; где он был на прошлом шаге (станции ездят за ним); погиб ли (`_SetDeadStatus`: остаётся в
    /// мире); наибольшее здоровье станции.
    Ship { logic: crate::bosses::Boss04, dead: bool, station_max: f32 },
    /// Станция: критические группы мешей части (`CriticalMeshGroups`), их наибольшее здоровье, сломана ли
    /// (`m_bDestroyed`).
    Station { critical: Vec<usize>, max: f32, destroyed: bool },
    Drone(crate::bosses::Boss04Drone),
}

/// Машина игрока для интерфейса: здоровье, топливо, скорость, прочность кабины и кузова.
pub struct PlayerStatus {
    pub alive: bool,
    pub health: (f32, f32),
    pub fuel: (f32, f32),
    /// Скорость и направление хода, м/с; предел скорости кабины, м/с.
    pub velocity: Vec3,
    pub forward: Vec3,
    pub max_speed: f32,
    /// Прочность кабины и кузова (сейчас, наибольшая); нет части — `None`.
    pub cabin: Option<(f32, f32)>,
    pub basket: Option<(f32, f32)>,
    pub position: Vec3,
    /// Вид машины для окон с моделью.
    pub look: std::sync::Arc<VehicleLook>,
}

/// Вид части машины в окнах с моделью: `ComplexModelWnd::SetupForVehicle` оригинала показывает узлы самой машины
/// (разбитые варианты групп), а не прототип; у нас ещё вмятины и сдвиг на мятой точке крепления (issue #73). Номер —
/// как у частей сборки `vehicle::build_with`, модель — для сверки.
#[derive(Clone)]
pub struct PartLook {
    pub model: String,
    pub slot: String,
    pub cfg: usize,
    pub dents: Option<std::sync::Arc<crate::deform::Dents>>,
    pub shift: Vec3,
    pub local: Mat4,
    /// Декали части в осях её модели (№204: у оригинала окно рисует узлы части с детьми, `SgDecalsNode` — ребёнок).
    pub decals: Option<std::sync::Arc<crate::decals::Local>>,
}

/// Вид машины: части и номер версии (новый при каждой смене — окна по нему узнают, что пересобрать).
#[derive(Default)]
pub struct VehicleLook {
    pub rev: u64,
    pub parts: Vec<PartLook>,
    /// Положение колёс без хода пружины и вращения, заполнено при смятой раме.
    pub wheel_mounts: Vec<Option<Mat4>>,
}

static LOOK_REV: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Босс в окне здоровья (`BossIndicatorWnd`): прототип, имя объекта, здоровье — сейчас и наибольшее (`GetBossHealth`).
#[derive(Clone, Debug, PartialEq)]
pub struct BossStatus {
    pub prototype: String,
    pub name: String,
    pub health: (f32, f32),
}

/// Сведения о цели (`TargetInfoWnd`): имя объекта сцены и прототип, группировка и отношение
/// игрока к ней (`CheckTolerance(игрок, цель)`), здоровье, прочность кабины и кузова (у машины),
/// их стойкость к пулям, взрывам и энергии, расстояние от машины игрока.
pub struct InfoStatus {
    pub name: String,
    pub prototype: String,
    pub belong: i32,
    pub tolerance: u8,
    pub health: (f32, f32),
    pub durability: Option<(f32, f32)>,
    pub resist: [f32; 3],
    pub distance: f32,
    /// Сеть: машина другого игрока — его ник (окно пишет его вместо имени машины).
    pub nick: Option<String>,
}

/// Машина или турель для радара: где, отношение её группировки к игроку (`CheckTolerance`), на
/// прицеле ли у игрока (цель ракет или захваченная).
pub struct RadarObject {
    pub pos: Vec3,
    pub tolerance: u8,
    pub turret: bool,
    pub targeted: bool,
}

/// Стрелок ИИ машины (`Vehicle::FireFromWeaponAI`, `GetSmoothTargetPointForObj`): когда снова
/// оглядеться, очереди и паузы, точка прицела и приказ роли на этот шаг.
#[derive(Default)]
struct Gunner {
    look_timer: f32,
    shooting: bool,
    change_ms: f64,
    wait_ms: f64,
    reaim: f32,
    aim_target: Option<i32>,
    aim_point: Vec3,
    /// Стрелять по цели (`Some(Some)`), не стрелять (`Some(None)`), приказа нет (`None`).
    order: Option<Option<i32>>,
}

impl Unit {
    fn tractor_hitch(&self) -> Vec3 {
        self.hitch.0.or(self.hitch.1).unwrap_or(Vec3::new(0.0, 1.0, -3.0))
    }

    fn trailer_hitch(&self) -> Vec3 {
        self.hitch.1.unwrap_or(Vec3::new(0.0, 1.0, 3.0))
    }

    fn new(game: &Game, renderer: &mut Renderer, physics: &mut physics::Physics, spec: &vehicle::VehicleSpec, pos: Vec3, rot: Quat, belong: i32) -> Self {
        let car = physics.add_car(spec, pos, rot);
        physics.set_belong(&car, belong);
        let half_of = |i: usize| spec.hull.iter().find(|h| h.0 == i).map_or(Vec3::splat(0.3), |h| h.2);
        // Середина коробки корпуса (в осях машины) — в оси части.
        let center_of = |i: usize, local: Mat4| spec.hull.iter().find(|h| h.0 == i).map_or(Vec3::ZERO, |h| local.inverse().transform_point3(h.1));
        let piece = |model: &str, handle, local, half| Piece {
            model: model.to_string(),
            prototype: String::new(),
            handle,
            local,
            parent: None,
            role: Role::Detail,
            durability: 0.0,
            max_durability: 0.0,
            coeffs: [0.0; 4],
            mass: 10.0,
            droppable: false,
            slot: String::new(),
            compound: String::new(),
            center: Vec3::ZERO,
            half,
            blow: "ET_PS_HARD_BLOW".to_string(),
            fate: Fate::Attached,
            action: None,
            effects: None,
            anim: None,
            saved_actions: (0, 0),
            groups: None,
            jaded_keys: Vec::new(),
            decals: Vec::new(),
            decal_log: Default::default(),
            stop: None,
            dents: crate::deform::Dents::new(half),
            dents_dirty: false,
            surface: None,
            shift: Vec3::ZERO,
        };
        let parts: Vec<Piece> = spec
            .parts
            .iter()
            .enumerate()
            .map(|(i, p)| Piece {
                prototype: p.prototype.clone(),
                parent: p.parent,
                role: p.role,
                durability: p.durability,
                max_durability: p.durability,
                coeffs: p.coeffs,
                mass: p.mass.max(1.0),
                droppable: p.droppable,
                slot: p.slot.clone(),
                compound: p.compound.clone(),
                center: center_of(i, p.local),
                blow: game.prototype_attr(&p.prototype, "BlowEffect").unwrap_or("ET_PS_HARD_BLOW").trim().to_string(),
                ..piece(&p.model, renderer.add_dynamic(game, &p.model), p.local, half_of(i))
            })
            .collect();
        let mut parts = parts;
        // `_InternalCreateVisualPart`: кабина и кузов получают действия эффектов машины (`STAND1`, фары выключены)
        // и анимацию первого.
        for p in parts.iter_mut().filter(|p| matches!(p.role, Role::Cabin | Role::Basket)) {
            p.effects = Some(vec![crate::anim::STAND1, crate::anim::RESERVED1]);
            p.anim = Some(crate::anim::STAND1);
            // Модель уже у рендера — с диска не читать (загрузки посреди игры — фризы).
            p.surface = p.handle.and_then(|h| renderer.dynamic_gam(h)).map(|m| crate::deform::surface(&p.model, m));
        }
        // Шасси мнётся от ударов корпусом (`Unit::dent`, №125).
        for p in parts.iter_mut().filter(|p| p.role == Role::Chassis) {
            p.surface = p.handle.and_then(|h| renderer.dynamic_gam(h)).map(|m| crate::deform::surface(&p.model, m));
        }
        let wheels: Vec<Piece> = spec
            .wheels
            .iter()
            .map(|w| Piece { blow: w.blow_effect.clone(), ..piece(&w.model, renderer.add_dynamic(game, &w.model), w.mount, Vec3::new(w.radius * 0.4, w.radius, w.radius)) })
            .collect();
        // Части машины (`VehiclePart::DefineSuppressedLPs` при создании узла): точки скрытых вариантов групп мешей эффектов
        // не дают; при смене конфигурации рендер пересчитывает их сам.
        for h in parts.iter().chain(&wheels).filter_map(|p| p.handle) {
            renderer.define_suppressed_lps(game, h);
            // Логотип группировки на её мешах-логотипах (`Belong` узла машины).
            renderer.set_dynamic_logo(game, h, belong);
        }
        Unit {
            effect_actions: [crate::anim::STAND1, crate::anim::RESERVED1],
            car,
            hitch: (spec.hitch_basket, spec.hitch_chassis),
            hidden: false,
            script_hidden: false,
            frozen: false,
            script_horn: false,
            base_speed: spec.max_speed / 3.6,
            base_torque: spec.engine.max_torque,
            cruising: spec.max_speed / 3.6,
            real_parts: parts.iter().filter(|p| p.role != Role::Detail).count().max(1),
            parts,
            wheels,
            breaks: Vec::new(),
            suspensions: spec.wheels.iter().map(|w| w.suspension.map(|p| (p, w.suspension_range, spec.parts[p].local))).collect(),
            guns: spec.guns.iter().map(|g| Gun::new(g, g.base, g.barrel)).collect(),
            health: spec.max_health.max(1.0),
            max_health: spec.max_health.max(1.0),
            belong,
            dead: false,
            last_hit_part: 0,
            last_damage: PIERCING,
            skin: 0,
            skin_pending: None,
            skin_applied: false,
            skin_seen: None,
            since_death: 0.0,
            since_blow: 0.0,
            blown: 0,
            last_fx: -1.0,
            part_broken: false,
            look: Default::default(),
            look_dirty: true,
            part_effects: Vec::new(),
            engine_sound: spec.parts.iter().find(|p| p.role == Role::Cabin).and_then(|p| game.prototype_attr(&p.prototype, "EngineHighSound")).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()),
            gear_sound: spec.parts.iter().find(|p| p.role == Role::Chassis).and_then(|p| game.prototype_attr(&p.prototype, "GearShiftSound")).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()),
            gone: false,
            vanished: false,
            prototype: spec.prototype.clone(),
            regen: (game.prototype_f32(&spec.prototype, "HealthRegeneration").unwrap_or(0.0), game.prototype_f32(&spec.prototype, "DurabilityRegeneration").unwrap_or(0.0)),
            camera: (spec.camera_height, spec.camera_max_dist),
            pilot: Pilot::default(),
            radius: game.prototype_f32(&spec.prototype, "IntersectionRadius").unwrap_or(0.0),
            look_radius: game.prototype_f32(&spec.prototype, "LookRadius").unwrap_or(0.0),
            size: spec.size(),
            // Камера бампера — на переднем краю машины (по просьбе пользователя: в оригинале
            // `m_bumperPoint` — полдлины коробки частей от начала модели, и у машин, чья модель
            // начинается не посередине, камера оказывается внутри капота): посередине по ширине, на
            // середине высоты самой выступающей вперёд коробки корпуса столкновений, на 0,1 м впереди
            // того, что торчит дальше, — корпуса или видимых частей (бампер Жука, поручни и лестница
            // Белаза стоят впереди корпуса).
            bumper: match spec.hull.iter().max_by(|a, b| (a.1.z + a.2.z).total_cmp(&(b.1.z + b.2.z))) {
                Some(&(_, center, half)) => Vec3::new(0.0, center.y, (center.z + half.z).max(spec.front) + 0.1),
                None => {
                    let size = spec.parts_box.1 - spec.parts_box.0;
                    Vec3::new(0.0, size.y * 0.2, size.z * 0.5 + 0.1)
                }
            },
            blast: spec.blast,
            max_speed: spec.max_speed / 3.6,
            recollection: combat::Recollection::default(),
            gunner: Gunner::default(),
            boss: None,
            ufo: None,
            remote: false,
            net_fire: None,
            aimed: None,
            hull0: Vec::new(),
            hull_dirty: false,
            bent_suspension: false,
            boss_anim: None,
            boss_aim: false,
        }
    }

    /// Сила машины (`Vehicle::GetSchwarz`): цены частей, каждая × доля своей прочности (у части без
    /// прочности — 0), вместе × доля прочности кабины и кузова.
    fn schwarz(&self, game: &Game) -> f32 {
        let parts: f32 = self
            .parts
            .iter()
            .filter(|p| p.attached() && !p.prototype.is_empty())
            .map(|p| generator::price(game, &p.prototype) * if p.max_durability >= 0.001 { p.durability / p.max_durability } else { 0.0 })
            .sum();
        let (now, max) = self.durability();
        if max >= 0.001 { parts * now / max } else { 0.0 }
    }

    /// Оценка урона всех орудий (`EstimateDamageAI`): урон выстрела каждого уцелевшего орудия.
    fn estimate_damage(&self) -> f32 {
        self.guns.iter().filter(|g| self.parts[g.base].attached()).map(|g| g.spec.damage * g.spec.pellets as f32).sum()
    }

    /// Дальность самого дальнобойного уцелевшего орудия (`WeaponFirer::GetMaxFiringRange`).
    fn max_range(&self) -> f32 {
        self.guns.iter().filter(|g| self.parts[g.base].attached()).map(|g| g.spec.firing_range).fold(0.0, f32::max)
    }

    /// Прочность кабины и кузова вместе: сейчас и наибольшая (`GetFullDurability`).
    pub fn durability(&self) -> (f32, f32) {
        let armor = self.parts.iter().filter(|p| p.attached() && matches!(p.role, Role::Cabin | Role::Basket));
        armor.fold((0.0, 0.0), |(now, max), p| (now + p.durability, max + p.max_durability))
    }

    /// Урон `raw` вида `kind` в часть `part` (`Vehicle::InflictDamage`): прочность кабины и кузова
    /// срезает его долю, остаток снимается со здоровья, а прочность задетой части изнашивается.
    /// Возвращает `true`, если машина от этого погибла.
    fn inflict(&mut self, part: usize, raw: f32, kind: usize, coeff: f32, hit: Option<HitAt>) -> bool {
        if self.dead || raw < 0.01 {
            return false;
        }
        let (now, max) = self.durability();
        let special: f32 = self.parts.iter().filter(|p| p.attached() && matches!(p.role, Role::Cabin | Role::Basket)).map(|p| p.coeffs[kind]).sum();
        let soak = if now > 0.0001 { ((max + now) * 0.05 + special) * 0.01 } else { 0.0 };
        let dealt = (1.0 - soak) * coeff * raw;
        if dealt < 0.01 {
            return false;
        }
        // Ствол и подвеска — детали своей части.
        let mut part = if part < self.parts.len() { part } else { 0 };
        while self.parts[part].role == Role::Detail {
            part = self.parts[part].parent.unwrap_or(0);
            if part == 0 {
                break;
            }
        }
        self.last_hit_part = part;
        self.last_damage = kind;
        let piece = &mut self.parts[part];
        let wear = (100.0 - special) * dealt * 0.0005;
        piece.durability = (piece.durability - wear).max(0.0);
        // Видимые повреждения — кроме воды (`BreakModel` с износом прочности).
        if let (Some(hit), false) = (hit, kind == WATER) {
            self.breaks.push((part, hit, Some(wear)));
        }
        self.health -= dealt;
        self.health <= 0.0
    }

    /// Декали частей на кадр (`DecalsServer::RenderItem` узлов `SgDecalsNode`): в мир за частью — прикреплённой или
    /// оторванной, на видимых мешах, за костью у меша на кости.
    fn decals_frame(&mut self, game: &Game, physics: &physics::Physics, renderer: &mut Renderer, chassis: Mat4) {
        let cat = crate::decals::catalog(game);
        let mut out = Vec::new();
        for i in 0..self.parts.len() {
            if self.parts[i].decals.is_empty() {
                continue;
            }
            let at = match self.parts[i].fate {
                Fate::Attached => self.part_matrix(i, chassis),
                Fate::Flying(body, offset, _) => physics.body_transform(body) * offset,
                Fate::Gone => continue,
            };
            let piece = &mut self.parts[i];
            let Some(model) = crate::breakage::model(game, &piece.model) else { continue };
            let visible = model.visible_cfg(piece.groups.as_ref().map_or(0, |g| g.cfg(&model)));
            let pose = piece.handle.filter(|_| crate::decals::needs_pose(&model, &piece.decals)).and_then(|h| renderer.dynamic_pose(h));
            for list in &mut piece.decals {
                let Some(p) = cat.proto(list.id) else { continue };
                out.clear();
                let bend = (!piece.dents.is_empty()).then_some(&piece.dents);
                list.world(at, |m| visible.get(m).copied().unwrap_or(false).then(|| crate::decals::bone_shift(&model, m, pose.as_deref())), bend, &mut out);
                renderer.push_decals(p.texture.clone(), &out);
            }
        }
    }

    /// Попадание в призрака сети: только декаль (меши, прочность и дым ему шлёт владелец, `apply_wear`).
    pub(crate) fn stamp_ghost(&mut self, part: usize, hit: HitAt) {
        let mut part = if part < self.parts.len() { part } else { 0 };
        while self.parts[part].role == Role::Detail && part != 0 {
            part = self.parts[part].parent.unwrap_or(0);
        }
        self.breaks.push((part, hit, None));
    }

    /// Декали части после смены варианта групп (`_RecalcDecals` у `BreakModel`; у призрака — варианты от владельца):
    /// декали меша, ушедшего из видимых, — на первый меш нового варианта его группы.
    fn recalc_decals(game: &Game, piece: &mut Piece, model: &crate::formats::gam::Model, group: usize, old_mesh: usize) {
        let Some(groups) = piece.groups.as_ref() else { return };
        let g = &model.groups[group];
        let Some(new_mesh) = g.variants.get(groups.variants[group]).and_then(|v| v.first()).and_then(|&k| g.meshes.get(k as usize)).map(|&m| m as usize) else { return };
        let cat = crate::decals::catalog(game);
        for list in &mut piece.decals {
            if let Some(p) = cat.proto(list.id) {
                list.recalc(p, old_mesh, new_mesh, model.meshes.get(new_mesh));
            }
        }
    }

    /// Босс, а не машина (`Boss03`, тарелка, её станция и дроны): вода не топит, на радаре и в окне сведений его нет.
    fn is_boss(&self) -> bool {
        self.boss.is_some() || self.ufo.is_some()
    }

    /// Гибель (`Vehicle::_EvaluateToDead`). От пуль: машину подбрасывает, подбитая часть — если
    /// это не шасси — отлетает или взрывается, каждое колесо с шансом 1/2 отлетает, остальное —
    /// обгоревший остов. От взрыва: подбитая часть взрывается, остальные и все колёса
    /// разлетаются, остова нет. От энергии: подбрасывает и сгорает целиком, потом от остова
    /// отгорают части (`dead_step`). От воды — просто остов.
    /// Остов из сейва: машина уже мертва (без вспышки, обломков и подброса), часы гибели идут дальше.
    fn wreck_loaded(&mut self, physics: &mut physics::Physics, since: f32, damage: usize, blown: usize, absent: &[String], absent_wheels: &[usize]) {
        (self.dead, self.skin_pending, self.health) = (true, Some(crate::skins::WRECK), 0.0);
        (self.last_damage, self.since_death, self.blown) = (damage.min(WATER), since, blown);
        physics.kill_car(&mut self.car, 0.0);
        // Слетевшие с остова части (`present="0"`): их нет — без обломков.
        let chassis = physics.car_transform(&self.car);
        let mut seed = 0;
        for slot in absent {
            if let Some(i) = (1..self.parts.len()).find(|&i| self.parts[i].attached() && self.parts[i].slot.eq_ignore_ascii_case(slot)) {
                self.shed(physics, i, None, chassis, &mut seed);
            }
        }
        for &w in absent_wheels {
            if self.wheels.get(w).is_some_and(|p| p.attached()) {
                self.shed_wheel(physics, w, None, chassis, &mut seed);
            }
        }
    }

    /// Анимации частей из сейва (`PhysicBody::LoadRuntimeValues` → `SetNodeAnimAction(AnimAction, true)`, потом
    /// `CurAnimTime`): у орудия — его узлу и стволу.
    fn load_anims(&mut self, anims: &[(String, usize, i32)]) {
        for g in &mut self.guns {
            let slot = self.parts.get(g.base).map(|p| p.slot.clone()).unwrap_or_default();
            if let Some(&(_, action, ms)) = anims.iter().find(|(s, _, _)| !slot.is_empty() && s.eq_ignore_ascii_case(&slot)) {
                g.set_node_action(action);
                g.pending_elapsed = (ms > 0).then_some(ms);
            }
        }
    }

    /// `Vehicle::Update` после проверки гибели: здоровье (`Health().regenerate`) и прочность частей
    /// (`Durability().regenerate`) растут со скоростью прототипа, в пределах 0…наибольшего. Призрак — у владельца.
    fn regenerate(&mut self) {
        if self.dead || self.gone || self.remote {
            return;
        }
        let (health, durability) = self.regen;
        if health != 0.0 {
            self.health = crate::cpp::clamp(self.health + health * physics::STEP, 0.0, self.max_health);
        }
        if durability != 0.0 {
            for p in self.parts.iter_mut().filter(|p| p.attached() && p.role != Role::Detail) {
                p.durability = crate::cpp::clamp(p.durability + durability * physics::STEP, 0.0, p.max_durability);
            }
        }
    }

    /// Состояние машины из её узла сцены или сейва (`Vehicle::LoadRuntimeValues`): фары, здоровье, гибель, действия
    /// тел, анимации, прочность и повреждения частей. Ход (`motion`) ставит вызывающий.
    fn apply_saved(&mut self, game: &Game, renderer: &mut Renderer, physics: &mut physics::Physics, s: &crate::level::PlayerStart) {
        self.set_headlights(s.headlights);
        if let Some(h) = s.health {
            self.health = h.min(self.max_health);
        }
        if let Some((since, damage, blown)) = s.wreck {
            self.wreck_loaded(physics, since, damage, blown, &s.absent, &s.absent_wheels);
        }
        self.load_actions(&s.actions);
        self.load_anims(&s.anims);
        self.load_durability(&s.durability);
        self.load_groups(game, renderer, &s.groups);
        self.reshape_hull(physics);
    }

    /// Действия тел из сейва (`PhysicBody::LoadRuntimeValues`: `SetNodeAnimAction(AnimAction, true)`, потом
    /// `SetNodeEffectAction(EffectAction)`): у остова — огонь и анимация гибели частей и колёс (№338, #124).
    fn load_actions(&mut self, saved: &crate::level::BodyActions) {
        let apply = |p: &mut Piece, (anim, effect): (usize, usize)| {
            if !p.attached() {
                return;
            }
            if anim != 0 {
                p.anim = Some(anim);
            }
            if effect != 0 {
                p.effects = Some(vec![effect]);
            }
            p.saved_actions = (anim, effect);
        };
        for (slot, a) in &saved.parts {
            for p in self.parts.iter_mut().filter(|p| p.role != Role::Detail && p.slot.eq_ignore_ascii_case(slot)) {
                apply(p, *a);
            }
        }
        // Колесо гибель играет `SetNodeAction` (анимация и эффекты одним действием) — так же.
        for &(i, (anim, effect)) in &saved.wheels {
            if let Some(w) = self.wheels.get_mut(i).filter(|w| w.attached()) {
                w.action = Some(if effect != 0 { effect } else { anim });
                w.saved_actions = (anim, effect);
            }
        }
    }

    /// Повреждения мешей из сейва (`MpHealth<i>`, `Cfg`): здоровье групп и варианты.
    /// Прочность частей из сейва (`level::scene_durability`): наибольшая, потом текущая; у составного орудия — поровну
    /// половинкам (сейв пишет сумму, `CompoundVehiclePart::GetDurability`).
    fn load_durability(&mut self, saved: &[(String, Option<f32>, Option<f32>)]) {
        for (slot, cur, max) in saved {
            let halves: Vec<usize> = (0..self.parts.len()).filter(|&i| self.parts[i].attached() && self.parts[i].role != Role::Detail && self.parts[i].slot.eq_ignore_ascii_case(slot)).collect();
            let n = halves.len().max(1) as f32;
            for i in halves {
                let p = &mut self.parts[i];
                if let Some(m) = max {
                    p.max_durability = (m / n).max(0.0);
                }
                if let Some(c) = cur {
                    p.durability = (c / n).clamp(0.0, p.max_durability.max(c / n));
                }
            }
        }
    }

    fn load_groups(&mut self, game: &Game, renderer: &mut Renderer, saved: &[SavedGroups]) {
        if saved.iter().any(|g| !g.5.is_empty()) {
            self.hull_dirty = true;
        }
        for piece in self.parts.iter_mut().filter(|p| !p.slot.is_empty()) {
            let Some((_, health, cfg, jaded, decals, dents)) = saved.iter().find(|(s, ..)| s.eq_ignore_ascii_case(&piece.slot)) else { continue };
            if !dents.is_empty() {
                piece.dents = dents.clone();
                piece.dents_dirty = true;
                if std::env::var_os("EXM_DEBUG_CRASH").is_some() {
                    println!("вмятины из сейва: {} — {}", piece.model, dents.list.len());
                }
            }
            let Some(model) = crate::breakage::model(game, &piece.model) else { continue };
            // Декали — на модель части заново (`_InternalCreateVisualPart`: `AddDecal` каждой записанной).
            piece.decals = crate::decals::restore(&crate::decals::catalog(game), &model, decals);
            if std::env::var("EXM_DEBUG_BREAK").is_ok() && !piece.decals.is_empty() {
                println!("декали восстановлены: {} — {}", piece.model, piece.decals.iter().map(|l| l.stamps.len()).sum::<usize>());
            }
            let Some(mut g) = crate::breakage::Groups::new(game, &model, &piece.prototype, piece.max_durability) else { continue };
            for (i, h) in health.iter().enumerate() {
                if let (Some(h), Some(x)) = (h, g.health.get_mut(i)) {
                    *x = *h;
                }
            }
            g.set_cfg(&model, *cfg);
            if let Some(handle) = piece.handle {
                renderer.set_dynamic_cfg(game, handle, g.cfg(&model));
            }
            // Дым из сейва — снова ребёнок части на своём месте.
            for (i, j) in jaded.iter().enumerate() {
                let (Some((name, at)), Some(slot)) = (j, g.jaded.get_mut(i)) else { continue };
                *slot = Some((name.clone(), *at));
                if let Some(k) = piece.handle.and_then(|h| renderer.attach_effect(game, h, name, Mat4::from_translation(*at))) {
                    piece.jaded_keys.push((i, k));
                }
            }
            piece.groups = Some(g);
        }
        self.place_children();
        self.look_dirty = true;
    }

    /// Повреждения мешей для сейва (`VehiclePart::SaveRuntimeValues`): гнездо, здоровье групп, номер конфигурации.
    /// У части без попаданий — полное здоровье (оригинал пишет `MpHealth<i>` всегда).
    fn part_groups(&self, game: &Game) -> Vec<(String, Vec<f32>, usize, crate::breakage::Jaded, crate::decals::Saved, crate::deform::Dents)> {
        let cat = crate::decals::catalog(game);
        self.parts
            .iter()
            .filter(|p| p.attached() && !p.slot.is_empty() && p.role != Role::Detail)
            .filter_map(|p| {
                let model = crate::breakage::model(game, &p.model)?;
                let decals = crate::decals::save(&cat, &p.decals);
                // Часть без групп мешей — только с декалями и вмятинами.
                let Some(g) = p.groups.clone().or_else(|| crate::breakage::Groups::new(game, &model, &p.prototype, p.max_durability)) else {
                    return (!decals.is_empty() || !p.dents.is_empty()).then(|| (p.slot.clone(), Vec::new(), 0, Vec::new(), decals, p.dents.clone()));
                };
                Some((p.slot.clone(), g.health.clone(), g.cfg(&model), g.jaded.clone(), decals, p.dents.clone()))
            })
            .collect()
    }

    /// Анимации орудий для сейва (`PhysicBody::SaveRuntimeValues`): гнездо, действие, сколько сыграно.
    fn part_anims(&self, renderer: &Renderer) -> Vec<(String, usize, i32)> {
        self.guns
            .iter()
            .filter_map(|g| {
                let p = self.parts.get(g.base)?;
                let ms = p.handle.map_or(0, |h| renderer.dynamic_elapsed(h));
                (!p.slot.is_empty() && (g.node_action != 0 || ms > 0)).then(|| (p.slot.clone(), g.node_action, ms))
            })
            .collect()
    }

    /// Модели частей машины по гнёздам (`m_vehicleParts`).
    fn part_models(&self) -> crate::skins::PartModels {
        let mut parts: crate::skins::PartModels = self.parts.iter().filter(|p| !p.slot.is_empty()).map(|p| (p.slot.to_ascii_uppercase(), p.model.to_ascii_lowercase())).collect();
        parts.sort();
        parts
    }

    fn die(&mut self, game: &Game, physics: &mut physics::Physics, seed: &mut u32) {
        if self.dead {
            return;
        }
        self.dead = true;
        // `Vehicle::OnDie`: `SetSkin(SKIN_WRECK)` — каждая часть надевает свой остов.
        self.skin_pending = Some(crate::skins::WRECK);
        let chassis = physics.car_transform(&self.car);
        let death = &game.death;
        match self.last_damage {
            BLAST => {
                for i in 0..self.parts.len() {
                    if self.parts[i].role == Role::Detail || !self.parts[i].attached() {
                        continue;
                    }
                    if i == self.last_hit_part {
                        self.blow(physics, i, chassis, seed);
                    } else {
                        self.shed(physics, i, Some(death.flow_part_velocity), chassis, seed);
                    }
                }
                for i in 0..self.wheels.len() {
                    self.shed_wheel(physics, i, Some(death.flow_wheel_velocity), chassis, seed);
                }
                physics.vanish_car(&mut self.car);
                self.gone = true;
            }
            PIERCING => {
                physics.kill_car(&mut self.car, death.throw_coeff);
                let root = self.last_hit_part;
                // Часть последнего попадания (не шасси) отлетает или взрывается, остальные играют гибель
                // (`SetNodeEffectAction(DEATH1|DEATH2)`, `SetNodeAnimAction(DEATH1)`): огонь остова вместо выхлопа и фар.
                for i in 0..self.parts.len() {
                    if self.parts[i].role == Role::Detail || !self.parts[i].attached() || (i == root && root != 0) {
                        continue;
                    }
                    let d = death_action(seed);
                    self.parts[i].effects = Some(vec![d]);
                    self.parts[i].anim = Some(crate::anim::DEATH1);
                    self.parts[i].saved_actions = (crate::anim::DEATH1, d);
                }
                if root != 0 && self.parts[root].attached() {
                    if coin(seed) {
                        self.shed(physics, root, Some(death.flow_part_velocity), chassis, seed);
                    } else {
                        self.blow(physics, root, chassis, seed);
                    }
                }
                for i in 0..self.wheels.len() {
                    // Подвеска — `SetProperty(8704, гибель)`; колесо отлетает или играет гибель само.
                    if let Some((s, ..)) = self.suspensions.get(i).copied().flatten() {
                        self.parts[s].action = Some(death_action(seed));
                    }
                    if coin(seed) {
                        self.shed_wheel(physics, i, Some(death.flow_wheel_velocity), chassis, seed);
                    } else {
                        let d = death_action(seed);
                        self.wheels[i].action = Some(d);
                        self.wheels[i].saved_actions = (d, d);
                    }
                }
                self.shed_orphans(physics, death.flow_wheel_velocity, chassis, seed);
            }
            ENERGY => {
                physics.kill_car(&mut self.car, death.throw_coeff);
                // Сгорает целиком: все части и колёса играют гибель.
                for i in 0..self.parts.len() {
                    if self.parts[i].role != Role::Detail && self.parts[i].attached() {
                        let d = death_action(seed);
                        self.parts[i].effects = Some(vec![d]);
                        self.parts[i].anim = Some(crate::anim::DEATH1);
                        self.parts[i].saved_actions = (crate::anim::DEATH1, d);
                    }
                }
                for i in 0..self.wheels.len() {
                    if let Some((s, ..)) = self.suspensions.get(i).copied().flatten() {
                        self.parts[s].action = Some(death_action(seed));
                    }
                    if self.wheels[i].attached() {
                        let d = death_action(seed);
                        self.wheels[i].action = Some(d);
                        self.wheels[i].saved_actions = (d, d);
                    }
                }
            }
            _ => physics.kill_car(&mut self.car, 0.0),
        }
    }

    /// Фары (`Vehicle::ActivateHeadLights`): второе действие эффектов — `RESERVED2` или `RESERVED1`, кабине и кузову.
    pub fn set_headlights(&mut self, on: bool) {
        let wanted = if on { crate::anim::RESERVED2 } else { crate::anim::RESERVED1 };
        if self.effect_actions[1] != wanted {
            self.effect_actions[1] = wanted;
            self.push_effect_actions(false);
        }
    }

    /// Фары включены (`m_effectActions[1] == AT_RESERVED2`, `Headlights` сейва).
    pub fn headlights(&self) -> bool {
        self.effect_actions[1] == crate::anim::RESERVED2
    }

    /// `SetEffectActions` кабине и кузову (и `SetNodeAnimAction` первого действия).
    fn push_effect_actions(&mut self, anim: bool) {
        let list = self.effect_actions.to_vec();
        for p in self.parts.iter_mut().filter(|p| p.attached() && matches!(p.role, Role::Cabin | Role::Basket)) {
            p.effects = Some(list.clone());
            if anim {
                p.anim = Some(list[0]);
            }
        }
    }

    /// Остов после гибели: обломки доживают свой срок, а сгоревшая от энергии машина раз в
    /// `EnergyBlowDeltaTime` теряет части и колёса, пока не останется 40% (`_DeadActions`).
    fn dead_step(&mut self, game: &Game, physics: &mut physics::Physics, seed: &mut u32) {
        for piece in self.parts.iter_mut().chain(&mut self.wheels) {
            if let Fate::Flying(body, _, life) = &mut piece.fate {
                *life -= physics::STEP;
                if *life <= 0.0 {
                    physics.remove_body(*body);
                    piece.fate = Fate::Gone;
                }
            }
        }
        // У нескольких моделей одного обломка тело общее: убираем его один раз.
        if !self.dead || self.gone {
            return;
        }
        self.since_death += physics::STEP;
        self.since_blow += physics::STEP;
        let death = &game.death;
        let total = self.real_parts + self.wheels.len();
        if self.last_damage != ENERGY || self.since_death < death.energy_blow_delta * 2.0 || self.since_blow < death.energy_blow_delta || self.blown as f32 > total as f32 * 0.6 {
            return;
        }
        let chassis = physics.car_transform(&self.car);
        let part_chance = 1.0 / (death.energy_part_chance * self.real_parts as f32).max(1.0);
        for i in 1..self.parts.len() {
            if self.parts[i].role != Role::Detail && self.parts[i].attached() && uniform(seed) < part_chance {
                self.blow(physics, i, chassis, seed);
                self.blown += 1;
                self.since_blow = 0.0;
            }
        }
        let wheel_chance = 1.0 / (death.energy_wheel_chance * self.wheels.len() as f32).max(1.0);
        for i in 0..self.wheels.len() {
            if self.wheels[i].attached() && uniform(seed) < wheel_chance {
                self.blow_wheel(physics, i, chassis, seed);
                self.blown += 1;
                self.since_blow = 0.0;
            }
        }
        self.shed_orphans(physics, death.flow_wheel_velocity, chassis, seed);
    }

    /// Часть взрывается (`ComplexPhysicObj::Blow`): её `BlowEffect` в её позе, и части с деталями больше нет.
    fn blow(&mut self, physics: &mut physics::Physics, root: usize, chassis: Mat4, seed: &mut u32) {
        let (_, rot, pos) = self.part_matrix(root, chassis).to_scale_rotation_translation();
        if std::env::var_os("EXM_DEBUG_BREAK").is_some() {
            println!("часть {} взорвалась: {} в {pos:.1}", self.parts[root].model, self.parts[root].blow);
        }
        if !self.parts[root].blow.is_empty() {
            self.part_effects.push((self.parts[root].blow.clone(), Mat4::from_rotation_translation(rot, pos)));
        }
        self.shed(physics, root, None, chassis, seed);
    }

    /// Колесо взрывается (`Vehicle::Blow`): его `BlowEffect` на месте колеса с поворотом машины.
    fn blow_wheel(&mut self, physics: &mut physics::Physics, index: usize, chassis: Mat4, seed: &mut u32) {
        if !self.wheels[index].attached() {
            return;
        }
        let pos = physics.wheel_transforms(&self.car)[index].w_axis.truncate();
        let (_, rot, _) = chassis.to_scale_rotation_translation();
        if std::env::var_os("EXM_DEBUG_BREAK").is_some() {
            println!("колесо {} взорвалось: {} в {pos:.1}", self.wheels[index].model, self.wheels[index].blow);
        }
        if !self.wheels[index].blow.is_empty() {
            self.part_effects.push((self.wheels[index].blow.clone(), Mat4::from_rotation_translation(rot, pos)));
        }
        self.shed_wheel(physics, index, None, chassis, seed);
    }

    /// Часть `root` вместе со своими деталями (ствол, подвеска) покидает машину: со скоростью
    /// `speed` отлетает обломком (`Flow`), без неё — исчезает без следа (снятие при загрузке, в ящик;
    /// взрыв с эффектом — `blow`).
    fn shed(&mut self, physics: &mut physics::Physics, root: usize, speed: Option<f32>, chassis: Mat4, seed: &mut u32) {
        let group: Vec<usize> = (0..self.parts.len())
            .filter(|&i| i == root || (self.parts[i].role == Role::Detail && self.parts[i].attached() && std::iter::successors(Some(i), |&j| self.parts[j].parent.filter(|_| self.parts[j].role == Role::Detail)).any(|j| j == root)))
            .collect();
        physics.detach_part(&mut self.car, root);
        let Some(speed) = speed else {
            for i in group {
                self.parts[i].fate = Fate::Gone;
            }
            return;
        };
        // Закон разлёта — `_CreateSplinterFromSgNode`: от центра машины (а если часть в центре —
        // вверх) с отклонением до радиана, скорость от половины до полутора средних; обломок
        // кувыркается вокруг оси, поперечной полёту и ходу машины, 2–6 рад/с.
        let at = self.part_matrix(root, chassis);
        let away = at.w_axis.truncate() - chassis.w_axis.truncate();
        let fly = deviate(if away.length() < 0.0001 { Vec3::Y } else { away.normalize() }, 1.0, seed);
        let velocity = fly * speed * (0.5 + uniform(seed));
        let forward = chassis.transform_vector3(Vec3::Z);
        let heading = if forward.dot(fly) < 0.0 { -forward } else { forward };
        let spin = fly.cross(heading).normalize_or(Vec3::X) * (2.0 + uniform(seed) * 4.0);
        let body = physics.spawn_debris(at, self.parts[root].center, self.parts[root].half, velocity, spin, self.parts[root].mass);
        for i in group {
            let offset = at.inverse() * self.part_matrix(i, chassis);
            self.parts[i].fate = Fate::Flying(body, offset, DEBRIS_LIFE);
            self.parts[i].action = Some(crate::anim::DEATH1);
            self.parts[i].saved_actions = (crate::anim::DEATH1, crate::anim::DEATH1);
        }
    }

    /// Колесо отлетает (`Vehicle::Flow`: от центра машины, приподнятого на её высоту) или
    /// взрывается (`Vehicle::Blow`).
    fn shed_wheel(&mut self, physics: &mut physics::Physics, index: usize, speed: Option<f32>, chassis: Mat4, seed: &mut u32) {
        if !self.wheels[index].attached() {
            return;
        }
        let place = physics.wheel_transforms(&self.car)[index];
        if std::env::var_os("EXM_DEBUG_BREAK").is_some() {
            println!("колесо {index} {}", if speed.is_some() { "отлетело" } else { "взорвалось" });
        }
        physics.drop_wheel(&mut self.car, index);
        let Some(speed) = speed else {
            self.wheels[index].fate = Fate::Gone;
            return;
        };
        let away = place.w_axis.truncate() - chassis.w_axis.truncate() + Vec3::Y * self.size.y;
        let velocity = deviate(away.normalize_or(Vec3::Y), 1.0, seed) * speed * (0.5 + uniform(seed));
        let body = physics.spawn_debris(place, Vec3::ZERO, self.wheels[index].half, velocity, Vec3::ZERO, 10.0);
        self.wheels[index].fate = Fate::Flying(body, Mat4::IDENTITY, DEBRIS_LIFE);
        self.wheels[index].action = Some(crate::anim::DEATH1);
        self.wheels[index].saved_actions = (crate::anim::DEATH1, crate::anim::DEATH1);
    }

    /// Части, которым больше не на чем стоять (орудия оторванной кабины), отлетают следом
    /// (`FlowUnattachableParts`).
    fn shed_orphans(&mut self, physics: &mut physics::Physics, speed: f32, chassis: Mat4, seed: &mut u32) {
        for i in 1..self.parts.len() {
            let orphan = self.parts[i].role != Role::Detail && self.parts[i].attached() && std::iter::successors(self.parts[i].parent, |&j| self.parts[j].parent).any(|j| !self.parts[j].attached());
            if orphan {
                self.shed(physics, i, Some(speed), chassis, seed);
            }
        }
    }

    /// Место части на корпусе с учётом поворота орудий.
    fn part_matrix(&self, index: usize, chassis: Mat4) -> Mat4 {
        for gun in &self.guns {
            if gun.base == index {
                return gun.base_matrix(chassis);
            }
            if gun.barrel == index {
                return gun.barrel(chassis);
            }
        }
        chassis * Mat4::from_translation(self.parts[index].shift) * self.parts[index].local
    }

    /// Вмятина от удара в часть `part` (`deform.rs`): точка и направление вдавливания в мире, размер. Мнутся кабина и
    /// кузов — попадание в деталь или орудие мнёт часть, на которой оно стоит; удар в шасси (низ корпуса, бампер — о
    /// стену и столб) мнёт ближайшую к точке кабину или кузов (issue #73: удары о статику почти не мяли), а удар
    /// корпусом (со складками) — ещё и само шасси: бампер и крылья (№125). `project` — точку сперва на коробку части
    /// (волна приходит из своей середины). Точки крепления детей и коробки корпуса идут следом.
    fn dent(&mut self, chassis: Mat4, part: usize, at: Vec3, dir: Vec3, size: crate::deform::Size, project: bool) -> Option<usize> {
        if size.depth <= 1e-4 || self.hidden {
            return None;
        }
        let mut part = part;
        let mut project = project;
        while let Some(p) = self.parts.get(part) {
            if matches!(p.role, Role::Cabin | Role::Basket) {
                break;
            }
            match p.parent {
                Some(up) => part = up,
                None => {
                    if size.fold > 0.0 && p.role == Role::Chassis {
                        self.dent_piece(chassis, part, at, dir, size, false);
                    }
                    part = self.nearest_shell(chassis, at)?;
                    project = true;
                    break;
                }
            }
        }
        self.dent_piece(chassis, part, at, dir, size, project)
    }

    /// Вмятина самой части `part` (`Unit::dent`).
    fn dent_piece(&mut self, chassis: Mat4, part: usize, at: Vec3, dir: Vec3, size: crate::deform::Size, project: bool) -> Option<usize> {
        let piece = self.parts.get_mut(part).filter(|p| p.attached())?;
        let to_local = (chassis * Mat4::from_translation(piece.shift) * piece.local).inverse();
        let crate::deform::Size { depth, radius, fold, slide, scrape, .. } = size;
        let mut c = to_local.transform_point3(at);
        if project {
            c = c.clamp(piece.center - piece.half, piece.center + piece.half);
        }
        let mut d = to_local.transform_vector3(dir).normalize_or_zero();
        if d.dot(piece.center - c) < 0.0 {
            d = -d;
        }
        let crash = fold > 0.0;
        if let Some(surface) = piece.surface.as_deref() {
            let hit = if crash {
                let cfg = surface.model().zip(piece.groups.as_ref()).map_or(0, |(m, g)| g.cfg(m));
                surface.contact(cfg, c, d, radius.max(0.55))
            } else {
                None
            };
            c = hit.unwrap_or_else(|| {
                let p = crate::deform::nearest(surface, c).unwrap_or(c);
                if crash { crate::deform::foremost(surface, p, d, radius * 0.6).unwrap_or(p) } else { p }
            });
        }
        let stretch = if crash {
            let up = to_local.transform_vector3(chassis.transform_vector3(Vec3::Y));
            crate::deform::crash_stretch(d, up, to_local.transform_vector3(slide), fold)
        } else {
            Vec3::ZERO
        };
        if !piece.dents.add(crate::deform::Dent { center: c, push: d * depth, radius, fold, stretch, crush: false, crush_up: Vec3::ZERO }, scrape) {
            return None;
        }
        piece.dents_dirty = true;
        self.place_children();
        self.hull_dirty = true;
        Some(part)
    }

    /// Одна зона смятия проходит через шасси и панели, попавшие под тот же удар.
    fn crush_frame(&mut self, chassis: Mat4, at: Vec3, dir: Vec3, severity: f32) -> bool {
        if severity <= 0.0 || self.hidden { return false; }
        let to_car = chassis.inverse();
        let contact = to_car.transform_point3(at);
        let mut dir = to_car.transform_vector3(dir).normalize_or_zero();
        if dir.dot(Vec3::new(-contact.x, 0.0, -contact.z)) < 0.0 {
            dir = -dir;
        }
        let up = if dir.z.abs() >= 0.72 { Vec3::Y } else { Vec3::ZERO };
        let radius = (self.size.x * 0.66).clamp(1.05, 2.3);
        let mut changed = false;
        for p in self.parts.iter_mut().filter(|p| p.attached() && matches!(p.role, Role::Chassis | Role::Cabin | Role::Basket)) {
            let to_local = (Mat4::from_translation(p.shift) * p.local).inverse();
            let center = to_local.transform_point3(contact);
            let axis = to_local.transform_vector3(dir).normalize_or_zero();
            let up = to_local.transform_vector3(up).normalize_or_zero();
            let dent = crate::deform::crumple(center, axis, radius, severity, up);
            if p.dents.add(dent, false) {
                p.dents_dirty = true;
                changed = true;
            }
        }
        if changed {
            self.place_children();
            self.hull_dirty = true;
        }
        changed
    }

    /// Кабина или кузов на машине, чья коробка ближе всех к точке мира `at` (для вмятины от удара в шасси).
    fn nearest_shell(&self, chassis: Mat4, at: Vec3) -> Option<usize> {
        let gap = |p: &Piece| {
            let c = (chassis * Mat4::from_translation(p.shift) * p.local).inverse().transform_point3(at);
            c.distance(c.clamp(p.center - p.half, p.center + p.half))
        };
        (0..self.parts.len())
            .filter(|&i| matches!(self.parts[i].role, Role::Cabin | Role::Basket) && self.parts[i].attached())
            .min_by(|&a, &b| gap(&self.parts[a]).total_cmp(&gap(&self.parts[b])))
    }

    /// Сдвиги частей на мятых точках крепления родителей (`Piece::shift`, в осях машины) и орудий на них.
    fn place_children(&mut self) {
        for i in 0..self.parts.len() {
            let shift = match self.parts[i].parent.filter(|&p| p < i) {
                Some(p) => {
                    let parent = &self.parts[p];
                    let lp = parent.local.inverse().transform_point3(self.parts[i].local.w_axis.truncate());
                    // Мятое шасси (бампер, крылья) кабину и кузов не двигает: они стоят на раме.
                    let dent = if parent.role == Role::Chassis { Vec3::ZERO } else { parent.dents.offset(lp) };
                    parent.shift + parent.local.transform_vector3(dent)
                }
                None => Vec3::ZERO,
            };
            self.parts[i].shift = shift;
        }
        for g in &mut self.guns {
            g.shift = self.parts.get(g.base).map_or(Vec3::ZERO, |p| p.shift);
        }
    }

    /// Коробки корпуса по вмятинам частей (`deform::shrink_box`).
    fn reshape_hull(&mut self, physics: &mut physics::Physics) {
        if !std::mem::take(&mut self.hull_dirty) {
            return;
        }
        if self.hull0.is_empty() {
            self.hull0 = physics.car_boxes(&self.car).collect();
        }
        for &(h, part, center, half) in &self.hull0 {
            let Some(p) = self.parts.get(part) else { continue };
            let (c, hh) = crate::deform::shrink_box(&p.dents, Mat4::from_translation(p.shift) * p.local, center + p.shift, half);
            physics.set_car_box(h, c, hh);
        }
        let frame = self.parts.iter().position(|p| p.role == Role::Chassis && p.attached());
        let bent = frame.is_some_and(|i| self.parts[i].dents.list.iter().any(|d| d.crush));
        if self.bent_suspension || bent {
            self.bent_suspension = bent;
            self.look_dirty = true;
            let frame = frame.filter(|_| bent);
            let frame_pos = frame.map_or(Mat4::IDENTITY, |i| {
                let p = &self.parts[i];
                Mat4::from_translation(p.shift) * p.local
            });
            let to_frame = frame_pos.inverse();
            for (i, wheel) in self.wheels.iter().enumerate() {
                let shift = |at| frame.map_or(Vec3::ZERO, |j| {
                    frame_pos.transform_vector3(self.parts[j].dents.frame_offset(to_frame.transform_point3(at)))
                });
                let at = wheel.local.w_axis.truncate();
                let cap = (wheel.half.y * 0.9).min(0.85);
                let travel = shift(at).clamp_length_max(cap);
                let side = shift(at + 0.35 * Vec3::Z).x - shift(at - 0.35 * Vec3::Z).x;
                let toe = (side / 0.7).atan().clamp(-0.16, 0.16);
                physics.set_wheel_mount(&mut self.car, i, at + travel, toe);
                let suspension = self.suspensions[i].map(|(part, _, rest)| {
                    let local = suspension_after_crush(rest, at, travel, toe);
                    self.parts[part].local = local;
                    (part, local.w_axis.truncate() - rest.w_axis.truncate())
                });
                if (travel.length_squared() > 1e-4 || toe.abs() > 0.01) && std::env::var_os("EXM_DEBUG_CRASH").is_some() {
                    println!("  крепление колеса {i}: смещение {:.3?} м, схождение {:.1}°", travel.to_array(), toe.to_degrees());
                    if let Some((part, delta)) = suspension {
                        println!("  подвеска колеса {i} ({}): смещение {:.3?} м", self.parts[part].model, delta.to_array());
                    }
                }
            }
        }
    }

    /// Передать рендеру положения частей и колёс.
    fn sync(&mut self, game: &Game, physics: &physics::Physics, renderer: &mut Renderer, rand: &mut dyn FnMut() -> u32, prof: &mut [f64; 5]) {
        let mut clock = std::time::Instant::now();
        let mut lap = |i: usize| { let now = std::time::Instant::now(); prof[i] += (now - clock).as_secs_f64(); clock = now; };
        // Части машины — одна группа для теней её фар (`Renderer::set_dynamic_group`).
        let group = self.car.body().into_raw_parts().0;
        for h in self.parts.iter().chain(&self.wheels).filter_map(|p| p.handle) {
            renderer.set_dynamic_group(h, group);
        }
        let hidden = Mat4::from_scale(Vec3::ZERO);
        if let Some(skin) = self.skin_pending.take() {
            // `Vehicle::SetSkin`: номер объекта, частям и колёсам — если их модель его носит (`HasPartSkin`).
            let parts = self.part_models();
            let skin = crate::skins::set(game, &parts, skin);
            let part_skin = crate::skins::part_skin(game, &parts, skin);
            for piece in self.parts.iter().chain(&self.wheels) {
                if let Some(h) = piece.handle.filter(|_| crate::skins::has_part_skin(game, &piece.model, part_skin)) {
                    renderer.set_dynamic_skin(game, h, if part_skin == crate::skins::WRECK { crate::render::SKIN_WRECK } else { part_skin as usize });
                }
            }
            self.skin = skin;
            self.skin_applied = true;
        }
        // Пропавшие насовсем части больше не рисуются: их модели уходят другим.
        for piece in self.parts.iter_mut().chain(&mut self.wheels) {
            if let (Fate::Gone, Some(handle)) = (&piece.fate, piece.handle) {
                renderer.release_dynamic(handle);
                piece.handle = None;
            }
        }
        // Действия анимации: орудия (стрельба) — узлу основания и стволу, все по порядку (за выстрел их два:
        // `STAND1`, затем `MOVE1`); оторванные части — гибель (`_CreateSplinterFromSgNode`: `SetNodeAction(DEATH1, true)`).
        for g in &mut self.guns {
            if g.slow_anim() && !g.slow_next_set {
                let handles: Vec<usize> = [g.base, g.barrel].iter().filter_map(|&p| self.parts.get(p).and_then(|p| p.handle)).collect();
                if !handles.is_empty() {
                    g.slow_next_set = true;
                    for h in handles {
                        renderer.set_dynamic_next(h, crate::anim::MOVE1, Some(crate::anim::STAND1));
                    }
                }
            }
            if !g.pending_action.is_empty() {
                let elapsed = g.pending_elapsed.take();
                for a in std::mem::take(&mut g.pending_action) {
                    for p in [g.base, g.barrel] {
                        if let Some(h) = self.parts.get(p).and_then(|p| p.handle) {
                            renderer.set_dynamic_action(game, h, a, true);
                        }
                    }
                }
                // Время из сейва (`SetNodeElapsedAnimationTimeInMs` в `PostLoad`).
                if let Some(ms) = elapsed {
                    for p in [g.base, g.barrel] {
                        if let Some(h) = self.parts.get(p).and_then(|p| p.handle) {
                            renderer.set_dynamic_elapsed(h, ms);
                        }
                    }
                }
            }
        }
        // `_KeepThrottle(true)` → `doApplyActions`: действие езды кабины и кузова — `MOVE1`, пока не тормозит, `MOVE2` —
        // тормозит на ходу, `STAND1` — стоит; сменилось — эффекты и анимация заново.
        if !self.dead {
            let v = physics.car_velocity(&self.car);
            let a = if !self.car.is_braking() {
                crate::anim::MOVE1
            } else if v.length_squared() >= 0.1 {
                crate::anim::MOVE2
            } else {
                crate::anim::STAND1
            };
            if a != self.effect_actions[0] {
                self.effect_actions[0] = a;
                self.push_effect_actions(true);
            }
        }
        for piece in self.parts.iter_mut().chain(&mut self.wheels) {
            let Some(h) = piece.handle else { continue };
            if let Some(a) = piece.action.take() {
                renderer.set_dynamic_action(game, h, a, true);
            }
            if let Some(list) = piece.effects.take() {
                renderer.set_dynamic_effect_actions(game, h, &list);
            }
            if let Some(a) = piece.anim.take() {
                renderer.set_dynamic_anim_action(h, a, true);
            }
            if let Some(stop) = piece.stop.take() {
                renderer.set_dynamic_manual(h, stop);
            }
        }
        if self.boss.is_some() {
            let spawner = self.parts.iter().find(|p| p.attached() && p.slot.eq_ignore_ascii_case(crate::bosses::DRONE_SPAWNER));
            self.boss_anim = spawner.and_then(|p| p.handle).and_then(|h| renderer.dynamic_real_action(h));
        }
        for piece in &mut self.parts {
            if std::mem::take(&mut piece.dents_dirty) {
                self.look_dirty = true;
                if let Some(h) = piece.handle {
                    renderer.set_dynamic_dents(h, &piece.dents);
                }
            }
        }
        lap(0);
        let chassis = physics.car_transform(&self.car);
        for i in 0..self.parts.len() {
            let Some(handle) = self.parts[i].handle else { continue };
            let at = match self.parts[i].fate {
                _ if self.hidden => hidden,
                Fate::Attached => self.part_matrix(i, chassis),
                Fate::Flying(body, offset, _) => physics.body_transform(body) * offset,
                Fate::Gone => hidden,
            };
            renderer.set_dynamic(handle, at);
        }
        lap(1);
        // Удары по частям (`VehiclePart::BreakModel`): меш под ударом, здоровье его группы, разбитый вариант.
        if !self.breaks.is_empty() {
            for (part, (pos, dir, normal, decal), wear) in std::mem::take(&mut self.breaks) {
                let at = self.part_matrix(part, chassis);
                let piece = &mut self.parts[part];
                let Some(model) = crate::breakage::model(game, &piece.model) else { continue };
                if piece.groups.is_none() {
                    piece.groups = crate::breakage::Groups::new(game, &model, &piece.prototype, piece.max_durability);
                }
                let cfg = piece.groups.as_ref().map_or(0, |g| g.cfg(&model));
                let Some((group, mesh, lp, ln)) = crate::breakage::pick(&model, cfg, at, pos, dir, normal) else { continue };
                // `_AddDecal` — по нормали меша попадания (её возвращает `_CalcMeshToBreak` вместо направления удара), до
                // смены варианта.
                if let Some(id) = decal {
                    let cat = crate::decals::catalog(game);
                    let source = crate::decals::Source::new(lp, ln);
                    if crate::decals::stamp(&cat, &mut piece.decals, id, source, &model, mesh) {
                        piece.decal_log.push(id, source, mesh);
                        self.look_dirty = true;
                        if std::env::var("EXM_DEBUG_BREAK").is_ok() {
                            let n: usize = piece.decals.iter().map(|l| l.stamps.len()).sum();
                            println!("декаль {} на {} меш {} ({}), в точке {:.2} нормаль {:.2}; у части декалей {n}", cat.names[id as usize], piece.model, mesh, model.meshes[mesh].name, lp, ln);
                        }
                    }
                }
                let (Some(wear), Some(group)) = (wear, group) else { continue };
                let Some(groups) = piece.groups.as_mut() else { continue };
                let changed = groups.hit(&model, group, wear);
                if changed {
                    self.part_broken = true;
                    self.look_dirty = true;
                    if std::env::var("EXM_DEBUG_BREAK").is_ok() {
                        println!("часть {} разбита: группа {} ({}), вариант {}, здоровье {:.1}/{:.1}", piece.model, group, model.groups[group].name, groups.variants[group], groups.health[group], groups.max[group]);
                    }
                    if let Some(h) = piece.handle {
                        renderer.set_dynamic_cfg(game, h, groups.cfg(&model));
                    }
                    // Вспышка на месте попадания: поворот — `Quaternion::FromMatrix` от `lookAtLH(0, -нормаль, вверх)`
                    // (матрица вида, то есть обратный поворот «взгляда» вдоль `-нормали»).
                    let z = -at.transform_vector3(ln).normalize_or(Vec3::Y);
                    let x = Vec3::Y.cross(z).normalize_or(Vec3::X);
                    let y = z.cross(x);
                    let rot = Quat::from_mat3(&Mat3::from_cols(x, y, z).transpose());
                    self.part_effects.push(("ET_PS_VEH_PART_BROKEN".to_string(), Mat4::from_rotation_translation(rot, at.transform_point3(lp))));
                }
                // Разрушенная группа (у неё есть разбитые варианты) горит, дымит или искрит до ремонта.
                if model.groups[group].variants.len() > 1 && groups.health[group] < 0.01 && groups.max[group] > 0.01 && groups.jaded[group].is_none() {
                    let name = JADED_EFFECTS[3 * rand() as usize / 0x8000];
                    groups.jaded[group] = Some((name.to_string(), lp));
                    if let Some(k) = piece.handle.and_then(|h| renderer.attach_effect(game, h, name, Mat4::from_translation(lp))) {
                        piece.jaded_keys.push((group, k));
                    }
                }
                // `_RecalcDecals(meshId, …)`: декали меша попадания — на новый вариант (декали других мешей старого
                // варианта остаются, как у оригинала, — но те меши спрятаны, и с ними не рисуются: `decals_frame`).
                if changed {
                    Self::recalc_decals(game, piece, &model, group, mesh);
                }
            }
        }
        if !self.hidden {
            self.decals_frame(game, physics, renderer, chassis);
        }
        lap(2);
        // Подвески (`Vehicle::_UpdateSuspensions`): кадр — ход колеса в осях машины от положения при сборке, в
        // пределах `±SuspensionRange`, середина анимации — колесо в покое; время анимацию не двигает.
        let places = physics.wheel_transforms(&self.car);
        // Те же позы нужны и подвескам, и рендеру: не искать тела колёс второй раз.
        let rise = physics.wheel_rise(&self.car, &places);
        for (w, wheel) in self.wheels.iter().enumerate() {
            let Some((p, range, _)) = self.suspensions.get(w).copied().flatten() else { continue };
            let Some(h) = self.parts.get(p).filter(|p| p.attached()).and_then(|p| p.handle) else { continue };
            renderer.set_dynamic_manual(h, true);
            if wheel.attached() && range > 0.0 {
                let delta = rise.get(w).copied().unwrap_or(0.0).clamp(-range, range);
                renderer.set_dynamic_progress(h, (delta + range) / (range * 2.0));
            }
        }
        for (wheel, place) in self.wheels.iter().zip(places) {
            let Some(handle) = wheel.handle else { continue };
            let at = match wheel.fate {
                _ if self.hidden => hidden,
                Fate::Attached => place,
                Fate::Flying(body, offset, _) => physics.body_transform(body) * offset,
                Fate::Gone => hidden,
            };
            renderer.set_dynamic(handle, at);
        }
        if !self.hidden && !self.gone && renderer.vehicle_sky_enabled() {
            let handles = self.parts.iter().chain(&self.wheels).filter(|p| p.attached()).filter_map(|p| p.handle);
            renderer.add_vehicle_sky(self.car.body().into_raw_parts(), chassis, handles);
        }
        if std::mem::take(&mut self.look_dirty) {
            self.look = std::sync::Arc::new(self.make_look(game, physics));
        }
        lap(3);
    }

    /// Вид частей для окон с моделью: вариант групп, вмятины, сдвиг на мятой точке крепления.
    fn make_look(&mut self, game: &Game, physics: &physics::Physics) -> VehicleLook {
        let cat = crate::decals::catalog(game);
        let parts = self
            .parts
            .iter_mut()
            .map(|p| {
                let model = crate::breakage::model(game, &p.model);
                let cfg = p.groups.as_ref().zip(model.as_ref()).map_or(0, |(g, m)| g.cfg(m));
                let dents = (!p.dents.is_empty()).then(|| std::sync::Arc::new(p.dents.clone()));
                // Декали — только у части на машине: оторванная и пропавшая в окне не рисуются.
                let decals = model
                    .filter(|_| matches!(p.fate, Fate::Attached) && !p.decals.is_empty())
                    .and_then(|m| crate::decals::local(&cat, &m, cfg, &mut p.decals, (!p.dents.is_empty()).then_some(&p.dents)))
                    .map(std::sync::Arc::new);
                PartLook { model: p.model.clone(), slot: p.slot.clone(), cfg, dents, shift: p.shift, local: p.local, decals }
            })
            .collect();
        let wheel_mounts = if self.bent_suspension {
            (0..self.wheels.len()).map(|i| physics.wheel_model_mount(&self.car, i)).collect()
        } else {
            Vec::new()
        };
        VehicleLook { rev: LOOK_REV.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1, parts, wheel_mounts }
    }
}

/// Смятая подвеска переносит точку колеса и поворачивается вокруг неё на угол схождения.
fn suspension_after_crush(rest: Mat4, wheel: Vec3, travel: Vec3, toe: f32) -> Mat4 {
    if toe == 0.0 {
        return Mat4::from_translation(travel) * rest;
    }
    Mat4::from_rotation_translation(Quat::from_rotation_y(toe), wheel + travel) * Mat4::from_translation(-wheel) * rest
}

#[cfg(test)]
mod suspension_tests {
    use super::*;

    #[test]
    fn suspension_visual_keeps_wheel_attachment_after_crush() {
        let rest = Mat4::from_rotation_translation(Quat::from_rotation_z(0.2), Vec3::new(0.7, 1.0, 1.5));
        let wheel = Vec3::new(1.0, 0.4, 1.6);
        let end_in_suspension = rest.inverse().transform_point3(wheel);
        let travel = Vec3::new(-0.12, -0.11, -0.38);
        let toe = -0.13;
        let damaged = suspension_after_crush(rest, wheel, travel, toe);
        assert!(damaged.transform_point3(end_in_suspension).distance(wheel + travel) < 1e-5);
        let expected = Quat::from_rotation_y(toe) * rest.transform_vector3(Vec3::X);
        assert!(damaged.transform_vector3(Vec3::X).distance(expected) < 1e-5);
        assert_eq!(suspension_after_crush(rest, wheel, Vec3::ZERO, 0.0), rest);
    }
}

/// Отладка ИИ (`EXM_DEBUG_AI=1`): дважды в секунду — что делает водитель каждой машины ИИ.
pub(crate) fn debug_ai() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("EXM_DEBUG_AI").is_ok_and(|v| v != "0"))
}

/// `EXM_DEBUG_SMOKE=1`: выпуск облаков завесы и раз в секунду — их радиус и кто в дыму.
fn debug_smoke() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("EXM_DEBUG_SMOKE").is_ok_and(|v| v != "0"))
}

/// Взгляд роли на мир (`combat::View`): машины — из боя и физики, остальное — из реестра.
struct SceneView<'a> {
    drive: &'a Drive,
    world: &'a world::World,
    fighters: &'a HashMap<i32, combat::Fighter>,
    level: &'a Level,
    time: f64,
}

impl SceneView<'_> {
    fn unit(&self, id: i32) -> Option<(Who, &Unit)> {
        let who = self.drive.who_of(id)?;
        Some((who, self.drive.unit(who)?))
    }
}

impl combat::View for SceneView<'_> {
    fn alive(&self, id: i32) -> bool {
        self.world.get(id).is_some_and(|e| e.alive) && self.unit(id).is_none_or(|(_, u)| !u.dead && !u.hidden)
    }

    fn enemies(&self, a: i32, b: i32) -> bool {
        self.world.enemies(a, b)
    }

    fn pos(&self, id: i32) -> Option<Vec3> {
        match self.unit(id) {
            Some((_, u)) => Some(self.drive.physics.car_transform(&u.car).w_axis.truncate()),
            None => self.world.get(id).map(|e| e.pos),
        }
    }

    fn center(&self, id: i32) -> Option<Vec3> {
        match self.drive.who_of(id) {
            Some(who) => Some(self.drive.center(who, self.level)),
            None => self.pos(id),
        }
    }

    fn velocity(&self, id: i32) -> Vec3 {
        self.unit(id).map_or(Vec3::ZERO, |(_, u)| self.drive.physics.car_velocity(&u.car))
    }

    fn forward(&self, id: i32) -> Vec3 {
        match self.unit(id) {
            Some((_, u)) => self.drive.physics.car_transform(&u.car).z_axis.truncate(),
            None => self.world.get(id).map_or(Vec3::Z, |e| e.rot * Vec3::Z),
        }
    }

    fn size(&self, id: i32) -> Vec3 {
        self.unit(id).map_or_else(|| self.world.get(id).map_or(Vec3::ONE, |e| e.size), |(_, u)| u.size)
    }

    fn max_speed(&self, id: i32) -> f32 {
        self.unit(id).map_or(0.0, |(_, u)| u.max_speed)
    }

    fn range(&self, id: i32) -> Option<f32> {
        // Турель — дальность её орудия (`StaticAutoGun::GetMaxFiringRangeAI`).
        if let Some(Who::Turret(t)) = self.drive.who_of(id) {
            return self.drive.turrets.iter().find(|x| x.target == t).map(|x| x.gun.spec.firing_range);
        }
        self.unit(id).and(self.fighters.get(&id)).map(|f| f.range)
    }

    fn turret_radius(&self, id: i32) -> Option<f32> {
        let &target = self.drive.turret_of.get(&id)?;
        Some(self.level.targets[target].intersection)
    }

    /// `GetHeightWithCollisions(x, z, false)`: луч сверху с 3000 м по неподвижному — рельеф, дороги, постройки.
    fn height(&self, x: f32, z: f32) -> f32 {
        const TOP: f32 = 3000.0;
        self.drive.physics.static_ray(Vec3::new(x, TOP, z), -Vec3::Y, TOP + 100.0).map_or_else(|| self.level.terrain.height(x, z), |d| TOP - d)
    }

    fn land(&self) -> f32 {
        self.level.terrain.world_size()
    }

    fn game_time(&self) -> f64 {
        self.time
    }

    fn damage_at(&self, me: i32, from: Option<Vec3>, at: Vec3, except: &[i32]) -> f32 {
        let Some((who, u)) = self.unit(me) else { return 0.0 };
        let owner = self.drive.physics.car_transform(&u.car);
        let except: Vec<Who> = except.iter().filter_map(|&e| self.drive.who_of(e)).collect();
        u.guns
            .iter()
            .filter(|g| u.parts[g.base].attached())
            .filter(|g| {
                let origin = from.unwrap_or_else(|| g.fire_point(owner));
                origin.distance(at) <= g.spec.firing_range && self.drive.line_clear(who, &except, origin, at)
            })
            .map(|g| g.spec.damage * g.spec.pellets as f32)
            .sum()
    }

    fn team_of(&self, me: i32) -> Vec<i32> {
        let Some(team) = self.world.get(me).and_then(|e| e.parent) else { return Vec::new() };
        self.world.get(team).map_or(Vec::new(), |t| t.children.iter().copied().filter(|&c| self.world.get(c).is_some_and(|e| e.alive && matches!(e.kind, Kind::Vehicle(Some(_))))).collect())
    }
}

/// Препятствия для объезда ИИ на этом шаге: статика карты, машины, ломаемые объекты, турели,
/// ящики и поселения (`IntersectionManager`: всё, у чего есть шар пересечения).
#[allow(clippy::too_many_arguments)]
fn collect_obstacles(
    physics: &physics::Physics,
    player: &Unit,
    others: &[Unit],
    chests: &[Chest],
    chest_radius: f32,
    targets: &[(Vec3, f32)],
    target_health: &[f32],
    statics: &[pilot::Obstacle],
    settlements: &[(i32, f32)],
    world: &world::World,
) -> Vec<pilot::Obstacle> {
    collect_obstacles_near(physics, player, others, chests, chest_radius, targets, target_health, statics, settlements, world, None)
}

/// То же, но только препятствия, которые достают до шара обзора хоть одной из машин `near` (место и `LookRadius`):
/// дальше их водитель ИИ не замечает (`steering_force`), а копировать и перебирать все деревья карты каждый шаг
/// стоило 0,4 мс на `r1m3`.
#[allow(clippy::too_many_arguments)]
fn collect_obstacles_near(
    physics: &physics::Physics,
    player: &Unit,
    others: &[Unit],
    chests: &[Chest],
    chest_radius: f32,
    targets: &[(Vec3, f32)],
    target_health: &[f32],
    statics: &[pilot::Obstacle],
    settlements: &[(i32, f32)],
    world: &world::World,
    near: Option<&[(Vec3, f32)]>,
) -> Vec<pilot::Obstacle> {
    let keep = |pos: Vec3, radius: f32| near.is_none_or(|n| n.iter().any(|&(at, look)| pos.distance_squared(at) < (radius + look).powi(2)));
    let mut v: Vec<pilot::Obstacle> = statics.iter().filter(|o| keep(o.pos, o.radius)).cloned().collect();
    let units = std::iter::once(player).chain(others.iter()).enumerate();
    for (key, u) in units.filter(|(_, u)| !u.gone && u.radius > 0.01) {
        let pos = physics.car_transform(&u.car).w_axis.truncate();
        if keep(pos, u.radius) {
            v.push(pilot::Obstacle { pos, radius: u.radius, cuboid: None, owner: Some(key) });
        }
    }
    v.extend(physics.breakable_obstacles().filter(|&(pos, radius)| keep(pos, radius)).map(|(pos, radius)| pilot::Obstacle { pos, radius, cuboid: None, owner: None }));
    for (&(pos, radius), &health) in targets.iter().zip(target_health) {
        if health > 0.0 && radius > 0.01 && keep(pos, radius) {
            v.push(pilot::Obstacle { pos, radius, cuboid: None, owner: None });
        }
    }
    if chest_radius > 0.01 {
        // Ушедший ящик (подобран, опустел) остаётся в списке до `sync`, а его тела уже нет.
        for c in chests.iter().filter(|c| !c.gone) {
            let pos = physics.body_transform(c.body).w_axis.truncate();
            if keep(pos, chest_radius) {
                v.push(pilot::Obstacle { pos, radius: chest_radius, cuboid: None, owner: None });
            }
        }
    }
    for &(id, radius) in settlements {
        if let Some(e) = world.get(id).filter(|e| keep(e.pos, radius)) {
            v.push(pilot::Obstacle { pos: e.pos, radius, cuboid: None, owner: None });
        }
    }
    v
}

pub const PROF_PARTS: usize = 9;
/// Части шага в замере `EXM_PROFILE`.
pub const PROF_NAMES: [&str; PROF_PARTS] = ["волны", "физика", "удары", "вода, захват, орудия игрока", "турели", "снаряды", "остовы", "скрипты и ИИ", "остальное"];
/// Части «скриптов и ИИ» шага для `EXM_PROFILE`.
pub const AI_PARTS: usize = 7;
pub const AI_NAMES: [&str; AI_PARTS] = ["скрипты и водители", "бой ИИ", "зоны", "странники", "прочее", "снимок для Lua", "обновление Lua"];
/// Части синхронизации с рендером (`Drive::sync`) для `EXM_PROFILE`.
pub const SYNC_PARTS: usize = 8;
pub const SYNC_NAMES: [&str; SYNC_PARTS] = ["погода и эффекты", "пересборка, группировки, кран", "ломаемые, куклы, скриптовые", "гибель, остовы", "машины", "снаряды и ящики", "следы и трассеры", "ворота, турели, обломки"];

/// Турель сцены: цель со здоровьем, которая сама высматривает врага и стреляет.
/// Кран-босс в бою (`BossMetalArm`): модель, тело из её геометрии, логика; с рендера — ход анимации и матрица
/// точки груза; действие, ждущее рендера; гибель, ждущая разбора модели на обломки (`CreateBrokenObj` в `sync`).
struct Arm {
    id: i32,
    model: String,
    handle: Option<usize>,
    body: physics::RigidBodyHandle,
    pos: Vec3,
    belong: i32,
    mass: f32,
    logic: crate::bosses::MetalArm,
    anim: Option<(Option<usize>, usize, usize)>,
    lp: Option<Mat4>,
    pending: Option<usize>,
    /// Действие узла (`AnimAction`) и сколько его сыграно, мс (`CurAnimTime`) — для сейва.
    action: usize,
    elapsed: i32,
    dying: bool,
    dead: bool,
    /// Рука платформы (`Boss02Arm`): номер платформы; её место — точка `LP_GUN` платформы.
    platform: Option<usize>,
    /// Скорость груза в руке (`m_curLoadVelocity`).
    load_velocity: Vec3,
    /// Эффекты включены (`m_bEffectsEnabled`: нет — действия меняют только анимацию); погасить их (`DEATH2`) и
    /// прыгнуть на кадр (`SetNodeCurAnimationFrame`) — в `sync`.
    effects: bool,
    effects_pending: bool,
    frame_to: Option<usize>,
    net_elapsed: Option<i32>,
}

impl Arm {
    /// Действие, которое играет, кадр и число кадров; только что велено — играет с первого кадра (рендер возьмёт его в
    /// `sync`).
    fn anim_now(&self) -> (Option<usize>, usize, usize) {
        match (self.pending, self.anim) {
            (Some(p), _) => (Some(p), 0, usize::MAX),
            (None, Some(x)) => x,
            (None, None) => (None, 0, 0),
        }
    }
}

/// Платформа-босс в бою (`Boss02`): модель платформы, тело из её геометрии, логика; рука — `Arm` с `platform`. С
/// рендера — точка `LP_GUN` в мире; действие, ждущее рендера (`SetNodeAction(…, true)`), и сыгранное — для сейва.
struct Platform {
    id: i32,
    handle: Option<usize>,
    body: physics::RigidBodyHandle,
    pos: Vec3,
    rot: Quat,
    logic: crate::bosses::Boss02,
    arm: usize,
    gun: Option<Mat4>,
    pending: Option<usize>,
    action: usize,
    elapsed: i32,
    net_elapsed: Option<i32>,
    dead: bool,
    /// Прототипы платформы и руки (для сейва частей).
    protos: (String, String),
}

/// Как груз крана сталкивается (`BossMetalArmLoad::CollisionMode`): ни с чем (в руке), как обычно (контейнер), взрывом.
const LOAD_NONE: u8 = 0;
const LOAD_NORMAL: u8 = 1;
const LOAD_EXPLODE: u8 = 2;

/// Груз крана (`BossMetalArmLoad`): в руке — коробка без столкновений на точке руки, брошенный — свободное тело,
/// взрывается при первом касании; здоровье — от пуль и волн, на нуле — взрыв (волна `BlastWavePrototype`).
struct ArmLoad {
    id: i32,
    handle: Option<usize>,
    body: physics::RigidBodyHandle,
    collider: physics::ColliderHandle,
    health: f32,
    mass: f32,
    blast: Option<Blast>,
    effect: String,
    /// Кран, у которого груз в руке (подписан на его гибель — `GE_SUBSCRIBE`).
    arm: Option<usize>,
    /// `CollisionMode` (`LOAD_*`); скорость до шага и когда искрил (`CanCreateCollisionEffect`).
    mode: u8,
    velocity: Vec3,
    last_fx: f64,
    gone: bool,
}

/// Обломок машины из сейва (`VehicleSplinter`, `_CreateSplinterFromSgNode`): своё тело-коробка, модель части в
/// скине остова, действие гибели (огонь), срок (`SetDeadTimer`). Пока лежит — снова пишется в сейв (№338, #124).
struct LooseDebris {
    saved: crate::level::SavedDebris,
    handle: Option<usize>,
    body: Option<physics::RigidBodyHandle>,
    life: f32,
    action_pending: bool,
}

impl LooseDebris {
    fn spawn(game: &Game, renderer: &mut Renderer, physics: &mut physics::Physics, d: &crate::level::SavedDebris) -> Self {
        let at = Mat4::from_rotation_translation(d.rot, d.pos);
        let body = physics.spawn_debris(at, d.center, d.half, Vec3::ZERO, Vec3::ZERO, d.mass);
        let handle = renderer.add_dynamic(game, &d.model);
        if let Some(h) = handle {
            if crate::skins::has_part_skin(game, &d.model, crate::skins::WRECK) {
                renderer.set_dynamic_skin(game, h, crate::render::SKIN_WRECK);
            }
            renderer.set_dynamic(h, at);
        }
        LooseDebris { saved: d.clone(), handle, body: Some(body), life: d.life, action_pending: true }
    }
}

/// Модель, разобранная на обломки (`CompositeObj`, прототип `BrokenModel`): объект реестра `id`, узел модели
/// `handle`, коробки по геометриям костей (`m_Members`); кости ведут обломки, кости без геометрии — их поза покоя под
/// родителем, корни — где модель стояла (`m_initialNodeTransform`, `origin`). Убирается по таймеру (`SetDeadTimer`), с
/// проверкой видимости — только когда её не видно.
struct Composite {
    id: i32,
    handle: usize,
    model: std::sync::Arc<crate::formats::gam::Model>,
    model_name: String,
    members: Vec<CompositeMember>,
    origin: Mat4,
    mass: f32,
    dies_at: Option<f64>,
    test_visibility: bool,
    /// Когда разобрана (часы боя): до первого шага мира обломки не засыпают.
    born: f64,
}

/// Обломок (`Member`): тело, кость, геометрия в кости, масса в единицах оригинала; выключен ли (улёгся на землю —
/// `CheckDisablePhysics`, или ушёл за край карты — `RecalcBoundBox`: такой не входит в габарит).
struct CompositeMember {
    body: physics::RigidBodyHandle,
    bone: usize,
    bone_from_body: Mat4,
    mass: f32,
    off: bool,
    lost: bool,
}

/// Смена состояния ломаемого объекта расстановки (`BreakableObject::SetState`): сорван (`ENABLED`) или убран
/// (`REMOVED`); толчок обломкам (`m_initVelocities`: откуда и сила) и эффект убранного неуничтожимого
/// (`m_removingEffectName`).
struct BreakEvent {
    placement: usize,
    removed: bool,
    cause: Option<(Vec3, f32)>,
    removing: Option<String>,
}

/// Кукла (`JointedObj`): тело погибшего пешехода (`RagDoll`) или оборванный провод (`brokenRope`) — объект реестра
/// `id`, узел модели `handle`, тела по геометриям костей (`m_Members`; `false` — снесено за край карты и выключено),
/// якоря корней (`m_ExtraMembers`), внешние шарниры (`m_externalJoints`: к столбу или к миру).
struct Ragdoll {
    id: i32,
    handle: usize,
    model: std::sync::Arc<crate::formats::gam::Model>,
    model_name: String,
    members: Vec<(physics::RigidBodyHandle, bool)>,
    extras: Vec<(usize, physics::RigidBodyHandle)>,
    externals: Vec<(physics::ImpulseJointHandle, Vec3, String, bool)>,
    splines: Vec<crate::ragdoll::Spline>,
    origin: Mat4,
    mass: f32,
    stretch: f32,
    as_rope: bool,
    /// Тела в мире (`m_enabled`): улеглась — выключены.
    enabled: bool,
    /// Когда убрать (`SetDeadTimer`), по часам боя; `test_visibility` — только пока её не видно.
    dies_at: Option<f64>,
    test_visibility: bool,
}

struct Turret {
    target: usize,
    gun: Gun,
    world: Mat4,
    /// Куда целилась на последнем шаге (гостям — `netturrets.rs`).
    aim: Vec3,
    /// Все расстановки этой турели: свои пули сквозь них проходят.
    own: Vec<usize>,
    belong: i32,
    look_radius: f32,
    /// Секунд до следующего поиска врага.
    timer: f32,
    enemy: Option<Who>,
    /// Сейчас по врагу есть прямой выстрел.
    firing: bool,
}

impl Turret {
    fn new(target: usize, t: &crate::level::Target) -> Option<Self> {
        let (gun, base, barrel) = t.gun.as_ref()?;
        Some(Self {
            target,
            gun: Gun::new(gun, *base, *barrel),
            world: Mat4::from_rotation_translation(t.rot, t.pos),
            aim: Vec3::ZERO,
            own: t.parts.clone().collect(),
            belong: t.belong,
            look_radius: t.look_radius,
            timer: 0.1,
            enemy: None,
            firing: false,
        })
    }
}

/// Что исчезло из мира с прошлой синхронизации — рендеру надо сменить модели.
enum Kill {
    Turret { target: usize, wreck: bool },
}

/// Чей снаряд и что он несёт.
#[derive(Clone, Copy)]
struct Shot {
    who: Who,
    belong: i32,
    damage: f32,
    kind: usize,
    /// Волна орудия в точке попадания и волна самого снаряда.
    gun_blast: Option<Blast>,
    shell_blast: Option<Blast>,
    /// Прототип орудия (номер в `Drive::gun_names`) — для `SM_PLAYER_VEHICLE_DAMAGED`.
    gun: usize,
}

/// Как летит снаряд.
enum Flight {
    /// Ракета: сама разгоняется и доворачивает к цели, пока есть топливо (`Rocket::Update`).
    Rocket { target: Option<Who>, radius: f32, launch_dir: Vec3, circles: u32, angle_limit: bool, drift: Vec3 },
    /// Ракета без топлива: просто падает.
    Falling { velocity: Vec3 },
    /// Мина миномёта: дуга из точки пуска (`Mortar::GetMortarShellPosition`).
    Mortar { from: Vec3, velocity: Vec3, gravity: f32 },
    /// Плазма: прямо, с разгоном.
    Plasma,
    /// Мина (`Mine::Update`): падает сама до земли, лежит на половине `Size.z` прототипа над ней; `age` — `m_TL`.
    Mine { armed: bool, y_velocity: f32, rest: f32 },
}

/// Летящий снаряд.
struct Projectile {
    shot: Shot,
    flight: Flight,
    pos: Vec3,
    dir: Vec3,
    speed: f32,
    max_speed: f32,
    acceleration: f32,
    /// Секунд в полёте и сколько их отпущено.
    age: f32,
    fly_time: f32,
    model: Option<String>,
    handle: Option<usize>,
    /// Действие модели, уже отданное рендеру: `STAND2` в полёте (эффект следа), `DEATH1` — ракета без топлива.
    action: Option<usize>,
}

/// Взрывная волна, которая сработает на следующем шаге (в оригинале — через кадр).
struct Wave {
    at: Vec3,
    blast: Blast,
    attacker: Option<Who>,
    /// Прототип орудия, чей снаряд взорвался (номер в `Drive::gun_names`).
    gun: Option<usize>,
}

/// Где луч `from + dir·t` (t до `max`) впервые входит в воду сверху. Вода у оригинала — квадраты тайлов 32 м на уровне
/// воды тайла (`GeomObjectWater`, `Landscape::LoadWaterMap`): луч идёт по тайлам и ищет переход уровня внутри тайла.
fn water_entry(water: &crate::level::Water, from: Vec3, dir: Vec3, max: f32) -> Option<f32> {
    if dir.y >= 0.0 || max <= 0.0 {
        return None;
    }
    let tile = crate::level::TILE;
    let flat = Vec3::new(dir.x, 0.0, dir.z);
    let mut t = 0.0f32;
    for _ in 0..256 {
        let p = from + dir * t;
        let inside = p + flat.normalize_or_zero() * 0.001;
        let (cx, cz) = ((inside.x / tile).floor(), (inside.z / tile).floor());
        let exit = |c: f32, p: f32, d: f32| {
            if d > 1e-6 {
                ((c + 1.0) * tile - p) / d
            } else if d < -1e-6 {
                (c * tile - p) / d
            } else {
                f32::INFINITY
            }
        };
        let end = (t + exit(cx, p.x, dir.x).min(exit(cz, p.z, dir.z)).max(0.001)).min(max);
        let level = water.level_at(inside.x, inside.z);
        if level > 0.0 && p.y >= level && from.y + dir.y * end < level {
            return Some(t + (p.y - level) / -dir.y);
        }
        if end >= max {
            return None;
        }
        t = end;
    }
    None
}

/// Тип брызг воды (`m_SplashType` 2000 у `CollideWheelAndWater`).
const WATER_SPLASH_TYPE: &str = "2000";
/// Брызги частей корпуса в `Drive::splashes` — номерами с этого, после колёс.
const WATER_PART: usize = 1000;

/// Брызги колеса: эффект, тип поверхности (у оригинала `m_SplashType`: дорога — 1000), место, узел рендера.
struct Splash {
    effect: String,
    surface: Option<String>,
    at: Vec3,
    /// Поворот узла: у брызг воды — колеса или машины (`SetRotation`), у прочих — без поворота.
    turn: glam::Quat,
    key: Option<u64>,
    made: bool,
}

/// Ящик (`Chest`): объект реестра со складом (содержимое — в `World::repos`), тело и модель.
/// Выпавший из машины (`vanishingChest`) живёт `LifeTime` секунд, ящики сцены — всегда.
pub struct Chest {
    pub entity: i32,
    body: physics::RigidBodyHandle,
    handle: Option<usize>,
    life: Option<f32>,
    gone: bool,
}

/// Режимы камеры (`CameraModes`): по `IM_CAR_SWITCHCAMERA` они идут по кругу (`OnGameSwitchCamera`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CameraMode {
    Follow,
    Bumper,
    Fly,
}

/// Сколько секунд машина игрока неуязвима после конца пути выезда из города — выбраться из проезда (решение
/// пользователя 27.10.2026; у оригинала на выезде неуязвимости нет).
const EXIT_SHIELD: f32 = 5.0;
/// Хост сети: через сколько секунд после выезда из города без катсцены скрипты получают её конец (№225). Не сразу:
/// триггер, включённый репликой (`SPYMER` с `timeout="0"`), включает ждущего конца (`SPYMER_Start`) только на
/// следующем ходе скриптов, а событие слышат лишь включённые к его подъёму. У оригинала ролик выезда идёт 7 с и
/// больше — здесь короче: катсцены нет, игрок уже едет.
const NET_EXIT_END: f32 = 0.5;

/// Поездка машины игрока по пути въезда или выезда города (`Town::SendVehicleIn`,
/// `SendVehicleOff`): город, въезд ли это, номер пути машины (`m_PlayerPathIndex`), отложенная
/// постановка на начало пути (`m_VehicleShouldBeMoved`: первая и последняя точки) — её делает
/// проявление катсцены (`_OnInCinematic`).
struct TownRide {
    town: usize,
    entering: bool,
    index: i32,
    placement: Option<Vec<glam::Vec2>>,
}

/// Внешний путь машины (`Vehicle::SetExternalPath`, `m_pPath`, `m_pathNum`): точки на земле,
/// следующая, номер пути.
struct ExtPath {
    points: Vec<Vec3>,
    next: usize,
    index: i32,
    cinematic: Option<pilot::CinematicPilot>,
}

/// Чем заменить машину игрока и её части в проверочном прогоне (`--vehicle`, `--part`).
#[derive(Default, Clone)]
pub struct Outfit {
    pub vehicle: Option<String>,
    /// Гнездо и прототип части, которую в него поставить.
    pub parts: Vec<(String, String)>,
    /// Прицеп машины игрока (`AttachTrailer` из скриптов, например `MolokovozTrailer`).
    pub trailer: Option<String>,
}

/// Езда и бой на карте: физический мир, игрок, чужие машины, турели и камера следования.
/// Орудие игрока для интерфейса (`WeaponInfoWnd`): гнездо, прототип, может ли стрелять
/// (`CanFire`), готово ли (`IsGunReady`: без перезарядки или она не идёт), обойма и сколько в ней,
/// время перезарядки и сколько её прошло, нужна ли перезарядка, запас (если ограничен).
pub struct GunStatus {
    pub slot: String,
    pub prototype: String,
    pub can_fire: bool,
    pub ready: bool,
    pub charge_size: u32,
    pub shells: u32,
    pub recharging_time: f32,
    pub recharging: f32,
    pub with_charging: bool,
    pub pool: Option<u32>,
    /// Группа оружия гнезда (`GetWeaponGroupIdForWeapon`).
    pub group: Option<usize>,
}

/// Удар по машине игрока для интерфейса (сообщение 66561 из `Vehicle::InflictDamage`): где
/// середина обидчика (`None` — обидчика нет, номер −1), вид урона, сколько снято здоровья; номер
/// удара по счёту и когда он был (мс от начала прогона). Удары держатся секунду.
pub struct PlayerHit {
    pub seq: u64,
    pub ms: u64,
    pub from: Option<Vec3>,
    pub kind: usize,
    pub damage: f32,
}

pub struct Drive {
    pub physics: physics::Physics,
    pub player: Unit,
    /// Чужие машины из сцены: стоят на тормозе, их можно толкать и расстрелять.
    pub others: Vec<Unit>,
    /// Машины других игроков по сети (`ghosts.rs`): в бою их нет.
    pub ghosts: Vec<Ghost>,
    /// Сетевая игра (`--host`/`--join`): роль, урон, катсцена хоста; без сети — `None`.
    pub net: Option<NetRole>,
    /// Места машин игроков сети в этом мире (`netsave::Places`, `netplayers.xml` сейва хоста): прочитаны загрузкой, у
    /// хоста дополняются ушедшими (`drop_ghost`) и пишутся в каждый его сейв (`save_game`) вместе с живыми призраками.
    pub net_places: crate::netsave::Places,
    /// Личные данные игроков последнего согласованного сетевого сохранения.
    pub net_players: Option<crate::netsave::PlayerStates>,
    /// Идёт разговор (окно разговора открыто): в сети мир под ним идёт, и машина игрока стоит на тормозе (issue #21).
    pub talk_stop: bool,
    /// Опция «Динамическая смена времени суток» (`Settings::day_cycle`): время суток сменяется само и плавно, не
    /// дожидаясь выезда из города. В сети — всегда (решение пользователя 27.10.2026).
    pub day_cycle: bool,
    /// Опция «Постоянная смена времени суток» (`Settings::day_smooth`, issue #72): при динамической смене переход
    /// растянут на весь цикл (`Weather::set_smooth`), в одиночной игре и в сети.
    pub day_smooth: bool,
    /// Опции времени суток (`day_cycle`, `day_smooth`) прошлого шага: их смена сразу ставит вид по часам (№122).
    day_mode: Option<(bool, bool)>,
    /// Смена на весь цикл: опоры, чьи лайтмапы и облака стоят в рендере, и опоры с долей, что ушли в постэффекты
    /// (`None` — после `Reload` погоды поставить заново).
    smooth_drawn: Option<((usize, usize), (usize, usize))>,
    smooth_posted: Option<(((usize, usize), (usize, usize)), f32)>,
    /// Опция «Смена погоды» (`Settings::weather_change`, №279): на смене времени суток с шансом другая погода карты.
    pub weather_change: bool,
    /// Текстуры погод карты отданы рендеру читать заранее (№330, `Renderer::prepare_weather`).
    weather_prepared: bool,
    /// Угол обзора камеры игрока по горизонтали (`Settings::fov`, issue #67); у катсцены — `cine_fov`.
    pub fov: f32,
    /// Опция «Деформация машин» (`Settings::deform`, `deform.rs`): сила вмятин, 0 — выключена.
    pub deform: f32,
    /// Угол обзора катсцены по горизонтали — `fov` из `config.cfg` (`m_fov` вида игры у оригинала, общий для всех камер).
    cine_fov: f32,
    /// Сеть, пожелания #34 (`Settings::coop_teleport`, `coop_triggers`): гость — вставать к хосту на сюжетных моментах;
    /// хост — триггеры локаций замечают машины гостей (выезд гостя и прочее «от лица въехавшего»).
    pub coop_teleport: bool,
    pub coop_triggers: bool,
    turrets: Vec<Turret>,
    arms: Vec<Arm>,
    platforms: Vec<Platform>,
    arm_loads: Vec<ArmLoad>,
    composites: Vec<Composite>,
    /// Обломки машин из сейва (`vehicleSplinter`, №338): у своих машин обломки — их части (`Fate::Flying`).
    loose_debris: Vec<LooseDebris>,
    ragdolls: Vec<Ragdoll>,
    /// Погибшие пешеходы, что станут куклами в `sync` (там есть их узлы): номер и толчок (откуда, сила).
    pending_ragdolls: Vec<(i32, Option<(Vec3, f32)>, usize)>,
    /// Ломаемые объекты расстановки, сменившие состояние: обломки, эффекты, волна и провода — в `sync`.
    breaks: Vec<BreakEvent>,
    /// Ломаемые объекты из скрипта (`CreateNewObject`): номер -> модель и её коллайдеры; `SetEnabled`/`SetDestroyed`
    /// им (номер, убран ли) — в `sync`.
    scripted_breakables: HashMap<i32, (String, Vec<physics::ColliderHandle>)>,
    scripted_breaks: Vec<(i32, bool)>,
    /// Повреждения частей приехавших машин, ещё не нашедшие свою машину (`Carry::groups`).
    pending_groups: HashMap<i32, Vec<SavedGroups>>,
    /// Оборванные провода (`Level::wires`) и оборванные провода на объекте-столбе (`m_connectedRopes`: имя столба ->
    /// номера кукол), чьи вторые концы ещё висят на мире.
    broken_wires: HashSet<usize>,
    rope_links: HashMap<String, Vec<i32>>,
    /// Здоровье турелей (по `Level::targets`).
    target_health: Vec<f32>,
    turret_wrecks: HashMap<usize, (Option<usize>, Vec<physics::ColliderHandle>)>,
    pending_turret_deaths: Vec<u32>,
    /// Сетевые номера турелей и ломаемых (№221: индексы уровня у хоста и гостя разные).
    net_keys: netkeys::NetKeys,
    kills: Vec<Kill>,
    projectiles: Vec<Projectile>,
    waves: Vec<Wave>,
    /// Волны с эффектом → тряска кадра (`BlastWave::Update`), независимо от урона игроку.
    pub shake_events: Vec<(Vec3, f32, f32)>,
    pub chests: Vec<Chest>,
    /// Модели снарядов, отлетавших своё: их место в рендере занимают следующие.
    spare: HashMap<String, Vec<usize>>,
    retired: Vec<(String, usize)>,
    chest_model: Option<String>,
    /// Препятствия для ИИ: коробки статики, радиус ящика, поселения (объект и радиус), числа объезда.
    static_obstacles: Vec<pilot::Obstacle>,
    /// Цели (турели): место и радиус препятствия.
    target_obstacles: Vec<(Vec3, f32)>,
    chest_radius: f32,
    /// Сколько ящиков было в досягаемости на прошлом шаге (для подсказки о грузе).
    nearby_chests: usize,
    /// Города карты (`towns.rs`); в локации въезда какого из них машина игрока; едет ли она по пути
    /// въезда или выезда; в каком городе игрок; только что въехал (для интерфейса).
    pub towns: Vec<crate::towns::Town>,
    near_town: Option<usize>,
    town_ride: Option<TownRide>,
    /// Сколько секунд машина игрока ещё неуязвима после выезда из города (`EXIT_SHIELD`).
    exit_shield: f32,
    /// Хост сети: через сколько секунд выдать скриптам конец выезда из города (`GE_END_CINEMATIC`), которого в сети
    /// нет — выезд там без катсцены (№225).
    net_exit_end: Option<f32>,
    pub in_town: Option<usize>,
    /// Внешние пути машин по номеру объекта, счётчик путей; машины на своём управлении
    /// (`SetCustomControlEnabled`) и их газ (`SetThrottle`).
    ext_paths: HashMap<i32, ExtPath>,
    path_index: i32,
    custom: std::collections::HashSet<i32>,
    throttles: HashMap<i32, f32>,
    steers: HashMap<i32, f32>,
    /// Педали игрока, которые держит машина, пока идёт катсцена: `Controls` в ней не зовётся, и у
    /// машины остаётся последнее (`SetThrottle` скриптов его меняет).
    held: physics::Input,
    /// Камера была у катсцены на прошлом кадре; верх и увеличение камеры кадра.
    cine_owned: bool,
    /// Проверочный ключ `--skip-intro` и место `--car`: катсцены первой секунды карты кончаются
    /// сразу, машина через секунду встаёт в точку снова (конец вступления r1m1 ставит её на старт).
    pub skip_intro: Option<Option<[f32; 3]>>,
    /// Кадр ещё не рисовался: сервер оригинала обновляется каждый кадр до отрисовки (`CWorld::Update`), поэтому
    /// триггеры `GE_TIME_PERIOD` с `timeout="0"` (вступление r1m1 — `trFirstRolik`) срабатывают до первого кадра.
    pub first_frame: bool,
    /// Модели пустышек скриптов (`DummyObject`) по номеру объекта и убранные (`Remove`) — их
    /// модели снимет `sync`.
    placed_models: HashMap<i32, usize>,
    /// Столкновения твёрдых пустышек скриптов: снимаются с `Remove` вместе с моделью (на r1m3 убранный целый мост
    /// иначе держал невидимым настилом обломки взорванного).
    placed_solids: HashMap<i32, Vec<physics::ColliderHandle>>,
    /// Где твёрдая пустышка встала (место и поворот): `SetPosition` на то же место (`CreateNewDummyObject` ставит сразу
    /// после создания) её не трогает — опору на ней (`ground_for_vehicle`) ищут по неподвижному миру.
    placed_at: HashMap<i32, (Vec3, Quat)>,
    /// Твёрдые пустышки, которые скрипт двигает (`SetPosition`: `cinematicMover` катсцены везёт субмарину r1m4): их
    /// геометрия — на своём кинематическом теле, которое едет вместе с моделью. Раньше столкновения оставались там, где
    /// пустышку создали, и машина проезжала сквозь приплывшую субмарину в воду.
    moving_solids: HashMap<i32, physics::RigidBodyHandle>,
    /// Пустышки, которые скрипт переставил (`SetPosition`, `SetRotation`): модель — на место объекта в `sync`.
    placed_moves: HashSet<i32>,
    /// Тела пешеходов для пуль: номер объекта -> тело, коллайдер -> номер объекта.
    walker_bodies: HashMap<i32, physics::RigidBodyHandle>,
    walker_colliders: HashMap<physics::ColliderHandle, i32>,
    unplaced: Vec<usize>,
    /// Анимации пустышек от скриптов, ждущие рендера (`Command::NodeAction`, `NextForAnimation`).
    dummy_anims: Vec<Command>,
    pub camera_up: Vec3,
    pub camera_zoom: f32,
    pub town_entered: bool,
    settlements: Vec<(i32, f32)>,
    /// Точка в мире, куда смотрит камера (туда наводятся орудия), и сам луч взгляда.
    aim: Vec3,
    look_from: Vec3,
    look_dir: Vec3,
    /// Захват цели ракетами (`_UpdateLockedObj`): кого держим на прицеле и сколько, кто захвачен.
    seen: Option<Who>,
    /// Объект сведений — то, что игрок видит в прицеле (`Player::m_infoObjId`), и секунд с прошлого
    /// поиска.
    info: Option<Who>,
    info_timer: f32,
    /// Окно интерфейса езды в дереве окон (`MainGameInterfaceWnd` в станции): обводки ставит его `OnNewFrame`, а
    /// снимает `OnAfterRemoveFromWndStation` — спрятанный F7 интерфейс, город, катсцена обводок не дают. Ставит
    /// `Hud::update` каждый кадр; без интерфейса (прогон без `Hud`) — да.
    pub interface_shown: std::cell::Cell<bool>,
    seen_for: f32,
    pub locked: Option<Who>,
    /// Ввод игрока: педали, гашетка и группы оружия (пишут окно и прогон, читает шаг мира).
    pub input: crate::sim::PlayerInput,
    /// Трассеры: от дула до попадания и сколько им ещё светиться.
    /// Брызги колёс (`Wheel::m_SplashEffect`) по корпусу машины и номеру колеса; отпущенные узлы — рендеру на следующем
    /// кадре; пауза эффекта удара колеса (`m_timeFromLastCollisionEffect`).
    splashes: HashMap<(physics::RigidBodyHandle, usize), Splash>,
    /// Лужи в дождь (№319): где на карте стоит вода — для брызг колёс.
    puddles: crate::puddles::Field,
    /// Узлы-эффекты скриптов (`CreateNewSgNodeObject("ET_PS_HOUSE_MED_FIRE", …)`: пожар Глухоя) по объекту реестра и
    /// их переезды до кадра.
    placed_nodes: HashMap<i32, u64>,
    script_nodes: nodes::Nodes,
    /// Фонари `LightObj` по объекту реестра (`Renderer::add_lamp`) и снятые до кадра.
    placed_lamps: HashMap<i32, u64>,
    lamps_out: Vec<u64>,
    node_moves: Vec<(u64, Mat4)>,
    splash_free: Vec<u64>,
    /// Пыль из-под колёс при обычной езде (№257, `dust.rs`).
    dust: crate::dust::Dust,
    /// Следы колёс (`WheelTraceMgr`) и номер шага для них (`m_lastFramestamp`: пропущенный шаг обрывает след).
    traces: crate::traces::WheelTraces,
    /// Узлы ненастья (частицы и звук) и для какой погоды они заведены.
    rain_nodes: Vec<u64>,
    /// Узел звука ненастья (`soundName`) и эффект ненастья, чьи узлы стоят.
    rain_sound: Option<u64>,
    rain_for: Option<String>,
    trace_step: u64,
    wheel_hit_timer: HashMap<(physics::RigidBodyHandle, usize), f32>,
    /// Трассеры: концы, жизнь и тело машины стрелка. Узел трассера оригинала — ребёнок узла ствола
    /// (`BulletLauncher`: `barrelNode->AddChild(tracerNode)`) и едет с машиной: у машины начало — в осях её корпуса,
    /// конец — точка попадания в мире (`SpecifyTracer`: частицы протянуты к ней); у турели оба — в мире.
    tracers: Vec<(Vec3, Vec3, f32, Option<physics::RigidBodyHandle>)>,
    /// Трассеры пуль — эффекты `TracerEffect` (`BulletLauncher::_LaunchShells`, `Bullet::Update`, `SpecifyTracer`).
    tracer_fx: Vec<TracerFx>,
    /// Молнии Зевса (`Thunderbolt::Render`) — ломаные от дул до середин целей.
    bolts: Vec<Bolt>,
    /// Облака дымовой завесы (`smoke.rs`) и кто в них сейчас: машины ИИ по номерам `others`, турели по номерам `turrets`.
    smoke: Vec<crate::smoke::Cloud>,
    smoked: Vec<bool>,
    smoked_turrets: Vec<bool>,
    /// Лужи масла и россыпи гвоздей (`traps.rs`).
    traps: Vec<crate::traps::Zone>,
    /// Тихие копии эффекта выпуска, накрывающие зону (`traps::spots`): только частицы, звук — у эффекта оригинала.
    quiet_effects: Vec<(String, Mat4)>,
    seed: u32,
    pub shots: u32,
    pub hits: u32,
    /// Счётчики уничтоженного: турели, машины, объекты.
    pub destroyed: [u32; 3],
    pub enemy_shots: u32,
    /// Выстрелы чужих по стрелкам (объект мира → сколько) — для итога прогона.
    pub shots_by: HashMap<i32, u32>,
    pub enemy_hits: u32,
    /// Попадания по видам: мир, турели, ломаемые объекты, машины.
    pub hit_kinds: [u32; 4],
    /// Сколько здоровья игрок потерял от ударов и от воды; сколько взрывных волн прошло.
    pub crash_damage: f32,
    pub water_damage: f32,
    pub wave_count: u32,
    /// Машина игрока погибла — игра окончена (в оригинале постэффект `Dead` и скрипт `PlayerDead`).
    pub game_over: bool,
    /// Место гибели игрока, пока скрипт `PlayerDead` не позван (его зовёт ближайший шаг скриптов): облёт остова
    /// катсценой, по её концу — меню гибели.
    dead_call: Option<Vec3>,
    /// Удары по игроку с прошлого кадра интерфейса; их забирает интерфейс.
    pub player_hits: Vec<PlayerHit>,
    player_hits_total: u64,
    /// Просьбы боя к постэффектам (`posteffects.rs`) по порядку вызовов оригинала: погода, город, гибель; их забирает кадр.
    pub post_asks: Vec<crate::posteffects::Ask>,
    /// Скрипты игры и триггеры карты; объект реестра у игрока (0) и у чужих машин (`i + 1`).
    pub script: Option<Script>,
    entities: Vec<Option<i32>>,
    /// Машины, погибшие на этом шаге, — для событий триггеров.
    deaths: Vec<Who>,
    inside: HashSet<(i32, i32)>,
    /// Машины и постройки, созданные скриптами: появятся в мире при ближайшей синхронизации.
    spawn: Vec<i32>,
    /// Скорость, с которой машина встаёт в мир (дрон из отсека босса: `SetLinearVelocity(0, -2, 0)`).
    drop_velocity: HashMap<i32, Vec3>,
    /// Грузы, которые краны подхватили на этом шаге: модель им заводит `sync` (кран, номер объекта, прототип).
    pick_ups: Vec<(usize, i32, String)>,
    /// Пути новых дронов тарелки (`SetFlyPathName` сразу после `CreateNewObject`) — до того, как они встанут в бой.
    drone_paths: HashMap<i32, String>,
    /// Части прогона (`--part`): машина игрока из реестра получает их при первой пересборке. У загрузки сейва части
    /// нужны только для сборки машины боя — объекты в реестре уже из сейва (`forget_outfit`).
    outfit_parts: Vec<(String, String)>,
    /// Явный `--vehicle` переносит в реестр весь собранный комплект.
    replace_outfit: bool,
    /// Сколько построек и машин скрипты поставили в мир.
    pub placed: u32,
    pub spawned_cars: u32,
    /// Сколько секунд ушло на части шага (для `EXM_PROFILE`): см. `PROF_NAMES`.
    pub prof: [f64; PROF_PARTS],
    /// То же для синхронизации с рендером: см. `SYNC_NAMES`.
    pub sync_prof: [f64; SYNC_PARTS],
    /// Части «скриптов и ИИ» шага: см. `AI_NAMES`.
    pub ai_prof: [f64; AI_PARTS],
    pub unit_sync_prof: [f64; 5],
    /// Зоны заражения карты, их числа, каталог частей для генератора банд; части машин, которые
    /// встанут в мир (номер реестра → гнездо и прототип); счётчик имён банд; где камера.
    zones: Vec<zones::Zone>,
    zone_props: zones::Props,
    catalog: Option<generator::Catalog>,
    refits: HashMap<i32, Vec<(String, String)>>,
    zone_seq: u32,
    camera_pos: Vec3,
    pub zone_waves: u32,
    /// Караваны и бродяги: менеджеры карты, их команды, генераторы машин по имени, какие машины
    /// стоят в локациях точек (менеджер, точка, машина), дистанция, после которой караван исчезает.
    wanderers: Vec<wanderers::Manager>,
    wander_teams: HashMap<i32, wanderers::Team>,
    wander_gens: HashMap<String, Option<generator::Wanderers>>,
    wander_inside: HashSet<(usize, usize, i32)>,
    wander_pending: HashMap<i32, glam::Vec2>,
    /// Караваны поручений (`DynamicQuestConvoy`): команда и куда её отправить, когда её машина
    /// встанет в мир (`Team::SetDestination`).
    convoy_pending: HashMap<i32, Vec3>,
    moveout: f32,
    /// Погода и время суток карты (`weather.rs`); `None` — у карты нет погоды из `weather.xml`.
    /// Высота купола неба без погоды (ширина / делитель карты).
    pub weather: Option<weather::Weather>,
    sky_dome_base: f32,
    /// Объекты реестра турелей (по номеру цели уровня) и обратно: турель — такой же объект сцены,
    /// как машина, её видят скрипты, команды бьют её и узнают о её выстрелах.
    /// Ломаемые объекты сцены по номеру расстановки — имена объектов (для сейва).
    /// Прототипы орудий по номеру из выстрелов (`Shot::gun`).
    /// Что было в окне сведений, на захвате и захвачено в прошлый шаг (энциклопедия).
    met_prev: [Option<Who>; 3],
    gun_names: Vec<String>,
    /// Ворота городов: модель в рендере и коллайдеры (по номеру города в `towns`).
    gate_handles: HashMap<usize, usize>,
    gate_colliders: HashMap<usize, Vec<rapier3d::prelude::ColliderHandle>>,
    breakable_objects: HashMap<usize, String>,
    turret_ids: Vec<Option<i32>>,
    /// Расстановки убранных объектов (баррикады): рендер их прячет в `sync`.
    hidden_placements: Vec<usize>,
    turret_of: HashMap<i32, usize>,
    /// Отношения группировок: общая со скриптами таблица, урон от игрока её снижает.
    relations: game::SharedRelations,
    /// Секунд с начала прогона; попадания по чужим машинам на этом шаге (жертва и стрелок) — для
    /// `GE_UNDER_ATTACK`; сколько раз машины ИИ заметили врага.
    clock: f64,
    /// Когда кнопка «выбраться» последний раз подбросила машину (`clock`), №273.
    unstuck_hop_at: f64,
    under_fire: Vec<(Who, Who)>,
    pub ai_shots: u32,
    /// Бой игрока для музыки (`Player::m_playerFightState`, `m_prevPlayerFightState`, `m_timeOfNoBattle`):
    /// 0 — тихо, 1 — тревога, 2 — бой, 3 — бой только что кончился, 4 — ещё не считалось. Смены уходят в
    /// `fight_events` (сообщение 66555 → `BlockMusicManager::SetMusicType`).
    fight_state: u8,
    fight_prev: u8,
    no_battle: f32,
    pub fight_events: Vec<u8>,
    /// Разовые эффекты в мире (`CreateEffectNode`): рендер рождает их частицы в `sync`, звук окна забирает потом.
    pub effects: Vec<(String, Mat4)>,
    /// Сколько первых из `effects` уже рождены частицами (`spawn_effects`).
    effects_spawned: usize,
    /// Эффекты скриптов (`CreateEffectTTLed`…) после того, как их частицы родились, — звуку окна.
    pub script_effects: Vec<(String, Vec3, Option<f32>)>,
    /// Осколки систем `PhysicModel` (`particleSplinter`): тело, модель, сколько жить, масштаб.
    splinters: Vec<(physics::RigidBodyHandle, usize, f32, f32)>,
    pub collect_effects: bool,
    /// Гудок держится (`IM_CAR_HORN` каждый кадр, `Vehicle::SetHorn`); началась перезарядка орудия игрока.
    pub horn_held: bool,
    /// `IM_CAR_TURNTOWHEELS` держится (и `ai_turntowheels_allowed`): машину игрока тянет вверх; `IM_PAUSE` — мир стоит
    /// (`CServer::SetPause`); машину игрока надо вытащить (`m_bMustGetOutOfDifficultPlace`).
    pub turn_to_wheels: bool,
    pub paused: bool,
    unstuck: bool,
    pub recharge_sound: bool,
    /// Погибшие объекты без машины боя (опустевшие команды) — к гибелям шага для триггеров.
    dead_names: Vec<String>,
    /// Команды скриптов объектам, которые ещё не встали в бой.
    deferred: Vec<Command>,
    /// Свойства ждут появления физического тела. У целого дерева его нет до срыва (#134).
    pending_body: HashMap<i32, Vec<world::BodyProperty>>,
    /// Радио (`RadioManager`): машины ИИ в шаре игрока (подписаны на радио) и сообщения окну (`SM_SOUND_MESSAGE`:
    /// группировка, вид, имя реплики).
    radio_near: Vec<bool>,
    pub radio: Vec<(i32, u8, String)>,
    fight_sent: u8,
    /// Скорость свободной камеры, м/с (`camSpeed` из `config.cfg`; консоль меняет её на ходу).
    pub fly_speed: f32,
    /// Радиус шара камеры следования (`camcolradius` из `config.cfg`, по умолчанию 2): ближе к преграде, чем его
    /// пускает шар, и ниже `радиус + 0,1` над водой камера не встаёт (`CMiracle3d::CollideCamera`).
    camera_radius: f32,
    pub orbit_yaw: f32,
    pub orbit_pitch: f32,
    mouse_turn: crate::camera::MouseTurn,
    /// Режим камеры (`m_player.m_cameraMode`): за машиной, с бампера, свободная; у бамперной —
    /// место и поворот, догоняющие машину; у свободной — место, поворот и куда её ведут стрелки
    /// (`m_flyCamMove`, в осях взгляда).
    pub camera_mode: CameraMode,
    bumper: Option<(Vec3, Quat)>,
    fly: (Vec3, f32, f32),
    pub fly_move: Vec3,
    /// Текущая дистанция и та, к которой она идёт.
    rho: f32,
    desired: f32,
    /// Пока экран темнеет перед другой картой, машина игрока неуязвима (`setGodMode` в
    /// `ObjContainer::PassToMap`); сколько секунд он темнеет (`fadingTimeBeforeNextMap`).
    god: bool,
    fade_before_map: f32,
}

/// Вопрос новой игры об интерактивной помощи (`tr_Tutotial_Start` на `r1m1`).
const TUTORIAL_QUESTION: i32 = 90000;

/// Переезд в новый бой (`PassageData` и всё, что сервер при связанной карте не перечитывает): скрипты
/// (Lua, квесты, журнал, отношения, посещённые карты), объекты игрока, куда и с каким курсом его
/// поставить.
pub struct Carry {
    pub script: Script,
    pub net_players: Option<crate::netsave::PlayerStates>,
    pub passed: Option<world::Passed>,
    pub passage: crate::script::Passage,
    /// Карта, на которой игрок уже был: её сцена — записанная при отъезде (`LoadVisitedMap`, `SAVE_LEVEL`).
    pub revisit: bool,
    /// Дальность камеры: текущая и желаемая (`m_gameCameraRho`, `m_desiredDistance` — поля вида игры, а не карты: переезд
    /// их не сбрасывает). Иначе на r3m2 её задавал Scout сцены (`ScoutAAA`), и приехавший Урал ездил с камерой вплотную (№63).
    pub camera: (f32, f32),
    /// Фары машины игрока (`m_effectActions[1]`): у оригинала машина едет целым объектом и фары с ней, у нас бой на новой
    /// карте собирает её заново — без этого фары гасли при каждом переезде (issue #63).
    pub headlights: bool,
    /// Повреждения частей уезжающих машин (игрок, спутники) по номерам объектов: группы мешей, дым, декали. Часть у
    /// оригинала едет сама с собой (`m_modelParts`, `m_cfgNum`; дым и декали — `PassToAnotherMapData`), у нас машина
    /// собирается на новой карте заново.
    pub groups: HashMap<i32, Vec<SavedGroups>>,
}

/// Повреждения части в сейве и переезде: гнездо, здоровье групп (`MpHealth<i>`), конфигурация, дым, декали,
/// вмятины (`deform.rs`).
pub type SavedGroups = (String, Vec<Option<f32>>, usize, crate::breakage::Jaded, crate::decals::Saved, crate::deform::Dents);

/// Что `SaveVisitedMap` выбрасывает из покидаемой карты. В реестре движка из них живут только банды зон.
const TRANSIENT_CLASSES: &[&str] = &["ParticleSplinter", "VehicleSplinter", "CompositeObj", "JointedObj", "Shell", "Thunderbolt", "EngineOilLocation", "SmokeScreenLocation", "InfectionTeam"];

impl Drive {
    pub fn new(game: &Game, level: &Level, renderer: &mut Renderer, place: Option<[f32; 3]>, outfit: &Outfit) -> Option<Self> {
        let start = level.player.as_ref();
        let observer = start.is_none();
        let (view, yaw, pitch) = level.camera.unwrap_or_else(|| {
            let c = level.terrain.world_size() / 2.0;
            (Vec3::new(c, level.terrain.height(c, c) + 60.0, c), 0.0, -15.0)
        });
        let (start_pos, start_rot) = match place {
            Some([x, z, yaw]) if !observer => (Vec3::new(x, f32::MIN, z), Quat::from_rotation_y(yaw.to_radians())),
            _ => start.map_or((view, Quat::IDENTITY), |s| (s.pos, s.rot)),
        };
        let spec = if let Some(start) = start {
            match vehicle::build_with(game, outfit.vehicle.as_deref().unwrap_or(&start.prototype), &outfit.parts) {
                Ok(spec) => spec,
                Err(e) => {
                    eprintln!("машина игрока: {e:#}");
                    return None;
                }
            }
        } else {
            // При прямой загрузке r3m1/r4m1/r4m2 игрок есть, но машину ему обычно приносит переезд.
            // Пустой слот боя держит положение камеры, пока скрипт не назначит машину.
            vehicle::VehicleSpec { mass_size: Vec3::ONE, ..Default::default() }
        };
        let mut physics = physics::Physics::new(&level.terrain);
        physics.set_gravity(game.gravity());
        physics.impact_min_speed = 1.0_f32.min(game.config_f32("ai_min_hit_velocity", 40.0) / 3.6);
        let solids = physics.add_statics(game, level);
        // Ломаемые объекты, севшие на землю при постановке, — модель туда же.
        for &i in &physics.grounded {
            if let Some(m) = physics.breakable_place(i) {
                let p = &level.placements[i];
                renderer.set_placement(i, Mat4::from_scale_rotation_translation(p.scale, p.rot, m.w_axis.truncate()));
            }
        }
        // Сцена хранит высоту машины приблизительно; ставим её над землёй, дальше сядет сама.
        let grounded = |pos: Vec3| Vec3::new(pos.x, pos.y.max(level.terrain.height(pos.x, pos.z) + 1.2), pos.z);
        let mut player = Unit::new(game, renderer, &mut physics, &spec, grounded(start_pos), start_rot, start.map_or(-1, |s| s.belong));
        if let Some(start) = start {
            player.set_headlights(start.headlights);
            player.load_anims(&start.anims);
            player.load_groups(game, renderer, &start.groups);
            player.reshape_hull(&mut physics);
            // Ход из сейва (`LoadRuntimeValues`): машина едет дальше, как ехала.
            if let Some(m) = start.motion.as_ref().filter(|_| place.is_none()) {
                physics.set_saved_motion(&mut player.car, m);
            }
        } else {
            player.dead = true;
            player.gone = true;
            player.hidden = true;
            player.car.dead = true;
            physics.disable_car(&player.car);
        }
        let mut others = Vec::new();
        for other in &level.vehicles {
            // Части из сцены (сейв: что выдал генератор), здоровье — из сейва.
            match vehicle::build_with(game, &other.prototype, &other.parts) {
                Ok(spec) => {
                    let mut unit = Unit::new(game, renderer, &mut physics, &spec, grounded(other.pos), other.rot, other.belong);
                    unit.apply_saved(game, renderer, &mut physics, other);
                    if let Some(m) = &other.motion {
                        physics.set_saved_motion(&mut unit.car, m);
                    }
                    others.push(unit);
                }
                Err(e) => eprintln!("машина {}: {e:#}", other.prototype),
            }
        }
        // Обломки машин из сейва (`vehicleSplinter`, №338).
        let loose_debris: Vec<LooseDebris> = level.debris.iter().map(|d| LooseDebris::spawn(game, renderer, &mut physics, d)).collect();
        // Прицеп встаёт за машиной игрока и цепляется к ней (`Vehicle::AttachTrailer`).
        if let (Some(name), Some(start)) = (&outfit.trailer, start) {
            match vehicle::build(game, name) {
                Ok(trailer) => {
                    let mut unit = Unit::new(game, renderer, &mut physics, &trailer, grounded(start_pos) - start_rot * Vec3::Z * 10.0, start_rot, start.belong);
                    let on_tractor = spec.hitch_basket.or(spec.hitch_chassis).unwrap_or(Vec3::new(0.0, 1.0, -spec.size().z * 0.5));
                    let on_trailer = trailer.hitch_chassis.unwrap_or(Vec3::new(0.0, 1.0, trailer.size().z * 0.5));
                    physics.attach_trailer(&player.car, &mut unit.car, on_tractor, on_trailer, true);
                    println!("прицеп {name}: сцепка на тягаче {on_tractor:.2}, на прицепе {on_trailer:.2}");
                    others.push(unit);
                }
                Err(e) => eprintln!("прицеп {name}: {e:#}"),
            }
        }
        let turrets = level
            .targets
            .iter()
            .enumerate()
            .filter_map(|(target, t)| Turret::new(target, t))
            .collect();
        let static_obstacles = pilot::load_static(&level.dir.join(level.keys.get("STATICOBSTACLES").map_or("static_obstacles.xml", |s| s.trim())));
        println!("твёрдых тел обстановки: {solids}, чужих машин: {}, препятствий для ИИ: {}", others.len(), static_obstacles.len());
        if !observer {
            println!(
                "машина {}: частей {}, колёс {}, масса {:.0}, предел {:.0} км/ч",
                spec.prototype,
                spec.parts.len(),
                spec.wheels.len(),
                spec.mass,
                spec.max_speed
            );
        }
        for g in &spec.guns {
            println!(
                "  орудие {}: сектор {:.0}..{:.0}°, подъём {:.0}..{:.0}°, дул {}, урон {:.0}, темп {:.0}/мин, обойма {}",
                spec.parts[g.base].prototype,
                g.left_stop.to_degrees(),
                g.right_stop.to_degrees(),
                g.low_stop.to_degrees(),
                g.high_stop.to_degrees(),
                g.muzzles.len(),
                g.damage * g.pellets as f32,
                g.firing_rate,
                g.charge_size
            );
        }
        // Сначала камера смотрит вдоль машины, чуть сверху.
        let forward = start_rot * Vec3::Z;
        let distance = CAMERA_DISTANCE.min(spec.camera_max_dist);
        Some(Self {
            physics,
            player,
            others,
            ghosts: Vec::new(),
            net: None,
            net_places: Default::default(),
            net_players: None,
            talk_stop: false,
            turrets,
            arms: Vec::new(),
            platforms: Vec::new(),
            arm_loads: Vec::new(),
            composites: Vec::new(),
            loose_debris,
            ragdolls: Vec::new(),
            pending_ragdolls: Vec::new(),
            breaks: Vec::new(),
            scripted_breakables: HashMap::new(),
            scripted_breaks: Vec::new(),
            pending_groups: HashMap::new(),
            broken_wires: HashSet::new(),
            rope_links: HashMap::new(),
            target_health: level.targets.iter().map(|t| t.max_health).collect(),
            turret_wrecks: HashMap::new(),
            pending_turret_deaths: Vec::new(),
            net_keys: netkeys::NetKeys::new(level),
            kills: Vec::new(),
            projectiles: Vec::new(),
            waves: Vec::new(),
            shake_events: Vec::new(),
            chests: Vec::new(),
            spare: HashMap::new(),
            retired: Vec::new(),
            chest_model: game.prototype_model(CHEST_PROTOTYPE).filter(|m| game.model_file(m).is_some()).map(str::to_ascii_lowercase),
            static_obstacles,
            prof: [0.0; PROF_PARTS],
            sync_prof: [0.0; SYNC_PARTS],
            ai_prof: [0.0; AI_PARTS],
            unit_sync_prof: [0.0; 5],
            zones: Vec::new(),
            zone_props: zones::Props::load(&game.root.join("data/gamedata/globalproperties.xml")),
            catalog: None,
            refits: HashMap::new(),
            zone_seq: 0,
            camera_pos: Vec3::ZERO,
            zone_waves: 0,
            weather: None,
            sky_dome_base: {
                let divider = level.keys.get("SKYDOMEDIVIDER").and_then(|v| v.trim().parse::<f32>().ok()).filter(|d| *d > 0.0).unwrap_or(8.0);
                crate::level::sky_dome_width(level.terrain.n as f32 / 16.0) / divider
            },
            turret_ids: Vec::new(),
            hidden_placements: Vec::new(),
            gun_names: Vec::new(),
            met_prev: [None; 3],
            gate_handles: HashMap::new(),
            gate_colliders: HashMap::new(),
            breakable_objects: level.placements.iter().enumerate().filter(|(_, p)| p.breakable.is_some() && !p.object.is_empty()).map(|(i, p)| (i, p.object.clone())).collect(),
            turret_of: HashMap::new(),
            wanderers: Vec::new(),
            wander_teams: HashMap::new(),
            wander_gens: HashMap::new(),
            wander_inside: HashSet::new(),
            wander_pending: HashMap::new(),
            convoy_pending: HashMap::new(),
            moveout: crate::formats::xml::load(&game.root.join("data/gamedata/globalproperties.xml"))
                .ok()
                .and_then(|d| d.child("Caravans").and_then(|c| c.attr_f32("DistanceFromPlayerToMoveout")))
                .unwrap_or(300.0),
            relations: std::rc::Rc::new(std::cell::RefCell::new(game.relations().clone())),
            clock: 0.0,
            unstuck_hop_at: f64::NEG_INFINITY,
            under_fire: Vec::new(),
            fight_state: FIGHT_NONE,
            fight_prev: FIGHT_NONE,
            no_battle: 0.0,
            fight_events: Vec::new(),
            effects: Vec::new(),
            effects_spawned: 0,
            script_effects: Vec::new(),
            splinters: Vec::new(),
            collect_effects: false,
            horn_held: false,
            turn_to_wheels: false,
            paused: false,
            unstuck: false,
            recharge_sound: false,
            dead_names: Vec::new(),
            deferred: Vec::new(),
            pending_body: HashMap::new(),
            radio_near: Vec::new(),
            radio: Vec::new(),
            fight_sent: FIGHT_NONE,
            ai_shots: 0,
            chest_radius: game.prototype_f32(CHEST_PROTOTYPE, "IntersectionRadius").unwrap_or(0.0),
            nearby_chests: 0,
            camera_mode: if observer { CameraMode::Fly } else { CameraMode::Follow },
            bumper: None,
            fly: if observer { (view, yaw, pitch) } else { (Vec3::ZERO, 0.0, 0.0) },
            fly_move: Vec3::ZERO,
            towns: Vec::new(),
            near_town: None,
            town_ride: None,
            exit_shield: 0.0,
            net_exit_end: None,
            in_town: None,
            ext_paths: HashMap::new(),
            path_index: 0,
            custom: Default::default(),
            throttles: HashMap::new(),
            steers: HashMap::new(),
            held: physics::Input::default(),
            cine_owned: false,
            skip_intro: None,
            first_frame: true,
            placed_models: HashMap::new(),
            placed_solids: HashMap::new(),
            placed_at: HashMap::new(),
            moving_solids: HashMap::new(),
            placed_moves: HashSet::new(),
            walker_bodies: HashMap::new(),
            walker_colliders: HashMap::new(),
            dummy_anims: Vec::new(),
            unplaced: Vec::new(),
            camera_up: Vec3::Y,
            camera_zoom: 1.0,
            town_entered: false,
            target_obstacles: level.targets.iter().map(|t| (t.pos, t.intersection)).collect(),
            settlements: Vec::new(),
            aim: grounded(start_pos) + forward * 300.0,
            look_from: grounded(start_pos),
            look_dir: forward,
            seen: None,
            info: None,
            interface_shown: std::cell::Cell::new(true),
            info_timer: 0.0,
            seen_for: 0.0,
            locked: None,
            input: crate::sim::PlayerInput::default(),
            tracers: Vec::new(),
            tracer_fx: Vec::new(),
            bolts: Vec::new(),
            smoke: Vec::new(),
            smoked: Vec::new(),
            smoked_turrets: Vec::new(),
            traps: Vec::new(),
            quiet_effects: Vec::new(),
            splashes: HashMap::new(),
            puddles: crate::puddles::Field::new(game, level),
            placed_nodes: HashMap::new(),
            script_nodes: nodes::Nodes::default(),
            placed_lamps: HashMap::new(),
            lamps_out: Vec::new(),
            day_cycle: true,
            day_smooth: false,
            day_mode: None,
            smooth_drawn: None,
            smooth_posted: None,
            weather_change: false,
            weather_prepared: false,
            deform: crate::deform::POWER_DEFAULT as f32 / 100.0,
            fov: game.config_f32("fov", 90.0),
            cine_fov: game.config_f32("fov", 90.0),
            coop_teleport: true,
            coop_triggers: true,
            node_moves: Vec::new(),
            splash_free: Vec::new(),
            dust: Default::default(),
            traces: Default::default(),
            rain_nodes: Vec::new(),
            rain_sound: None,
            rain_for: None,
            trace_step: 0,
            wheel_hit_timer: HashMap::new(),
            seed: 0x2545_f491,
            shots: 0,
            hits: 0,
            destroyed: [0; 3],
            enemy_shots: 0,
            shots_by: HashMap::new(),
            enemy_hits: 0,
            hit_kinds: [0; 4],
            crash_damage: 0.0,
            water_damage: 0.0,
            wave_count: 0,
            game_over: false,
            dead_call: None,
            player_hits: Vec::new(),
            player_hits_total: 0,
            post_asks: Vec::new(),
            script: None,
            entities: Vec::new(),
            deaths: Vec::new(),
            inside: HashSet::new(),
            spawn: Vec::new(),
            drop_velocity: HashMap::new(),
            pick_ups: Vec::new(),
            outfit_parts: outfit.parts.clone(),
            replace_outfit: outfit.vehicle.is_some(),
            drone_paths: HashMap::new(),
            placed: 0,
            spawned_cars: 0,
            orbit_yaw: forward.x.atan2(forward.z).to_degrees(),
            orbit_pitch: -12.0,
            mouse_turn: crate::camera::MouseTurn::default(),
            rho: distance,
            desired: distance,
            god: false,
            fade_before_map: game.config_f32("fadingTimeBeforeNextMap", 2.0),
            fly_speed: game.config_f32("camSpeed", 200.0),
            camera_radius: game.config_f32("camcolradius", 2.0),
        })
    }

    fn unit(&self, who: Who) -> Option<&Unit> {
        match who {
            Who::Player => Some(&self.player),
            Who::Other(i) => self.others.get(i),
            Who::Turret(_) => None,
        }
    }

    fn unit_mut(&mut self, who: Who) -> Option<&mut Unit> {
        match who {
            Who::Player => Some(&mut self.player),
            Who::Other(i) => self.others.get_mut(i),
            Who::Turret(_) => None,
        }
    }

    /// Чья это часть корпуса: машина и номер части.
    /// Колесо — урон по шасси (у оригинала `Wheel` не часть машины, и урон по нему пропадал; решение пользователя
    /// 25.10.2026: по колёсам и шасси проходит любой урон).
    fn owner_of(&self, collider: physics::ColliderHandle) -> Option<(Who, usize)> {
        let wheel = self.physics.wheel_owner(collider);
        let body = wheel.or_else(|| self.physics.collider_body(collider))?;
        let (who, car) = if self.player.car.body() == body {
            (Who::Player, &self.player.car)
        } else {
            let (i, unit) = self.others.iter().enumerate().find(|(_, u)| u.car.body() == body)?;
            (Who::Other(i), &unit.car)
        };
        let part = if wheel.is_some() { 0 } else { car.part_of(collider)? };
        Some((who, part))
    }

    fn belong(&self, who: Who, level: &Level) -> i32 {
        match who {
            Who::Turret(t) => level.targets[t].belong,
            _ => self.unit(who).map_or(-1, |u| u.belong),
        }
    }

    fn alive(&self, who: Who) -> bool {
        match who {
            Who::Turret(t) => self.target_health[t] > 0.0,
            _ => self.unit(who).is_some_and(|u| !u.dead && !u.hidden),
        }
    }

    /// Скорость и момент машин по просьбам скриптов (`World::speeds`): предел (`Vehicle::GetMaxSpeed` — кабина под
    /// `LimitMaxSpeed`), момент (`GetMaxTorque` — навязанный или кабины), крейсерская (`m_cruisingSpeed`: заданная, иначе
    /// предел, у машины команды — не больше 50 км/ч). Действующие числа уходят скриптам (`World::speed_now`).
    fn apply_speeds(&mut self) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let mut sh = shared.borrow_mut();
        let mut now = HashMap::new();
        for n in 0..self.entities.len() {
            let Some(id) = self.entities[n] else { continue };
            let sp = sh.world.speeds.get(&id).copied().unwrap_or_default();
            let team = sh.team_of(id).is_some();
            let u = if n == 0 { &mut self.player } else if let Some(u) = self.others.get_mut(n - 1) { u } else { continue };
            let cabin = sp.cabin_speed.unwrap_or(u.base_speed);
            let max = sp.limit.map_or(cabin, |l| l.min(cabin));
            let torque = sp.cabin_torque.unwrap_or(u.base_torque);
            u.max_speed = max;
            u.car.set_top_speed(max);
            u.car.set_max_torque(torque);
            u.car.forced_torque = sp.forced_torque;
            u.cruising = sp.cruising.map_or_else(|| if team { max.min(13.888_889) } else { max }, |speed| speed.clamp(0.0, max));
            // Машина игрока без топлива ползёт (`m_maxSpeedWithNoFuel`) — если предел не снят ограничением.
            let shown = if n == 0 && sp.limit.is_none() && u.car.fuel <= 0.0 && u.car.max_fuel() > 0.0 { max.min(physics::NO_FUEL_SPEED) } else { max };
            now.insert(id, (shown, u.cruising, sp.forced_torque.unwrap_or(torque)));
        }
        sh.world.speed_now = now;
    }

    /// Тело любого PhysicObj: машина, пустышка/пешеход или сорванный ломаемый объект.
    fn script_body(&self, id: i32) -> Option<physics::RigidBodyHandle> {
        if let Some(body) = self.who_of(id).and_then(|who| self.unit(who)).map(|u| u.car.body()) { return Some(body) }
        self.moving_solids.get(&id).or_else(|| self.walker_bodies.get(&id)).copied().or_else(|| {
            let name = self.script.as_ref()?.shared.borrow().world.get(id)?.name.clone();
            self.breakable_objects.iter().find(|(_, n)| **n == name).and_then(|(&p, _)| self.physics.breakable_body(p))
        })
    }

    /// Машины замерших команд прячутся, оттаявших — возвращаются (`Team::SetTeamFrozen` → `ShowVehicle`).
    fn sync_frozen(&mut self) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let sh = shared.borrow();
        // Сеть: у гостя противники — хоста (`ghosts.rs`), свои машины ИИ спрятаны.
        let guest = self.net.as_ref().is_some_and(|n| !n.host);
        // Свой прицеп гостя — его, а не машина ИИ: не прячется (№344, #123: купленный прицеп не появлялся).
        let own_trailer = if guest { self.own_trailer() } else { None };
        // И машина, из которой гость пересел (`left_vehicles`, №346: мод даёт минуту забрать из неё груз) — видна ему.
        for i in 0..self.others.len() {
            if self.others[i].remote {
                continue;
            }
            let left = guest && self.entity_of(Who::Other(i)).is_some_and(|id| sh.world.left_vehicles.contains(&id));
            let frozen = (guest && own_trailer != Some(i) && !left) || self.entity_of(Who::Other(i)).and_then(|id| sh.team_of(id)).is_some_and(|t| sh.world.frozen_teams.contains(&t));
            let u = &mut self.others[i];
            if u.dead { continue }
            let invisible = self.entities.get(i + 1).copied().flatten().is_some_and(|id| sh.world.invisible.contains(&id));
            let visibility_changed = u.script_hidden != invisible;
            u.script_hidden = invisible;
            if visibility_changed && invisible {
                u.guns.iter_mut().for_each(|g| g.volley_targets.clear());
            }
            u.hidden = frozen || invisible;
            if u.frozen != frozen {
                u.frozen = frozen;
                if frozen { self.physics.disable_car(&u.car); } else { self.physics.enable_car(&u.car); }
                if !frozen && invisible { self.physics.set_car_solid(&u.car, false); }
            } else if visibility_changed && !frozen {
                self.physics.set_car_solid(&u.car, !invisible);
            }
        }
    }

    /// Середина цели в мире.
    fn center(&self, who: Who, level: &Level) -> Vec3 {
        match who {
            Who::Turret(t) => level.targets[t].pos + Vec3::Y,
            _ => self.unit(who).map_or(Vec3::ZERO, |u| self.physics.car_transform(&u.car).transform_point3(Vec3::Y * u.size.y * 0.5)),
        }
    }

    /// Живые враги не дальше `radius`, ближние первыми (`GetEnemiesInNeighborhood`): машины и турели.
    fn enemies_near(&self, of: Who, radius: f32, level: &Level) -> Vec<Who> {
        let (mine, from) = (self.belong(of, level), self.center(of, level));
        let all = std::iter::once(Who::Player).chain((0..self.others.len()).map(Who::Other)).chain(self.turrets.iter().map(|t| Who::Turret(t.target)));
        let mut found: Vec<(f32, Who)> = all
            .filter(|&w| w != of && self.alive(w) && self.tolerance(mine, self.belong(w, level)) <= game::ENEMY)
            .map(|w| (self.center(w, level).distance(from), w))
            .filter(|(d, _)| *d < radius)
            .collect();
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found.into_iter().map(|(_, w)| w).collect()
    }

    /// Путь снаряда стрелка `who`: его собственный корпус и расстановки не в счёт.
    fn ray(&self, who: Who, from: Vec3, dir: Vec3, max: f32) -> Option<(f32, physics::Hit)> {
        match who {
            Who::Turret(t) => {
                let own = self.turrets.iter().find(|x| x.target == t).map_or(&[][..], |x| &x.own[..]);
                self.physics.bullet_ray(None, own, from, dir, max)
            }
            _ => self.physics.bullet_ray(self.unit(who).map(|u| &u.car), &[], from, dir, max),
        }
    }

    /// Урон машине (`Vehicle::InflictDamage`): по своим и союзникам он не идёт, если удар не
    /// «бьёт всех» (`friends`); по игроку снаряды и волны бьют с коэффициентом сложности, таран
    /// игрока по чужим — со своим.
    #[allow(clippy::too_many_arguments)]
    fn hurt_unit(&mut self, game: &Game, level: &Level, victim: Who, part: usize, raw: f32, kind: usize, attacker: Option<Who>, agent: Agent, friends: bool, hit: Option<HitAt>) -> f32 {
        // На пути въезда машина игрока неуязвима (`setGodMode(true)` в `SendVehicleIn`), и пока
        // экран темнеет перед другой картой. На выезде — тоже и ещё `EXIT_SHIELD` после него: у оригинала
        // `SendVehicleOff` неуязвимости не даёт, и тяжёлая машина (Белаз из Сели) разбивалась в проезде (решение
        // пользователя 27.10.2026).
        if victim == Who::Player && (self.god || self.town_ride.is_some() || self.exit_shield > 0.0 || self.net.as_ref().is_some_and(|r| r.host_dead)) {
            return 0.0;
        }
        // Сеть: пока игрок в городе, мир идёт, а его машина у ворот неуязвима (`MULTYPLAYER-TODO.md`, «Синхронизация
        // мира»; в одиночной игре город держит мир, и урона нет сам собой).
        if victim == Who::Player && self.in_town.is_some() && self.net.is_some() {
            return 0.0;
        }
        if let (false, Some(a)) = (friends, attacker) {
            if self.relations.borrow().value(self.belong(a, level), self.belong(victim, level)) >= 3.0 {
                return 0.0;
            }
        }
        if agent == Agent::Wave && self.player_wave_spares(attacker, self.belong(victim, level)) {
            return 0.0;
        }
        if !self.net_hurt(victim, part, raw, kind, attacker, agent, hit) {
            return 0.0;
        }
        // Машина скриптов без урона (`Vehicle::InflictDamage`: при `m_bGodMode` — сразу выход) и бессмертная
        // (здоровье до нуля, но не гибнет — `_EvaluateToDead` не зовётся).
        let (god, immortal) = match (self.entity_of(victim), self.script.as_ref()) {
            (Some(id), Some(s)) => {
                let w = &s.shared.borrow().world;
                (w.god.contains(&id), w.immortal.contains(&id))
            }
            _ => (false, false),
        };
        if god {
            return 0.0;
        }
        if let Some(i) = Some(victim).and_then(|v| if let Who::Other(i) = v { Some(i) } else { None }).filter(|&i| self.others[i].boss.is_some()) {
            return self.hurt_boss(i, part, raw, kind, hit);
        }
        if let Some(i) = Some(victim).and_then(|v| if let Who::Other(i) = v { Some(i) } else { None }).filter(|&i| self.others[i].ufo.is_some()) {
            return self.hurt_ufo(i, part, raw, kind, hit);
        }
        let coeff = match (victim, agent) {
            (Who::Player, Agent::Shell | Agent::Wave) => game.difficulty.coeffs().enemy_weapon_coeff,
            (Who::Other(_), Agent::Ram) if attacker == Some(Who::Player) => game.config_f32("ai_enemies_ramming_damage_coeff", 1.0),
            _ => 1.0,
        };
        // Попадание с известным стрелком поднимает команду жертвы (`GE_UNDER_ATTACK`).
        if let (Who::Other(_), Some(a), Agent::Shell | Agent::Wave) = (victim, attacker, agent) {
            self.under_fire.push((victim, a));
        }
        let Some(unit) = self.unit_mut(victim) else { return 0.0 };
        let before = unit.health;
        let mut died = unit.inflict(part, raw, kind, coeff, hit);
        if immortal && died {
            unit.health = 0.0;
            died = false;
        }
        let lost = before - unit.health;
        let share = lost / unit.max_health.max(1.0);
        let victim_belong = unit.belong;
        // `RadioManager::_OnUnderAttack` (`GE_UNDER_ATTACK` — при отношении стрелка не выше 2): игрок ударил нейтральную машину
        // рядом — «neutral_player_hit_me».
        if let (Who::Other(i), Some(Who::Player)) = (victim, attacker) {
            let vb = self.belong(victim, level);
            if self.near_radio(i) && vb != self.player.belong && self.relations.borrow().value(self.player.belong, vb) <= 2.0 && self.tolerance(self.player.belong, vb) > game::ENEMY {
                self.radio_msg(crate::radio::RM_UNDER_ATTACK, vb, "neutral_player_hit_me");
            }
        }
        // `Chassis::_OnHealthChange`: удар врага по машине игрока — `GE_UNDER_ATTACK` (бой для музыки).
        if let (Who::Player, Some(a)) = (victim, attacker) {
            if a != Who::Player && self.relations.borrow().value(self.belong(a, level), victim_belong) <= 2.0 && self.fight_state < FIGHT_BATTLE {
                self.fight_state = FIGHT_BATTLE;
            }
        }
        if victim == Who::Player && lost > 0.0 {
            let from = attacker.map(|a| self.center(a, level));
            let seq = self.player_hits.last().map_or(self.player_hits_total, |h| h.seq + 1);
            self.player_hits_total = seq + 1;
            self.player_hits.push(PlayerHit { seq, ms: self.clock_ms(), from, kind, damage: lost });
        }
        // Урон от игрока портит отношение группировки жертвы к нему (`Chassis::_OnHealth…`).
        if let Some(me) = self.credit_belong(attacker).filter(|&me| victim != Who::Player && self.tolerance(victim_belong, me) != game::OWN && lost > 0.0) {
            let victim_id = self.entity_of(victim);
            self.lose_reputation(victim_belong, share, victim_id, me);
        }
        if died {
            self.kill_unit(game, victim, attacker);
        }
        lost
    }

    /// `EncyclopaediaWnd::OnNewFrameForce`: машина в окне сведений о цели, на захвате и захваченная — с
    /// частями и группировкой, когда меняется.
    fn met_targets(&mut self) {
        let Some(script) = self.script.as_ref() else { return };
        let now = [self.info, self.seen, self.locked];
        for (i, who) in now.into_iter().enumerate() {
            if who == self.met_prev[i] {
                continue;
            }
            self.met_prev[i] = who;
            let Some(w @ Who::Other(_)) = who.filter(|&w| self.alive(w)) else { continue };
            let (Some(u), Some(id)) = (self.unit(w), self.entity_of(w)) else { continue };
            let mut sh = script.shared.borrow_mut();
            let Some(e) = sh.world.get(id) else { continue };
            let (proto, belong) = (e.prototype.clone(), e.belong);
            let mut seen = HashSet::new();
            let parts: Vec<(String, String)> = u.parts.iter().filter(|p| p.attached() && !p.slot.is_empty() && !p.prototype.is_empty() && seen.insert(p.slot.clone())).map(|p| (p.slot.clone(), p.slot_prototype().to_string())).collect();
            let sh = &mut *sh;
            let cat = sh.world.items.clone();
            sh.journal.enc_add_vehicle(&cat, &proto, &parts, belong);
        }
    }

    /// Игрока ранило орудие (`SM_PLAYER_VEHICLE_DAMAGED` → `OnPlayerVehicleDamaged`): его прототип — в энциклопедию.
    fn met_gun(&self, gun: Option<usize>) {
        let (Some(script), Some(name)) = (self.script.as_ref(), gun.and_then(|g| self.gun_names.get(g))) else { return };
        script.shared.borrow_mut().world.met_protos.push(name.clone());
    }

    /// Гибель машины: взрывная волна, ящик с грузом и уцелевшими орудиями, разлёт частей.
    fn kill_unit(&mut self, game: &Game, victim: Who, killer: Option<Who>) {
        if matches!(victim, Who::Turret(_)) {
            return;
        }
        // `_EvaluateToDead`: убитая игроком машина идёт в статистику карты — до ящика.
        if let (Some(script), Who::Player) = (self.script.as_ref(), victim) {
            let mut sh = script.shared.borrow_mut();
            let level = sh.world.level_name.clone();
            sh.world.stats.add_int(crate::stats::DEATH_COUNTER, &level, 1);
        }
        if let (Some(Who::Player), Some(script)) = (killer, self.script.as_ref()) {
            if victim != Who::Player {
                let belong = self.unit(victim).map_or(-1, |u| u.belong);
                let mut sh = script.shared.borrow_mut();
                let level = sh.world.level_name.clone();
                sh.world.stats.add_int(crate::stats::VEHICLE_KILLED, &level, 1);
                // `DynamicQuestManager::ConsiderPlayerKill`: охоты считают убитых врагов.
                sh.world.dynamic.kills.push(belong);
            }
        }
        if std::env::var("EXM_DEBUG_NET").is_ok() && self.net.is_some() {
            println!("сеть: гибель {victim:?}, убийца {killer:?}");
        }
        self.net_credit(victim, killer);
        if let Some(script) = self.script.as_ref() {
            let mut sh = script.shared.borrow_mut();
            // Погибшая машина теряет роль и выходит из боя (`~VehicleRole` → `ATTACK_IDLE`): иначе её
            // команда ждала бы её в атаке вечно.
            if let Some(id) = self.entity_of(victim) {
                sh.roles.remove(&id);
                if sh.fighters.contains_key(&id) {
                    combat::set_attacking(&mut sh, id, false);
                }
                // Команда отпускает погибшую машину и пересматривает бой (`Team::_OnObjectDie`: `RemoveChild`).
                if let Some(team) = sh.team_of(id) {
                    sh.world.entities[team as usize].children.retain(|&c| c != id);
                    sh.world.entities[id as usize].parent = None;
                    sh.team_state(team).need_adjust = true;
                    // Опустевшая команда с `RemoveWhenChildrenDead` (по умолчанию да) исчезает — `GE_OBJECT_DIE`
                    // команды для триггеров (засада r1m1: `trFirstDie` по команде `FirstB`).
                    let t = &sh.world.entities[team as usize];
                    let empty = !t.children.iter().any(|&c| sh.world.get(c).is_some_and(|e| e.alive && matches!(e.kind, crate::world::Kind::Vehicle(_))));
                    let remove = sh.world.src.get(&team).and_then(|e| e.attr("RemoveWhenChildrenDead")).or_else(|| game.prototype_attr(&t.prototype, "RemoveWhenChildrenDead")).is_none_or(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "0"));
                    if empty && remove {
                        let name = t.name.clone();
                        sh.world.entities[team as usize].alive = false;
                        // `Team::_TeamUpdate` → `Remove()`: команда уходит из контейнера, её имя свободно — `getObj`
                        // скрипта отдаёт nil (база безумцев r4m2: `trActivateArmyDie` заводит волну по `getObj(…) == nil`;
                        // погибшая, но найденная команда держала её вечно — софтлок, №165).
                        sh.world.erase(team);
                        if !name.is_empty() {
                            self.dead_names.push(name);
                        }
                    }
                }
            }
            // Вариант эффекта взрыва — `3 * rand() / 0x8000` до ящика: `DestroyEffect<вид урона>`, с вариантом 1 или 2
            // — с цифрой (по умолчанию `ET_PS_VEH_EXP`).
            let variant = 3 * sh.rand.next() / 0x8000;
            drop(sh);
            if let Some(u) = self.unit(victim) {
                let key = ["DestroyEffectPiercing", "DestroyEffectBlast", "DestroyEffectEnergy", "DestroyEffectWater"][u.last_damage.min(WATER)];
                let mut name = game.prototype_attr(&u.prototype, key).unwrap_or("ET_PS_VEH_EXP").trim().to_string();
                if variant > 0 {
                    name += &variant.to_string();
                }
                let at = self.physics.car_transform(&u.car).w_axis.truncate();
                self.effect(&name, at);
            }
        }
        if let Who::Other(i) = victim {
            if self.near_radio(i) {
                self.radio_died(i);
            }
        }
        self.drop_chest(game, victim);
        let mut seed = self.seed;
        let (physics, unit) = match victim {
            Who::Player => (&mut self.physics, &mut self.player),
            Who::Other(i) => (&mut self.physics, &mut self.others[i]),
            Who::Turret(_) => return,
        };
        let chassis = physics.car_transform(&unit.car);
        if let Some(blast) = unit.blast {
            self.waves.push(Wave { at: chassis.w_axis.truncate(), blast, attacker: None, gun: None });
        }
        unit.die(game, physics, &mut seed);
        let gone = unit.gone;
        self.seed = seed;
        self.deaths.push(victim);
        // Разнесённая взрывом машина (`_EvaluateToDead` → `Remove`) уводит и прицеп (`Vehicle::Remove`), №340.
        if gone {
            if let Some(id) = self.entity_of(victim) {
                self.remove_trailer(id);
            }
        }
        match victim {
            Who::Player => {
                self.game_over = true;
                self.dead_call = Some(chassis.w_axis.truncate());
                // `Vehicle::_SetDeadStatus` машины игрока: постэффекты урона гаснут, идёт `Dead`.
                self.post_asks.extend(crate::posteffects::dead());
                println!("машина игрока уничтожена");
            }
            _ => self.destroyed[1] += 1,
        }
    }

    /// Ящик из остова (`Vehicle::_DropChests`): позади машины, подброшен вверх; в него с шансом
    /// `ProbabilityToDropArticlesFromDeadVehicles` (× 0,2, пока игрок на карте никого не убил)
    /// попадает каждый предмет кузова и с шансом `ProbabilityToDropGunsFromDeadVehicles` — каждое
    /// орудие из энциклопедии, потрёпанное до 20–50% прочности. Пустой ящик не остаётся.
    /// Случайности — `rand()` в порядке оригинала: скорость, направление, по одной на предмет, по
    /// одной на каждую часть (по именам гнёзд), по одной на прочность выпавшего орудия.
    fn drop_chest(&mut self, game: &Game, victim: Who) {
        let link = match victim {
            Who::Player => 0,
            Who::Other(i) => i + 1,
            Who::Turret(_) => return,
        };
        let (Some(shared), Some(&Some(entity))) = (self.script.as_ref().map(|s| s.shared.clone()), self.entities.get(link)) else { return };
        if !game.death.drop_chests {
            return;
        }
        let mut sh = shared.borrow_mut();
        let sh = &mut *sh;
        let w = &mut sh.world;
        let rand = &mut sh.rand;
        let chest = w.create(CHEST_PROTOTYPE);
        let speed = rand.next() as f32 * 0.000_152_592_55 + 2.0;
        let dir = deviate_rand(Vec3::Y, PI * 0.5, rand);
        let mut added = false;
        // Груз.
        let kills = w.stats.level_int(crate::stats::VEHICLE_KILLED, &w.level_name) as f32;
        let factor = if kills > 0.0 { kills.clamp(0.2, 1.0) } else { 0.2 };
        let cargo: Vec<i32> = w.repos.get(&entity).map_or(Vec::new(), |r| r.items.iter().map(|it| it.obj).collect());
        for obj in cargo {
            if game.death.drop_article_probability * factor > rand.unit() * 0.99 {
                w.repo_take(entity, obj);
                added |= w.repo_add_object(chest, obj);
            }
        }
        // Орудия.
        let unit = match victim {
            Who::Player => &mut self.player,
            Who::Other(i) => &mut self.others[i],
            Who::Turret(_) => return,
        };
        let mut order: Vec<usize> = (0..unit.parts.len()).filter(|&i| !unit.parts[i].slot.is_empty() && unit.parts[i].attached()).collect();
        order.sort_by(|&a, &b| unit.parts[a].slot.cmp(&unit.parts[b].slot));
        let chosen: Vec<usize> = order.into_iter().filter(|&i| game.death.drop_gun_probability > rand.unit() * 0.99 && unit.parts[i].droppable).collect();
        let chassis = self.physics.car_transform(&unit.car);
        for &i in &chosen {
            // `chest->AddChild(part)`: в ящик уходит сама часть из реестра — с аффиксами; раньше заводилась новая по
            // прототипу, и аффиксы выпавшего орудия пропадали. Части нет в реестре (машина прогона) — новая.
            let gun = w.take_dead_part(entity, &unit.parts[i].slot).unwrap_or_else(|| w.create(&unit.parts[i].prototype));
            added |= w.repo_add_object(chest, gun);
            // Наибольшая — части после снятия с машины (`m_durability.maxValue()` после `SetPartByName`): уже без правок
            // гаджетов остова (№348); у боя она с ними.
            let max = w.get(gun).and_then(|e| e.health).map(|h| h.1).filter(|&m| m > 0.0).unwrap_or(unit.parts[i].max_durability);
            let left = (rand.unit() * 0.3 + 0.2) * max;
            if let Some(e) = w.get_mut(gun) {
                e.health = Some((left, max));
            }
        }
        let mut seed = self.seed;
        for &i in &chosen {
            unit.shed(&mut self.physics, i, None, chassis, &mut seed);
        }
        self.seed = seed;
        if !added {
            w.remove(chest);
            return;
        }
        let back = chassis.transform_vector3(Vec3::Z) * (unit.size.z * 0.6 + 1.0);
        let at = chassis.w_axis.truncate() - back + Vec3::Y * CHEST_HALF.y * 2.0;
        if let Some(e) = w.get_mut(chest) {
            e.pos = at;
        }
        let life = game.prototype_f32(CHEST_PROTOTYPE, "LifeTime").filter(|&l| l > 0.0);
        let body = self.physics.spawn_debris(Mat4::from_translation(at), Vec3::ZERO, CHEST_HALF, dir * speed, Vec3::ZERO, 15.0);
        self.chests.push(Chest { entity: chest, body, handle: None, life, gone: false });
    }

    /// Поставить в мир ящик-объект (ящики сцены, ящик с тем, что не влезло в машину): на землю.
    fn add_chest(&mut self, game: &Game, level: &Level, entity: i32, prototype: &str, pos: Vec3, saved: Option<f32>) {
        let ground = level.terrain.height(pos.x, pos.z);
        let at = Vec3::new(pos.x, pos.y.max(ground) + CHEST_HALF.y, pos.z);
        // Остаток жизни из сейва (`Chest::LoadRuntimeValues`: `ChestLifeTime`), иначе полный срок прототипа.
        let life = game.prototype_f32(prototype, "LifeTime").filter(|&l| l > 0.0).map(|l| saved.unwrap_or(l));
        let body = self.physics.spawn_debris(Mat4::from_translation(at), Vec3::ZERO, CHEST_HALF, Vec3::ZERO, Vec3::ZERO, 15.0);
        self.chests.push(Chest { entity, body, handle: None, life, gone: false });
    }

    /// Груз машин для итога прогона: имя машины и прототипы предметов в её кузове (только непустые).
    pub fn cargo(&self) -> Vec<(String, Vec<String>)> {
        let Some(script) = self.script.as_ref() else { return Vec::new() };
        let sh = script.shared.borrow();
        let mut out = Vec::new();
        for id in self.entities.iter().flatten() {
            let Some(r) = sh.world.repos.get(id).filter(|r| !r.items.is_empty()) else { continue };
            let name = sh.world.get(*id).map_or(String::new(), |e| format!("{} {}", e.prototype, e.name));
            out.push((name, r.items.iter().filter_map(|it| sh.world.get(it.obj)).map(|e| e.prototype.clone()).collect()));
        }
        out
    }

    /// Локация въезда города (`Town::_OnObjectEntersLocation` с типом 1): машина игрока въехала —
    /// подсказка «Нажмите гудок…» (город свой и открыт), «закрыт» или «вражеский»; значок «рядом
    /// город» — пока она там и город её пускает.
    fn update_towns(&mut self) {
        if self.in_town.is_some() || self.town_ride.is_some() || self.player.dead {
            return;
        }
        let Some(script) = self.script.as_ref() else { return };
        // Ворота — как их поставили скрипты (`SetOpenGateToPlayer`).
        {
            let sh = script.shared.borrow();
            for t in &mut self.towns {
                t.open_gate = !sh.world.closed_gates.contains(&t.entity);
                // `Town::SetRuined` скрипта: разрушенный город не пускает и пропадает из значка «рядом город»
                // (`MainGameInterfaceWnd::OnTownRuined`).
                t.ruined = sh.world.ruined.contains(&t.entity);
            }
        }
        let at = self.physics.car_transform(&self.player.car).w_axis.truncate();
        let now = {
            let sh = script.shared.borrow();
            self.towns.iter().position(|t| t.enter.and_then(|l| sh.world.get(l)).is_some_and(|l| l.alive && at.distance(l.pos) <= l.radius))
        };
        if now != self.near_town {
            if let Some(t) = now.map(|i| &self.towns[i]).filter(|t| !t.ruined) {
                let text = if self.tolerance(t.belong, self.player.belong) <= game::ENEMY {
                    "fm_town_cant_enter_enemy"
                } else if t.open_gate {
                    "fm_town_enter"
                } else {
                    "fm_town_cant_enter_locked"
                };
                let params = if text == "fm_town_enter" { vec![MsgParam::Str("IM_CAR_HORN".into())] } else { Vec::new() };
                script.shared.borrow_mut().messages.push(Message { important: false, by_id: true, text: text.into(), params });
            }
            self.near_town = now;
        }
    }

    /// `_OpenGates`.
    fn open_gate(&mut self, t: usize) {
        if let Some(g) = self.towns[t].gate.as_mut() {
            g.open();
        }
        self.gate_solid(t);
    }

    /// Столкновения ворот по их состоянию (`SetNodeCollisionGeomsEnabled`) и состояние — в реестр для сейва.
    fn gate_solid(&mut self, t: usize) {
        let Some(g) = self.towns[t].gate.as_ref() else { return };
        if let Some(c) = self.gate_colliders.get(&t) {
            self.physics.set_solid_enabled(c, g.solid());
        }
        if let Some(script) = self.script.as_ref() {
            script.shared.borrow_mut().world.gates.insert(self.towns[t].entity, (g.state, g.time));
        }
    }

    /// Ворота идут своим временем (`Town::Update`).
    fn update_gates(&mut self) {
        for t in 0..self.towns.len() {
            let Some(g) = self.towns[t].gate.as_mut() else { continue };
            if g.time <= 0.0 {
                continue;
            }
            g.update(physics::STEP);
            self.gate_solid(t);
        }
    }

    /// Горит ли значок «рядом город» (сообщение 66568 из `_OnObjectEntersLocation`).
    pub fn town_nearby(&self) -> bool {
        self.in_town.is_none() && self.town_ride.is_none() && self.near_town.map(|i| &self.towns[i]).is_some_and(|t| !t.ruined && t.open_gate && self.tolerance(t.belong, self.player.belong) > game::ENEMY)
    }

    /// Гудок (`IM_CAR_HORN` → `Town::_OnPlayerVehicleHorn`): машина в локации въезда, город её
    /// пускает — въезд (`SendVehicleIn`).
    pub fn horn(&mut self, level: &Level) {
        if self.town_nearby() && !self.player.dead && !self.in_cinematic() {
            if let Some(t) = self.near_town {
                self.send_in(t, level);
            }
        }
    }

    /// Въезд (`Town::SendVehicleIn`): без пути — сразу интерфейс города и камера в его точке; с
    /// путём — машина неуязвима, едет по пути (на его начало её поставит проявление катсцены, а до
    /// того она едет туда, где стоит), камера — катсцена города.
    fn send_in(&mut self, t: usize, level: &Level) {
        let town = self.towns[t].clone();
        // Сеть: камер и путей въезда нет — везде как в деревне (решение пользователя 26.10.2026, `MULTYPLAYER-TODO.md`,
        // «Синхронизация мира»): мир идёт, и катсцена одного игрока не должна уводить его машину по пути у других.
        if town.entry.vehicle.is_empty() || self.net.is_some() {
            // `SendVehicleIn` без пути: ворота открываются, счётчик въезда — 1.
            self.open_gate(t);
            self.towns[t].entering = 1;
            self.enter_town(t);
            return;
        }
        let index = self.set_ext_path(Who::Player, &town.entry.vehicle, level, false);
        self.towns[t].player_path = index;
        self.towns[t].entering = 2;
        self.open_gate(t);
        self.town_ride = Some(TownRide { town: t, entering: true, index, placement: Some(town.entry.vehicle.clone()) });
        self.start_town_cinematic(town.entry.camera.iter().map(|c| *c + town.pos).collect(), false);
        println!("въезд в {}", town.name);
    }

    /// Катсцена въезда и выезда (`Town::_StartCinematic`): затемнения на входе и выходе, камера
    /// летит по точкам пути города за 7 с (`Play(7.0)`), смотрит на машину игрока и ждёт в конце
    /// (`SetWaitWhenStop`), пока машина не доедет. На выезде затемнение входа пропускается
    /// (`HandleCinematic(cinematicFadePeriod)` в `SendVehicleOff`).
    fn start_town_cinematic(&mut self, points: Vec<Vec3>, exit: bool) {
        let vehicle = self.entities.first().copied().flatten().unwrap_or(-1);
        let Some(script) = self.script.as_ref() else { return };
        let period = {
            let mut sh = script.shared.borrow_mut();
            let at = sh.cine.cam.pos;
            let c = &mut sh.cine;
            c.load_defaults();
            c.cur.flags = 3;
            c.change_mode(true);
            let mut states: Vec<crate::cinematic::PathState> = points.iter().map(|&p| crate::cinematic::PathState { point: p, ..Default::default() }).collect();
            if states.is_empty() {
                states.push(crate::cinematic::PathState { point: at, ..Default::default() });
            }
            c.set_camera_states(states);
            c.cur.look_to = true;
            c.cur.look_at_id = vehicle;
            c.cur.wait_when_stop = true;
            c.play(7.0);
            c.start();
            c.fade_period
        };
        if exit {
            script.cinematic(period);
        }
    }

    /// Машина доехала до конца пути въезда (или пути нет): игрок в городе, камера — в точке
    /// города (`66540`, `CM_CONST`).
    fn enter_town(&mut self, t: usize) {
        self.town_ride = None;
        self.in_town = Some(t);
        self.town_entered = true;
        // `TruxxUiManager::OnEnterTown`: плёнка на всё время в городе.
        self.post_asks.extend(crate::posteffects::fade_in());
        // Машина остаётся в локации въезда (`Location` не видит её выхода, пока она в городе): после выезда подсказка
        // «Нажмите гудок…» не повторяется — она только на новый вход в локацию (`Town::_OnObjectEntersLocation`).
        self.near_town = Some(t);
        let body = self.player.car.body();
        let place = self.physics.car_transform(&self.player.car);
        self.physics.place_car(body, place.w_axis.truncate(), None);
        // Сеть: мир идёт и в городе, а машина игрока стоит у ворот — её не сдвинуть (и урона по ней нет — `hurt_unit`).
        if self.net.is_some() {
            self.physics.pin_car(&self.player.car, true);
        }
        println!("в городе {}", self.towns[t].name);
    }

    /// Выезд (`MotherPanel::LeaveTown` → `Town::SendVehicleOff`): машина встаёт на начало пути
    /// выезда и едет по нему под катсцену (`quick` — сразу в его конец); после города время суток
    /// пересчитывается (`UpdateDayTime` в `OnLeaveTown`).
    pub fn leave_town(&mut self, game: &Game, level: &Level, quick: bool) {
        let Some(t) = self.in_town.take() else { return };
        let town = self.towns[t].clone();
        if let Some(script) = self.script.as_ref() {
            let mut sh = script.shared.borrow_mut();
            // `OnLeaveTown`: время суток пересчитывается, и если за время в городе оно сменилось — сообщение
            // `66563` с номером 10 + время суток (`fm_sunrise`, `fm_day`, `fm_sunset`, `fm_night`).
            if let Some(w) = self.weather.as_mut() {
                let changed = w.update_day_time(sh.world.time.list());
                // Смена погоды (№279) — ступенью с временем суток, как у оригинала оно само.
                if changed && self.weather_change && self.net.as_ref().is_none_or(|n| n.host) && w.roll(&mut sh.rand) {
                    println!("смена погоды при выезде: {}", w.kind().name);
                }
                self.smooth_posted = None;
                if self.day_cycle && self.day_smooth {
                    w.set_smooth(Some(sh.world.time.day_seconds()));
                    Self::post_smooth_weather(w, &mut self.smooth_posted, &mut self.post_asks);
                } else {
                    self.post_asks.extend(w.post_asks());
                }
                if changed {
                    let text = ["fm_sunrise", "fm_day", "fm_sunset", "fm_night"][w.day_time];
                    println!("сообщение: {text}");
                    sh.messages.push(Message { important: false, by_id: true, text: text.into(), params: Vec::new() });
                }
            }
            // `TruxxUiManager::OnLeaveTown`: цены города, какими игрок их оставил (`ObjectInfo::SavePrices`).
            let prices = town.shop.map(|s| crate::shop::ware_prices(game, &sh.world, s)).unwrap_or_default();
            let map = sh.world.level_name.clone();
            sh.levels.save_prices(&map, &town.name, prices);
            // `TruxxUiManager::OnLeaveTown`: оба события нужны скриптам карты. В частности,
            // r4m1 `trCreateMolokovoz` создаёт нефтевоз и подписывается на конец пути выезда.
            if let Some(player) = sh.world.player {
                sh.world.raise("GE_LEAVE_TOWN", player);
            }
            sh.world.raise("GE_LEAVE_TOWN", town.entity);
        }
        // Конец `OnLeaveTown`: плёнка гаснет — уже после перезагрузки постэффектов погодой выше; возвращать после `Reload`
        // нечего, и тонировка остаётся погодной (у оригинала пропадала — `posteffects::PostEffects::start`).
        self.post_asks.extend(crate::posteffects::fade_out());
        // `SendVehicleOff`: счётчик въезда — 0, путь выезда — путь игрока (по его концу ворота закроются).
        self.towns[t].entering = 0;
        if self.net.is_some() {
            self.physics.pin_car(&self.player.car, false);
        }
        // Сеть — выезд, как из деревни: машина там же, где въехала (`send_in`).
        if town.exit.vehicle.is_empty() {
            return;
        }
        if self.net.is_some() {
            // №225: у оригинала обычный выезд (не `quick`) — катсцена, и скрипты ждут её конца: r1m3 после разговора с
            // рабочими Минина (`TActivate('SPYMER'); LeaveTown()`) — `SPYMER_Start` по `GE_END_CINEMATIC`. В сети ролика
            // нет — хост, ведущий сюжет, выдаёт его конец сам (`net_exit_end_step`).
            if !quick && self.net.as_ref().is_some_and(|n| n.host) {
                self.net_exit_end = Some(NET_EXIT_END);
            }
            return;
        }
        self.put_on_path(&town.exit.vehicle, level);
        let index = self.set_ext_path(Who::Player, &town.exit.vehicle, level, false);
        self.towns[t].player_path = index;
        if quick {
            self.place_to_end_of_path(Who::Player, level, None);
            self.exit_shield = EXIT_SHIELD;
            return;
        }
        self.town_ride = Some(TownRide { town: t, entering: false, index, placement: None });
        self.start_town_cinematic(town.exit.camera.iter().map(|c| *c + town.pos).collect(), true);
        println!("выезд из {}", town.name);
    }

    /// Хост сети (№225): конец выезда из города без катсцены — `GE_END_CINEMATIC`, как у ролика выезда оригинала. Если
    /// скрипт тем временем начал свою катсцену (Пешт: `LeaveTown()` и сразу `FlyAround`), конец даст она, а наш
    /// снимается — иначе ждущие её конца триггеры сработали бы посреди ролика.
    fn net_exit_end_step(&mut self) {
        let Some(left) = self.net_exit_end else { return };
        let Some(script) = self.script.as_ref() else {
            self.net_exit_end = None;
            return;
        };
        let mut sh = script.shared.borrow_mut();
        if sh.cine.in_cinematic || sh.cine.mode == crate::cinematic::Mode::Cinematic {
            self.net_exit_end = None;
            return;
        }
        let left = left - physics::STEP;
        if left > 0.0 {
            self.net_exit_end = Some(left);
            return;
        }
        self.net_exit_end = None;
        println!("сеть: выезд из города без катсцены — её конец скриптам");
        sh.cine.events.push(crate::cinematic::Event::End);
    }

    /// События катсцены для поездки по городу (`Town::_OnInCinematic`, `_OnSkipCinematic`):
    /// проявление ставит машину на начало пути; конец или пропуск — машина в конец пути, после
    /// въезда — интерфейс города.
    fn town_cinematic_events(&mut self, level: &Level) {
        let Some(events) = self.script.as_ref().map(|s| s.shared.borrow().cine_events.clone()) else { return };
        use crate::cinematic::Event;
        for e in events {
            match e {
                Event::EnterFadeIn | Event::In => {
                    if let Some(path) = self.town_ride.as_mut().and_then(|r| r.placement.take()) {
                        self.put_on_path(&path, level);
                    }
                }
                Event::End | Event::Skip => {
                    let Some(r) = self.town_ride.take() else { continue };
                    self.place_to_end_of_path(Who::Player, level, None);
                    // `_OnSkipCinematic`: на въезде ворота сразу открыты, счётчик въезда — на один меньше.
                    if e == Event::Skip {
                        if self.towns[r.town].entering > 0 {
                            if let Some(g) = self.towns[r.town].gate.as_mut() {
                                g.set_open();
                            }
                            self.gate_solid(r.town);
                        }
                        self.towns[r.town].entering -= 1;
                    }
                    if r.entering {
                        self.enter_town(r.town);
                    } else {
                        self.exit_shield = EXIT_SHIELD;
                    }
                }
                _ => {}
            }
        }
    }

    /// `Gun::OnEvent(GE_CINEMATIC_ENTER_FADE_IN)`: орудие, застигнутое катсценой посреди очереди, встаёт в `STAND1`
    /// и перестаёт стрелять.
    fn cinematic_guns(&mut self) {
        let fade_in = self.script.as_ref().is_some_and(|s| s.shared.borrow().cine_events.iter().any(|e| *e == crate::cinematic::Event::EnterFadeIn));
        if !fade_in {
            return;
        }
        let guns = std::iter::once(&mut self.player).chain(self.others.iter_mut()).flat_map(|u| u.guns.iter_mut()).chain(self.turrets.iter_mut().map(|t| &mut t.gun));
        for g in guns {
            if g.node_action != crate::anim::STAND1 {
                g.set_node_action(crate::anim::STAND1);
                g.is_firing = false;
            }
        }
    }

    /// Точки пути на земле.
    fn path_points(&self, path: &[glam::Vec2], level: &Level) -> Vec<Vec3> {
        path.iter().map(|p| Vec3::new(p.x, level.terrain.height(p.x, p.y), p.y)).collect()
    }

    /// `Town::PrepareVehicleForPath`: на первую точку, носом к последней, без скорости.
    fn put_on_path(&mut self, path: &[glam::Vec2], level: &Level) {
        let (Some(first), Some(last)) = (path.first(), path.last()) else { return };
        let dir = (*last - *first).normalize_or_zero();
        let rot = (dir.length() > 0.1).then(|| glam::Quat::from_rotation_y(dir.x.atan2(dir.y)));
        let body = self.player.car.body();
        // `SetGamePositionOnGround(pos, true, false)`: земля для машины — со слоями города (въезд в туннель Минина).
        let at = Vec3::new(first.x, self.vehicle_ground(level, first.x, first.y) + 1.2, first.y);
        self.clear_spot_for_player(at, level);
        self.physics.place_car(body, at, rot);
        // `SetGamePositionOnGround`: над опорой — высота колёс этой машины. Постоянные 1,2 м вдавливали
        // Урал и Белаз в площадку города, и они застревали или разлетались от контакта (issue #45).
        self.put_on_ground(level, 0, Vec3::new(first.x, 0.0, first.y));
    }

    /// Машины, стоящие там, куда встаёт машина игрока (начало пути выезда, конец пути при пропуске катсцены), отходят
    /// на ближайшее свободное место (`GetValidPosition`). У оригинала луч опоры идёт мимо подвижных тел
    /// (`dontCollideWithDynamic`), и машина игрока встаёт внутрь бота, а ODE их мягко расталкивает; rapier так не умеет —
    /// игрок застревал в машине, перегородившей выезд. Явное правило вместо расталкивания.
    fn clear_spot_for_player(&mut self, at: Vec3, level: &Level) {
        let player_r = self.player.radius;
        let blocking: Vec<usize> = (0..self.others.len())
            .filter(|&i| !self.others[i].gone && self.physics.car_transform(&self.others[i].car).w_axis.truncate().distance(at) < player_r + self.others[i].radius)
            .collect();
        for i in blocking {
            let place = self.physics.car_transform(&self.others[i].car);
            let (_, rot, pos) = place.to_scale_rotation_translation();
            let mut taken: Vec<(Vec3, f32)> = vec![(at, player_r)];
            taken.extend((0..self.others.len()).filter(|&j| j != i && !self.others[j].gone).map(|j| (self.physics.car_transform(&self.others[j].car).w_axis.truncate(), self.others[j].radius)));
            let Some(free) = self.valid_position(pos, self.others[i].radius, &taken) else { continue };
            let ground = self.vehicle_ground(level, free.x, free.z);
            self.physics.place_car(self.others[i].car.body(), Vec3::new(free.x, ground + 1.2, free.z), Some(rot));
        }
    }

    /// Земля под машиной (`GetGroundPos(pos, true, forVehicle = true)`): рельеф, дороги, постройки, город — по слоям.
    fn vehicle_ground(&self, level: &Level, x: f32, z: f32) -> f32 {
        self.physics.ground_for_vehicle(x, z).unwrap_or_else(|| level.terrain.height(x, z))
    }

    /// `Vehicle::SetExternalPath`: машина едет по точкам; номер пути.
    fn set_ext_path(&mut self, who: Who, path: &[glam::Vec2], level: &Level, cinematic: bool) -> i32 {
        self.path_index += 1;
        let points = self.path_points(path, level);
        if let Some(id) = self.entity_of(who) {
            self.ext_paths.insert(id, ExtPath {
                points, next: 0, index: self.path_index, cinematic: cinematic.then(pilot::CinematicPilot::default),
            });
            if let Some(unit) = self.unit_mut(who) {
                unit.pilot.reset();
            }
        }
        self.path_index
    }

    /// `Vehicle::PlaceToEndOfPath`: на последнюю точку пути носом вдоль последнего отрезка; путь
    /// пройден (`GE_TARGET_REACHED`).
    fn place_to_end_of_path(&mut self, who: Who, level: &Level, seq: Option<u64>) {
        let Some(id) = self.entity_of(who) else { return };
        let Some(path) = self.ext_paths.get(&id) else { return };
        let Some(&end) = path.points.last() else {
            self.path_done(id, seq);
            return;
        };
        let rot = path.points.len().checked_sub(2).map(|i| path.points[i]).map(|prev| end - prev).filter(|d| d.length() > 0.01).map(|d| glam::Quat::from_rotation_y(d.x.atan2(d.z)));
        if let Some(body) = self.unit(who).map(|u| u.car.body()) {
            let at = Vec3::new(end.x, self.vehicle_ground(level, end.x, end.z) + 1.2, end.z);
            if who == Who::Player {
                self.clear_spot_for_player(at, level);
            }
            self.physics.place_car(body, at, rot);
            // `SetGamePositionOnGround(pos, true)`: над опорой — высота колеса этой машины, а не 1,2 м — Урал садился
            // колёсами в пандус тоннеля r1m3 в конце ролика `RolikBegin_Tunel` (issue #31).
            let link = match who {
                Who::Player => Some(0),
                Who::Other(i) => Some(i + 1),
                Who::Turret(_) => None,
            };
            if let Some(n) = link {
                self.put_on_ground(level, n, end);
            }
        }
        self.path_done(id, seq);
    }

    /// Путь пройден (`_SetIdleMoveStatusAndCauseTargetReached`): машина встаёт, событие объекту;
    /// машина игрока на пути въезда или выезда — катсцена города уходит в затемнение
    /// (`Town::_OnTargetReached` → `OnChangeMode(GS_GAME)`).
    fn path_done(&mut self, id: i32, seq: Option<u64>) {
        let Some(path) = self.ext_paths.remove(&id) else { return };
        if Some(id) == self.entities.first().copied().flatten() {
            // `Town::_OnTargetReached`: машина игрока доехала свой путь города; после выезда — ворота закрываются.
            if let Some(t) = self.towns.iter().position(|t| t.player_path == path.index) {
                if self.towns[t].entering <= 0 {
                    if let Some(g) = self.towns[t].gate.as_mut() {
                        g.close();
                    }
                    self.gate_solid(t);
                }
                self.towns[t].entering -= 1;
            }
            // `MOVE_IDLE` по концу пути: `SetThrottle(0, true)` — машина игрока тормозит до остановки.
            self.held = physics::Input { auto_brake: true, ..Default::default() };
            if let Some(script) = self.script.as_ref() {
                let mut sh = script.shared.borrow_mut();
                let seq = seq.unwrap_or_else(|| sh.world.reserve_event());
                sh.world.raise_at("GE_TARGET_REACHED", id, seq);
                if self.town_ride.as_ref().is_some_and(|r| r.index == path.index) {
                    sh.cine.change_mode(false);
                }
            }
        } else if let Some(script) = self.script.as_ref() {
            let mut sh = script.shared.borrow_mut();
            let seq = seq.unwrap_or_else(|| sh.world.reserve_event());
            sh.world.raise_at("GE_TARGET_REACHED", id, seq);
        }
    }

    /// Газ и руль машины на внешнем пути (`Vehicle::Update`: точка за точкой, последняя — точно);
    /// дошла — путь пройден.
    fn ext_path_input(&mut self, level: &Level, who: Who, budget: Option<&std::cell::Cell<u32>>) -> Option<physics::Input> {
        let id = self.entity_of(who)?;
        let unit = self.unit(who)?;
        let place = self.physics.car_transform(&unit.car);
        let (pos, size, cruise) = (place.w_axis.truncate(), unit.size, unit.cruising);
        let velocity = self.physics.car_velocity(&unit.car);
        let speed = velocity.with_y(0.0).length();
        let path = self.ext_paths.get_mut(&id)?;
        if let Some(driver) = path.cinematic.as_mut() {
            if let Some(input) = driver.drive(place, velocity, size, &path.points, &mut path.next) {
                return Some(input);
            }
            self.path_done(id, None);
            return Some(physics::Input { auto_brake: true, ..Default::default() });
        }
        while path.next < path.points.len() {
            let point = path.points[path.next];
            let previous = path.next.checked_sub(1).map(|i| path.points[i]);
            let reached = if let Some(after) = path.points.get(path.next + 1) {
                pilot::passed_path_point(pos, size, previous, point, *after)
            } else {
                let tolerance = pilot::stop_radius(size);
                (point - pos).with_y(0.0).length_squared() <= tolerance * tolerance && speed <= 1.2
            };
            if !reached {
                break;
            }
            path.next += 1;
        }
        if path.next >= path.points.len() {
            self.path_done(id, None);
            return Some(physics::Input { auto_brake: true, ..Default::default() });
        }
        let point = path.points[path.next];
        let next = path.points.get(path.next + 1).copied();
        let path_aim = next.map(|_| pilot::path_aim(pos, speed, size, &path.points, path.next));
        let target = pilot::Target { point, path_aim, bias: Vec3::ZERO, stop: next.is_none(), cruise };
        let (unit, key) = match who {
            Who::Player => (&mut self.player, 0),
            Who::Other(i) => (self.others.get_mut(i)?, i + 1),
            Who::Turret(_) => return None,
        };
        let tick = (self.clock / physics::STEP as f64).round() as u64;
        let shared = self.script.as_ref().filter(|_| budget.is_some()).map(|s| s.shared.borrow());
        let recovery = budget.map(|budget| pilot::RecoveryFrame { map: shared.as_ref().and_then(|sh| sh.passmap.as_ref()), budget });
        let input = unit.pilot.drive(&self.physics, level, &unit.car, size, target, tick, key, recovery);
        if debug_ai() && tick % 30 == 0 {
            let vel = self.physics.car_velocity(&unit.car);
            let slip = place.z_axis.truncate().cross(vel).y.atan2(place.z_axis.truncate().dot(vel));
            println!("  путь {id}: у {:.2} {:.2}, к {:.2} {:.2}, газ {:.2} руль {:.2}, {:.1} км/ч, боковой угол {:.1}°",
                pos.x, pos.z, point.x, point.z, input.throttle, input.steer, vel.with_y(0.0).length() * 3.6, slip.to_degrees());
        }
        Some(input)
    }

    /// `IM_RELOAD_WEAPON` → `WeaponGroupManager::ReloadAllWeapon`: все орудия игрока перезаряжаются (`Gun::Recharge`).
    pub fn reload_weapons(&mut self) {
        let mut started = false;
        for g in &mut self.player.guns {
            started |= g.recharge();
        }
        // `BeginReCharge` → `PlaySoundOnRechargeWeapon`.
        if started {
            self.recharge_sound = true;
        }
    }

    /// Моторы живых видимых машин для звука: номер машины, заготовка, место шасси, множитель частоты
    /// (`Vehicle::Update`: 0,5 до 500 об/мин, дальше +0,0002 на оборот — по средним оборотам за 10 шагов). Машина игрока
    /// в городе стоит невидимой (`SetInvisible` гасит мотор).
    pub fn engine_sounds(&self) -> Vec<(u64, String, Vec3, f32)> {
        let mut out = Vec::new();
        for (i, u) in std::iter::once(&self.player).chain(&self.others).enumerate() {
            let Some(name) = u.engine_sound.as_ref() else { continue };
            if u.dead || u.gone || (i == 0 && self.in_town.is_some()) {
                continue;
            }
            let rpm = u.car.avg_rpm.abs();
            let pitch = if rpm <= 500.0 { 0.5 } else { (rpm - 500.0) * 0.0002 + 0.5 };
            let at = self.physics.car_transform(&u.car).w_axis.truncate();
            out.push((i as u64, name.clone(), at, pitch));
        }
        out
    }

    /// Щелчки передач машин с прошлого вызова (`Car::hear_gear`): заготовка `GearShiftSound` шасси и место шасси — те же
    /// машины, что звучат мотором. Забирает щелчки всегда, и при выключенной опции: включённая не выдаст старых разом.
    pub fn gear_sounds(&mut self) -> Vec<(String, Vec3)> {
        let mut out = Vec::new();
        let in_town = self.in_town.is_some();
        for (i, u) in std::iter::once(&mut self.player).chain(&mut self.others).enumerate() {
            let shifts = u.car.take_gear_shifts();
            let Some(name) = u.gear_sound.as_ref().filter(|_| shifts > 0) else { continue };
            if u.dead || u.gone || (i == 0 && in_town) {
                continue;
            }
            out.push((name.clone(), self.physics.car_transform(&u.car).w_axis.truncate()));
        }
        out
    }

    /// Счётчики для `exm_perf.log` (`diag_line`): что может копиться за игру.
    pub fn diag_counts(&self) -> String {
        let alive = self.others.iter().filter(|u| !u.gone && !u.dead).count();
        let ghosts = self.ghosts.iter().filter(|g| !g.gone).count();
        let entities = self.script.as_ref().map_or(0, |s| s.shared.borrow().world.entities.iter().filter(|e| e.alive).count());
        format!(
            "машин {} (живых {alive}), призраков {ghosts}, ящиков {}, трассеров {}+{}, брызг колёс {}, эффектов в очереди {}, объектов мира {entities}",
            self.others.len(),
            self.chests.iter().filter(|c| !c.gone).count(),
            self.tracers.len(),
            self.tracer_fx.len(),
            self.splashes.len(),
            self.effects.len()
        )
    }

    /// Гудок машины игрока (`Vehicle::SetHorn`: `HornSound` прототипа машины с петлёй на шасси), пока держится клавиша
    /// и машина едет сама (не по внешнему пути, жива, не в городе).
    pub fn horn_sound(&self, game: &Game) -> Option<(String, Vec3)> {
        let on = !self.player.hidden && (self.player.script_horn || (self.horn_held && !self.player.dead && self.in_town.is_none() && !self.entity_of(Who::Player).is_some_and(|id| self.ext_paths.contains_key(&id))));
        let name = game.prototype_attr(&self.player.prototype, "HornSound").map(str::trim).filter(|n| on && !n.is_empty())?;
        Some((name.to_string(), self.physics.car_transform(&self.player.car).w_axis.truncate()))
    }

    /// Частицы разовых эффектов (`Drive::effects`), ещё не рождённые. Зовётся и в начале `sync`, и в конце: эффекты,
    /// добавленные посреди `sync` (взрыв бочки `BreakEffect`, поломка части), в окне иначе забирал звук до следующего
    /// `sync` — взрыв звучал, а частиц не было.
    fn spawn_effects(&mut self, game: &Game, renderer: &mut Renderer) {
        let from = self.effects_spawned.min(self.effects.len());
        for (name, at) in &self.effects[from..] {
            renderer.spawn_effect(game, name, *at, None);
        }
        for (name, at) in self.quiet_effects.drain(..) {
            renderer.spawn_effect(game, &name, at, None);
        }
        if self.collect_effects {
            self.effects_spawned = self.effects.len();
        } else {
            self.effects.clear();
            self.effects_spawned = 0;
        }
    }

    /// Разовые эффекты для звука окна (частицы им уже рождены).
    pub fn take_effects(&mut self) -> Vec<(String, Mat4)> {
        self.effects_spawned = 0;
        std::mem::take(&mut self.effects)
    }

    /// Частицы разовых эффектов боя и скриптов, модели частиц, осколки `PhysicModel` (`particleSplinter`: модель с
    /// массой, своей физикой и таймером гибели).
    fn sync_effects(&mut self, game: &Game, renderer: &mut Renderer) {
        // Брызги колёс: отпущенные доигрывают, новые рождаются, живые едут за точкой касания.
        for key in std::mem::take(&mut self.splash_free) {
            renderer.free_node(key);
        }
        for key in std::mem::take(&mut self.lamps_out) {
            renderer.remove_lamp(key);
        }
        for (key, m) in std::mem::take(&mut self.node_moves) {
            renderer.move_node(key, m);
        }
        for s in self.splashes.values_mut() {
            let at = Mat4::from_rotation_translation(s.turn, s.at);
            match s.key {
                Some(key) => renderer.move_node(key, at),
                None => s.key = Some(renderer.start_node(game, &s.effect, at)),
            }
        }
        self.dust.sync(game, renderer);
        self.spawn_effects(game, renderer);
        let scripted = self.script.as_ref().map(|s| std::mem::take(&mut s.shared.borrow_mut().effects)).unwrap_or_default();
        for (name, at, ttl) in &scripted {
            renderer.spawn_effect(game, name, Mat4::from_translation(*at), *ttl);
        }
        self.net_op_effects(&scripted);
        if self.collect_effects {
            self.script_effects.extend(scripted);
        }
        for s in std::mem::take(&mut renderer.particles.splinters) {
            let Some(handle) = renderer.add_dynamic(game, &s.model.to_ascii_lowercase()) else { continue };
            let (center, half) = crate::breakage::model(game, &s.model.to_ascii_lowercase())
                .and_then(|m| m.visible_bounds().map(|(a, b)| ((Vec3::from(a) + Vec3::from(b)) * 0.5, (Vec3::from(b) - Vec3::from(a)) * 0.5)))
                .unwrap_or((Vec3::ZERO, Vec3::splat(0.3)));
            let body = self.physics.spawn_debris(Mat4::from_rotation_translation(s.rot, s.at), center * s.scale, half * s.scale, s.vel, s.spin, s.mass);
            self.splinters.push((body, handle, s.life, s.scale));
        }
        // `SetDeadTimer`: отжившие осколки пропадают.
        let mut i = 0;
        while i < self.splinters.len() {
            let (body, handle, life, scale) = self.splinters[i];
            if life <= 0.0 {
                renderer.set_dynamic(handle, Mat4::from_scale(Vec3::ZERO));
                renderer.release_dynamic(handle);
                self.physics.remove_body(body);
                self.splinters.swap_remove(i);
                continue;
            }
            renderer.set_dynamic(handle, self.physics.body_transform(body) * Mat4::from_scale(Vec3::splat(scale)));
            i += 1;
        }
        renderer.place_particle_models(game);
    }

    /// `PhysicBody::CreateEffectNode`: разовый эффект в мире (для звука; без окна не копится).
    fn effect(&mut self, name: &str, at: Vec3) {
        self.effects.push((name.to_string(), Mat4::from_translation(at)));
    }

    /// Радио молчит без окна и после `PauseRadio` скриптов.
    fn radio_msg(&mut self, kind: u8, belong: i32, msg: &str) {
        let paused = self.script.as_ref().is_some_and(|s| s.shared.borrow().radio_paused);
        if self.collect_effects && !paused {
            self.radio.push((belong, kind, msg.to_string()));
        }
    }

    /// Реплика голосом группировки игрока об объекте той же группировки — молчит: у оригинала герой кричит «Смерть
    /// бандитам!» и прочее на сюжетную машину белонга игрока (`RadioManager` говорит голосом группы по белонгу
    /// говорящего). Отступление — решение пользователя 03.11.2026 (#80).
    fn radio_own(&self, speaker: i32, about: i32) -> bool {
        speaker == self.player.belong && about == self.player.belong
    }

    fn near_radio(&self, i: usize) -> bool {
        self.radio_near.get(i).copied().unwrap_or(false)
    }

    /// Машины ИИ в шаре игрока (`IntersectWithWorld`: новые — `SubscribeRadioManagerOnNearbyObjId` и `GE_NOTICE_SOMEONE`,
    /// `_OnSomeoneAtSight`): враг — игрок говорит «neutral_first_see_other», враг — «enemy_first_see_other»; нейтрал —
    /// «neutral_first_see_other».
    fn radio_subscribe(&mut self) {
        self.radio_near.resize(self.others.len(), false);
        let at = self.physics.car_transform(&self.player.car).w_axis.truncate();
        let (look, me) = (self.player.look_radius, self.player.belong);
        for i in 0..self.others.len() {
            let u = &self.others[i];
            let near = !self.player.dead && !u.dead && !u.gone && self.physics.car_transform(&u.car).w_axis.truncate().distance(at) < look + u.radius;
            if near && !self.radio_near[i] {
                let b = u.belong;
                if self.tolerance(me, b) <= game::ENEMY {
                    self.radio_msg(crate::radio::RM_NOTICE, me, "neutral_first_see_other");
                    self.radio_msg(crate::radio::RM_NOTICE, b, "enemy_first_see_other");
                } else if !self.radio_own(b, b) {
                    self.radio_msg(crate::radio::RM_NOTICE, b, "neutral_first_see_other");
                }
            }
            self.radio_near[i] = near;
        }
    }

    /// Свидетели — живые машины в шаре машины `i` (`GetNearbyObstacles`).
    fn radio_witnesses(&self, i: usize) -> Vec<i32> {
        let u = &self.others[i];
        let at = self.physics.car_transform(&u.car).w_axis.truncate();
        let look = u.look_radius;
        std::iter::once(&self.player)
            .chain(self.others.iter().enumerate().filter(|&(j, _)| j != i).map(|(_, w)| w))
            .filter(|w| !w.dead && !w.gone && self.physics.car_transform(&w.car).w_axis.truncate().distance(at) < look + w.radius)
            .map(|w| w.belong)
            .collect()
    }

    /// `RadioManager::_OnObjectDie`: погибшая машина рядом — её группа и свидетели.
    fn radio_died(&mut self, i: usize) {
        let (me, dead) = (self.player.belong, self.others[i].belong);
        let own = if self.tolerance(me, dead) > game::ENEMY { "neutral_self_died" } else { "enemy_self_died" };
        if !self.radio_own(dead, dead) {
            self.radio_msg(crate::radio::RM_OBJECT_DIE, dead, own);
        }
        for w in self.radio_witnesses(i) {
            if self.radio_own(w, dead) {
                continue;
            }
            let witness_neutral = self.tolerance(me, w) > game::ENEMY;
            let dead_neutral = self.tolerance(dead, w) > game::ENEMY;
            let msg = match (witness_neutral, dead_neutral) {
                (true, true) => "neutral_neutral_died",
                (true, false) => "neutral_enemy_died",
                (false, true) => "enemy_neutral_died",
                (false, false) => "enemy_enemy_died",
            };
            self.radio_msg(crate::radio::RM_OBJECT_DIE, w, msg);
        }
    }

    /// `RadioManager::_OnPartBroken`: у машины рядом разбилась часть — её группа; свидетели-враги — от её же группировки.
    fn radio_part_broken(&mut self, i: usize) {
        if !self.near_radio(i) || self.radio_own(self.others[i].belong, self.others[i].belong) {
            return;
        }
        let (me, broken) = (self.player.belong, self.others[i].belong);
        let own = if self.tolerance(me, broken) > game::ENEMY { "neutral_self_broken" } else { "enemy_self_broken" };
        self.radio_msg(crate::radio::RM_PART_BROKEN, broken, own);
        for w in self.radio_witnesses(i) {
            if self.tolerance(broken, w) > game::ENEMY {
                continue;
            }
            let msg = if self.tolerance(me, w) > game::ENEMY { "neutral_enemy_broken" } else { "enemy_enemy_broken" };
            self.radio_msg(crate::radio::RM_PART_BROKEN, broken, msg);
        }
    }

    /// `Vehicle::_UpdateAlarmStatus`, пока игрок ведёт машину сам: враждебная машина или турель в шаре обзора —
    /// `GE_NOTICE_ENEMY` (тревога для музыки).
    fn notice_enemies(&mut self) {
        // Машину ведёт не игрок: внешний путь или управление скрипта (`playerDrives && !m_bCustomControl`).
        if self.player.dead || self.fight_state >= FIGHT_ALARM || self.entity_of(Who::Player).is_some_and(|id| self.ext_paths.contains_key(&id) || self.custom.contains(&id)) {
            return;
        }
        let at = self.physics.car_transform(&self.player.car).w_axis.truncate();
        let (look, belong) = (self.player.look_radius, self.player.belong);
        let car = (0..self.others.len()).filter_map(|i| self.unit(Who::Other(i))).any(|u| {
            !u.dead && !u.gone && self.physics.car_transform(&u.car).w_axis.truncate().distance(at) < look + u.radius && self.tolerance(belong, u.belong) <= game::ENEMY
        });
        let turret = self.turrets.iter().any(|t| self.target_health[t.target] > 0.0 && t.world.w_axis.truncate().distance(at) < look && self.tolerance(belong, t.belong) <= game::ENEMY);
        if car || turret {
            self.fight_state = FIGHT_ALARM;
        }
    }

    /// `Player::Update`: после боя 7 с держится «бой только что кончился», смены состояния — в `fight_events`.
    fn update_fight(&mut self) {
        let current = self.fight_state;
        if current != FIGHT_BATTLE && matches!(self.fight_prev, FIGHT_BATTLE | FIGHT_JUST_FINISHED) {
            self.fight_state = FIGHT_JUST_FINISHED;
            if self.fight_prev == FIGHT_BATTLE {
                self.no_battle = 0.0;
            }
        }
        let new = self.fight_state;
        // Повтор того же вида (бой после «бой только что кончился») музыка всё равно отбрасывает (`SetMusicType`).
        let mut send = |e: u8, events: &mut Vec<u8>, sent: &mut u8| {
            if e != *sent {
                *sent = e;
                events.push(e);
            }
        };
        if new <= FIGHT_BATTLE {
            if new != self.fight_prev {
                send(new, &mut self.fight_events, &mut self.fight_sent);
            }
        } else if new == FIGHT_JUST_FINISHED {
            self.no_battle = (self.no_battle + physics::STEP).min(NO_BATTLE_TIME);
            if self.no_battle >= NO_BATTLE_TIME {
                self.fight_state = current;
                if current != self.fight_prev {
                    send(current, &mut self.fight_events, &mut self.fight_sent);
                }
            }
        }
        self.fight_prev = self.fight_state;
        self.fight_state = FIGHT_CLEAR;
    }

    /// Педали игрока на этот шаг: путь (въезд, выезд, путь скрипта), в городе — стоит, в катсцене —
    /// что держала машина, иначе — клавиши.
    fn player_input(&mut self, level: &Level, keys: physics::Input) -> physics::Input {
        // Сеть: катсцена хоста — гость стоит.
        if self.net_cine_on() {
            return physics::Input { auto_brake: true, ..Default::default() };
        }
        let cinematic = self.cinematic_mode();
        if !cinematic {
            self.player.script_horn = false;
            self.held = keys;
        }
        if self.ext_paths.contains_key(&self.entities.first().copied().flatten().unwrap_or(-1)) {
            if let Some(i) = self.ext_path_input(level, Who::Player, None) {
                return i;
            }
        }
        // Сеть: в разговоре — как в городе (в одиночной игре разговор держит мир). Решение пользователя 27.10.2026.
        if self.in_town.is_some() || (self.talk_stop && self.net.is_some()) {
            return physics::Input { auto_brake: true, ..Default::default() };
        }
        if cinematic { self.held } else { keys }
    }

    /// `IM_CAR_LIGHTS`: фары машины игрока переключаются (`ActivateHeadLights`).
    pub fn toggle_headlights(&mut self) {
        let on = !self.player.headlights();
        self.player.set_headlights(on);
    }

    /// `IM_CAR_GET_OUT_OF_DIFFICULT_PLACE` → `Vehicle::GetOutOfDifficultPlace`: машину вытащат на её ходе.
    pub fn request_unstuck(&mut self) {
        self.unstuck = true;
    }

    /// `Vehicle::SetGamePositionOnGround(pos, true, false)` машине по номеру связи (0 — игрок): высота точки не важна —
    /// земля под ней лучом сверху (`GetHeightWithCollisions`: с 3000 м, с постройками и дорогами), над ней — высота
    /// колеса (`hover_height`, без колёс — половина высоты машины), курс прежний, наклон — по нормали рельефа (`getNormal`).
    fn put_on_ground(&mut self, level: &Level, n: usize, pos: Vec3) {
        let ground = self.physics.ground_for_vehicle(pos.x, pos.z).unwrap_or_else(|| level.terrain.height(pos.x, pos.z));
        if let Some((body, at, rot)) = self.ground_pose(level, n, pos, ground) {
            self.physics.place_car(body, at, rot);
        }
    }

    /// Поза `put_on_ground` над опорой `ground`: тело машины, место и поворот (`None` — прежний).
    fn ground_pose(&self, level: &Level, n: usize, pos: Vec3, ground: f32) -> Option<(physics::RigidBodyHandle, Vec3, Option<Quat>)> {
        let unit = self.unit_by_link(n)?;
        let hover = unit.car.hover_height().unwrap_or(unit.size.y * 0.5);
        let h = |x: f32, z: f32| level.terrain.height(x, z);
        let normal = Vec3::new(h(pos.x - 1.0, pos.z) - h(pos.x + 1.0, pos.z), 2.0, h(pos.x, pos.z - 1.0) - h(pos.x, pos.z + 1.0)).normalize();
        let place = self.physics.car_transform(&unit.car);
        let dir = place.z_axis.truncate();
        let projected = dir - normal * dir.dot(normal);
        let rot = (projected.length_squared() > 0.001).then(|| {
            let z = projected.normalize();
            Quat::from_mat3(&Mat3::from_cols(normal.cross(z), normal, z))
        });
        let body = unit.car.body();
        // Высота — как у оригинала (колесо + 0,1 м над опорой в точке), без прежнего метра запаса (issue #45): он ронял
        // машину в катсценах, а тягач с прицепом гремел о землю (решение пользователя 03.11.2026, #78). Опора по правилу
        // слоёв (`smartCollideWithTowns`) бывает ниже пола города (начало выезда из Сели — рельеф в 2,3 м под площадкой):
        // ODE оригинала колёса из пола выталкивает мягко, а Rapier раскачивал Белаз до сотен км/ч. Колесо, ушедшее бы в
        // пол (луч от верха колеса вниз), поднимает машину ровно на свою глубину.
        let at = Vec3::new(pos.x, ground + hover, pos.z);
        let turn = rot.unwrap_or_else(|| Quat::from_mat4(&place));
        let lift = unit
            .car
            .wheel_bottoms_and_radii()
            .into_iter()
            .filter_map(|(b, r)| {
                let bottom = at + turn * b;
                let top = bottom + Vec3::Y * (2.0 * r);
                self.physics.ray_distance(&unit.car, top, -Vec3::Y, 2.0 * r).map(|d| 2.0 * r - d)
            })
            .fold(0.0f32, f32::max);
        Some((body, at + Vec3::Y * lift, rot))
    }

    /// Машина игрока едет по внешнему пути (`bIsMovingAlongExternalPath`): клавиши её не ведут.
    pub fn player_on_ext_path(&self) -> bool {
        self.entities.first().copied().flatten().is_some_and(|id| self.ext_paths.contains_key(&id))
    }

    /// Угол обзора камеры по вертикали для `Camera::fov`: у камеры катсцены — `fov` оригинала, у камеры игрока — опция
    /// (решение пользователя 02.11.2026, issue #67: катсцены она не трогает).
    pub fn camera_fov(&self, aspect: f32) -> f32 {
        crate::camera::Camera::fov_y_from_x(if self.cine_owned { self.cine_fov } else { self.fov }, aspect)
    }

    /// Идёт катсцена (`GS_CINEMATIC`): клавиши игры не действуют.
    pub fn cinematic_mode(&self) -> bool {
        self.script.as_ref().is_some_and(|s| s.shared.borrow().cine.mode == crate::cinematic::Mode::Cinematic)
    }

    /// Выходное затемнение последнего ролика: оно идёт и под модальным окном (`HandleCinematic` — по
    /// немасштабированному времени кадра), иначе сообщение из `GE_END_CINEMATIC` остаётся под чёрным экраном.
    pub fn cinematic_exit_fade(&self) -> bool {
        self.script.as_ref().is_some_and(|s| s.shared.borrow().cine.state == crate::cinematic::State::ExitFadeIn)
    }

    /// Видна панель затемнения катсцены (`IW_WND_CINEMA_FADE_PANEL`): пока она видна, окна импульсов не получают
    /// (`TruxxUiManager::HandleImpulse`), хотя повторный пропуск в затемнении выхода уже вернул режим игры.
    pub fn cinema_fade_shown(&self) -> bool {
        self.cinema_view().fade.is_some()
    }

    /// Главное меню ещё ждёт первого облёта: катсцены не было, а скрипт ещё может её начать. Облёт заводит въезд в зону
    /// (`GE_OBJECT_ENTERS_LOCATION`), а машину создаёт стартовый триггер: локация видит её только шагом позже, в свои
    /// первые кадры (`m_numFramesPassed <= 2`). До того экран чёрный, как первый кадр затемнения облёта, — иначе видны
    /// машина и меню (решение пользователя 04.11.2026, №148: у оригинала меню затемнено сразу).
    pub fn menu_intro_pending(&self) -> bool {
        self.script.as_ref().is_some_and(|s| {
            let sh = s.shared.borrow();
            !sh.cine.started && sh.world_steps < 3
        })
    }

    /// Пора меню гибели (`OnGameModeChanged`: из катсцены в игру при погибшем игроке): игрок погиб, облёт остова
    /// (`PlayerDead`) позван и кончился.
    pub fn death_menu_due(&self) -> bool {
        self.game_over && self.dead_call.is_none() && !self.cinematic_mode()
    }

    /// Катсцена для интерфейса: панель, затемнение, спрятан ли интерфейс игры.
    pub fn cinema_view(&self) -> crate::cinematic::View {
        if let Some(v) = self.net_cine_view() {
            return v;
        }
        self.script.as_ref().map(|s| s.shared.borrow().cine.view()).unwrap_or_default()
    }

    /// Катсцена просит закрыть модальные окна (`CloseAllModalWithCancelRet`) — один раз.
    pub fn take_close_modals(&self) -> bool {
        self.script.as_ref().is_some_and(|s| std::mem::take(&mut s.shared.borrow_mut().cine.close_modals))
    }

    /// Ход катсцены за кадр: до шага мира (`after == false`) и после него (`HandleCinematic(0)`,
    /// поворот камеры, панель катсцены).
    pub fn cinematic_frame(&mut self, dt: f32, after: bool) {
        let Some(script) = self.script.as_ref() else { return };
        // Машины-цели — на месте, где их рисует кадр (`render_alpha`), а не после последнего шага.
        {
            let mut sh = script.shared.borrow_mut();
            let targets = [sh.cine.cur.look_at_id, sh.cine.cur.base_id];
            sh.cine_poses.clear();
            for id in targets.into_iter().filter(|&id| id != -1) {
                let Some(unit) = self.entities.iter().position(|e| *e == Some(id)).and_then(|n| self.unit_by_link(n)) else { continue };
                let place = self.physics.car_transform(&unit.car);
                sh.cine_poses.insert(id, (place.w_axis.truncate(), Quat::from_mat4(&place)));
            }
        }
        if after {
            script.cinematic_after(dt);
        } else {
            script.cinematic(dt);
        }
        // Проверочный `--skip-intro`: катсцены первой секунды карты (вступление) кончаются сразу.
        // Сеть: у гостя свои катсцены кончаются сразу — показывается катсцена хоста.
        if (self.skip_intro.is_some() && self.clock < 1.0) || (self.net_skip_own_cine() && self.cinematic_mode()) {
            script.shared.borrow_mut().cine.finish_now();
        }
    }

    /// Поставить машину игрока в точку (`--car x z рыск`): над землёй, без скорости, без пути.
    pub fn place_player(&mut self, level: &Level, [x, z, yaw]: [f32; 3]) {
        if let Some(id) = self.entities.first().copied().flatten() {
            self.ext_paths.remove(&id);
        }
        let body = self.player.car.body();
        self.physics.place_car(body, Vec3::new(x, level.terrain.height(x, z) + 1.2, z), Some(Quat::from_rotation_y(yaw.to_radians())));
    }

    /// `IM_CINEMATIC_SKIP` (Esc в катсцене) и `IM_CINEMATIC_SKIP_MSG` (пробел — следующее сообщение).
    pub fn skip_cinematic(&mut self, message: bool) {
        // Сеть: катсцену хоста пропускает только хост.
        if self.net_cine_skip_asked() {
            return;
        }
        let Some(script) = self.script.as_ref() else { return };
        let mut sh = script.shared.borrow_mut();
        if sh.cine.mode != crate::cinematic::Mode::Cinematic {
            return;
        }
        if message {
            sh.cine.panel.skip_message();
        } else {
            sh.cine.skip();
        }
    }

    /// Содержимое ящиков для итога прогона: прототипы предметов каждого.
    pub fn chest_contents(&self) -> Vec<Vec<String>> {
        let Some(script) = self.script.as_ref() else { return Vec::new() };
        let sh = script.shared.borrow();
        if std::env::var_os("EXM_DEBUG_CHESTS").is_some() {
            for c in self.chests.iter().filter(|c| !c.gone) {
                let at = self.physics.body_transform(c.body).w_axis.truncate();
                println!("ящик {} {}: {:.1} {:.1} {:.1}", c.entity, sh.world.get(c.entity).map_or("", |e| e.name.as_str()), at.x, at.y, at.z);
            }
        }
        self.chests
            .iter()
            .filter(|c| !c.gone)
            .map(|c| sh.world.repos.get(&c.entity).map_or(Vec::new(), |r| r.items.iter().filter_map(|it| sh.world.get(it.obj)).map(|e| e.prototype.clone()).collect()))
            .collect()
    }

    /// Урон турели (`StaticAutoGun::InflictDamage`): весь идёт в здоровье.
    fn hurt_turret(&mut self, level: &Level, target: usize, raw: f32, attacker: Option<Who>, friends: bool) {
        if self.net_turret_hurt(target, raw, attacker) {
            return;
        }
        if let (false, Some(a)) = (friends, attacker) {
            if self.relations.borrow().value(self.belong(a, level), level.targets[target].belong) >= 3.0 {
                return;
            }
        }
        // Волна «бьёт всех» (`friends`) — только у волн; своя волна игрока союзную турель не трогает (#95).
        if friends && self.player_wave_spares(attacker, level.targets[target].belong) {
            return;
        }
        let belong = level.targets[target].belong;
        if let Some(me) = self.credit_belong(attacker).filter(|&me| self.tolerance(belong, me) != game::OWN && self.target_health[target] > 0.0) {
            let lost = raw.min(self.target_health[target]);
            let victim_id = self.turret_ids.get(target).copied().flatten();
            self.lose_reputation(belong, lost / level.targets[target].max_health.max(1.0), victim_id, me);
        }
        self.set_turret_health(level, target, self.target_health[target] - raw);
    }

    fn set_turret_health(&mut self, level: &Level, target: usize, health: f32) {
        if self.target_health[target] <= 0.0 {
            return;
        }
        let max = level.targets[target].max_health.max(0.0);
        let health = health.clamp(0.0, max);
        if health == 0.0 {
            self.turret_down(target);
        } else {
            self.target_health[target] = health;
            if let (Some(script), Some(id)) = (&self.script, self.turret_ids[target]) {
                if let Some(e) = script.shared.borrow_mut().world.get_mut(id) {
                    e.health = Some((health, max));
                }
            }
        }
    }

    /// Снаряд во что-то попал (`ProcessShellAndBody`): волна орудия и волна снаряда в точке
    /// попадания, прямой урон — чужим (другой группировки) машинам и турелям.
    fn shell_hit(&mut self, game: &Game, level: &Level, shot: Shot, at: Vec3, dir: Vec3, hit: physics::Hit) {
        self.shell_effect(game, level, shot.gun, at, &hit);
        for blast in [shot.shell_blast, shot.gun_blast].into_iter().flatten() {
            self.waves.push(Wave { at, blast, attacker: Some(shot.who), gun: Some(shot.gun) });
        }
        if shot.who == Who::Player {
            self.hits += 1;
            self.hit_kinds[match hit {
                physics::Hit::World(_) => 0,
                physics::Hit::Placement(_) => 1,
                physics::Hit::Breakable(_) | physics::Hit::ScriptedBreakable(_) => 2,
                physics::Hit::Car(_) => 3,
            }] += 1;
        }
        let player_hit = shot.who == Who::Player
            && match hit {
                physics::Hit::Placement(index) => level.placements[index].owner.is_some_and(|t| level.targets[t].belong != shot.belong),
                physics::Hit::Car(collider) => self.owner_of(collider).is_some_and(|(v, _)| v != shot.who && self.belong(v, level) != shot.belong),
                _ => false,
            };
        if let (true, Some(script)) = (player_hit, self.script.as_ref()) {
            let mut sh = script.shared.borrow_mut();
            let level = sh.world.level_name.clone();
            sh.world.stats.add_ratio(crate::stats::HIT_RATIO, &level, 1, 0);
        }
        match hit {
            physics::Hit::Placement(index) => {
                if let Some(target) = level.placements[index].owner {
                    if shot.who != Who::Turret(target) && level.targets[target].belong != shot.belong {
                        self.hurt_turret(level, target, shot.damage, Some(shot.who), false);
                    }
                }
            }
            // Ломаемый объект снаряд не ломает (`CollideVehicleAndBreakableObject`): взрывоопасный выпускает свою волну, если
            // стрелок — тело в мире (машина, не турель); ломают волны.
            physics::Hit::Breakable(index) => {
                if !matches!(shot.who, Who::Turret(_)) {
                    self.breakable_wave(game, level, index);
                }
            }
            physics::Hit::ScriptedBreakable(id) => {
                if !matches!(shot.who, Who::Turret(_)) {
                    if let Some((proto, at)) = self.scripted_breakable_at(id) {
                        if let Some(blast) = game.prototype_attr(&proto, "BlastWave").and_then(|b| game.blast(b.trim())) {
                            self.waves.push(Wave { at, blast, attacker: None, gun: None });
                        }
                    }
                }
            }
            physics::Hit::Car(collider) => {
                // Груз крана (`Obj::InflictDamage`: здоровье — на весь урон).
                if let Some(l) = self.arm_loads.iter().position(|l| !l.gone && l.collider == collider) {
                    if !self.net_arm_hurt(l, shot.damage, Some(shot.who)) { self.hurt_arm_load(game, l, shot.damage); }
                    return;
                }
                // Пешеход (`CollidePhysicUnitAndShell`): гибнет, засчитан стрелку, кукла летит от пули с силой
                // `ai_ragdoll_shell_coeff`.
                if let Some(&walker) = self.walker_colliders.get(&collider) {
                    let by = self.entity_of(shot.who);
                    self.kill_walker(walker, by, Some((at, game.config_f32("ai_ragdoll_shell_coeff", 12.0))), crate::anim::DEATH1);
                    return;
                }
                let Some((victim, part)) = self.owner_of(collider) else { return };
                if victim == shot.who || self.belong(victim, level) == shot.belong {
                    return;
                }
                if victim == Who::Player && matches!(shot.who, Who::Turret(_) | Who::Other(_)) {
                    self.enemy_hits += 1;
                }
                if victim == Who::Player {
                    self.met_gun(Some(shot.gun));
                }
                // Снаряд: точка попадания и направление полёта (`DamageInfo::hitPos`, `hitDir`), декаль орудия (`decalId`).
                let decal = self.gun_names.get(shot.gun).and_then(|g| crate::decals::catalog(game).of_gun(game, g));
                self.hurt_unit(game, level, victim, part, shot.damage, shot.kind, Some(shot.who), Agent::Shell, false, Some((at, dir, -dir, decal)));
                // Пушки и ракеты (`BLAST`) оставляют небольшую вмятину, пули и лазеры — нет.
                if shot.kind == BLAST {
                    self.dent_unit(victim, part, at, dir, crate::deform::shell(self.deform), false);
                }
            }
            physics::Hit::World(_) => {}
        }
    }

    /// Тип взрыва орудия (`ExplosionType`, `DynamicScene::GetExplosionType`).
    fn explosion_type(&self, game: &Game, gun: usize) -> String {
        self.gun_names.get(gun).and_then(|g| game.prototype_attr(g, "ExplosionType")).unwrap_or("").trim().to_string()
    }

    /// Эффект попадания снаряда (`ProcessShellAndBody`): рельеф — `ET_PS_<взрыв><брызги грунта>EXPLOSION`, дорога —
    /// `…ROADEXPLOSION`, постройка — `…STATICSEXPLOSION`, машина и прочие тела — `…VEHICLEEXPLOSION`, ломаемый объект —
    /// `ET_PS_<взрыв><EffectType>HIT` (`GetBoShellEffectName`).
    fn shell_effect(&mut self, game: &Game, level: &Level, gun: usize, at: Vec3, hit: &physics::Hit) {
        let e = self.explosion_type(game, gun);
        let name = match hit {
            physics::Hit::World(physics::Surface::Land) => format!("ET_PS_{e}{}EXPLOSION", self.physics.splash_at(at.x, at.z)),
            physics::Hit::World(physics::Surface::Road) => format!("ET_PS_{e}ROADEXPLOSION"),
            physics::Hit::World(physics::Surface::Statics) | physics::Hit::Placement(_) => format!("ET_PS_{e}STATICSEXPLOSION"),
            physics::Hit::Car(_) => format!("ET_PS_{e}VEHICLEEXPLOSION"),
            physics::Hit::Breakable(index) => {
                let t = game.prototype_attr(&level.placements[*index].prototype, "EffectType").unwrap_or("").trim();
                format!("ET_PS_{e}{t}HIT")
            }
            physics::Hit::ScriptedBreakable(id) => {
                let proto = self.scripted_breakable_at(*id).map(|(proto, _)| proto);
                let t = proto.as_deref().and_then(|p| game.prototype_attr(p, "EffectType")).unwrap_or("").trim();
                format!("ET_PS_{e}{t}HIT")
            }
        };
        self.effect(&name, at);
    }

    /// Взрывная волна (`BlastWave::CollideBlastWaveAndPhysicObj`): каждой задетой части машины —
    /// урон и толчок, ослабленные расстоянием и поделённые на число частей; ломаемые объекты
    /// сносит, если толчок сильнее их порога. Бьёт и своих.
    fn blast(&mut self, game: &Game, level: &Level, wave: Wave) {
        self.wave_count += 1;
        let Wave { at, blast, attacker, gun } = wave;
        // Пешеходы в шаре волны гибнут (`CollidePhysicUnitAndBlastWave`: `AT_DEATH1`, `SetState(DEAD)`); засчитан —
        // хозяин орудия.
        let near: Vec<i32> = self.script.as_ref().map_or(Vec::new(), |s| {
            let sh = s.shared.borrow();
            sh.world.walkers.iter().filter(|(_, w)| w.dead.is_none()).filter_map(|(&id, _)| sh.world.get(id).filter(|e| e.alive && e.pos.distance(at) < blast.radius).map(|_| id)).collect()
        });
        let by = attacker.filter(|_| gun.is_some()).and_then(|w| self.entity_of(w));
        // Толчок кукле — от места волны с её силой, не больше 20.
        for id in near {
            self.kill_walker(id, by, Some((at, blast.force.min(20.0))), crate::anim::DEATH1);
        }
        // `BlastWave::Update`: эффект волны (`Effect`) на первом шаге.
        if let Some(effect) = blast.proto.and_then(|p| game.prototype_order().get(p)).and_then(|p| game.prototype_attr(p, "Effect")).map(|e| e.trim().to_string()).filter(|e| !e.is_empty()) {
            self.effect(&effect, at);
            self.shake_events.push((at, blast.radius, blast.damage));
        }
        // Часть — один раз на волну: у части бывает несколько коробок (подрезанный низ), колесо бьёт по шасси.
        let mut struck: Vec<(Who, usize)> = Vec::new();
        for hit in self.physics.sphere_hits(at, blast.radius) {
            match hit {
                physics::Hit::Car(collider) => {
                    if let Some(l) = self.arm_loads.iter().position(|l| !l.gone && l.collider == collider) {
                        let dist = self.physics.body_transform(self.arm_loads[l].body).w_axis.truncate().distance(at);
                        let damage = blast.damage_at(dist);
                        if !self.net_arm_hurt(l, damage, attacker) { self.hurt_arm_load(game, l, damage); }
                        continue;
                    }
                    let Some((victim, part)) = self.owner_of(collider) else { continue };
                    if struck.contains(&(victim, part)) {
                        continue;
                    }
                    struck.push((victim, part));
                    let Some(unit) = self.unit(victim) else { continue };
                    let center = unit.part_matrix(part, self.physics.car_transform(&unit.car)).w_axis.truncate();
                    let (dist, parts) = (center.distance(at), unit.real_parts as f32);
                    let push = ((center - at).normalize_or_zero() + Vec3::Y * 0.1).normalize_or(Vec3::Y) * blast.force_at(dist) / parts;
                    let body = unit.car.body();
                    self.physics.push_car(body, push);
                    if victim == Who::Player {
                        self.met_gun(gun);
                    }
                    // Волна: касание шара с частью — точка на части к центру волны, нормаль от центра.
                    let n = (center - at).normalize_or(Vec3::Y);
                    self.hurt_unit(game, level, victim, part, blast.damage_at(dist) / parts, BLAST, attacker, Agent::Wave, true, Some((center, n, -n, None)));
                    let near = 1.0 - dist / blast.radius.max(1e-3);
                    self.dent_unit(victim, part, at, n, crate::deform::wave(near, self.deform), true);
                }
                physics::Hit::Breakable(index) => {
                    let Some(threshold) = self.physics.breakable_threshold(index) else { continue };
                    let force = blast.force_at(level.placements[index].pos.distance(at));
                    if force <= game.config_f32("ai_bo_activate_coeff", 0.01) * threshold {
                        continue;
                    }
                    // Уничтожимый разлетается обломками от волны, неуничтожимый пропадает с эффектом попадания по нему
                    // (`GetBoShellEffectName` от типа взрыва волны).
                    self.physics.remove_breakable(index);
                    let p = &level.placements[index];
                    let destroyable = p.breakable.is_some_and(|b| b.destroyable);
                    let removing = (!destroyable).then(|| {
                        let e = gun.map_or_else(|| first_explosion_type(game), |g| self.explosion_type(game, g));
                        format!("ET_PS_{e}{}HIT", game.prototype_attr(&p.prototype, "EffectType").unwrap_or("").trim())
                    });
                    self.breaks.push(BreakEvent { placement: index, removed: true, cause: destroyable.then_some((at, force)), removing });
                }
                physics::Hit::Placement(index) => {
                    let Some(target) = level.placements[index].owner else { continue };
                    let parts = level.targets[target].parts.len().max(1) as f32;
                    let dist = level.placements[index].pos.distance(at);
                    self.hurt_turret(level, target, blast.damage_at(dist) / parts, attacker, true);
                }
                physics::Hit::ScriptedBreakable(id) => {
                    let Some((proto, pos)) = self.scripted_breakable_at(id) else { continue };
                    let threshold = game.prototype_f32(&proto, "CriticalHitEnergy").unwrap_or(0.0);
                    if blast.force_at(pos.distance(at)) > game.config_f32("ai_bo_activate_coeff", 0.01) * threshold {
                        self.scripted_breaks.push((id, true));
                    }
                }
                physics::Hit::World(_) => {}
            }
        }
    }

    /// Орудия стрелка `who`: доворот к `aim`, перезарядка и, если `firing`, выстрелы.
    /// Орудия носителя: доворот к `aim`, огонь по `firing`. `gate` — для ИИ: точка прицела и цель;
    /// орудие стреляет, только если точка в его дальности, линию огня ничто не закрывает (кроме
    /// самой цели) и ствол смотрит на неё (`WeaponFirer::FireFromWeaponsIfPossible`).
    #[allow(clippy::too_many_arguments)]
    /// Брызги колёс за шаг (`MakeSplash` из `CollideWheelAndAsphalt`/`CollideWheelAndLandscape`, `Wheel::Update`): колесо,
    /// чей обод крутится быстрее или медленнее хода больше `skidDeltaSpeed`, держит эффект поверхности под собой —
    /// дорога `ET_PS_<тип колеса>ROADSMOKE`, грунт `ET_PS_<тип колеса><брызги тайла>SPLASH`, у тормозящей машины
    /// (`bIsBraking`: тормоз сильнее самоторможения) или колеса под ручником — с `_BRAKE`: свист шин. При смене
    /// поверхности или режима торможения прежний эффект отпускается. Удар о землю быстрее 2 м/с — `ET_PS_WHEEL_HIT`
    /// (не чаще раза в 0,1 с). Колесо не скользит —
    /// эффект отпускается доиграть.
    ///
    /// Скользящее колесо оставляет и след (`TraceSkid`): на первом шаге скольжения полоса заводится, дальше каждый шаг —
    /// сечение в точке касания, поднятой по нормали на десятую радиуса (не выше 0,1).
    fn wheel_splashes(&mut self, game: &Game, level: &Level) {
        let skid = game.config_f32("skidDeltaSpeed", 5.0);
        let min_dist = game.config_f32("skidMinDist", 2.0);
        let opaque = game.config_str("skidOpaque").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(127).clamp(0, 255) as u8;
        self.trace_step += 1;
        for t in self.wheel_hit_timer.values_mut() {
            *t += physics::STEP;
        }
        for s in self.splashes.values_mut() {
            s.made = false;
        }
        let cars: Vec<_> = std::iter::once(&self.player)
            .chain(self.others.iter())
            .filter(|u| !u.dead && !u.hidden)
            .map(|u| (u.car.body(), self.physics.wheel_touches(&u.car)))
            .collect();
        let wet = self.water_splashes(level);
        // Лужи в дождь (№319, у оригинала нет): колесо, катящееся по луже, брызжет водой, как в воде, — вместо
        // брызг грунта. Лужа — там же, где её рисует шейдер (`puddles::Field`), с половины её доли.
        let puddle_wet = self.weather.as_ref().map_or(0.0, |w| w.wet());
        let dust_on = crate::dust::enabled();
        self.dust.begin();
        for (body, touches) in cars {
            for t in touches {
                let id = (body, t.wheel);
                if puddle_wet > 0.0
                    && !wet.contains(&id)
                    && t.velocity.length() >= 1.0
                    && self.puddles.depth(t.point.x, t.point.z, puddle_wet, t.road) > 0.5
                {
                    let flat = Vec3::new(t.velocity.x, 0.0, t.velocity.z);
                    let turn = if flat.length_squared() > 1.0e-6 { glam::Quat::from_rotation_arc(Vec3::Z, flat.normalize()) } else { glam::Quat::IDENTITY };
                    if std::env::var_os("EXM_DEBUG_PUDDLES").is_some() && !self.splashes.get(&id).is_some_and(|s| s.surface.as_deref() == Some(WATER_SPLASH_TYPE)) {
                        println!("t={:.1} с: лужа: колесо {} в {:.1} {:.1}, {:.1} м/с", self.clock, t.wheel, t.point.x, t.point.z, t.velocity.length());
                    }
                    self.hold_water_splash(id, t.point, turn);
                    continue;
                }
                if t.slip > skid {
                    let (index, generation) = body.into_raw_parts();
                    let owner = ((index as u64) << 32 | generation as u64, t.wheel);
                    if !self.traces.started(owner) {
                        self.traces.start(owner, t.soil, self.trace_step);
                    } else {
                        let at = t.point + t.normal * (t.radius * 0.1).min(0.1);
                        self.traces.add(at, t.axle, t.width, owner, t.soil, true, self.trace_step, min_dist, opaque);
                    }
                    let brake = if t.braking { "_BRAKE" } else { "" };
                    let (surface, effect) = if t.road {
                        (None, format!("ET_PS_{}ROADSMOKE{brake}", t.effect_type))
                    } else {
                        let splash = self.physics.splash_at(t.point.x, t.point.z);
                        (Some(splash.to_string()), format!("ET_PS_{}{splash}SPLASH{brake}", t.effect_type))
                    };
                    // Колесо в воде держит брызги воды (`CollideWheelAndWater`): у оригинала оба коллайдера сменяли бы
                    // эффект друг друга каждый шаг, порядок их вызова не задан — вода главнее (отступление).
                    if wet.contains(&id) {
                        continue;
                    }
                    if self.splashes.get(&id).is_some_and(|s| s.surface != surface || s.effect != effect) {
                        if let Some(key) = self.splashes.remove(&id).and_then(|s| s.key) {
                            self.splash_free.push(key);
                        }
                    }
                    let s = self.splashes.entry(id).or_insert(Splash { effect, surface, at: t.point, turn: glam::Quat::IDENTITY, key: None, made: true });
                    s.at = t.point;
                    s.made = true;
                    let timer = self.wheel_hit_timer.entry(id).or_insert(f32::MAX);
                    if t.normal.dot(t.velocity).abs() > 2.0 && *timer > 0.1 {
                        *timer = 0.0;
                        self.effects.push(("ET_PS_WHEEL_HIT".to_string(), Mat4::from_translation(t.point)));
                    }
                } else if dust_on && !t.road && !wet.contains(&id) {
                    let speed = Vec3::new(t.velocity.x, 0.0, t.velocity.z).length();
                    let splash = self.physics.splash_at(t.point.x, t.point.z);
                    self.dust.hold(body, t.wheel, &t.effect_type, t.point, crate::dust::density(speed, splash, puddle_wet));
                }
            }
        }
        self.dust.end(physics::STEP);
        let gone: Vec<_> = self.splashes.iter().filter(|(_, s)| !s.made).map(|(id, _)| *id).collect();
        for id in gone {
            if let Some(key) = self.splashes.remove(&id).and_then(|s| s.key) {
                self.splash_free.push(key);
            }
        }
    }

    /// Брызги в воде за шаг: колесо (`CollideWheelAndWater`) и часть корпуса (`CollideVehicleAndWater`), пересекающие
    /// поверхность воды (у оригинала вода — плоские треугольники на её уровне: касание — только пока тело пересекает
    /// поверхность), при скорости колеса или машины от 1 м/с держат `ET_PS_WATERSPLASH` в точке касания (над серединой
    /// колеса или коробки части на уровне воды) с поворотом колеса или машины. Возвращает колёса с брызгами воды.
    fn water_splashes(&mut self, level: &Level) -> std::collections::HashSet<(physics::RigidBodyHandle, usize)> {
        let mut wet = std::collections::HashSet::new();
        let mut made = Vec::new();
        for u in std::iter::once(&self.player).chain(self.others.iter()).filter(|u| !u.dead && !u.hidden) {
            let body = u.car.body();
            for (i, pose, velocity, radius) in self.physics.wheel_poses(&u.car) {
                let p = pose.w_axis.truncate();
                let surface = level.water.level_at(p.x, p.z);
                if surface > 0.0 && p.y - radius < surface && p.y + radius > surface && velocity.length() >= 1.0 {
                    let (_, turn, _) = pose.to_scale_rotation_translation();
                    wet.insert((body, i));
                    made.push(((body, i), Vec3::new(p.x, surface, p.z), turn));
                }
            }
            if self.physics.car_velocity(&u.car).length() < 1.0 {
                continue;
            }
            let m = self.physics.car_transform(&u.car);
            let (_, turn, _) = m.to_scale_rotation_translation();
            let mut parts = Vec::new();
            for (_, part, center, half) in self.physics.car_boxes(&u.car) {
                if parts.contains(&part) {
                    continue;
                }
                let mid = m.transform_point3(center);
                let reach = m.x_axis.y.abs() * half.x + m.y_axis.y.abs() * half.y + m.z_axis.y.abs() * half.z;
                let surface = level.water.level_at(mid.x, mid.z);
                if surface > 0.0 && mid.y - reach < surface && mid.y + reach > surface {
                    parts.push(part);
                    // Части — номера после колёс, чтобы не делить брызги с колесом того же номера.
                    made.push(((body, WATER_PART + part), Vec3::new(mid.x, surface, mid.z), turn));
                }
            }
        }
        for (id, at, turn) in made {
            self.hold_water_splash(id, at, turn);
        }
        wet
    }

    /// Брызги воды `ET_PS_WATERSPLASH` на колесе или части (`id`) в точке `at`: прежние брызги другой поверхности
    /// отпускаются доиграть.
    fn hold_water_splash(&mut self, id: (physics::RigidBodyHandle, usize), at: Vec3, turn: glam::Quat) {
        if self.splashes.get(&id).is_some_and(|s| s.surface.as_deref() != Some(WATER_SPLASH_TYPE)) {
            if let Some(key) = self.splashes.remove(&id).and_then(|s| s.key) {
                self.splash_free.push(key);
            }
        }
        let s = self.splashes.entry(id).or_insert(Splash {
            effect: "ET_PS_WATERSPLASH".into(),
            surface: Some(WATER_SPLASH_TYPE.into()),
            at,
            turn,
            key: None,
            made: true,
        });
        (s.at, s.turn, s.made) = (at, turn, true);
    }

    /// Трассер от `from` до `to` (мир): у машины начало — в осях её корпуса `owner`, чтобы ехало с ней; конец
    /// остаётся в мире — в осях корпуса он мотался за поворотом и креном машины на сотни метров дальности.
    fn push_tracer(&mut self, who: Who, owner: Mat4, from: Vec3, to: Vec3, life: f32) {
        match self.unit(who).map(|u| u.car.body()) {
            Some(body) => {
                let inverse = owner.inverse();
                self.tracers.push((inverse.transform_point3(from), to, life, Some(body)));
            }
            None => self.tracers.push((from, to, life, None)),
        }
    }

    /// Трассер пули эффектом (`BulletLauncher::_LaunchShells`): узел в 20 м впереди дула по лучу пули, в осях ствола.
    #[allow(clippy::too_many_arguments)]
    fn push_tracer_fx(&mut self, who: Who, index: usize, owner: Mat4, effect: &str, from: Vec3, way: Vec3, end: Vec3, at: Vec3) {
        let to_barrel = self.gun(who, index).barrel(owner).inverse();
        let local = to_barrel * Mat4::from_translation(from + way * 20.0);
        // Дуло — в осях ствола, как и узел: частицы рождаются в `sync`, когда машина уже сдвинулась с шага выстрела, и
        // начало трассера в мировых координатах шага отставало от ствола на ходу.
        let from = to_barrel.transform_point3(from);
        self.tracer_fx.push(TracerFx { effect: effect.to_string(), gun: (who, index), local, from, end, at, key: None, life: TRACER_FX_LIFE });
    }

    /// Ствол орудия в мире сейчас — для узла трассера в `sync`; машины нет на карте — `None`.
    fn barrel_now(&self, (who, index): (Who, usize)) -> Option<Mat4> {
        let (owner, gun) = match who {
            Who::Turret(t) => {
                let turret = self.turrets.iter().find(|x| x.target == t)?;
                (turret.world, &turret.gun)
            }
            _ => {
                let unit = self.unit(who)?;
                let body = unit.car.body();
                if !self.physics.has_body(body) {
                    return None;
                }
                (self.physics.body_transform(body), unit.guns.get(index)?)
            }
        };
        Some(gun.barrel(owner))
    }

    fn work_guns(&mut self, game: &Game, level: &Level, who: Who, owner: Mat4, aim: Option<Vec3>, firing: bool, gate: Option<(Vec3, Option<Who>)>) {
        let count = match who {
            Who::Turret(_) => 1,
            _ => self.unit(who).map_or(0, |u| u.guns.len()),
        };
        let belong = self.belong(who, level);
        // Орудия игрока стреляют группами (`WeaponGroupManager::KeepFire`): орудие вне групп молчит.
        let groups = (who == Who::Player).then(|| self.script.as_ref().map(|s| s.shared.borrow().world.weapon_groups.clone()).unwrap_or_default());
        let all_firing = firing;
        let net_fire = self.unit(who).and_then(|u| u.net_fire);
        if let Some(u) = self.unit_mut(who) {
            u.aimed = aim;
        }
        for index in 0..count {
            let firing = match (&groups, net_fire) {
                (_, Some(mask)) => index < 16 && mask & (1 << index) != 0,
                (Some(g), None) => all_firing && g.group_of(&self.gun(who, index).spec.slot).is_some_and(|i| self.input.fire_groups[i]),
                (None, None) => all_firing,
            };
            // Прочность орудия на нуле — оно молчит (`IsDurabilityEnoughForFiring`).
            let durable = self.unit(who).is_none_or(|u| {
                let p = &u.parts[u.guns[index].base];
                p.attached() && (p.max_durability <= 0.0 || p.durability > 0.0)
            });
            // Износ снижает характеристики (решение пользователя 11.11.2026, №238, `gunwear.rs`).
            let wear = self.unit(who).map_or(1.0, |u| {
                let p = &u.parts[u.guns[index].base];
                crate::gunwear::factor(p.durability, p.max_durability)
            });
            self.gun_mut(who, index).wear = wear;
            let action_dist = self.gun(who, index).spec.action_dist;
            let kind = self.gun(who, index).spec.kind;
            // Залповая установка (в начале залпа) и молния сами ищут врагов вокруг.
            let volley_idle = self.gun(who, index).volley_targets.is_empty();
            let enemies = match kind {
                GunKind::Rocket { volley: true } if firing && volley_idle && durable => self.enemies_near(who, action_dist, level),
                GunKind::Thunderbolt if firing => self.enemies_near(who, action_dist, level),
                _ => Vec::new(),
            };
            // `RocketVolleyLauncher::Fire`: залп начинается, если его нет, — цель на каждое дуло, пока хватает обоймы:
            // ближние враги по порядку, а если их меньше дул — случайные из них (`rand()`). Прицел ИИ (`gate`) решает
            // только начало: дальше залп идёт сам (`Update` → `_TryToLaunch`), как бы ни менялись враги и спуск.
            if matches!(kind, GunKind::Rocket { volley: true }) && !enemies.is_empty() {
                let starts = match gate {
                    Some((point, target)) => self.gun_sees(who, index, owner, point, target),
                    None => true,
                };
                if starts {
                    let gun = self.gun(who, index);
                    let count = gun.shells.min(gun.spec.muzzles.len() as u32) as usize;
                    let mut queue = Vec::with_capacity(count);
                    for i in 0..count {
                        let target = match enemies.get(i) {
                            Some(&w) => w,
                            None => {
                                let r = self.script.as_ref().map_or(0, |s| s.shared.borrow_mut().rand.next()) as usize;
                                enemies[r % enemies.len()]
                            }
                        };
                        queue.push(target);
                    }
                    self.gun_mut(who, index).volley_targets = queue;
                }
            }
            let locked = match who {
                Who::Player => self.locked,
                Who::Turret(t) => self.turrets.iter().find(|x| x.target == t).and_then(|x| x.enemy),
                // Цель ИИ (`Gun::SetTargetId`): по ней наводятся ракеты.
                Who::Other(_) => gate.and_then(|g| g.1),
            };
            let gravity = self.physics.gravity();
            let gun = self.gun_mut(who, index);
            gun.step();
            gun.update_node_action();
            if let Some(point) = aim {
                gun.aim_at(owner, point, gravity);
            }
            let mut trigger = firing;
            match kind {
                GunKind::Idle => trigger = false,
                // Залп идёт, пока очередь целей не пуста; без врагов рядом он и не начинается (очередь пуста).
                GunKind::Rocket { volley: true } => trigger = !gun.volley_targets.is_empty(),
                GunKind::Thunderbolt => trigger = firing && !enemies.is_empty(),
                // Залп мортир (`MortarVolleyLauncher::Fire`: `_DoFire` на каждое дуло). Отступление (решение пользователя
                // 28.10.2026): дул стреляет не больше, чем снарядов в обойме. У оригинала стреляют все, и беззнаковая
                // обойма уходит через ноль в 4294967295 — почти бесконечный запас mars после перезарядки 1–2 снарядов.
                GunKind::Mortar if gun.spec.salvo => {
                    if gun.volley == 0 && firing {
                        gun.volley = gun.shells.min(gun.spec.muzzles.len() as u32);
                    }
                    trigger = gun.volley > 0;
                }
                _ => {}
            }
            let volley_rockets = matches!(kind, GunKind::Rocket { volley: true });
            if let (true, false, Some((point, target))) = (trigger, volley_rockets, gate) {
                trigger = self.gun_sees(who, index, owner, point, target);
            }
            let gun = self.gun_mut(who, index);
            // `Gun::Fire`: спуск жмут, только если стрелять можно — в перезарядке узел уходит в покой (без пламени и
            // звука выстрела). Залп ракет стреляет `_DoFire` напрямую: проверка только темпа (обойма на залп хватает).
            gun.is_firing = trigger && (volley_rockets || gun.can_fire(durable));
            if !gun.is_firing {
                if gun.spec.salvo {
                    gun.volley = 0;
                }
                continue;
            }
            let recoil_axis = gun.recoil_axis(owner);
            let Some((from, dir)) = gun.fire(owner) else { continue };
            // `_TryToLaunch`: цель выпущенной ракеты уходит из очереди.
            let volley_target = (volley_rockets && !gun.volley_targets.is_empty()).then(|| gun.volley_targets.remove(0));
            // `Gun::_Shot`: выстрел был только что.
            gun.just_shot = true;
            gun.was_shot = true;
            gun.volley = gun.volley.saturating_sub(1);
            // Следующее дуло залпа — без ожидания темпа (`m_timeFromLastShot = 1000000`), шагом позже.
            if gun.spec.salvo && gun.volley > 0 {
                gun.since_shot = 1e6;
            }
            let spec = gun.spec.clone();
            let gun_id = match self.gun_names.iter().position(|n| *n == spec.prototype) {
                Some(i) => i,
                None => {
                    self.gun_names.push(spec.prototype.clone());
                    self.gun_names.len() - 1
                }
            };
            // Износ (№238): урон попадания и урон волн выстрела × k; радиус и толчок волны — прежние.
            let worn_blast = |b: Option<crate::game::Blast>| b.map(|b| crate::game::Blast { damage: b.damage * wear, ..b });
            let shot = Shot { who, belong, damage: spec.damage * wear, kind: spec.damage_type, gun_blast: worn_blast(spec.blast), shell_blast: worn_blast(spec.shell.blast), gun: gun_id };
            if who == Who::Player {
                if let Some(script) = self.script.as_ref() {
                    let mut sh = script.shared.borrow_mut();
                    let level = sh.world.level_name.clone();
                    let st = &mut sh.world.stats;
                    st.add_int(crate::stats::SHELLS_EMITTED, &level, 1);
                    st.add_favorite(crate::stats::FAVORITE_GUN, &level, &spec.prototype);
                    st.add_ratio(crate::stats::HIT_RATIO, &level, 0, 1);
                }
            }
            match who {
                Who::Player => self.shots += 1,
                Who::Turret(_) => self.enemy_shots += 1,
                Who::Other(_) => {
                    self.enemy_shots += 1;
                    self.ai_shots += 1;
                }
            }
            if let Some(id) = self.entity_of(who).filter(|_| who != Who::Player) {
                *self.shots_by.entry(id).or_default() += 1;
            }
            // Отдача (`Gun::DoRecoil`): сила против оси дула и чуть вниз, в месте орудия.
            if let (true, Some(body)) = (spec.recoil > 0.0, self.unit(who).map(|u| u.car.body())) {
                let force = -recoil_axis * spec.recoil - Vec3::Y * spec.recoil * 0.3;
                self.physics.force_car_at(body, force, spec.mount.w_axis.truncate());
            }
            let owner_velocity = self.unit(who).map_or(Vec3::ZERO, |u| self.physics.car_velocity(&u.car));
            let flying = |flight: Flight, speed: f32, fly_time: f32| Projectile {
                shot,
                flight,
                pos: from,
                dir,
                speed,
                max_speed: spec.shell.velocity,
                acceleration: spec.shell.acceleration,
                age: 0.0,
                fly_time,
                model: spec.shell.model.clone(),
                handle: None,
                action: None,
            };
            match kind {
                GunKind::Bullet => {
                    for _ in 0..spec.pellets {
                        let way = deviate(dir, crate::gunwear::grouping_angle(spec.grouping_angle, game.death.max_grouping_angle, wear), &mut self.seed);
                        let mut hit = self.ray(who, from, way, spec.firing_range);
                        // Вода — первая на пути луча (`TraceLine` пули с водой, `CollideShellAndWater`): всплеск, пуля гаснет.
                        let wet = water_entry(&level.water, from, way, hit.map_or(spec.firing_range, |h| h.0));
                        if let Some(t) = wet {
                            hit = None;
                            let name = format!("ET_PS_{}WATERSPLASH", self.explosion_type(game, shot.gun));
                            self.effect(&name, from + way * t);
                        }
                        // `BulletLauncher::_LaunchShells`: счёт до трассера — по пуле, только у орудия с его эффектом.
                        let traced = spec.tracer.as_ref().is_some_and(|(_, range)| {
                            let gun = self.gun_mut(who, index);
                            gun.tracer += 1;
                            let due = gun.tracer >= *range;
                            if due {
                                gun.tracer = 0;
                            }
                            due
                        });
                        if let Some((effect, _)) = spec.tracer.as_ref().filter(|_| traced) {
                            let end = from + way * spec.firing_range;
                            let at = wet.map(|t| from + way * t).or(hit.map(|h| from + way * h.0)).unwrap_or(end);
                            self.push_tracer_fx(who, index, owner, effect, from, way, end, at);
                        }
                        if let Some((distance, what)) = hit {
                            self.shell_hit(game, level, shot, from + way * distance, way, what);
                        }
                    }
                }
                GunKind::Rocket { volley } => {
                    let target = if volley { volley_target } else { locked };
                    let drift = owner_velocity;
                    self.projectiles.push(flying(Flight::Rocket { target, radius: spec.shell.turning_radius, launch_dir: dir, circles: 0, angle_limit: spec.angle_limit, drift }, 0.0, spec.shell.fly_time));
                }
                GunKind::Mortar => self.projectiles.push(flying(Flight::Mortar { from, velocity: dir * spec.initial_velocity, gravity }, spec.initial_velocity, spec.shell.fly_time)),
                // Сгусток стартует со скоростью машины и разгоняется сам.
                GunKind::Plasma => self.projectiles.push(flying(Flight::Plasma, owner_velocity.length(), spec.shell.fly_time)),
                GunKind::Thunderbolt => {
                    // Молния бьёт по всем врагам с той стороны машины, где стоит орудие.
                    let side = owner.transform_vector3(Vec3::X);
                    let muzzle_side = (from - owner.w_axis.truncate()).dot(side);
                    // `ThunderboltSegment::Render`: ломаная эффекта снаряда (`ET_PS_ZEUS01_FIRE`) от дула до цели;
                    // без эффекта — прежний отрезок трассера.
                    let effect = game.prototype_attr(&spec.shell.prototype, "Effect").map(str::trim).filter(|e| !e.is_empty()).map(str::to_string);
                    let seg = game.prototype_f32(&spec.shell.prototype, "AverageSegmentLength").unwrap_or(0.1).max(0.01);
                    let to_barrel = self.gun(who, index).barrel(owner).inverse();
                    for enemy in enemies {
                        let at = self.center(enemy, level);
                        if (at - owner.w_axis.truncate()).dot(side) * muzzle_side <= 0.0 {
                            continue;
                        }
                        match effect.clone() {
                            Some(effect) => self.bolts.push(Bolt {
                                effect,
                                gun: (who, index),
                                from: to_barrel.transform_point3(from),
                                head: from,
                                target: enemy,
                                at,
                                steps: (at.distance(from) / seg) as usize,
                                life: spec.shell.fly_time,
                                key: None,
                            }),
                            None => self.push_tracer(who, owner, from, at, TRACER_LIFE * 4.0),
                        }
                        match enemy {
                            Who::Turret(t) => self.hurt_turret(level, t, spec.shell.damage, Some(who), false),
                            _ => {
                                let way = (at - from).normalize_or(Vec3::Z);
                                self.hurt_unit(game, level, enemy, 0, spec.shell.damage, ENERGY, Some(who), Agent::Shell, false, Some((at, way, -way, None)));
                            }
                        }
                    }
                }
                GunKind::Smoke => self.launch_smoke(game, level, who, &spec.shell.prototype, from, belong),
                GunKind::Oil | GunKind::Nails => self.launch_trap(game, level, who, kind, &spec.shell.prototype, from, belong),
                GunKind::Mine => {
                    // `MinePusher::_LaunchShells`: позади машины на полдлины и метр, без скорости, смотрит по стволу.
                    let at = self.unit(who).map_or(from, |u| {
                        let m = self.physics.car_transform(&u.car);
                        m.w_axis.truncate() - m.z_axis.truncate().normalize_or(Vec3::Z) * (u.size.z * 0.5 + 1.0)
                    });
                    // NOTE оригинала: лежит на половине `Size.z` (длины), а не высоты.
                    let rest = game.prototype_attr(&spec.shell.prototype, "Size").and_then(|s| s.split_whitespace().nth(2)?.parse::<f32>().ok()).unwrap_or(0.0) * 0.5;
                    let ttl = game.prototype_f32(&spec.shell.prototype, "TTL").unwrap_or(100.0);
                    let mut mine = flying(Flight::Mine { armed: false, y_velocity: 0.0, rest }, 0.0, ttl);
                    mine.pos = at;
                    self.projectiles.push(mine);
                }
                GunKind::Turbo => {
                    // `TurboAccelerationPusher::_LaunchShells`: время и сила разгона — машине, на которой стоит.
                    let time = game.prototype_f32(&spec.prototype, "AccelerationTime").unwrap_or(0.0);
                    let value = game.prototype_f32(&spec.prototype, "AccelerationValue").unwrap_or(1.0);
                    if let Some(u) = self.unit_mut(who) {
                        u.car.turbo = (time, value);
                    }
                }
                GunKind::Idle => {}
            }
        }
    }

    /// Выстрел дымовой завесы (`LocationPusher::_LaunchShells`): локация — позади машины, в `LookRadius + полдлины + 4`
    /// от её середины, и смотрит туда же, где эффект выпуска (`CreateEffectNode`); у турели — у орудия. Само облако —
    /// своё (`smoke.rs`, решение пользователя 26.10.2026).
    fn launch_smoke(&mut self, game: &Game, level: &Level, who: Who, shell: &str, muzzle: Vec3, belong: i32) {
        let look = game.prototype_f32(shell, "LookRadius").unwrap_or(10.0);
        let place = match self.unit(who) {
            Some(u) => {
                let m = self.physics.car_transform(&u.car);
                let dir = m.z_axis.truncate().normalize_or(Vec3::Z);
                let at = m.w_axis.truncate() - dir * (look + u.size.z * 0.5 + 4.0);
                Mat4::from_rotation_translation(Quat::from_mat4(&m), at)
            }
            None => Mat4::from_translation(muzzle),
        };
        let at = place.w_axis.truncate();
        if let Some(effect) = game.prototype_attr(shell, "Effect").map(str::trim).filter(|e| !e.is_empty()) {
            self.effects.push((effect.to_string(), place));
        }
        let activate = game.prototype_f32(shell, "ActivateTime").unwrap_or(0.0);
        let ttl = game.prototype_f32(shell, "TTL").unwrap_or(10.0);
        let ground = |x: f32, z: f32| level.terrain.height(x, z);
        let center = Vec3::new(at.x, ground(at.x, at.z), at.z);
        if self.smoke.iter_mut().any(|c| c.belong == belong && c.renew(center, ttl)) {
            if debug_smoke() {
                println!("  завеса: выпуск у {:.0} {:.0} — облако рядом продлено на {ttl} с", center.x, center.z);
            }
            return;
        }
        if debug_smoke() {
            println!("  завеса: облако у {:.0} {:.0} {:.0}, включится через {activate} с, проживёт {ttl} с", center.x, center.y, center.z);
        }
        let seed = &mut self.seed;
        self.smoke.push(crate::smoke::Cloud::new(center, belong, look, activate, ttl, ground, &mut || uniform(seed)));
    }

    /// Выстрел масла или гвоздей (`LocationPusher::_LaunchShells`): зона позади машины в `радиус + полдлины + 4` от её
    /// середины (радиус — свой, `traps.rs`), эффект выпуска оригинала в её середине и тихие копии по всей зоне; у турели —
    /// у орудия.
    #[allow(clippy::too_many_arguments)]
    fn launch_trap(&mut self, game: &Game, level: &Level, who: Who, kind: GunKind, shell: &str, muzzle: Vec3, belong: i32) {
        let kind = if kind == GunKind::Oil { crate::traps::Kind::Oil } else { crate::traps::Kind::Nails };
        let activate = game.prototype_f32(shell, "ActivateTime").unwrap_or(0.0);
        let ttl = game.prototype_f32(shell, "TTL").unwrap_or(10.0);
        let mut zone = crate::traps::Zone::new(kind, muzzle, belong, activate, ttl);
        let place = match self.unit(who) {
            Some(u) => {
                let m = self.physics.car_transform(&u.car);
                let dir = m.z_axis.truncate().normalize_or(Vec3::Z);
                let at = m.w_axis.truncate() - dir * (zone.radius + u.size.z * 0.5 + 4.0);
                Mat4::from_rotation_translation(Quat::from_mat4(&m), at)
            }
            None => Mat4::from_translation(muzzle),
        };
        let at = place.w_axis.truncate();
        let ground = |x: f32, z: f32| self.physics.ground_for_vehicle(x, z).unwrap_or_else(|| level.terrain.height(x, z));
        zone.center = Vec3::new(at.x, ground(at.x, at.z), at.z);
        if let Some(effect) = game.prototype_attr(shell, "Effect").map(str::trim).filter(|e| !e.is_empty()) {
            let spot = game.prototype_f32(shell, "LookRadius").unwrap_or(zone.radius);
            let rot = Quat::from_mat4(&place);
            let mut quiet = Vec::new();
            // Выпуск поверх живой зоны того же вида (машина стоит, гашетка зажата) копий не добавляет: зона уже
            // накрыта, а частиц было бы в разы больше.
            let covered = self.traps.iter().any(|z| z.kind == kind && z.center.distance(zone.center) < spot);
            for d in crate::traps::spots(zone.radius, spot).into_iter().filter(|_| !covered) {
                let (x, z) = (zone.center.x + d.x, zone.center.z + d.y);
                quiet.push((effect.to_string(), Mat4::from_rotation_translation(rot, Vec3::new(x, ground(x, z), z))));
            }
            self.effects.push((effect.to_string(), Mat4::from_rotation_translation(rot, zone.center)));
            self.quiet_effects.extend(quiet);
        }
        if debug_smoke() {
            println!("  ловушка {kind:?}: у {:.0} {:.0} {:.0}, радиус {}, включится через {activate} с, проживёт {ttl} с", zone.center.x, zone.center.y, zone.center.z, zone.radius);
        }
        self.traps.push(zone);
    }

    /// Зоны масла и гвоздей за шаг (`OnObjectIn`/`OnObjectOut`): масло действует на все машины, гвозди щадят
    /// свою группировку и союзников бросившего (решение пользователя 25.11.2026, #127).
    fn step_traps(&mut self) {
        for z in &mut self.traps {
            z.update(physics::STEP);
        }
        self.traps.retain(|z| z.alive());
        let traps = &self.traps;
        let physics = &self.physics;
        let relations = self.relations.borrow();
        let mark = |u: &mut Unit| {
            let p = physics.car_transform(&u.car).w_axis.truncate();
            let live = !u.dead && !u.gone && !u.hidden;
            u.car.on_oil = live && traps.iter().any(|z| z.kind == crate::traps::Kind::Oil && z.covers(p, u.radius));
            u.car.stopped = live && traps.iter().any(|z| {
                z.kind == crate::traps::Kind::Nails && z.covers(p, u.radius) && relations.tolerance(u.belong, z.belong) < game::ALLY
            });
        };
        mark(&mut self.player);
        self.others.iter_mut().for_each(mark);
        if debug_smoke() && !self.traps.is_empty() && self.clock.fract() < physics::STEP as f64 {
            let held: Vec<String> = std::iter::once(&self.player).chain(&self.others).enumerate().filter(|(_, u)| u.car.on_oil || u.car.stopped).map(|(i, u)| {
                let who = if i == 0 { "игрок".to_string() } else { format!("№{}", i - 1) };
                format!("{who}{} {:.0} км/ч", if u.car.stopped { " на гвоздях" } else { " в масле" }, self.physics.car_velocity(&u.car).length() * 3.6)
            }).collect();
            println!("  ловушки {:.0} с: {}, попались: {}", self.clock, self.traps.len(), if held.is_empty() { "никто".to_string() } else { held.join(", ") });
        }
    }

    /// Мина взорвалась у машины `victim` (`ProcessShellAndBody`): эффект попадания по машине, волны снаряда и орудия,
    /// урон орудия — чужой группировке.
    fn detonate_mine(&mut self, game: &Game, level: &Level, shot: Shot, at: Vec3, victim: Who) {
        let e = self.explosion_type(game, shot.gun);
        self.effect(&format!("ET_PS_{e}VEHICLEEXPLOSION"), at);
        for blast in [shot.shell_blast, shot.gun_blast].into_iter().flatten() {
            self.waves.push(Wave { at, blast, attacker: Some(shot.who), gun: Some(shot.gun) });
        }
        if debug_smoke() {
            println!("  мина у {:.0} {:.0} {:.0} взорвалась у {victim:?}", at.x, at.y, at.z);
        }
        if self.belong(victim, level) == shot.belong {
            return;
        }
        if shot.who == Who::Player {
            self.hits += 1;
            self.hit_kinds[3] += 1;
        }
        if victim == Who::Player {
            self.met_gun(Some(shot.gun));
            if matches!(shot.who, Who::Turret(_) | Who::Other(_)) {
                self.enemy_hits += 1;
            }
        }
        let way = (self.center(victim, level) - at).normalize_or(Vec3::Y);
        self.hurt_unit(game, level, victim, 0, shot.damage, shot.kind, Some(shot.who), Agent::Shell, false, Some((at, way, -way, None)));
        if shot.kind == BLAST {
            self.dent_unit(victim, 0, at, way, crate::deform::shell(self.deform), false);
        }
    }

    /// Ближайшая к мине живая машина чужой группировки ближе `traps::MINE_TRIGGER`.
    fn mine_victim(&self, at: Vec3, belong: i32) -> Option<Who> {
        std::iter::once(Who::Player)
            .chain((0..self.others.len()).map(Who::Other))
            .filter_map(|w| {
                let u = self.unit(w).filter(|u| self.alive(w) && !u.gone && u.belong != belong)?;
                Some((self.physics.car_transform(&u.car).w_axis.truncate().distance(at), w))
            })
            .filter(|(d, _)| *d < crate::traps::MINE_TRIGGER)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, w)| w)
    }

    /// Облака завесы за шаг (`SmokeScreenLocation::OnObjectIn/OnObjectOut`): дым действует на машины ИИ и турели,
    /// щадя свою группировку и союзников стрелка (решение пользователя 25.11.2026, #127).
    fn step_smoke(&mut self) {
        for c in &mut self.smoke {
            c.update(physics::STEP);
        }
        self.smoke.retain(|c| c.alive());
        let relations = self.relations.borrow();
        let covered = |p: Vec3, size: f32, belong: i32| {
            self.smoke.iter().any(|c| c.covers(p, size) && relations.tolerance(belong, c.belong) < game::ALLY)
        };
        self.smoked = self.others.iter().map(|u| !u.dead && !u.gone && covered(self.physics.car_transform(&u.car).w_axis.truncate(), u.radius, u.belong)).collect();
        self.smoked_turrets = self.turrets.iter().map(|t| covered(t.world.w_axis.truncate(), 0.0, t.belong)).collect();
        if debug_smoke() && !self.smoke.is_empty() && self.clock.fract() < physics::STEP as f64 {
            let radii: Vec<String> = self.smoke.iter().map(|c| format!("{:.0}", c.radius())).collect();
            let inside: Vec<String> = (0..self.others.len()).filter(|&i| self.smoked[i]).map(|i| {
                let u = &self.others[i];
                format!("№{i} {:.0} км/ч", self.physics.car_velocity(&u.car).length() * 3.6)
            }).collect();
            println!("  завеса {:.0} с: облаков {} (радиусы {}), в дыму: {}, турелей {}", self.clock, self.smoke.len(), radii.join(", "), if inside.is_empty() { "никого".to_string() } else { inside.join(", ") }, self.smoked_turrets.iter().filter(|s| **s).count());
        }
    }

    /// Машина ИИ в облаке не видит дороги (`_DriveBySteeringForce` не зовётся): руль замирает, а газ — по просьбе
    /// пользователя — становится тормозом, пока машина не поползёт не быстрее `smoke::CRAWL`.
    fn smoke_blind_drivers(&mut self) {
        for i in 0..self.others.len() {
            if !self.smoked.get(i).copied().unwrap_or(false) {
                continue;
            }
            let u = &self.others[i];
            let m = self.physics.car_transform(&u.car);
            let ahead = self.physics.car_velocity(&u.car).dot(m.z_axis.truncate());
            let steer = u.car.pilot.map_or(0.0, |p| p.steer);
            let throttle = if ahead.abs() > crate::smoke::CRAWL { -ahead.signum() } else { 0.0 };
            self.others[i].car.pilot = Some(physics::Input { throttle, steer, handbrake: false, auto_brake: true });
        }
    }

    /// Клубы завесы — рендеру, каждый кадр.
    fn sync_smoke(&self, game: &Game, renderer: &mut Renderer) {
        let mut puffs = Vec::new();
        for c in &self.smoke {
            c.puffs(&mut puffs);
        }
        renderer.set_smoke(game, puffs);
    }

    /// Орудие достаёт точку и смотрит на неё (`Gun::PointIsReachable`, `isLookAtPoint`): точка в
    /// дальности, линия огня от дула свободна (цель не в счёт), синус угла между стволом и
    /// направлением на точку меньше 0,02 (точка точно позади ствола тоже проходит — как в оригинале).
    fn gun_sees(&self, who: Who, index: usize, owner: Mat4, point: Vec3, target: Option<Who>) -> bool {
        let gun = self.gun(who, index);
        let from = gun.fire_point(owner);
        if from.distance(point) > gun.spec.firing_range || !self.line_clear(who, &target.into_iter().collect::<Vec<_>>(), from, point) {
            return false;
        }
        // Спецоружие наводить не надо (`isLookAtPoint` у `LocationPusher`, `MinePusher`, `TurboAccelerationPusher` — «да»).
        if matches!(gun.spec.kind, GunKind::Smoke | GunKind::Oil | GunKind::Nails | GunKind::Mine | GunKind::Turbo) {
            return true;
        }
        let base = gun.barrel(owner).w_axis.truncate();
        gun.fire_dir(owner).cross((point - base).normalize_or_zero()).length() < 0.02
    }

    /// Линия от `from` до `to` ничем не закрыта, кроме объектов `except` и самого стрелка
    /// (`ai::PointIsReachable`).
    fn line_clear(&self, who: Who, except: &[Who], from: Vec3, to: Vec3) -> bool {
        let d = to - from;
        let distance = d.length();
        if distance < 0.001 {
            return true;
        }
        let excluded = std::iter::once(who).chain(except.iter().copied());
        let bodies: Vec<_> = excluded.clone().filter_map(|w| self.unit(w)).map(|u| u.car.body()).collect();
        let placements: Vec<_> = excluded.filter_map(|w| match w {
            Who::Turret(t) => self.turrets.iter().find(|x| x.target == t),
            _ => None,
        }).flat_map(|t| t.own.iter().copied()).collect();
        match self.physics.sight_ray(&bodies, &placements, from, d / distance, distance) {
            None => true,
            Some((hit, _)) => hit * hit + 0.01 > distance * distance,
        }
    }

    fn gun(&self, who: Who, index: usize) -> &Gun {
        match who {
            Who::Player => &self.player.guns[index],
            Who::Other(i) => &self.others[i].guns[index],
            Who::Turret(t) => &self.turrets.iter().find(|x| x.target == t).expect("турель").gun,
        }
    }

    fn gun_mut(&mut self, who: Who, index: usize) -> &mut Gun {
        match who {
            Who::Player => &mut self.player.guns[index],
            Who::Other(i) => &mut self.others[i].guns[index],
            Who::Turret(t) => &mut self.turrets.iter_mut().find(|x| x.target == t).expect("турель").gun,
        }
    }

    /// Полёт снарядов: ракеты, мины, плазма. Путь за шаг проверяется лучом — снаряд не
    /// проскочит сквозь тонкую преграду.
    fn fly(&mut self, game: &Game, level: &Level) {
        let dt = physics::STEP;
        let gravity = self.physics.gravity();
        let mut flying = std::mem::take(&mut self.projectiles);
        flying.retain_mut(|p| {
            p.age += dt;
            let mut next = p.pos;
            let mut burnt_out = false;
            match &mut p.flight {
                Flight::Rocket { target, radius, launch_dir, circles, angle_limit, drift } => {
                    if p.age >= p.fly_time {
                        burnt_out = true;
                    } else {
                        p.speed = (p.speed + p.acceleration * dt).min(p.max_speed);
                        // Скорость носителя гаснет после первой секунды полёта.
                        if p.age > 1.0 {
                            let left = (drift.length() - dt * 20.0).max(0.0);
                            *drift = drift.normalize_or_zero() * left;
                        }
                        let before = p.dir;
                        if let Some(who) = *target {
                            let alive = self.alive(who);
                            let to = self.center(who, level) - p.pos;
                            // Противоракетный гаджет цели (`GadgetAntiMissileRadius`): внутри радиуса ракета теряет цель.
                            let shield = self.entity_of(who).and_then(|id| self.script.as_ref().map(|s| crate::affix::get(&s.shared.borrow().world, id, crate::affix::ANTI_MISSILE_RADIUS))).unwrap_or(0.0);
                            if !alive || shield * shield > to.length_squared() {
                                *target = None;
                            } else if to.length_squared() > 0.01 {
                                let to = to.normalize();
                                let angle = p.dir.dot(to).clamp(-0.999_999, 0.999_999).acos();
                                if angle > 0.02 && p.speed > 0.000_001 {
                                    // Разворот по окружности наименьшего радиуса, сколько успевает за шаг.
                                    let axis = p.dir.cross(to).try_normalize().unwrap_or(p.dir.any_orthonormal_vector());
                                    p.dir = (Quat::from_axis_angle(axis, angle.min(p.speed / *radius * dt)) * p.dir).normalize();
                                }
                            }
                        }
                        next = p.pos + p.dir * p.speed * dt + *drift * dt;
                        // Цель брошена, если ракета развернулась от пуска больше чем на ~143° (когда
                        // угол ограничен) или сделала два круга.
                        let (new, old) = (launch_dir.dot(p.dir), launch_dir.dot(before));
                        if new < -0.8 && old >= -0.8 {
                            *circles += 1;
                        }
                        if (*angle_limit && new < -0.8) || *circles >= 2 {
                            *target = None;
                        }
                    }
                }
                Flight::Falling { velocity } => {
                    velocity.y -= gravity * dt;
                    next = p.pos + *velocity * dt;
                    p.dir = velocity.normalize_or(p.dir);
                    if p.age > p.fly_time + SHELL_LIFE {
                        self.retire(p);
                        return false;
                    }
                }
                Flight::Mortar { from, velocity, gravity } => {
                    if p.age >= p.fly_time {
                        self.retire(p);
                        return false;
                    }
                    next = *from + Vec3::new(velocity.x * p.age, (velocity.y - p.age * *gravity * 0.5) * p.age, velocity.z * p.age);
                    p.dir = (next - p.pos).normalize_or(p.dir);
                }
                Flight::Plasma => {
                    if p.age >= p.fly_time {
                        self.retire(p);
                        return false;
                    }
                    p.speed = (p.speed + p.acceleration * dt).min(p.max_speed);
                    next = p.pos + p.dir * p.speed * dt;
                }
                Flight::Mine { armed, y_velocity, rest } => {
                    // Взвод (`msActivation` → `msWaiting`) — `traps::MINE_ARM` (решение пользователя 03.11.2026), конец
                    // жизни — волна самой мины.
                    if !*armed {
                        if p.age > crate::traps::MINE_ARM {
                            p.age = 0.0;
                            *armed = true;
                        }
                    } else if p.age > p.fly_time {
                        if let Some(blast) = p.shot.shell_blast {
                            self.waves.push(Wave { at: p.pos, blast, attacker: Some(p.shot.who), gun: Some(p.shot.gun) });
                        }
                        self.retire(p);
                        return false;
                    }
                    *y_velocity -= gravity * dt;
                    p.pos.y += *y_velocity * dt;
                    let ground = self.physics.ground_for_vehicle(p.pos.x, p.pos.z).unwrap_or_else(|| level.terrain.height(p.pos.x, p.pos.z));
                    if ground + *rest > p.pos.y {
                        p.pos.y = ground + *rest;
                        *y_velocity = 0.0;
                    }
                    if *armed {
                        if let Some(victim) = self.mine_victim(p.pos, p.shot.belong) {
                            self.detonate_mine(game, level, p.shot, p.pos, victim);
                            self.retire(p);
                            return false;
                        }
                    }
                    return true;
                }
            }
            if burnt_out {
                // Топливо кончилось: дальше ракета летит как брошенное тело.
                p.flight = Flight::Falling { velocity: p.dir * p.speed };
                return true;
            }
            let step = next - p.pos;
            let length = step.length();
            if length > 0.0001 {
                // Вода на пути шага раньше попадания (`CollideShellAndWater`): всплеск, снаряд гаснет.
                let hit = self.ray(p.shot.who, p.pos, step / length, length);
                if let Some(t) = water_entry(&level.water, p.pos, step / length, hit.as_ref().map_or(length, |h| h.0)) {
                    let name = format!("ET_PS_{}WATERSPLASH", self.explosion_type(game, p.shot.gun));
                    self.effect(&name, p.pos + step / length * t);
                    self.retire(p);
                    return false;
                }
                if let Some((distance, what)) = hit {
                    let at = p.pos + step / length * distance;
                    self.shell_hit(game, level, p.shot, at, step / length, what);
                    self.retire(p);
                    return false;
                }
            }
            p.pos = next;
            // В воде снаряд гаснет (`CollideShellAndWater`): всплеск `ET_PS_<взрыв>WATERSPLASH`.
            let water = level.water.level_at(p.pos.x, p.pos.z);
            if water > 0.0 && p.pos.y < water {
                let name = format!("ET_PS_{}WATERSPLASH", self.explosion_type(game, p.shot.gun));
                self.effect(&name, Vec3::new(p.pos.x, water, p.pos.z));
                self.retire(p);
                return false;
            }
            true
        });
        flying.append(&mut self.projectiles);
        self.projectiles = flying;
    }

    /// Снаряд отлетал: его модель освобождается для следующего.
    fn retire(&mut self, p: &mut Projectile) {
        if let (Some(model), Some(handle)) = (p.model.take(), p.handle.take()) {
            self.retired.push((model, handle));
        }
    }

    /// Захват цели ракетами (`Vehicle::_UpdateLockedObj`): враг, которого держат на прицеле
    /// `LockTimeout` секунд, захвачен, пока не уйдёт далеко от прицела или не погибнет.
    fn update_lock(&mut self, game: &Game, level: &Level) {
        if !self.player.guns.iter().any(|g| matches!(g.spec.kind, GunKind::Rocket { .. })) || self.player.dead {
            (self.seen, self.seen_for, self.locked) = (None, 0.0, None);
            return;
        }
        // Кого видно под прицелом (`m_seenObjId`), ищется только в режиме игры (`_UpdateSeenObjAndWeapons` →
        // `bIsMousePointing`); в катсцене остаётся прежний.
        let seen = if self.cinematic_mode() {
            self.seen
        } else {
            match self.physics.bullet_ray(Some(&self.player.car), &[], self.look_from, self.look_dir, AIM_REACH).map(|h| h.1) {
                Some(physics::Hit::Car(c)) => self.owner_of(c).map(|o| o.0),
                Some(physics::Hit::Placement(p)) => level.placements[p].owner.map(Who::Turret),
                _ => None,
            }
        }
        // Прицеп на сцепке — не цель (`InfoCone`: прицеп «стоит за» тягача, №64): луч в него значит тягача,
        // а свой прицеп (тягач — сам игрок) не цель вовсе, как и своя машина в `_UpdateSeenObjAndWeapons`.
        .map(|w| match w {
            Who::Other(i) => match self.others[i].car.towed_by() {
                Some(t) if self.player.car.body() == t => Who::Player,
                Some(t) => self.others.iter().position(|u| u.car.body() == t).map_or(w, Who::Other),
                None => w,
            },
            _ => w,
        })
        .filter(|&w| w != Who::Player && self.alive(w));
        match seen {
            Some(who) if Some(who) != self.locked => {
                if self.seen != seen {
                    (self.seen, self.seen_for) = (seen, 0.0);
                }
                if self.seen_for >= game.death.lock_timeout {
                    (self.locked, self.seen, self.seen_for) = (seen, None, 0.0);
                    println!("ракеты захватили цель: {who:?}");
                } else {
                    self.seen_for += physics::STEP;
                }
            }
            _ => (self.seen, self.seen_for) = (None, 0.0),
        }
        if let Some(who) = self.locked {
            let to = (self.center(who, level) - self.look_from).normalize_or(self.look_dir);
            if !self.alive(who) || to.dot(self.look_dir) < UNLOCK_ANGLE.cos() {
                self.locked = None;
            }
        }
    }

    /// Объект сведений (`InfoCone`): конус от камеры вдоль взгляда до первой неподвижной преграды
    /// (не дальше 5 км; в небо — бесконечный) с полушириной `InfoAreaRadius` единиц экрана; из
    /// машин и турелей, задевших его и видных с камеры, — ближайшая к оси. Машина задевает конус
    /// своим описанным шаром (в оригинале — коробками корпуса).
    fn find_info(&self, game: &Game, level: &Level) -> Option<Who> {
        let (cam, dir) = (self.camera_pos, self.look_dir.normalize_or_zero());
        if dir == Vec3::ZERO {
            return None;
        }
        // Под прицелом что-то есть — конус до первой неподвижной преграды, иначе — в даль.
        let anything = self.physics.bullet_ray(Some(&self.player.car), &[], cam, dir, 1.0e5).map(|h| h.0);
        let reach = match anything {
            Some(hit) => self.physics.static_ray(cam, dir, 5000.0).unwrap_or(hit),
            None => 1.0e6,
        };
        let length = reach + 10.0;
        // Полуширина: точка `InfoAreaRadius` правее прицела при угле обзора камеры по высоте 60°.
        let coef = game.death.info_area_radius * (30.0f32).to_radians().tan() / 540.0;
        // Прицеп на сцепке целью не бывает (`InfoCone::GetInfoObjId`: он «стоит за» тягача — а тягач проверяется
        // своими коробками, так что и его прицеливание на прицеп не даёт; №64). Отцепленный прицеп — обычная цель.
        let candidates = (0..self.others.len())
            .filter(|&i| !self.others[i].gone && self.others[i].car.towed_by().is_none())
            .map(|i| (Who::Other(i), self.center(Who::Other(i), level), self.others[i].size.length() * 0.5))
            .chain(self.turrets.iter().filter(|t| self.target_health[t.target] > 0.0).map(|t| (Who::Turret(t.target), self.center(Who::Turret(t.target), level), level.targets[t.target].intersection.max(1.0))));
        let mut best: Option<(f32, Who)> = None;
        for (who, center, radius) in candidates {
            let to = center - cam;
            let along = to.dot(dir);
            if !(0.0..=length).contains(&along) {
                continue;
            }
            let axis = cam + dir * along;
            let off = center - axis;
            if off.length() > along * coef + radius {
                continue;
            }
            // Точка касания — на шаре со стороны оси; до неё (без 5 м) не должно быть преград.
            let contact = center - off.normalize_or_zero() * radius.min(off.length());
            let ray = contact - cam;
            let clear = (ray.length() - 5.0).max(1.0);
            if self.physics.static_ray(cam, ray.normalize_or_zero(), clear).is_some() {
                continue;
            }
            let cos = to.normalize_or_zero().dot(dir);
            if cos > best.map_or(0.0, |b| b.0) {
                best = Some((cos, who));
            }
        }
        best.map(|b| b.1)
    }

    /// Сведения о цели для интерфейса (`TargetInfoWnd`): только о живой машине или турели.
    pub fn info_status(&self, level: &Level) -> Option<InfoStatus> {
        // Окно сведений — только у машин и турелей (`TargetInfoWnd::IsObjClassValidForInfo`): босс целью сведений
        // бывает (`InfoCone`), а окна над ним нет.
        let who = self.info.filter(|&w| self.alive(w) && self.unit(w).is_none_or(|u| !u.is_boss()))?;
        let script = self.script.as_ref()?;
        let sh = script.shared.borrow();
        let entity = self.entity_of(who).and_then(|id| sh.world.get(id));
        let (name, prototype) = entity.map_or((String::new(), String::new()), |e| (e.name.clone(), e.prototype.clone()));
        // Сеть: призрак без записи реестра (машина ИИ хоста у гостя) — имя и прототип владельца; машина игрока — с ником.
        let (name, prototype, nick) = self.ghost_title(who, name, prototype);
        let (health, durability, resist) = match who {
            Who::Turret(t) => ((self.target_health[t].max(0.0), level.targets[t].max_health), None, [0.0; 3]),
            _ => {
                let u = self.unit(who)?;
                let armor = u.parts.iter().filter(|p| p.attached() && matches!(p.role, Role::Cabin | Role::Basket));
                let resist = armor.fold([0.0f32; 3], |mut r, p| {
                    for (k, c) in r.iter_mut().zip(p.coeffs) {
                        *k += c;
                    }
                    r
                });
                ((u.health.max(0.0), u.max_health), Some(u.durability()), resist)
            }
        };
        let belong = match who {
            Who::Turret(t) => level.targets[t].belong,
            _ => self.unit(who).map_or(0, |u| u.belong),
        };
        Some(InfoStatus {
            name,
            prototype,
            belong,
            tolerance: self.tolerance(self.player.belong, belong),
            health,
            durability,
            resist,
            distance: self.center(who, level).distance(self.physics.car_transform(&self.player.car).w_axis.truncate()),
            nick,
        })
    }

    /// Подключить скрипты: реестр объектов сцены, `core.lua` и `server.lua`, триггеры карты.
    /// Машины мира связываются с объектами реестра по именам из сцены.
    pub fn start_scripts(&mut self, game: &Game, level: &Level) {
        self.start_scripts_with(game, level, None);
    }

    /// Скрипты и реестр карты. `carry` — переезд с другой карты (`LoadLevel` с `bContinuousMap`):
    /// Lua, квесты и журнал те же, реестр — из сцены карты (у посещённой — из записанной при отъезде,
    /// `LoadVisitedMap`) с номерами после выданных, в него встают переехавшие объекты игрока
    /// (`PutPassedObjectsToObjContainer`), а машина игрока — в локацию прибытия (`SetPositionToPlayerVehicle`).
    pub fn start_scripts_with(&mut self, game: &Game, level: &Level, carry: Option<Carry>) {
        let map_dir = game.root.join("data/maps").join(&level.name);
        let mut carry = carry;
        if let Some(c) = carry.as_mut() {
            self.net_players = c.net_players.take();
            (self.rho, self.desired) = c.camera;
            self.player.set_headlights(c.headlights);
            self.pending_groups = std::mem::take(&mut c.groups);
        }
        let again = carry.as_ref().is_some_and(|c| c.revisit);
        let mut w = match carry.as_mut() {
            None => world::World::load(game, &map_dir, &level.name, level.terrain.world_size()),
            Some(c) => world::World::load_after(game, &map_dir, &level.name, level.terrain.world_size(), c.script.next_id()),
        };
        // Новая игра — первая карта (`firstLevel`) не из сейва и не переездом: своё правило движка — погода без ненастья
        // (иначе гром во вступлении r1m1) и скин машины игрока 0, а не случайный; скрипты карты могут сменить оба.
        let new_game = carry.is_none() && !w.from_save && level.name.eq_ignore_ascii_case(&game.first_level());
        // Исходные предметы прилавков (`Workshop::LoadFromXML` в `SAVE_LEVEL`): у сейва — его список.
        if !w.from_save || again {
            w.record_original_stock();
        }
        // Пустышки сцены со своей моделью (`ModelName`: дома и люди, которых ставили скрипты) встают в мир так же,
        // как поставленные скриптом, — их двигают, убирают и анимируют те же команды.
        // Узлы `SgNodeObj` сейва (`ModelFile`: пожар Глухоя) — тоже: без этого огонь пропадал после загрузки.
        let dummies: Vec<i32> = w.entities.iter().filter(|e| e.alive && matches!(e.class.as_str(), "DummyObject" | "SgNodeObj") && e.model.is_some()).map(|e| e.id).collect();
        w.created.extend(dummies);
        // Фонари сцены (`LightObj`, дети столбов: `LightObject2` → свет `LS_LIGHT_TEST2`) — тем же путём; горят по погоде
        // (`Renderer::set_lamps`).
        let lamps: Vec<i32> = w.entities.iter().filter(|e| e.alive && e.class == "LightObj").map(|e| e.id).collect();
        w.created.extend(lamps);
        // Пешеходы сцены (`PhysicUnit` с путями `PathsNames`) — тем же путём, что у `CreateHuman`: модель ходит, пули их
        // находят, гибель делает куклу.
        let walkers: Vec<i32> = w.walkers.keys().copied().filter(|&id| w.get(id).is_some_and(|e| e.alive)).collect();
        w.created.extend(walkers);
        // Куклы и обломки сейва (`JointedObj`, `CompositeObj`) собираются заново в бою; оборванные провода на столбах — бою.
        let ragdolls: Vec<i32> = w.entities.iter().filter(|e| e.alive && matches!(e.class.as_str(), "JointedObj" | "CompositeObj")).map(|e| e.id).collect();
        w.created.extend(ragdolls);
        self.rope_links = std::mem::take(&mut w.rope_links);
        // Прицепы сцены (узел `Trailer` машины) встают в мир после своих тягачей и цепляются к ним.
        // Прицеп машины на прилавке мастерской спрятан с ней (`Vehicle::SetInvisible`, №333) — не в бой.
        let trailers: Vec<i32> = w.trailers.iter().filter(|&(&v, &t)| w.get(t).is_some_and(|e| e.alive) && w.get(v).is_some_and(|e| e.holder.is_none())).map(|(_, &t)| t).collect();
        w.created.extend(trailers);
        // Боссы сцены — составные объекты со своей логикой (`bosses.rs`).
        let bosses: Vec<i32> = w.entities.iter().filter(|e| e.alive && matches!(e.class.as_str(), "Boss02" | "Boss03" | "Boss04" | "Boss04Station" | "Boss04Drone" | "BossMetalArm")).map(|e| e.id).collect();
        w.created.extend(bosses);
        // Грузы кранов из сейва — после кранов: груз в руке встаёт на руку.
        let loads: Vec<i32> = w.entities.iter().filter(|e| e.alive && e.class == "BossMetalArmLoad").map(|e| e.id).collect();
        w.created.extend(loads);
        w.pass_cell = level.keys.get("PASSMAPCELLSIZE").and_then(|v| v.trim().parse().ok()).unwrap_or(16.0);
        w.skins_to_load = level.skins_to_load.clone();
        match carry.as_mut().and_then(|c| c.passed.take()) {
            // Отношения переезжают с игроком (`Relationship` при `bContiniousMap` не перечитывается).
            Some(p) => {
                w.put_passed(p);
                self.relations = w.relations.clone();
            }
            None => w.relations = self.relations.clone(),
        }
        let mut gone_barricades: Vec<String> = Vec::new();
        self.zones = zones::load(game, &map_dir);
        // Банда зоны из сейва — её ребёнок-команда (`InfectionZone::AddChild`); номер для имени следующей — дальше.
        for z in &mut self.zones {
            let Some(zone) = w.find(&z.name) else { continue };
            let teams = w.entities[zone as usize].children.iter().copied().filter(|&c| w.get(c).is_some_and(|e| e.alive && crate::script::is_team(&e.class)));
            for t in teams {
                z.team = Some(t);
                let n = w.entities[t as usize].name.rsplit("_Team").next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
                self.zone_seq = self.zone_seq.max(n);
            }
        }
        // Странники: у точки без своей локации менеджер заводит `genericLocation` радиусом 30 м
        // (`_InternalPostLoad`).
        self.wanderers = wanderers::load(game, &map_dir);
        for m in &self.wanderers {
            let mut n = 0;
            for p in m.points.iter().filter(|p| p.location.is_none()) {
                n += 1;
                if w.find(&format!("{}_Location_{n}", m.name)).is_some() {
                    continue;
                }
                let (class, kind) = w.class_of("genericLocation");
                let mut e = world::Entity::new(format!("{}_Location_{n}", m.name), "genericLocation".into(), class, kind, -1, None);
                e.pos = Vec3::new(p.pos.x, level.terrain.height(p.pos.x, p.pos.y), p.pos.y);
                e.radius = wanderers::WAYPOINT_RADIUS;
                w.add(e);
            }
        }
        // Команды странников из сейва: менеджер помнит их состояния, бою нужна запись команды
        // (вид, охрана, ждёт ли игрока, обидчик — из `CaravanTeam` сейва).
        for (mi, m) in self.wanderers.iter().enumerate() {
            for team in m.saved_teams() {
                let Some(e) = w.get(team).filter(|e| e.alive) else { continue };
                let kind = if e.class == "CaravanTeam" { wanderers::Kind::Caravan } else { wanderers::Kind::Vagabond };
                let node = w.saved_teams.get(&team);
                let attr = |k: &str| node.and_then(|n| n.attr(k).or_else(|| n.child("Runtime").and_then(|r| r.attr(k))));
                let int = |k: &str| attr(k).and_then(|v| v.trim().parse::<i32>().ok()).filter(|&v| v >= 0);
                let remove_when_empty = kind == wanderers::Kind::Vagabond && attr("RemoveWhenChildrenDead").or_else(|| game.prototype_attr(&e.prototype, "RemoveWhenChildrenDead")).is_none_or(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "0"));
                let guards = attr("GuardVehicles").unwrap_or("").split_whitespace().filter_map(|v| v.parse().ok()).collect();
                let waiting = attr("WaitingForPlayerToMoveout").is_some_and(|v| v.trim() == "1");
                self.wander_teams.insert(team, wanderers::Team { kind, manager: mi, remove_when_empty, waiting, guard_team: int("GuardTeamId"), guards, attacker: int("CurAttackerId") });
            }
        }
        if !self.wanderers.is_empty() {
            println!("менеджеров странников: {} (караванов {}, бродяг {})", self.wanderers.len(), self.wanderers.iter().map(|m| m.caravans.len()).sum::<usize>(), self.wanderers.iter().map(|m| m.vagabonds.len()).sum::<usize>());
        }
        if !self.zones.is_empty() {
            self.catalog = Some(generator::Catalog::load(game));
            println!("зон заражения: {}", self.zones.len());
        }
        // Турели и прочие составные объекты сцены — объекты реестра: записанные в сцену уже там,
        // дети заготовок заводятся, как в `ObjPrefab::CreateChildren`.
        self.turret_ids = level
            .targets
            .iter()
            .map(|t| {
                // Безымянная заготовка даёт детям имена `_Child<N>`, одинаковые у всех таких — их не ищем.
                // Турели убранной баррикады заново не заводятся.
                let lower = t.name.to_ascii_lowercase();
                if gone_barricades.iter().any(|g| lower == g.to_ascii_lowercase() || lower.starts_with(&format!("{}_child", g.to_ascii_lowercase()))) {
                    return None;
                }
                let named = !t.name.is_empty() && !t.name.starts_with("_Child");
                let id = w.find_present(&t.name).filter(|_| named).or_else(|| {
                    let (class, kind) = w.class_of(&t.prototype);
                    let parent = t.name.rsplit_once("_Child").and_then(|(p, _)| w.find(p));
                    let mut e = world::Entity::new(t.name.clone(), t.prototype.clone(), class, kind, t.belong, parent);
                    (e.pos, e.rot, e.radius) = (t.pos, t.rot, t.intersection);
                    Some(w.add(e))
                })?;
                if let Some(e) = w.get_mut(id) {
                    (e.pos, e.rot, e.radius, e.belong) = (t.pos, t.rot, t.intersection, t.belong);
                    // На посещённой карте и из сейва турель такая, какой её оставили.
                    if e.health.is_none() {
                        e.health = Some((t.max_health, t.max_health));
                    }
                }
                Some(id)
            })
            .collect();
        self.turret_of = self.turret_ids.iter().enumerate().filter_map(|(t, id)| Some(((*id)?, t))).collect();
        // Здоровье турелей — из реестра (сейв, посещённая карта).
        for (t, id) in self.turret_ids.iter().enumerate() {
            if let Some((h, _)) = id.and_then(|id| w.get(id)).and_then(|e| e.health) {
                if let Some(slot) = self.target_health.get_mut(t) {
                    *slot = h;
                    if h <= 0.0 {
                        self.kills.push(Kill::Turret { target: t, wreck: true });
                    }
                }
            }
        }
        // Стены и прочие ломаемые части заготовок — объекты реестра (`ObjPrefab::CreateChildren`): так их
        // состояние уходит в сейв. Безымянная заготовка (`_Child<N>` у всех) — без объектов.
        for p in level.placements.iter().filter(|p| p.breakable.is_some() && p.object.contains("_Child") && !p.object.starts_with("_Child")) {
            if w.find(&p.object).is_some() {
                continue;
            }
            let (class, kind) = w.class_of(&p.prototype);
            let parent = p.object.rsplit_once("_Child").and_then(|(n, _)| w.find(n));
            let mut e = world::Entity::new(p.object.clone(), p.prototype.clone(), class, kind, p.belong, parent);
            (e.pos, e.rot) = (p.pos, p.rot);
            w.add(e);
        }
        let mut entities = vec![w.player_vehicle()];
        entities.extend(level.vehicles.iter().map(|v| v.id.filter(|&id| w.get(id).is_some_and(|e| e.alive && matches!(e.kind, world::Kind::Vehicle(_)))).or_else(|| w.find(&v.name).filter(|_| !v.name.is_empty()))));
        for (n, id) in entities.iter().enumerate() {
            if let Some(e) = id.and_then(|id| w.get_mut(id)) {
                e.kind = Kind::Vehicle(Some(n));
            }
        }
        self.entities = entities;
        // Бой собрал машины сцены по прототипам частей; у отличающихся (свойства и аффиксы частей сейва или сцены мода,
        // гаджеты) числа — в реестре, пусть пересоберёт по нему (№327). Остовы — как были.
        for (n, v) in level.vehicles.iter().enumerate() {
            if let Some(Some(id)) = self.entities.get(n + 1).copied().filter(|_| v.wreck.is_none()) {
                if w.parts_tuned(id) {
                    w.parts_changed.insert(id);
                }
            }
        }
        // Внешние пути машин сейва (`Vehicle::LoadRuntimeValues`): едут с той же точки.
        for (n, v) in level.vehicles.iter().enumerate() {
            let (Some((points, next, index)), Some(Some(id))) = (v.path.as_ref(), self.entities.get(n + 1)) else { continue };
            let pts = self.path_points(points, level);
            self.path_index = self.path_index.max(*index);
            self.ext_paths.insert(*id, ExtPath {
                points: pts, next: (*next).min(points.len().saturating_sub(1)), index: *index, cinematic: None,
            });
        }
        // Следы машин из сейва: последняя запись — «сейчас», прочие — на свой возраст раньше.
        for (vehicle, items) in std::mem::take(&mut w.saved_recollections) {
            let Some(latest) = items.iter().map(|i| i.0).reduce(f64::max) else { continue };
            let clock = self.clock;
            if let Some(u) = self.who_of(vehicle).and_then(|who| self.unit_mut(who)) {
                u.recollection.set_items(items.into_iter().map(|(t, p)| (clock - (latest - t), p)).collect());
            }
        }
        // Поселения — тоже препятствия для ИИ (шар `IntersectionRadius`).
        self.settlements = w
            .entities
            .iter()
            .filter(|e| matches!(e.class.as_str(), "Town" | "Lair"))
            .filter_map(|e| Some((e.id, game.prototype_f32(&e.prototype, "IntersectionRadius").filter(|&r| r > 0.01)?)))
            .collect();
        // Ящики сцены (тайники, грузы): тела на земле, содержимое — уже на их складах.
        let scene_chests: Vec<(i32, String, Vec3)> = w.entities.iter().filter(|e| e.kind == Kind::Chest && e.alive && e.holder.is_none()).map(|e| (e.id, e.prototype.clone(), e.pos)).collect();
        for (id, proto, pos) in scene_chests {
            let saved = w.chest_life.remove(&id);
            self.add_chest(game, level, id, &proto, pos, saved);
        }
        let started = std::time::Instant::now();
        let passage = carry.as_ref().map(|c| c.passage.clone());
        let made = match carry {
            Some(c) => {
                let mut script = c.script;
                script.enter_map(w, again, &map_dir);
                // Посещённая карта: ход и переменные её триггеров.
                script.apply_saved_triggers();
                Ok(script)
            }
            None => Script::new(&game.root, w, &map_dir),
        };
        match made {
            Ok(script) => {
                let sh = script.shared.borrow();
                println!(
                    "скрипты: файлов {}, триггеров {}, объектов сцены {}, за {:.2} с",
                    sh.report.files.len(),
                    sh.triggers.len(),
                    sh.world.entities.len(),
                    started.elapsed().as_secs_f32()
                );
                drop(sh);
                // Кто был в локациях по сейву (`Location::LoadRuntimeValues`, `InsideId`).
                self.inside.extend(std::mem::take(&mut script.shared.borrow_mut().world.saved_inside));
                // Погода (`WeatherManager::ReadFromXmlFile` + `UpdateDayTime` при загрузке мира):
                // случайная из погод карты, время суток — по игровому времени (у новой игры 0 — ночь).
                let detail = level.dir.join(level.keys.get("WEATHERDETAIL").filter(|v| !v.is_empty()).map_or("weatherdetail.xml", String::as_str));
                let mut sh = script.shared.borrow_mut();
                self.weather = weather::Weather::load(game, &detail, weather::Sun::from_keys(&level.keys), &mut sh.rand);
                if let Some(w) = self.weather.as_mut() {
                    if new_game {
                        w.set_calm();
                    }
                    w.update_day_time(sh.world.time.list());
                    self.post_asks.extend(w.post_asks());
                    println!("погода: {} ({}), {}", w.kind().name, w.kind().class, ["восход", "день", "закат", "ночь"][w.day_time]);
                }
                // Машины сцены (`ComplexPhysicObjPrototypeInfo::CreateObject` → `SetRandomSkin`, потом свойства
                // узла — `Skin`, если он есть, и `SkinNumber` сейва, `PhysicObj::LoadRuntimeValues`).
                {
                    let sh = &mut *sh;
                    // Баррикады новой карты и посещённой (`Barricade::LoadFromXML` в `SAVE_LEVEL`: посещённая
                    // получает их из сцены карты заново) — в том же порядке объектов сцены, что и случайные скины
                    // машин; из сейва (`SAVE_FULL`) — без броска.
                    let from_save = crate::level::scene_is_saved(&map_dir) && !again;
                    let bars: HashSet<i32> = if from_save { HashSet::new() } else { barricades(game, &sh.world).into_iter().collect() };
                    for id in 0..sh.world.entities.len() as i32 {
                        if bars.contains(&id) {
                            if !roll_barricade(game, &sh.world, id, &mut sh.rand) {
                                gone_barricades.push(sh.world.entities[id as usize].name.clone());
                                sh.world.remove(id);
                            }
                            continue;
                        }
                        // Приехавшая с игроком машина не создаётся заново — её скин остаётся.
                        let had = sh.world.get(id).filter(|e| e.alive && matches!(e.kind, Kind::Vehicle(_)) && !sh.world.passed.contains(&id)).map(|e| e.skin);
                        let Some(had) = had else { continue };
                        random_skin(game, &mut sh.world, &mut sh.rand, id, &[]);
                        if sh.world.src.get(&id).is_some_and(|n| n.attr("Skin").is_some() || n.attr("SkinNumber").is_some()) {
                            if let Some(e) = sh.world.get_mut(id) {
                                e.skin = had;
                            }
                        } else if new_game && sh.world.player_vehicle() == Some(id) {
                            if let Some(e) = sh.world.get_mut(id) {
                                e.skin = 0;
                            }
                        }
                    }
                }
                drop(sh);
                self.remove_barricades(level, &gone_barricades);
                self.towns = {
                    let mut sh = script.shared.borrow_mut();
                    let sh = &mut *sh;
                    crate::towns::load(game, &map_dir, &mut sh.world, &mut sh.rand)
                };
                if !self.towns.is_empty() {
                    let gates: Vec<String> = self.towns.iter().filter_map(|t| t.gate.as_ref().map(|g| format!("{} ({}, {:.1}/{:.1} с)", t.name, g.model, g.opening, g.closing))).collect();
                    println!("городов: {}, ворота: {}", self.towns.len(), if gates.is_empty() { "нет".to_string() } else { gates.join(", ") });
                }
                // Ворота городов (`_InternalCreateVisualPart`): коллайдеры модели на месте `LP_GATE`.
                self.gate_handles.clear();
                self.gate_colliders.clear();
                for (i, t) in self.towns.iter().enumerate() {
                    let Some(g) = t.gate.as_ref() else { continue };
                    let at = Mat4::from_rotation_translation(t.rot, t.pos) * g.local;
                    let colliders = self.physics.add_switchable_solid(game, &g.model, at);
                    self.physics.set_solid_enabled(&colliders, g.solid());
                    self.gate_colliders.insert(i, colliders);
                }
                script.shared.borrow_mut().terrain = Some(std::rc::Rc::new(level.terrain.clone()));
                self.script = Some(script);
                if let Some(s) = self.script.as_ref() {
                    s.enc_start();
                }
                match passage {
                    Some(p) => self.arrive(game, level, &map_dir, &p),
                    None => self.register_player_parts(),
                }
            }
            Err(e) => eprintln!("скрипты не загрузились: {e:#}"),
        }
    }

    /// Записать игру в папку сейва (`SavesManager::SaveGame`): реестр и скрипты (они знают всё, что
    /// пишет сейв: бой каждый шаг отражает в реестре место, здоровье, части, патроны и бак машин), погода,
    /// камера и снимок.
    /// Обломки из сейва в рендере: поза от тела, действие гибели — один раз; истёкший срок — модель уходит.
    fn sync_loose_debris(&mut self, game: &Game, renderer: &mut Renderer) {
        for d in &mut self.loose_debris {
            let Some(h) = d.handle else { continue };
            match d.body {
                Some(b) => {
                    renderer.set_dynamic(h, self.physics.body_transform(b));
                    if std::mem::take(&mut d.action_pending) {
                        let a = if d.saved.effect != 0 { d.saved.effect } else { d.saved.anim };
                        if a != 0 {
                            renderer.set_dynamic_action(game, h, a, true);
                        }
                    }
                }
                None => {
                    renderer.release_dynamic(h);
                    d.handle = None;
                }
            }
        }
        self.loose_debris.retain(|d| d.body.is_some() || d.handle.is_some());
    }

    /// Обломки машин для сейва (`vehicleSplinter`): оторванные части и колёса машин боя и обломки из сейва (№338).
    fn debris_to_save(&self) -> Vec<crate::level::SavedDebris> {
        let mut out = Vec::new();
        for u in std::iter::once(&self.player).chain(&self.others) {
            for p in u.parts.iter().chain(&u.wheels) {
                let Fate::Flying(body, offset, life) = p.fate else { continue };
                if p.model.is_empty() || life <= 0.0 {
                    continue;
                }
                let (_, rot, pos) = (self.physics.body_transform(body) * offset).to_scale_rotation_translation();
                let (anim, effect) = p.saved_actions;
                out.push(crate::level::SavedDebris { model: p.model.clone(), pos, rot, life, anim, effect, center: p.center, half: p.half, mass: p.mass });
            }
        }
        for d in self.loose_debris.iter().filter(|d| d.life > 0.0) {
            let Some(b) = d.body else { continue };
            let (_, rot, pos) = self.physics.body_transform(b).to_scale_rotation_translation();
            out.push(crate::level::SavedDebris { pos, rot, life: d.life, ..d.saved.clone() });
        }
        out
    }

    /// Анимации орудий машин боя для сейва по номерам машин (`part_anims` в `save_game`).
    pub fn part_anims(&self, renderer: &Renderer) -> HashMap<i32, Vec<(String, usize, i32)>> {
        std::iter::once(Who::Player)
            .chain((0..self.others.len()).map(Who::Other))
            .filter_map(|who| {
                let id = self.entity_of(who)?;
                let u = if let Who::Other(i) = who { &self.others[i] } else { &self.player };
                let a = u.part_anims(renderer);
                (!a.is_empty()).then_some((id, a))
            })
            .collect()
    }

    /// Машины, созданные, но ещё не вставшие в мир (`spawn_scripted` ставит их на кадре после шага, а волну
    /// зоны, бродяг и караваны шаг заводит после `run_scripts`): в сейв — части прототипа с переоснащением
    /// генератора. Иначе сейв в паузе сразу после волны писал пустой `Parts`, и загрузка собирала банду по
    /// прототипу — у `*EnemySpawn` и `BugForSale` он без орудий.
    fn pending_unit_parts<'a>(&'a self, game: &'a Game, world: &'a world::World) -> impl Iterator<Item = (i32, crate::save::UnitState)> + 'a {
        let mut ids: Vec<i32> = self.spawn.iter().chain(&world.created).copied().collect();
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter().filter_map(move |id| {
            let e = world.get(id).filter(|e| e.alive && e.kind == Kind::Vehicle(None) && world.player_vehicle() != Some(id))?;
            let refit = self.refits.get(&id).map_or(&[][..], Vec::as_slice);
            let spec = vehicle::build_with(game, &e.prototype, refit).ok()?;
            let mut seen = HashSet::new();
            let parts = spec.parts.iter().filter(|p| !p.slot.is_empty() && !p.prototype.is_empty() && seen.insert(p.slot.to_ascii_uppercase())).map(|p| (p.slot.clone(), p.slot_prototype().to_string())).collect();
            let absent = refit.iter().filter(|(s, p)| p.is_empty() && !seen.contains(&s.to_ascii_uppercase())).map(|(s, _)| s.clone()).collect();
            let health = e.health.map_or(spec.max_health.max(1.0), |(h, _)| h);
            // Прочность, заданную скриптом до того, как машина встала в бой (`GetCabin():SetProperty`, №162).
            let durability = world.ai_part_durability.iter().filter(|((v, _), _)| *v == id).filter_map(|((_, slot), &(cur, max))| {
                let def = spec.parts.iter().find(|p| p.slot.eq_ignore_ascii_case(slot)).map_or(0.0, |p| p.durability);
                let max = max.unwrap_or(def);
                Some((slot.clone(), (cur.unwrap_or(max), max)))
            }).collect();
            Some((id, crate::save::UnitState { parts, durability, absent, wheels: Vec::new(), health, wreck: None, gone: false, actions: Vec::new(), wheel_actions: Vec::new() }))
        })
    }

    pub fn save_game(&self, game: &Game, dir: &std::path::Path, name: &str, camera: (Vec3, f32, f32), screenshot: Option<(&[u8], u32, u32)>, anims: &HashMap<i32, Vec<(String, usize, i32)>>) -> anyhow::Result<()> {
        let script = self.script.as_ref().ok_or_else(|| anyhow::anyhow!("скрипты не загружены"))?;
        let triggers = script.trigger_states();
        let sh = script.shared.borrow();
        let snapshot = self.snapshot(game, script, &sh, triggers, camera, anims, false);
        crate::save::write(&snapshot, dir, name, screenshot)?;
        drop(sh);
        // Места машин игроков сети (`netsave::Places`): у хоста — с сейвом, у гостя и без сети — файла нет.
        self.net_places_now().save(dir)?;
        if let Some(players) = self.net_players.as_ref().filter(|_| self.net.as_ref().is_some_and(|n| n.host)) {
            players.save(dir)?;
        } else {
            let file = dir.join(crate::netsave::PLAYERS_FILE);
            if file.exists() { std::fs::remove_file(file)?; }
        }
        Ok(())
    }

    /// Что пишется о текущей карте (`ObjContainer::SaveToXML`): реестр и скрипты, а из боя — части и остовы
    /// машин, ломаемые объекты, следы, странники, зоны, погода. `level` — сцена покидаемой карты (`SAVE_LEVEL`).
    #[allow(clippy::too_many_arguments)]
    fn snapshot<'a>(&'a self, game: &'a Game, script: &'a Script, sh: &'a crate::script::Shared, triggers: HashMap<i32, crate::save::TriggerState>, camera: (Vec3, f32, f32), anims: &'a HashMap<i32, Vec<(String, usize, i32)>>, level: bool) -> crate::save::Snapshot<'a> {
        let q = &script.quests;
        let quests = q.quests.list.iter().enumerate().map(|(i, x)| (x.name.clone(), q.state(i as i32).unwrap_or_default())).collect();
        let r = &sh.radar;
        crate::save::Snapshot {
            game,
            map: &sh.world.level_name,
            world: &sh.world,
            visited: if level { Vec::new() } else { script.visited_scenes() },
            triggers,
            quests,
            journal: &sh.journal,
            conditional_closing: &sh.conditional_closing,
            levels: &sh.levels,
            radar: (r.scan_radius.unwrap_or(500.0), [r.nav_points, r.vehicles, r.turrets, r.distances]),
            boss_indicator: sh.boss_indicator,
            camera,
            desired_distance: self.desired,
            rope_links: self.rope_links.clone(),
            zones: self.zones.iter().map(|z| (z.name.clone(), z.runtime())).collect(),
            inside: self.inside.clone(),
            // Машины ИИ: части в реестре не живут — берутся из боя.
            arms: self.arms.iter().filter(|a| !a.dead && !a.dying && a.platform.is_none()).map(|a| (a.id, (a.logic.load.unwrap_or(-1), a.logic.state as i32, a.logic.cur_attack.map_or(-1, |c| c as i32), a.logic.exploded, a.logic.cur_exploded, a.action, a.elapsed))).collect(),
            arm_loads: self.arm_loads.iter().filter(|l| !l.gone).map(|l| (l.id, (l.mode as i32, l.health))).collect(),
            boss_nodes: self
                .platforms
                .iter()
                .map(|p| (p.id, self.platform_nodes(p)))
                .chain((0..self.others.len()).filter(|&i| self.others[i].ufo.is_some() && !self.others[i].gone).filter_map(|i| Some((self.entity_of(Who::Other(i))?, self.ufo_nodes(game, i)))))
                .chain(self.ragdolls.iter().map(|r| (r.id, self.ragdoll_nodes(r))))
                .chain(self.composites.iter().map(|c| (c.id, self.composite_nodes(c))))
                .collect(),
            bosses: (0..self.others.len())
                .filter_map(|i| {
                    let id = self.entity_of(Who::Other(i))?;
                    let u = &self.others[i];
                    let boss = u.boss.as_ref().filter(|_| !u.gone)?;
                    let parts = u.parts.iter().filter(|p| !p.slot.is_empty() && p.role != Role::Detail).map(|p| (p.slot.clone(), p.prototype.clone(), p.attached(), p.durability)).collect();
                    Some((id, crate::save::BossSave { boss: (**boss).clone(), parts }))
                })
                .collect(),
            ext_paths: self
                .ext_paths
                .iter()
                .filter(|(id, _)| Some(**id) != self.entities.first().copied().flatten())
                .map(|(&id, p)| (id, (p.points.iter().map(|q| glam::Vec2::new(q.x, q.z)).collect(), p.next, p.index)))
                .collect(),
            unit_parts: (0..self.others.len())
                .filter(|&i| !self.others[i].is_boss())
                .filter_map(|i| {
                    let id = self.entity_of(Who::Other(i))?;
                    let u = &self.others[i];
                    let mut seen = HashSet::new();
                    let parts = u.parts.iter().filter(|p| p.attached() && !p.slot.is_empty() && !p.prototype.is_empty() && seen.insert(p.slot.to_ascii_uppercase())).map(|p| (p.slot.clone(), p.slot_prototype().to_string())).collect();
                    let absent = u.parts.iter().filter(|p| !p.attached() && !p.slot.is_empty() && !seen.contains(&p.slot.to_ascii_uppercase())).map(|p| p.slot.clone()).collect();
                    let wreck = u.dead.then_some((u.since_death, u.last_damage, u.blown));
                    let wheels = u.wheels.iter().map(|w| w.attached()).collect();
                    let durability = u.parts.iter().filter(|p| p.attached() && !p.slot.is_empty() && p.role != Role::Detail).map(|p| (p.slot.to_ascii_uppercase(), slot_durability(u, &p.slot))).collect();
                    let actions = u.parts.iter().filter(|p| p.attached() && !p.slot.is_empty() && p.saved_actions != (0, 0)).map(|p| (p.slot.clone(), p.saved_actions)).collect();
                    let wheel_actions = u.wheels.iter().map(|w| if w.attached() { w.saved_actions } else { (0, 0) }).collect();
                    Some((id, crate::save::UnitState { parts, durability, absent, wheels, health: u.health, wreck, gone: u.gone, actions, wheel_actions }))
                })
                .chain(self.pending_unit_parts(game, &sh.world))
                .collect(),
            ais: &sh.ais,
            motions: std::iter::once(Who::Player)
                .chain((0..self.others.len()).map(Who::Other))
                .filter_map(|who| {
                    let u = self.unit(who).filter(|u| !u.gone && !u.is_boss())?;
                    let id = self.entity_of(who)?;
                    let protos = u.wheels.iter().map(|w| w.prototype.clone()).collect();
                    Some((id, (self.physics.saved_motion(&u.car), protos)))
                })
                .collect(),
            chest_life: self.chests.iter().filter(|c| !c.gone).filter_map(|c| Some((c.entity, c.life?))).collect(),
            headlights: std::iter::once(Who::Player).chain((0..self.others.len()).map(Who::Other)).filter(|&w| self.unit(w).is_some_and(|u| u.headlights())).filter_map(|w| self.entity_of(w)).collect(),
            part_anims: anims,
            debris: self.debris_to_save(),
            decal_ids: crate::decals::catalog(game).names.clone(),
            part_groups: std::iter::once(Who::Player)
                .chain((0..self.others.len()).map(Who::Other))
                .filter_map(|who| {
                    let id = self.entity_of(who)?;
                    let u = if let Who::Other(i) = who { &self.others[i] } else { &self.player };
                    Some((id, u.part_groups(game)))
                })
                .collect(),
            recollections: std::iter::once(Who::Player)
                .chain((0..self.others.len()).map(Who::Other))
                .filter_map(|who| {
                    let u = self.unit(who).filter(|u| !u.dead && !u.gone)?;
                    let id = self.entity_of(who)?;
                    let items: Vec<(f64, Vec3)> = u.recollection.items().into_iter().map(|(t, p)| (self.clock - t, p)).collect();
                    (!items.is_empty()).then_some((id, u.belong, items))
                })
                .collect(),
            time_diff: (sh.world.time.ms - sh.world.time.ms0) as f64 / sh.combat.game_time_mult.max(1e-6) as f64 * 0.001,
            breakables: self
                .physics
                .breakable_states()
                .into_iter()
                .filter_map(|(placement, state, pose)| Some((self.breakable_objects.get(&placement)?.to_ascii_lowercase(), (state, pose))))
                .collect(),
            wanderers: &self.wanderers,
            wander_teams: &self.wander_teams,
            teams: &sh.teams,
            weather: self.weather.as_ref().map(|w| (w.kind().name.clone(), w.day_time)),
            wetness: self.weather.as_ref().map(|w| w.wet()),
        }
    }

    /// Выполнить строки Lua в скриптах карты (ключ `--lua`, для проверок).
    pub fn run_lua(&mut self, code: &[String]) {
        if let Some(script) = &self.script {
            for c in code {
                script.exec(c);
            }
        }
    }

    /// Машина по номеру связи с реестром: 0 — игрок, `i + 1` — чужая.
    fn unit_by_link(&self, n: usize) -> Option<&Unit> {
        if n == 0 { Some(&self.player) } else { self.others.get(n - 1) }
    }

    /// Шаг скриптов: реестр узнаёт, где машины и кто погиб, триггеры срабатывают, просьбы
    /// скриптов исполняются.
    /// Убранные баррикады (`Remove` при загрузке): их расстановки — из физики сразу, из рендера — в `sync`; турели
    /// заготовки молчат.
    fn remove_barricades(&mut self, level: &Level, names: &[String]) {
        for name in names {
            let child = format!("{}_child", name.to_ascii_lowercase());
            let mine = |o: &str| {
                let o = o.to_ascii_lowercase();
                o == name.to_ascii_lowercase() || o.starts_with(&child)
            };
            for (i, p) in level.placements.iter().enumerate().filter(|(_, p)| !p.object.is_empty() && mine(&p.object)) {
                let _ = p;
                self.physics.remove_placement(i);
                self.hidden_placements.push(i);
            }
            for (t, target) in level.targets.iter().enumerate().filter(|(_, t)| mine(&t.name)) {
                let _ = target;
                if let Some(h) = self.target_health.get_mut(t) {
                    *h = 0.0;
                }
                // Модели турели (основание, орудие, дот) — её расстановки, у них может не быть своего имени объекта: убранная
                // засада пропадает целиком, а не стоит разбитой.
                for (i, _) in level.placements.iter().enumerate().filter(|(_, p)| p.owner == Some(t)) {
                    self.physics.remove_placement(i);
                    self.hidden_placements.push(i);
                }
            }
            // Машины её команды (`settlementTeam` внутри баррикады): в оригинале баррикады нет целиком, а здесь их тела уже
            // собраны — в реестре они умерли вместе с баррикадой, и, оставшись в бою, стояли без команды и ИИ, не замечая
            // игрока и не отвечая на огонь (issue #17).
            let cars: Vec<usize> = (0..self.others.len().min(level.vehicles.len())).filter(|&i| mine(&level.vehicles[i].name)).collect();
            for i in cars {
                self.vanish(i);
            }
            println!("баррикада {name} убрана (Probability)");
        }
    }

    /// Скины машин: случайные по просьбе (`SetRandomSkin`, новые объекты), номер реестра — машине боя (при первой —
    /// через `CheckSkin`, `_InternalCreateVisualPart`), надетый — обратно в реестр (остов — номером остова).
    fn sync_skins(&mut self, game: &Game) {
        let Some(script) = self.script.as_ref() else { return };
        let mut sh = script.shared.borrow_mut();
        let sh = &mut *sh;
        for id in std::mem::take(&mut sh.world.random_skins) {
            random_skin(game, &mut sh.world, &mut sh.rand, id, &[]);
        }
        // `SetSkin(машина:GetSkin())`, пока скин машины ждал выбора, — её выбранный скин (`World::skin_peek`).
        sh.world.skin_peek = None;
        for (o, src) in std::mem::take(&mut sh.world.skin_follow) {
            let skin = sh.world.get(src).map_or(0, |e| e.skin);
            let skin = match sh.world.skin_cache.parts(o) {
                Some(parts) => crate::skins::set(&sh.world.skin_cache, parts, skin),
                None => skin,
            };
            if let Some(e) = sh.world.get_mut(o) {
                e.skin = skin;
            }
        }
        let to_load = sh.world.skins_to_load.clone();
        for (n, id) in self.entities.iter().enumerate() {
            let Some(id) = *id else { continue };
            let Some(unit) = (if n == 0 { Some(&mut self.player) } else { self.others.get_mut(n - 1) }) else { continue };
            sh.world.skin_cache.remember(game, id, &unit.part_models());
            let Some(e) = sh.world.get_mut(id) else { continue };
            if std::mem::take(&mut unit.skin_applied) {
                e.skin = unit.skin;
                unit.skin_seen = Some(unit.skin);
            } else if !unit.dead && unit.skin_seen != Some(e.skin) {
                let skin = if unit.skin_seen.is_none() { crate::skins::check(game, &to_load, &unit.part_models(), e.skin, n == 0) } else { e.skin };
                unit.skin_seen = Some(e.skin);
                unit.skin_pending = Some(skin);
            }
        }
    }

    /// Мир на паузе под панелью (снаряжение, город: `CMiracle3d::Pause` — масштаб времени 0): сервер всё равно
    /// обновляется с нулевым временем, и события доходят до триггеров (`GE_TOWN_CONDITIONAL_CLOSING` у Пешта).
    pub fn paused_tick(&mut self, game: &Game, level: &Level) {
        self.run_scripts(game, level, 0.0);
    }

    fn run_scripts(&mut self, game: &Game, level: &Level, dt: f32) {
        let profile_started = std::time::Instant::now();
        self.sync_skins(game);
        let Some(script) = self.script.as_mut() else { return };
        let mut deaths = Vec::new();
        let mut dead_vehicles = Vec::new();
        let mut ready_body = Vec::new();
        {
            let mut sh = script.shared.borrow_mut();
            self.pending_body.retain(|&id, _| sh.world.get(id).is_some_and(|e| e.alive));
            let mut body_ready = |id| {
                if let Some(props) = self.pending_body.remove(&id) {
                    ready_body.extend(props.into_iter().map(|prop| Command::Body(id, prop)));
                }
            };
            for (&id, &body) in self.moving_solids.iter().chain(self.walker_bodies.iter()) {
                body_ready(id);
                let (v, angular) = self.physics.body_velocities(body);
                sh.world.velocities.insert(id, v);
                sh.world.angular_velocities.insert(id, angular);
                sh.world.body_debug.insert(id, self.physics.body_debug(body));
            }
            // Не искать каждую расстановку через breakable_body: он линейный, и на больших
            // картах этот снимок превращался в O(N²). Тела есть лишь у сорванных объектов.
            for (placement, body) in self.physics.breakable_bodies() {
                if let Some(id) = self.breakable_objects.get(&placement).and_then(|name| sh.world.find_present(name)) {
                    body_ready(id);
                    let (v, angular) = self.physics.body_velocities(body);
                    sh.world.velocities.insert(id, v);
                    sh.world.angular_velocities.insert(id, angular);
                    sh.world.body_debug.insert(id, self.physics.body_debug(body));
                }
            }
            // Силы машин (`GetSchwarz`) для наград поручений: игрока — каждый шаг, прочих — раз в
            // секунду (и сразу, пока их нет).
            let all = sh.world.schwarz.is_empty() || (self.clock - physics::STEP as f64).floor() != self.clock.floor();
            for (n, id) in self.entities.iter().enumerate() {
                if n > 0 && !all {
                    break;
                }
                let (Some(id), Some(unit)) = (*id, if n == 0 { Some(&self.player) } else { self.others.get(n - 1) }) else { continue };
                sh.world.schwarz.insert(id, unit.schwarz(game) as u32);
            }
            for (n, id) in self.entities.iter().enumerate() {
                let (Some(id), Some(unit)) = (*id, if n == 0 { Some(&self.player) } else { self.others.get(n - 1) }) else { continue };
                body_ready(id);
                let place = self.physics.car_transform(&unit.car);
                // Скорость тела для `GetLinearVelocity` скриптов (№162: караваны мода Revision меряют, не застряли ли).
                if !sh.world.parts_changed.contains(&id) {
                    let parts: std::collections::BTreeMap<_, _> = unit.parts.iter().filter(|p| p.attached() && !p.slot.is_empty() && p.role != Role::Detail)
                        .map(|p| (p.slot.clone(), p.slot_prototype().to_string())).collect();
                    sh.world.live_parts.insert(id, parts.into_iter().collect());
                }
                sh.world.velocities.insert(id, self.physics.body_velocity(unit.car.body()));
                sh.world.angular_velocities.insert(id, self.physics.body_velocities(unit.car.body()).1);
                sh.world.body_debug.insert(id, self.physics.body_debug(unit.car.body()));
                if !sh.world.commands.iter().chain(self.deferred.iter()).any(|c| matches!(c, Command::Throttle(v, _) | Command::Steer(v, _) | Command::Horn(v, _) if *v == id)) {
                    let throttle = if n == 0 { self.held.throttle } else { unit.car.pilot.map_or(0.0, |i| i.throttle) };
                    sh.world.vehicle_controls.insert(id, (throttle, unit.car.requested_steer(), unit.script_horn || (n == 0 && self.horn_held)));
                }
                for (gi, g) in unit.guns.iter().enumerate() {
                    if unit.guns[..gi].iter().any(|o| o.spec.slot == g.spec.slot) { continue }
                    if sh.world.commands.iter().chain(self.deferred.iter()).any(|c| matches!(c, Command::GunState(v, slot, _, _) if *v == id && *slot == g.spec.slot)) { continue }
                    let key = (id, g.spec.slot.clone());
                    let proto = sh.world.get(id).and_then(|e| sh.world.default_parts.get(&e.prototype.to_ascii_lowercase())).and_then(|ps| ps.iter().find(|(s, _)| *s == g.spec.slot)).map(|(_, p)| p.as_str()).unwrap_or("");
                    let fallback = crate::affix::default(&sh.world, proto, crate::affix::SHELLS_IN_POOL).map_or(0, |v| v.0 as u32);
                    let saved_pool = sh.world.part_in(id, &g.spec.slot).and_then(|p| sh.world.props.get(&p)).and_then(|p| p.shells).map(|p| p.0);
                    let pool = g.pool.unwrap_or_else(|| sh.world.gun_runtime.get(&key).map(|s| s.pool).or(saved_pool).unwrap_or(fallback));
                    // Первая половинка составного орудия владеет общим скриптовым состоянием.
                    {
                        sh.world.gun_runtime.insert((id, g.spec.slot.clone()), world::GunRuntime {
                            charge: g.shells, pool, state: g.charge_state(), elapsed: g.charging.unwrap_or(g.saved_charge_time),
                        });
                    }
                }

                // Живая прочность частей машин ИИ для `GetCabin():GetProperty("Durability")` (у игрока части — объекты
                // реестра со своей прочностью); раз в секунду, как силы машин выше — до первой записи скрипт видит прочность
                // прототипа и заданное им самим.
                if n > 0 && (self.clock - physics::STEP as f64).floor() != self.clock.floor() {
                    for p in unit.parts.iter().filter(|p| !p.slot.is_empty() && p.role != Role::Detail) {
                        sh.world.ai_part_durability.insert((id, p.slot.to_ascii_uppercase()), (Some(p.durability), Some(p.max_durability)));
                    }
                }
                let Some(e) = sh.world.get_mut(id) else { continue };
                e.pos = place.w_axis.truncate();
                e.rot = Quat::from_mat4(&place);
                // Ждущая пересборки машина игрока (сменили части, починили) берёт числа из реестра.
                let pending = sh.world.parts_changed.contains(&id);
                let Some(e) = sh.world.get_mut(id) else { continue };
                if !pending {
                    e.health = Some((unit.health.max(0.0), unit.max_health));
                }
                // Бессмертная без здоровья (`Vehicle::Update`): не гибнет, а каждый шаг шлёт `GE_VEHICLE_WITHOUT_HEALTH`.
                if !unit.dead && unit.health <= 0.0 && sh.world.immortal.contains(&id) {
                    sh.world.raise("GE_VEHICLE_WITHOUT_HEALTH", id);
                }
                let Some(e) = sh.world.get_mut(id) else { continue };
                e.size = unit.size;
                let who = if n == 0 { Who::Player } else { Who::Other(n - 1) };
                if self.deaths.contains(&who) {
                    deaths.push(e.name.clone());
                    dead_vehicles.push(id);
                }
                if !pending && (n == 0 || !sh.world.parts_of(id).is_empty()) {
                    store_parts(unit, &mut sh.world, id);
                    sh.world.fuel.insert(id, (unit.car.fuel, unit.car.max_fuel()));
                }
            }
            for (t, id) in self.turret_ids.iter().enumerate() {
                let Some(e) = id.and_then(|id| sh.world.get_mut(id)) else { continue };
                let health = self.target_health[t];
                e.health = Some((health.max(0.0), e.health.map_or(health, |h| h.1)));
                if self.deaths.contains(&Who::Turret(t)) {
                    e.alive = false;
                    deaths.push(e.name.clone());
                }
            }
        }
        self.deaths.clear();
        self.run_over_walkers();
        let Some(script) = self.script.as_mut() else { return };
        // `Vehicle::_SetDeadStatus` машины игрока: `PlayerDead(GetPosition())` — облёт остова (`FlyAround`).
        if let Some(at) = self.dead_call.take() {
            script.player_dead(at);
        }
        deaths.append(&mut self.dead_names);
        script.muted = self.net.as_ref().is_some_and(|n| !n.host);
        script.net = self.net.is_some();
        self.ai_prof[5] += profile_started.elapsed().as_secs_f64();
        let profile_lua = std::time::Instant::now();
        script.update(dt, &deaths, &mut self.inside);
        self.ai_prof[6] += profile_lua.elapsed().as_secs_f64();
        if dt > 0.0 {
            // `Vehicle::Update` проверяет ноль до регенерации. Триггеры должны увидеть это
            // состояние и событие `GE_VEHICLE_WITHOUT_HEALTH` до восстановления машины.
            for unit in std::iter::once(&mut self.player).chain(&mut self.others).filter(|u| u.health <= 0.0) {
                unit.regenerate();
            }
        }
        // Спутники игрока (`NPCMotionController::Update`): машина без роли едет к точке у игрока.
        {
            let mut sh = script.shared.borrow_mut();
            let sh = &mut *sh;
            sh.world.on_vehicles_died(&dead_vehicles);
            sh.on_paths = self.ext_paths.keys().copied().collect();
            if !sh.world.controllers.is_empty() {
                let player = sh.world.player_vehicle().filter(|_| !self.player.dead).map(|_| {
                    let place = self.physics.car_transform(&self.player.car);
                    companions::PlayerFrame {
                        pos: place.w_axis.truncate(),
                        center: place.transform_point3(Vec3::Y * self.player.size.y * 0.5),
                        velocity: self.physics.car_velocity(&self.player.car),
                        direction: place.z_axis.truncate(),
                    }
                });
                let mut controllers = std::mem::take(&mut sh.world.controllers);
                for (&c, ctrl) in controllers.iter_mut() {
                    if sh.world.get(c).is_none_or(|e| !e.alive) {
                        continue;
                    }
                    let Some(pos) = sh.world.get(ctrl.vehicle).filter(|e| e.alive && matches!(e.kind, Kind::Vehicle(Some(_)))).map(|e| e.pos) else { continue };
                    let has_role = sh.roles.contains_key(&ctrl.vehicle);
                    if let Some(to) = companions::step(ctrl, dt, has_role, pos, player.as_ref(), &mut sh.rand) {
                        if debug_ai() && (self.clock * 2.0).fract() < physics::STEP as f64 * 2.0 {
                            println!("  спутник {c}: стиль {} ({:.0} с из {:.0}), дистанция {:.0} м, к {:.0} {:.0}, сам у {:.0} {:.0} — {:.0} м до точки", ctrl.style, ctrl.elapsed, ctrl.time_for_state, ctrl.dist, to.x, to.z, pos.x, pos.z, (to - pos).with_y(0.0).length());
                        }
                        if let Some(e) = sh.world.get_mut(ctrl.vehicle) {
                            (e.destination, e.moving) = (Some((to, Vec3::ZERO, false)), true);
                        }
                    }
                }
                sh.world.controllers = controllers;
            }
        }
        // Машины ИИ едут к своему месту назначения (`MOVE_MOVING_BY_STEERING_FORCE`), объезжая
        // препятствия.
        let recovery_budget = std::cell::Cell::new(pilot::RECOVERY_BUDGET);
        {
            let mut sh = script.shared.borrow_mut();
            let tick = (self.clock / physics::STEP as f64).round() as u64;
            for (n, id) in self.entities.iter().enumerate().skip(1) {
                let (Some(id), Some(unit)) = (*id, self.others.get_mut(n - 1)) else { continue };
                let Some(e) = sh.world.get_mut(id) else { continue };
                // Машину на внешнем пути ведёт путь (`MOVE_MOVING_ALONG_PATH`), а не место назначения: иначе один водитель
                // за шаг тянули две силы — к цели роли и к точке пути, и машина металась между ними.
                if self.ext_paths.contains_key(&id) {
                    continue;
                }
                let Some((point, dir, formation_moving)) = e.destination.filter(|_| !unit.dead) else {
                    unit.pilot.reset();
                    unit.car.pilot = None;
                    continue;
                };
                let place = self.physics.car_transform(&unit.car);
                let pos = place.w_axis.truncate();
                // Строй стоит, а машина на месте — ехать некуда.
                if !formation_moving && (passed_point(pos, unit.size, point, point + dir, true)
                    || (pos - point).with_y(0.0).length_squared() <= pilot::stop_radius(unit.size).powi(2)
                        && self.physics.car_velocity(&unit.car).with_y(0.0).length_squared() <= 1.2 * 1.2)
                {
                    e.moving = false;
                    e.destination = None;
                    unit.pilot.reset();
                    unit.car.pilot = None;
                    continue;
                }
                let attacking = sh.fighters.get(&id).is_some_and(|f| f.attacking);
                let bias = if attacking {
                    sh.team_of(id).and_then(|t| sh.teams.get(&t)).and_then(|t| t.steering.get(&id)).copied().unwrap_or_default()
                } else {
                    Vec3::ZERO
                };
                // Явная скорость скрипта действует и в бою. Без неё бой позволяет
                // догнать цель на пределе шасси, а движущийся строй держит свою скорость.
                let assigned = sh.world.speeds.get(&id).is_some_and(|s| s.cruising.is_some());
                let cruise = if attacking && !assigned { unit.max_speed } else { unit.cruising };
                let target = pilot::Target { point, path_aim: None, bias, stop: !formation_moving, cruise };
                let recovery = pilot::RecoveryFrame { map: sh.passmap.as_ref(), budget: &recovery_budget };
                let input = unit.pilot.drive(&self.physics, level, &unit.car, unit.size, target, tick, n, Some(recovery));
                unit.car.pilot = Some(input);
                if debug_ai() && tick % 30 == 0 {
                    let velocity = self.physics.car_velocity(&unit.car);
                    println!(
                        "  ИИ {}: у {:.2} {:.2}, к {:.2} {:.2}, газ {:.2} руль {:.2}, скорость {:.1} км/ч",
                        sh.world.get(id).map_or("", |e| e.name.as_str()),
                        pos.x, pos.z, point.x, point.z, input.throttle, input.steer, velocity.length() * 3.6,
                    );
                }
                unit.car.cruise = cruise;
            }
        }
        // Машины на внешних путях (`MOVE_MOVING_ALONG_PATH`) и на своём управлении с газом скрипта.
        for n in 1..self.entities.len() {
            let (Some(id), who) = (self.entities[n], Who::Other(n - 1)) else { continue };
            if self.unit(who).is_none_or(|u| u.dead) {
                continue;
            }
            let input = if self.ext_paths.contains_key(&id) {
                self.ext_path_input(level, who, Some(&recovery_budget))
            } else if self.custom.contains(&id) {
                self.throttles.get(&id).map(|&t| physics::Input { throttle: t, steer: self.steers.get(&id).copied().unwrap_or(0.0) / physics::FULL_STEER, handbrake: false, auto_brake: false })
            } else {
                continue;
            };
            // Скорость — крейсерская (`Vehicle::Update`: предел — только у игрока и в атаке).
            if let Some(u) = self.unit_mut(who) {
                u.car.pilot = input;
                u.car.cruise = u.cruising;
            }
        }
        let Some(script) = self.script.as_mut() else { return };
        let (commands, created, new_player) = {
            let mut sh = script.shared.borrow_mut();
            let new_player = sh.world.player_vehicle().filter(|&v| self.entities.first() != Some(&Some(v)));
            (std::mem::take(&mut sh.world.commands), std::mem::take(&mut sh.world.created), new_player)
        };
        self.spawn.extend(created);
        // Команды машине, которая ещё не встала в бой (создана скриптом на этом шаге — `CreateVehicleEx`, `SetThrottle`,
        // `SetExternalPathByName` подряд), ждут её: у оригинала объект готов сразу. Так же ждут новую машину игрока, пока бой
        // не пересадил его (`rebuild_player` в `sync`): `AddPlayerNewVehicle` главного меню и сразу путь зоны.
        let commands = std::mem::take(&mut self.deferred).into_iter().chain(ready_body).chain(commands);
        let (wait, now): (Vec<_>, Vec<_>) = commands.partition(|c| !matches!(c, Command::Kill(_)) && (self.spawn.contains(&c.target()) || new_player == Some(c.target())));
        self.deferred = wait;
        for command in now {
            self.net_op_command(&command);
            match command {
                // Выезд сразу (`Hide(true)` → `SendVehicleOff`); панель закроется своим кадром, и её просьба выехать
                // уже ничего не сделает — игрок не в городе.
                Command::LeaveTown(quick) => self.leave_town(game, level, quick),
                // Хост: скрипт двигает машину другого игрока (триггер от его лица) — место уйдёт ему (`netask.rs`).
                Command::SetPositionOnGround(id, p) | Command::SetPosition(id, p) if self.net_remote_move(id, Some(p), None) => {}
                Command::SetRotation(id, r) if self.net_remote_move(id, None, Some(r)) => {}
                Command::SetPositionOnGround(id, p) if self.entities.iter().any(|e| *e == Some(id)) => {
                    let n = self.entities.iter().position(|e| *e == Some(id)).unwrap_or(0);
                    let p = if n != 0 { self.free_of_cars(n, p) } else { p };
                    self.put_on_ground(level, n, p);
                }
                Command::SetPosition(id, _) | Command::SetRotation(id, _) if self.entities.iter().any(|e| *e == Some(id)) => {
                    let n = self.entities.iter().position(|e| *e == Some(id)).unwrap_or(0);
                    let rot = match command {
                        Command::SetRotation(_, r) => Some(r),
                        _ => None,
                    };
                    let pos = match command {
                        Command::SetPosition(_, p) => Some(p),
                        _ => None,
                    };
                    if let Some(body) = self.unit_by_link(n).map(|u| u.car.body()) {
                        let at = pos.unwrap_or(self.physics.body_transform(body).w_axis.truncate());
                        self.physics.place_car(body, at, rot);
                    }
                }
                // Здоровье машины от скрипта (`Vehicle::SetHealth`): не больше наибольшего.
                Command::SetHealth(id, h) => {
                    if let Some(&target) = self.turret_of.get(&id) {
                        self.set_turret_health(level, target, h);
                        continue;
                    }
                    let n = self.entities.iter().position(|e| *e == Some(id));
                    let unit = match n {
                        Some(0) => Some(&mut self.player),
                        Some(n) => self.others.get_mut(n - 1),
                        None => None,
                    };
                    let mut killed = false;
                    if let Some(u) = unit.filter(|u| !u.dead) {
                        u.health = crate::cpp::clamp(h, 0.0, u.max_health);
                        killed = u.health <= 0.0;
                    }
                    // Здоровье на нуле — машина гибнет (`IsHealthZero` → `_EvaluateToDead`), кроме бессмертной.
                    let immortal = self.script.as_ref().is_some_and(|s| s.shared.borrow().world.immortal.contains(&id));
                    if let (true, false, Some(who)) = (killed, immortal, self.who_of(id)) {
                        self.kill_unit(game, who, None);
                    }
                }
                // Модификатор машины (`Vehicle::ApplyModifier`): здоровье и бак — в пределах 0…наибольшего, основа
                // действий `*`, `/`, `^` — наибольшее; бессмертие (`getGodMode`) здоровье не трогает.
                // `Vehicle::HoldFire`: очередь прервана, ждать `ms` (`m_shootTimeToWait`).
                Command::HoldFire(id, ms) => {
                    let now = self.clock * 1000.0;
                    if let Some(u) = self.who_of(id).and_then(|w| self.unit_mut(w)) {
                        (u.gunner.shooting, u.gunner.change_ms, u.gunner.wait_ms) = (false, now, ms as f64);
                    }
                }
                // `Vehicle::TakeOffAllGuns` (`SetPartByName(гнездо, nullptr)` у каждого орудия).
                Command::TakeOffGuns(id) => self.take_off_guns(id),
                // `BreakableObject::SetEnabled` / `SetDestroyed` (`SetState(ENABLED / REMOVED)`).
                Command::Break(id, destroyed) => {
                    let name = self.script.as_ref().and_then(|s| s.shared.borrow().world.get(id).map(|e| e.name.to_ascii_lowercase()));
                    let placement = name.and_then(|n| self.breakable_objects.iter().find(|(_, o)| o.to_ascii_lowercase() == n).map(|(&p, _)| p));
                    match placement {
                        Some(p) if destroyed => {
                            if self.physics.breakable_threshold(p).is_some() {
                                self.physics.remove_breakable(p);
                                self.breaks.push(BreakEvent { placement: p, removed: true, cause: None, removing: None });
                            }
                        }
                        Some(p) => self.physics.break_placement(p),
                        None => self.scripted_breaks.push((id, destroyed)),
                    }
                }
                Command::Boss(id, order) => self.boss_order(id, order),
                Command::ResetZone(id) => {
                    let name = self.script.as_ref().and_then(|s| s.shared.borrow().world.get(id).map(|e| e.name.clone()));
                    if let Some(z) = name.and_then(|n| self.zones.iter_mut().find(|z| z.name.eq_ignore_ascii_case(&n))) {
                        z.reset_timeout();
                    }
                }
                Command::Modify(id, prop, m) => {
                    if let Some(&target) = self.turret_of.get(&id) {
                        if prop.starts_with("hp") {
                            self.set_turret_health(level, target, m.apply(self.target_health[target], level.targets[target].max_health));
                        }
                        continue;
                    }
                    let n = self.entities.iter().position(|e| *e == Some(id));
                    let god = self.script.as_ref().is_some_and(|s| s.shared.borrow().world.god.contains(&id)) || (n == Some(0) && self.god);
                    let unit = match n {
                        Some(0) => Some(&mut self.player),
                        Some(n) => self.others.get_mut(n - 1),
                        None => None,
                    };
                    let mut killed = false;
                    if let Some(u) = unit.filter(|u| !u.dead) {
                        match prop.as_str() {
                            "hp" if !god => {
                                u.health = crate::cpp::clamp(m.apply(u.health, u.max_health), 0.0, u.max_health);
                                killed = u.health <= 0.0;
                            }
                            "maxhp" => {
                                u.max_health = m.apply(u.max_health, u.max_health).max(0.0);
                                u.health = u.health.min(u.max_health);
                                killed = u.health <= 0.0;
                            }
                            "fuel" => {
                                let max = u.car.max_fuel();
                                u.car.fuel = crate::cpp::clamp(m.apply(u.car.fuel, max), 0.0, max);
                            }
                            "maxfuel" => {
                                let max = u.car.max_fuel();
                                u.car.set_max_fuel(m.apply(max, max));
                            }
                            _ => {}
                        }
                        // Сразу и в реестр: машина, ждущая пересборки, его не получает из `sync`, а пересборка читает
                        // бак и здоровье оттуда (№325: гараж мода nekto — `AddChild`, `AddModifier("fuel", "= 40")`).
                        if let Some(s) = self.script.as_ref() {
                            let w = &mut s.shared.borrow_mut().world;
                            match prop.as_str() {
                                "fuel" | "maxfuel" => {
                                    w.fuel.insert(id, (u.car.fuel, u.car.max_fuel()));
                                }
                                "hp" | "maxhp" => {
                                    if let Some(e) = w.get_mut(id) {
                                        e.health = Some((u.health.max(0.0), u.max_health));
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    let immortal = self.script.as_ref().is_some_and(|s| s.shared.borrow().world.immortal.contains(&id));
                    if let (true, false, Some(who)) = (killed, immortal, self.who_of(id)) {
                        self.kill_unit(game, who, None);
                    }
                }
                // Прочность части по гнезду от скрипта (№162: караваны мода Revision — `GetCabin():SetProperty`):
                // наибольшая — `Numeric::set` (текущая не выше), текущая — как задана.
                Command::PartDurability(id, slot, cur, max) => {
                    if let Some(u) = self.who_of(id).and_then(|w| self.unit_mut(w)) {
                        if let Some(p) = u.parts.iter_mut().find(|p| p.role != Role::Detail && p.slot.eq_ignore_ascii_case(&slot)) {
                            if let Some(m) = max {
                                p.max_durability = m.max(0.0);
                                p.durability = p.durability.min(p.max_durability);
                            }
                            if let Some(c) = cur {
                                p.durability = c.max(0.0);
                            }
                        }
                    }
                }
                // `Vehicle::SetSteer` машине игрока — в педали, которые она держит в катсцене (главное меню мода Revision
                // доворачивает витринную машину, №162); у машин ИИ руль каждый шаг ставит водитель.
                Command::GunState(id, slot, prop, value) => {
                    let elapsed = self.script.as_ref().and_then(|s| s.shared.borrow().world.gun_runtime.get(&(id, slot.clone())).map(|r| r.elapsed));
                    if let Some(u) = self.who_of(id).and_then(|w| self.unit_mut(w)) {
                        // Составная установка делегирует первой половинке, как CompoundGun::_GetFirstGun.
                        if let Some(g) = u.guns.iter_mut().find(|g| g.spec.slot == slot) {
                            if let Some(t) = elapsed.filter(|_| matches!(prop, world::GunProperty::State)) { g.saved_charge_time = t; }
                            g.set_script_state(prop, value);
                        }
                    }
                }
                Command::Steer(id, v) => {
                    self.steers.insert(id, v);
                    if self.who_of(id) == Some(Who::Player) { self.held.steer = v / physics::FULL_STEER; }
                    if let Some(u) = self.who_of(id).and_then(|w| self.unit_mut(w)) { u.car.set_script_steer(v); }
                }
                Command::Horn(id, on) => {
                    if let Some(u) = self.who_of(id).and_then(|w| self.unit_mut(w)) { u.script_horn = on; }
                    if !on && self.entity_of(Who::Player) == Some(id) { self.horn(level); }
                }
                Command::Visible(id, show) => {
                    let who = self.who_of(id);
                    if let Some(u) = who.and_then(|w| self.unit_mut(w)) {
                        u.script_hidden = !show;
                        u.hidden = u.frozen || !show;
                        // `RocketVolleyLauncher::SetInvisible`: спрятанная установка бросает залп.
                        if !show {
                            u.guns.iter_mut().for_each(|g| g.volley_targets.clear());
                        }
                    }
                    match who {
                        Some(Who::Player) => self.physics.set_car_solid(&self.player.car, show && !self.player.frozen),
                        Some(Who::Other(i)) => self.physics.set_car_solid(&self.others[i].car, show && !self.others[i].frozen),
                        _ => {}
                    }
                }
                // `Vehicle::SetLinearVelocity`: корпус, колёса и прицеп.
                Command::Velocity(id, v) => {
                    if let Some(body) = self.script_body(id) { self.physics.set_car_linvel(body, v); }
                }
                Command::Body(id, prop) => {
                    if let Some(body) = self.script_body(id) {
                        match prop {
                            world::BodyProperty::AngularVelocity(v) => self.physics.set_body_angular_velocity(body, v),
                            world::BodyProperty::Updating(on) => self.physics.set_body_updating(body, on),
                            world::BodyProperty::Mass(mass) => self.physics.set_body_game_mass(body, mass),
                        }
                    } else if self.script.as_ref().is_some_and(|s| s.shared.borrow().world.get(id).is_some_and(|e| e.alive)) {
                        let props = self.pending_body.entry(id).or_default();
                        props.retain(|old| std::mem::discriminant(old) != std::mem::discriminant(&prop));
                        props.push(prop);
                    }
                }
                // `Obj::Remove` машины: исчезает без остова.
                Command::Kill(id) => {
                    if let Some(target) = self.turret_of.remove(&id) {
                        self.target_health[target] = 0.0;
                        self.turret_ids[target] = None;
                        self.kills.push(Kill::Turret { target, wreck: false });
                    }
                    if let Some(Who::Other(i)) = self.who_of(id) {
                        self.vanish(i);
                    }
                    // Убранная пустышка пропадает с глаз, узел-эффект доигрывает.
                    if let Some(h) = self.placed_models.remove(&id) {
                        self.unplaced.push(h);
                    }
                    if let Some(colliders) = self.placed_solids.remove(&id) {
                        self.physics.remove_colliders(&colliders);
                    }
                    if let Some(body) = self.moving_solids.remove(&id) {
                        self.physics.remove_body(body);
                    }
                    if let Some(key) = self.placed_nodes.remove(&id) {
                        self.splash_free.push(key);
                    }
                    if let Some(key) = self.placed_lamps.remove(&id) {
                        self.lamps_out.push(key);
                    }
                }
                Command::ExternalPath(id, path) => {
                    if let Some(who) = self.who_of(id).filter(|w| matches!(w, Who::Player | Who::Other(_))) {
                        self.set_ext_path(who, &path, level, self.cinematic_mode());
                    }
                }
                Command::PlaceToEndOfPath(id, seq) => {
                    if let Some(who) = self.who_of(id) {
                        self.place_to_end_of_path(who, level, Some(seq));
                    }
                }
                // `SetThrottle` игрока — педаль, которую машина держит в катсцене (вне её педали —
                // клавиши); газ отпускает ручной тормоз.
                Command::HandBrake(id) => {
                    if self.who_of(id) == Some(Who::Player) {
                        self.held.handbrake = true;
                    }
                }
                Command::Property(id, prop) => {
                    let data = self.script.as_ref().and_then(|s| {
                        let sh = s.shared.borrow(); let e = sh.world.get(id)?;
                        let name = crate::script::api::property_name(&e.class, prop)?;
                        let value = sh.world.src.get(&id)?.attr(name)?.to_string();
                        Some((e.name.clone(), value))
                    });
                    if let Some((name, value)) = data {
                        if prop == 12 {
                            if let Some(who) = self.who_of(id) { if let Some(u) = self.unit_mut(who) { u.car.set_drift(value.parse().unwrap_or(1.0)); } }
                        } else if prop == 14 {
                            if let Some(team) = self.wander_teams.get_mut(&id) { team.remove_when_empty = !matches!(value.as_str(), "0" | "false"); }
                        } else if let Some(zone) = self.zones.iter_mut().find(|z| z.name == name) { zone.set_property(prop, &value); }
                    }
                }
                Command::Throttle(id, t) => match self.who_of(id) {
                    Some(Who::Player) => {
                        // `SetThrottle(t)` скрипта: без автотормоза (второй аргумент не задан).
                        self.held.throttle = t;
                        self.held.auto_brake = false;
                        if t.abs() > 0.001 {
                            self.held.handbrake = false;
                        }
                    }
                    Some(Who::Other(_)) => {
                        self.throttles.insert(id, t);
                    }
                    _ => {}
                },
                Command::LinearVelocity(id, v) => {
                    if let Some(body) = self.who_of(id).and_then(|w| self.unit(w)).map(|u| u.car.body()) {
                        self.physics.set_car_velocity(body, v);
                    }
                }
                // Спящий ломаемый из скрипта садится на землю (`BreakableObject::SetPositionSelf` → `GetGroundPos(pos,
                // true)`: луч сверху по рельефу и неподвижному миру, свои геомы на время пробы выключены). Мост r1m3 CR
                // ставит на 205 м, а садится он на дно реки — иначе обломки висели на 45 м выше моста (issue #7).
                Command::SetPosition(id, _) if self.scripted_breakables.contains_key(&id) => {
                    if let (Some(script), Some((_, colliders))) = (self.script.as_ref(), self.scripted_breakables.get_mut(&id)) {
                        self.physics.remove_colliders(&std::mem::take(colliders));
                        self.physics.refresh_queries(false);
                        if let Some(e) = script.shared.borrow_mut().world.get_mut(id) {
                            const TOP: f32 = 3000.0;
                            if let Some(d) = self.physics.static_ray(Vec3::new(e.pos.x, TOP, e.pos.z), -Vec3::Y, TOP + 100.0) {
                                e.pos.y = TOP - d;
                            }
                        }
                    }
                    self.placed_moves.insert(id);
                }
                Command::SetPosition(id, _) | Command::SetRotation(id, _) if self.placed_models.contains_key(&id) => {
                    // Пешеход (`PhysicUnit::SetPositionSelf` → `GetGroundPos(pos, true)`): земля лучом сверху по
                    // неподвижному миру — по дорогам и постройкам, а не по рельефу (иначе он шёл по колено в полотне).
                    if let Some(script) = self.script.as_ref() {
                        let mut sh = script.shared.borrow_mut();
                        if sh.world.walkers.contains_key(&id) {
                            if let Some(e) = sh.world.get_mut(id) {
                                const TOP: f32 = 3000.0;
                                if let Some(d) = self.physics.static_ray(Vec3::new(e.pos.x, TOP, e.pos.z), -Vec3::Y, TOP + 100.0) {
                                    e.pos.y = TOP - d;
                                }
                            }
                        }
                    }
                    self.placed_moves.insert(id);
                }
                Command::SetPosition(id, _) | Command::SetRotation(id, _) if self.placed_nodes.contains_key(&id) => {
                    let place = self.script.as_ref().and_then(|s| s.shared.borrow().world.get(id).map(|e| Mat4::from_scale_rotation_translation(Vec3::splat(e.scale), e.rot, e.pos)));
                    if let (Some(&key), Some(m)) = (self.placed_nodes.get(&id), place) {
                        self.node_moves.push((key, m));
                    }
                }
                Command::CustomControl(id, on) => {
                    if on {
                        self.custom.insert(id);
                    } else {
                        self.custom.remove(&id);
                    }
                }
                // Анимация пустышки — рендеру в `sync` (люди катсцен: `CreateNewDummyObject` и сразу `SetNodeAction`).
                Command::NodeAction(..) | Command::NextForAnimation(..) => self.dummy_anims.push(command),
                _ => {}
            }
        }
    }

    /// Анимации пустышек скриптов (`SetNodeAction`, `SetNextForAnimation`) — их моделям в рендере.
    fn sync_dummy_anims(&mut self, game: &Game, renderer: &mut Renderer) {
        for command in std::mem::take(&mut self.dummy_anims) {
            match command {
                Command::NodeAction(id, action, restart) => {
                    if let Some(&h) = self.placed_models.get(&id) {
                        renderer.set_dynamic_action(game, h, action, restart);
                        if let Some(script) = &self.script { *script.shared.borrow_mut().world.node_action_seq.entry(id).or_default() += 1; }
                    }
                }
                Command::NextForAnimation(id, action, next) => {
                    if let Some(&h) = self.placed_models.get(&id) {
                        renderer.set_dynamic_next(h, action, next);
                    }
                }
                _ => {}
            }
        }
    }

    /// Отношение группировки `a` к `b` по общей таблице (`CheckTolerance`).
    fn tolerance(&self, a: i32, b: i32) -> u8 {
        self.relations.borrow().tolerance(a, b)
    }

    /// Игрок нанёс урон группировке (`DecToleranceWhenDamageFromPlayerInflicted`): её отношение к
    /// нему падает на 4 × долю снятого здоровья. Стала врагом та, что по умолчанию врагом не была, —
    /// `GE_RELATION_CHANGED` для триггеров и поручений (провал квестов её городов), а первый город,
    /// где игрока терпят, даёт квест на мир с ней.
    /// `me` — группировка игрока, нанёсшего урон: своя или (у хоста) двойник другого игрока сети — тогда отношение
    /// портится только ему (#115, решение пользователя 18.11.2026), и последствия — его: провал его поручений и мир с
    /// группировкой для него.
    fn lose_reputation(&mut self, victim: i32, share: f32, victim_id: Option<i32>, me: i32) {
        // Союзника игрока (`RS_ALLY`) урон от игрока не портит — отступление от оригинала по образцу Community
        // Remaster (решение пользователя 05.11.2026, #95): у оригинала `DecToleranceWhenDamageFromPlayerInflicted`
        // списывает и с союзника, и волна своих ракет (она бьёт всех) роняла Серсери (1026) в нейтралы, а там и во
        // враги. Скрипты (`SetTolerance`, `IncTolerance`) отношения союзника меняют, как прежде.
        if self.tolerance(victim, me) >= game::ALLY {
            return;
        }
        // В катсцене урон репутацию не трогает: `Chassis::_OnHealthValueBeforeApplyModifier` и
        // `StaticAutoGun` зовут списание только при `GetCurGameMode() != GS_CINEMATIC` (r1m3: Лиса в
        // ролике кражи диска таранит машину игрока, issue #30).
        if self.cinematic_mode() {
            return;
        }
        let (before, after, pristine) = {
            let mut r = self.relations.borrow_mut();
            let before = r.tolerance(victim, me);
            r.inc(victim, me, share * -4.0);
            (before, r.tolerance(victim, me), r.default_tolerance(victim, me))
        };
        if pristine <= game::ENEMY || before <= game::ENEMY || after > game::ENEMY {
            return;
        }
        if me != self.player.belong {
            let Some(owner) = self.alias_owner(me) else { return };
            println!("отношения: группировка {victim} теперь враг игроку {owner}");
            if let Some(script) = self.script.as_ref() {
                crate::dynquests::relation_turned_guest(&mut script.shared.borrow_mut(), victim, victim_id, &owner);
            }
            return;
        }
        println!("отношения: группировка {victim} теперь враг игроку");
        // `RadioManager::_OnRelationChanged`: машина рядом — «neutral_player_become_enemy».
        if let Some(Who::Other(i)) = victim_id.and_then(|v| self.who_of(v)) {
            if self.near_radio(i) {
                self.radio_msg(crate::radio::RM_RELATION_CHANGED, victim, "neutral_player_become_enemy");
            }
        }
        if let (Some(script), Some(player)) = (self.script.as_ref(), self.entity_of(Who::Player)) {
            let mut sh = script.shared.borrow_mut();
            sh.world.raise("GE_RELATION_CHANGED", player);
            match victim_id {
                Some(v) => {
                    let who = sh.world.host();
                    crate::dynquests::relation_turned(&mut sh, v, who);
                }
                None => sh.world.dynamic.relation_changes.push((victim, None)),
            }
        }
    }

    /// Волну игрока (снаряд его орудия; в сети — и другого игрока) не получают ни сам игрок, ни машины и турели
    /// группировок, союзных ему (`RS_ALLY` и свои). Отступление от оригинала (решение пользователя 05.11.2026, #95):
    /// у оригинала волна `BlastWave` бьёт всех, и своя ракета вплотную ранила игрока и союзников.
    fn player_wave_spares(&self, attacker: Option<Who>, victim_belong: i32) -> bool {
        self.credit_belong(attacker).is_some_and(|me| self.tolerance(victim_belong, me) >= game::ALLY)
    }

    /// Кто это в бою: машина по номеру реестра.
    fn who_of(&self, entity: i32) -> Option<Who> {
        match self.entities.iter().position(|e| *e == Some(entity)) {
            Some(0) => Some(Who::Player),
            Some(n) => Some(Who::Other(n - 1)),
            None => self.turret_of.get(&entity).map(|&t| Who::Turret(t)),
        }
    }

    fn entity_of(&self, who: Who) -> Option<i32> {
        match who {
            Who::Player => self.entities.first().copied().flatten(),
            Who::Other(i) => self.entities.get(i + 1).copied().flatten(),
            Who::Turret(t) => self.turret_ids.get(t).copied().flatten(),
        }
    }

    /// Бой ИИ за шаг (`combat.rs`): что известно о машинах, кто попал под огонь, кто заметил врага,
    /// шаг ролей и стрельба машин ИИ.
    fn fight(&mut self, game: &Game, level: &Level) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let mut guard = shared.borrow_mut();
        let sh: &mut Shared = &mut guard;
        // Оценки для выбора тактики и дальность стрельбы ИИ (с долей роли и `VehicleAIFiringRangeMult`).
        for (n, id) in self.entities.iter().enumerate() {
            let (Some(id), Some(unit)) = (*id, self.unit_by_link(n)) else { continue };
            let coeff = sh.roles.get(&id).map_or(1.0, |r| r.kind(&sh.tactics).range_coeff);
            let mult = sh.combat.range_mult;
            let f = sh.fighters.entry(id).or_default();
            (f.damage, f.max_speed, f.range, f.radius) = (unit.estimate_damage(), unit.max_speed, unit.max_range() * coeff * mult, unit.radius);
        }
        // Под огнём (`Chassis::_OnHealthValueBeforeApplyModifier`): стрелок не союзник — команда
        // жертвы узнаёт, кто бьёт.
        for (victim, attacker) in std::mem::take(&mut self.under_fire) {
            let (Some(v), Some(a)) = (self.entity_of(victim), self.entity_of(attacker)) else { continue };
            let Some(team) = sh.team_of(v) else { continue };
            if self.relations.borrow().value(self.belong(attacker, level), self.belong(victim, level)) <= 2.0 {
                sh.notices.push(Notice::Hit { team, attacker: a });
            }
        }
        // Машина команды, ещё не в бою, оглядывается (`IntersectWithWorld`, раз в случайные 0–0,1 с —
        // так у тел ODE): враг в шаре обзора — `GE_NOTICE_ENEMY` команде.
        for i in 0..self.others.len() {
            let Some(id) = self.entity_of(Who::Other(i)) else { continue };
            let Some(team) = sh.team_of(id).filter(|_| !self.others[i].dead) else { continue };
            // В дыму завесы (`smoke.rs`) машина врагов не замечает.
            if sh.fighters.get(&id).is_some_and(|f| f.attacking) || self.smoked.get(i).copied().unwrap_or(false) {
                continue;
            }
            let unit = &mut self.others[i];
            unit.gunner.look_timer -= physics::STEP;
            if unit.gunner.look_timer > 0.0 {
                continue;
            }
            unit.gunner.look_timer = sh.rand.unit() * 0.1;
            let me = self.physics.car_transform(&self.others[i].car).w_axis.truncate();
            let look = self.others[i].look_radius;
            for w in std::iter::once(Who::Player).chain((0..self.others.len()).map(Who::Other)) {
                let (Some(u), Some(wid)) = (self.unit(w), self.entity_of(w)) else { continue };
                if w == Who::Other(i) || u.dead || u.gone {
                    continue;
                }
                let at = self.physics.car_transform(&u.car).w_axis.truncate();
                if at.distance(me) < look + u.radius && sh.world.enemies(wid, id) {
                    sh.notices.push(Notice::Seen { team, enemy: wid });
                }
            }
        }
        // Роли: куда ехать и в кого стрелять.
        let mut roles: Vec<(i32, combat::Role)> = std::mem::take(&mut sh.roles).into_iter().collect();
        roles.sort_by_key(|r| r.0);
        let mut rand = std::mem::replace(&mut sh.rand, combat::Rand::new(0));
        let mut orders = Vec::new();
        {
            let view = SceneView { drive: self, world: &sh.world, fighters: &sh.fighters, level, time: self.clock * sh.combat.game_time_mult as f64 };
            for (id, role) in &mut roles {
                let Some(Who::Other(i)) = self.who_of(*id) else { continue };
                if self.others[i].dead {
                    continue;
                }
                // На внешнем пути роль не шагает (`Vehicle::Update`: `!m_bIsMovingAlongExternalPath ||
                // m_bCanBeDistractedFromMoving`): машина едет по пути и в бой не ввязывается.
                if self.ext_paths.contains_key(id) && !sh.world.distractable.contains(id) {
                    continue;
                }
                orders.push((*id, i, role.update(*id, &sh.tactics, physics::STEP, &view, &mut rand)));
            }
        }
        sh.rand = rand;
        let mut dropped = Vec::new();
        for (id, i, order) in orders {
            match order {
                // Цели нет — машина встаёт и выходит из боя, команда бросает тактику.
                Order::Drop => {
                    if let Some(e) = sh.world.get_mut(id) {
                        (e.destination, e.moving) = (None, false);
                    }
                    combat::set_attacking(sh, id, false);
                    self.others[i].gunner.order = None;
                    dropped.push(id);
                }
                Order::Hold { fire } => {
                    if let Some(e) = sh.world.get_mut(id) {
                        (e.destination, e.moving) = (None, false);
                    }
                    self.others[i].gunner.order = Some(Some(fire));
                }
                Order::Go { to, fire } => {
                    if let (Some(to), Some(e)) = (to, sh.world.get_mut(id)) {
                        (e.destination, e.moving) = (Some((to, Vec3::ZERO, false)), true);
                    }
                    self.others[i].gunner.order = Some(fire);
                }
            }
        }
        // Роль снимается с погибшей машины; машина, ещё не вставшая в бой (после загрузки сейва или
        // высадки), роль сохраняет, пока жива в реестре.
        sh.roles = roles
            .into_iter()
            .filter(|(id, _)| !dropped.contains(id) && self.who_of(*id).map_or(sh.world.get(*id).is_some_and(|e| e.alive), |w| self.unit(w).is_some_and(|u| !u.dead)))
            .collect();
        for id in dropped {
            if let Some(team) = sh.team_of(id) {
                combat::set_tactic(sh, team, None);
            }
        }
        // Стрельба машин ИИ (`FireFromWeaponAI`): очередь — пауза, прицел туда, где цель была
        // недавно, с разбросом. Решения — под замком скриптов, выстрелы — после: попадание может
        // убить машину, а гибель (`kill_unit`) сама берёт скрипты.
        let mut shots = Vec::new();
        // Сеть: спрятанные машины ИИ гостя (`sync_frozen`) молчат целиком — и по ролям, и по команде скрипта катсцены.
        let guest = self.net.as_ref().is_some_and(|n| !n.host);
        for i in 0..self.others.len() {
            if self.others[i].dead || (guest && self.others[i].hidden) {
                // Орудия остова живут дальше (`Gun::Update` → `_UpdateNodeFiringAction`): спуска нет, и узел уходит в
                // покой — пламя и петля звука выстрела гаснут. Раньше остов «стрелял» вечно.
                for g in &mut self.others[i].guns {
                    g.is_firing = false;
                    g.step();
                    g.update_node_action();
                }
                continue;
            }
            // Машину по сети ведёт владелец: орудия — в `move_ghosts`.
            if self.others[i].remote {
                continue;
            }
            let chassis = self.physics.car_transform(&self.others[i].car);
            let id = self.entity_of(Who::Other(i));
            // Босс (`WeaponFirer::AimAndFireFromWeapons` с машиной игрока): точка — по игроку, дальше дальности орудий —
            // не наводится и не стреляет; огонь — по готовности орудия.
            if self.others[i].is_boss() {
                let target = (self.others[i].boss_aim && !self.player.dead).then_some(Who::Player);
                let player_id = self.entity_of(Who::Player).unwrap_or(-1);
                let point = target.map(|w| self.smooth_target(game, level, i, w, player_id, &mut sh.rand, sh.combat.reaim));
                let point = point.filter(|p| self.others[i].max_range() > p.distance(chassis.w_axis.truncate()));
                shots.push((i, chassis, point, point.is_some(), point.map(|p| (p, target))));
                continue;
            }
            // Орудия под рукой скрипта (`m_bCustomControl && m_customControlWeapons` → `WeaponLookAtPoint`) и огонь
            // по его команде (`FireFromWeaponCustom2`): цель — точка или середина объекта.
            let custom = id.and_then(|id| sh.world.custom_weapons.get(&id).copied().filter(|_| self.custom.contains(&id)));
            let fire = id.and_then(|id| sh.world.custom_fire.get(&id).copied());
            let point_fire = id.and_then(|id| sh.world.fire_points.get(&id).copied());
            if custom.is_some_and(|c| c.0 != 0) || fire.is_some_and(|f| f.0) || point_fire.is_some_and(|f| f.0) {
                let target_point = |t: i32| self.who_of(t).map(|w| self.center(w, level)).or_else(|| sh.world.get(t).map(|e| e.pos));
                let aim = match custom {
                    Some((1, p, _)) => Some(p),
                    Some((2, _, t)) => target_point(t),
                    _ => point_fire.filter(|f| f.0).map(|f| f.1).or_else(|| fire.and_then(|f| target_point(f.1))),
                };
                let on = (fire.is_some_and(|f| f.0) || point_fire.is_some_and(|f| f.0)) && aim.is_some();
                shots.push((i, chassis, aim, on, None));
                continue;
            }
            // Караван стреляет по обидчику без ролей (`CaravanTeam::_TeamUpdate`).
            let forced = id.and_then(|id| sh.forced_fire.get(&id).copied());
            let attacking = forced.is_some() || id.and_then(|id| sh.fighters.get(&id)).is_some_and(|f| f.attacking);
            let order = self.others[i].gunner.order.take();
            let Some(target) = forced.map(Some).or(order).filter(|_| attacking) else {
                shots.push((i, chassis, None, false, None));
                continue;
            };
            let mut enable = target.is_some();
            if enable {
                let now = self.clock * 1000.0;
                let p = sh.combat;
                let g = &mut self.others[i].gunner;
                if now - g.change_ms > g.wait_ms {
                    let was = g.shooting;
                    (g.change_ms, g.shooting) = (now, !was);
                    g.wait_ms = if was { p.between_bursts as f64 } else { (p.min_burst + sh.rand.next() % (p.max_burst - p.min_burst).max(1)) as f64 };
                }
                enable = g.shooting;
            }
            let target_who = target.and_then(|t| self.who_of(t)).filter(|&w| self.alive(w));
            let mut aim = None;
            let mut point = Vec3::ZERO;
            if enable {
                match target_who {
                    Some(w) => {
                        point = self.smooth_target(game, level, i, w, target.unwrap_or(-1), &mut sh.rand, sh.combat.reaim);
                        let range = id.and_then(|id| sh.fighters.get(&id)).map_or(0.0, |f| f.range);
                        if range > point.distance(chassis.w_axis.truncate()) {
                            aim = Some(point);
                        } else {
                            enable = false;
                        }
                    }
                    None => enable = false,
                }
            }
            shots.push((i, chassis, aim, enable, enable.then_some((point, target_who))));
        }
        drop(guard);
        for (i, chassis, mut aim, mut enable, gate) in shots {
            if self.others[i].dead {
                continue;
            }
            // На внешнем пути роль машины не ведёт (`!m_bIsMovingAlongExternalPath || m_bCanBeDistractedFromMoving`):
            // орудия не наводятся и не стреляют.
            let distracted = |id: i32| self.script.as_ref().is_some_and(|s| s.shared.borrow().world.distractable.contains(&id));
            if self.entity_of(Who::Other(i)).is_some_and(|id| self.ext_paths.contains_key(&id) && !distracted(id)) {
                (aim, enable) = (None, false);
            }
            // В дыму завесы не стреляет (`FireFromWeaponsIfPossible`: `GetInSmokeScreenMode` — `enable = false`) и, по
            // решению пользователя 26.10.2026, не видит цель — орудия не наводятся.
            if self.smoked.get(i).copied().unwrap_or(false) {
                (aim, enable) = (None, false);
            }
            self.work_guns(game, level, Who::Other(i), chassis, aim, enable, gate);
        }
    }

    /// Точка прицела машины ИИ по цели (`GetSmoothTargetPointForObj`): по машине — раз в
    /// `TimeOutForReAimGuns` заново, туда, где она была случайные 0…`EnemyShootingDelay` секунд
    /// назад, с разбросом по осям в размер цели; по остальному — середина цели.
    #[allow(clippy::too_many_arguments)]
    fn smooth_target(&mut self, game: &Game, level: &Level, i: usize, target: Who, target_id: i32, rand: &mut combat::Rand, reaim: f32) -> Vec3 {
        let center = self.center(target, level);
        let Some(t) = self.unit(target) else { return center };
        let g = &self.others[i].gunner;
        let mut timer = if g.aim_target == Some(target_id) { g.reaim - physics::STEP } else { -1.0 };
        if timer >= 0.0 {
            self.others[i].gunner.reaim = timer;
            return self.others[i].gunner.aim_point;
        }
        timer = reaim;
        let back = rand.unit() * game.difficulty.coeffs().enemy_shooting_delay;
        let mut at = t.recollection.at(self.clock - back as f64, center);
        let relative = (self.physics.car_velocity(&t.car) - self.physics.car_velocity(&self.others[i].car)).length();
        let source = self.center(Who::Other(i), level);
        let spread = combat::aim_spread(relative, (at - source).length());
        let size = t.size;
        let flat = size.x.max(size.z);
        at.y += combat::aim_offset(rand) * spread * size.y;
        at.x += combat::aim_offset(rand) * spread * flat;
        at.z += combat::aim_offset(rand) * spread * flat;
        let g = &mut self.others[i].gunner;
        (g.reaim, g.aim_target, g.aim_point) = (timer, Some(target_id), at);
        at
    }

    /// Убрать чужую машину из мира без остова (`Obj::Remove`).
    fn vanish(&mut self, i: usize) {
        let Some(unit) = self.others.get_mut(i) else { return };
        for piece in unit.parts.iter_mut().chain(&mut unit.wheels) {
            if piece.attached() {
                piece.fate = Fate::Gone;
            }
        }
        (unit.dead, unit.gone, unit.vanished) = (true, true, true);
        self.physics.detach_trailer(&mut unit.car);
        self.physics.disable_car(&unit.car);
        if let (Some(id), Some(script)) = (self.entity_of(Who::Other(i)), self.script.as_ref()) {
            if let Some(e) = script.shared.borrow_mut().world.get_mut(id) {
                e.alive = false;
            }
        }
        if let Some(id) = self.entity_of(Who::Other(i)) {
            self.remove_trailer(id);
        }
    }

    /// Прицеп тягача `tractor` уходит вместе с ним (`Vehicle::Remove`: `trailer->Remove()`, `m_trailerObjId = -1`),
    /// №340, #123: прицеп оставался в мире, когда его тягач разносило взрывом или убирал скрипт.
    fn remove_trailer(&mut self, tractor: i32) {
        let Some(script) = self.script.as_ref() else { return };
        let Some(trailer) = script.shared.borrow_mut().world.trailers.remove(&tractor) else { return };
        if let Some(Who::Other(j)) = self.who_of(trailer) {
            if !self.others[j].gone {
                self.vanish(j);
            }
        }
    }

    /// Сцепить машину боя `trailer` с тягачом `tractor` (`Vehicle::_AttachExistingTrailer`): шарнир между точками
    /// `LP_TRAIL01` кузова тягача и шасси прицепа, ±45° по курсу и тангажу, крена нет.
    fn hitch_trailer(&mut self, tractor: i32, trailer: usize, put: bool) {
        let Some(who) = self.who_of(tractor) else {
            eprintln!("прицеп: тягача {tractor} нет в бою");
            return;
        };
        let (tractor_unit, trailer_unit) = match who {
            Who::Player => (&self.player, &mut self.others[trailer]),
            Who::Other(j) if j != trailer => {
                let (a, b) = if j < trailer {
                    let (lo, hi) = self.others.split_at_mut(trailer);
                    (&lo[j], &mut hi[0])
                } else {
                    let (lo, hi) = self.others.split_at_mut(j);
                    (&hi[0], &mut lo[trailer])
                };
                (a, b)
            }
            _ => return,
        };
        let on_tractor = tractor_unit.tractor_hitch();
        let on_trailer = trailer_unit.trailer_hitch();
        self.physics.attach_trailer(&tractor_unit.car, &mut trailer_unit.car, on_tractor, on_trailer, put);
        println!("прицеп {} к {}: сцепка на тягаче {on_tractor:.2}, на прицепе {on_trailer:.2}", trailer_unit.prototype, tractor_unit.prototype);
    }

    /// Видна ли игроку клетка 128 м (`SceneGraph::IsCellVisible`): шар клетки в пирамиде камеры
    /// (вертикальный угол 60°, кадр 16:9) не дальше конца тумана. Хост сети — камерой любого игрока (№283, issue #116:
    /// оригинал знает одного игрока, и банды зон, странники и ящики появлялись и пропадали у гостя на глазах).
    fn cell_visible(&self, level: &Level, x: f32, z: f32) -> bool {
        let (cx, cz) = ((x / 128.0).floor() * 128.0 + 64.0, (z / 128.0).floor() * 128.0 + 64.0);
        let center = Vec3::new(cx, level.terrain.height(cx, cz), cz);
        Self::cell_seen_from(center, self.camera_pos, self.look_dir) || self.net_player_cams().into_iter().any(|(at, dir)| Self::cell_seen_from(center, at, dir))
    }

    fn cell_seen_from(center: Vec3, camera: Vec3, look: Vec3) -> bool {
        let to = center - camera;
        let d = to.length();
        let radius = 128.0 * 0.75;
        if d <= radius {
            return true;
        }
        let half = (30f32.to_radians().tan() * 16.0 / 9.0).hypot(30f32.to_radians().tan()).atan();
        let angle = (to / d).dot(look).clamp(-1.0, 1.0).acos();
        angle - (radius / d).asin() <= half && to.dot(look) - radius <= render::FOG_END
    }

    /// Свободное место для шара (`GetValidPosition`): сама точка или первая свободная из 8 сторон
    /// на кольцах шагом в радиус, до 100 м; `taken` — шары уже поставленных машин.
    fn valid_position(&self, pos: Vec3, radius: f32, obstacles: &[(Vec3, f32)]) -> Option<Vec3> {
        Self::free_position(pos, radius, |p| obstacles.iter().all(|&(c, r)| c.distance(p) >= r + radius))
    }

    /// Машина скрипта (`SetGamePositionOnGround`, не игрок) не встаёт в другую машину: место, занятое шаром
    /// `IntersectionRadius` другой машины (кроме своего прицепа), сдвигается в свободное (`GetValidPosition`, сравнение
    /// по плоскости). Решение пользователя 04.11.2026 (#85): у оригинала `GetHeightWithCollisions` видит только статику,
    /// и r1m4 `trFreeExtremistLeader_Take` ставил молоковоз лидера в первую машину охраны — две `TeamCreate` в одну точку.
    fn free_of_cars(&self, n: usize, pos: Vec3) -> Vec3 {
        let Some(u) = self.unit_by_link(n) else { return pos };
        let body = u.car.body();
        let taken: Vec<(Vec3, f32)> = std::iter::once(&self.player)
            .chain(self.others.iter())
            .filter(|o| !o.gone && o.car.body() != body && o.car.towed_by() != Some(body))
            .map(|o| (self.physics.body_transform(o.car.body()).w_axis.truncate().with_y(pos.y), o.radius))
            .collect();
        let free = self.valid_position(pos, u.radius, &taken).unwrap_or(pos);
        if free != pos {
            println!("машина скрипта: место {:.0} {:.0} занято машиной, ставлю в {:.0} {:.0}", pos.x, pos.z, free.x, free.z);
        }
        free
    }

    /// `GetValidPosition` по препятствиям оригинала (`IsSphereValid`): у статики шар проверяется и против её коробки;
    /// `player` (`bForPlayerVehicle`) — ещё и против невидимых стен `player_passmap`.
    fn valid_position_obstacles(&self, level: &Level, pos: Vec3, radius: f32, obstacles: &[pilot::Obstacle], player: bool) -> Option<Vec3> {
        Self::free_position(pos, radius, |p| obstacles.iter().all(|o| !pilot::sphere_hits(o, p, radius)) && !(player && Self::pass_wall_hit(level, p, radius)))
    }

    /// Шар задевает невидимую стену `player_passmap` (коробка клетки 16 × 50 × 16 м на высоте рельефа в её середине, как
    /// `Physics::add_pass_walls`).
    pub(crate) fn pass_wall_hit(level: &Level, p: Vec3, r: f32) -> bool {
        let cell = |v: f32| ((v / crate::level::PASS_CELL).floor() as i64).max(0) as u32;
        let half = crate::level::PASS_CELL * 0.5;
        (cell(p.x - r)..=cell(p.x + r)).any(|x| {
            (cell(p.z - r)..=cell(p.z + r)).any(|z| {
                if level.pass_walls.binary_search(&(x, z)).is_err() {
                    return false;
                }
                let (cx, cz) = ((x as f32 + 0.5) * crate::level::PASS_CELL, (z as f32 + 0.5) * crate::level::PASS_CELL);
                let d = p - Vec3::new(cx, level.terrain.height(cx, cz), cz);
                d.distance_squared(d.clamp(Vec3::new(-half, -25.0, -half), Vec3::new(half, 25.0, half))) < r * r
            })
        })
    }

    /// Перебор `GetValidPosition`: сама точка или первая свободная из 8 сторон на кольцах шагом в радиус, до 100 м.
    fn free_position(pos: Vec3, radius: f32, free: impl Fn(Vec3) -> bool) -> Option<Vec3> {
        if free(pos) {
            return Some(pos);
        }
        const D: f32 = 0.707_1;
        let dirs = [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z, Vec3::new(D, 0.0, D), Vec3::new(-D, 0.0, D), Vec3::new(D, 0.0, -D), Vec3::new(-D, 0.0, -D)];
        let mut dist = radius.max(0.5);
        while dist <= 100.0 {
            if let Some(p) = dirs.iter().map(|d| pos + *d * dist).find(|p| free(*p)) {
                return Some(p);
            }
            dist += radius.max(0.5);
        }
        None
    }

    /// Зоны заражения за шаг (`InfectionZone::Update`, `InfectionTeam::_TeamUpdate`).
    fn infect(&mut self, game: &Game, level: &Level) {
        if self.zones.is_empty() || self.player.dead {
            return;
        }
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let Some(host_id) = self.entity_of(Who::Player) else { return };
        let place = self.physics.car_transform(&self.player.car);
        let (host_pos, host_dir) = (place.w_axis.truncate(), place.z_axis.truncate());
        // Lua видит местного игрока даже у гостя. Волны ведёт только хост.
        {
            let mut sh = shared.borrow_mut();
            sh.world.zones_inside = self.zones.iter().filter(|z| z.contains(host_pos)).filter_map(|z| sh.world.find(&z.name)).collect();
        }
        if self.net_guest() {
            return;
        }
        // Сеть, хост: машины других игроков (issue #34: высадки были только у хоста).
        let players: Vec<(Who, i32, Vec3, Vec3)> = std::iter::once((Who::Player, host_id, host_pos, host_dir)).chain((0..self.others.len())
            .filter(|&i| self.others[i].remote && !self.others[i].dead && !self.others[i].gone && !self.others[i].hidden)
            .filter_map(|i| {
                let id = self.entity_of(Who::Other(i))?;
                let t = self.physics.car_transform(&self.others[i].car);
                Some((Who::Other(i), id, t.w_axis.truncate(), t.z_axis.truncate()))
            }))
            .collect();
        let mut zones = std::mem::take(&mut self.zones);
        let teams: Vec<_> = {
            let sh = shared.borrow();
            zones.iter().map(|z| z.team.map_or_else(Vec::new, |team| sh.team_members(team))).collect()
        };
        let mut engaged: std::collections::HashSet<i32> = zones.iter().zip(&teams)
            .filter(|(_, members)| !members.is_empty())
            .flat_map(|(zone, _)| players.iter().filter(|r| zone.contains(r.2)).map(|r| r.1))
            .collect();
        for (zone, team_vehicles) in zones.iter_mut().zip(teams) {
            let inside: Vec<_> = players.iter().filter(|r| zone.contains(r.2)).collect();
            // Игрок зоны: хост, если он внутри, иначе первый игрок сети внутри.
            let (focus, player_id, player_pos, player_dir) = inside.first().map_or(players[0], |&&r| r);
            // Волна встала в мир — нападает (`AttackNow` сразу после `Generate` в оригинале).
            if let (true, Some(team)) = (zone.pending_attack, zone.team) {
                let spawned = !team_vehicles.is_empty() && team_vehicles.iter().all(|&v| self.who_of(v).is_some());
                if spawned {
                    let mut sh = shared.borrow_mut();
                    combat::adjust_roles(&mut sh, team, player_id);
                    if let Some(ai) = sh.ais.get_mut(&team) {
                        ai.ins_command(2, vec![crate::ai::Param::Id(player_id)]);
                    }
                    zone.pending_attack = false;
                }
            }
            if let Some(team) = zone.team {
                // Отстала ли банда (`BlindTeamDist`, `CriticalTeamDist`) — от ближайшего игрока сети (№283, issue #116: банду,
                // с которой дрался гость, убирало по расстоянию до хоста).
                let dist = team_vehicles.iter().filter_map(|&v| shared.borrow().world.get(v).map(|e| e.pos)).flat_map(|p| players.iter().map(move |r| p.distance(r.2))).reduce(f32::min);
                match zone.watch_team(physics::STEP, dist) {
                    Some(zones::Ask::Stop) => {
                        if let Some(ai) = shared.borrow_mut().ais.get_mut(&team) {
                            ai.put_command(3, Vec::new());
                        }
                    }
                    Some(zones::Ask::Remove) => {
                        for &v in &team_vehicles {
                            match self.who_of(v) {
                                Some(Who::Other(i)) => self.vanish(i),
                                _ => {
                                    if let Some(e) = shared.borrow_mut().world.get_mut(v) {
                                        e.alive = false;
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            let props = self.zone_props;
            // В пересекающихся зонах один игрок не получает две волны одновременно.
            let wave_active = !team_vehicles.is_empty() || inside.iter().any(|r| engaged.contains(&r.1));
            let ask = {
                let strength = || {
                    // `_GetPlayerSchwarz` — сила машины игрока (`Vehicle::GetSchwarz`), без денег: деньги прибавляет только
                    // `Player::GetSchwarz` (награды поручений). С деньгами банды выходили крупнее и чаще.
                    let Some(fu) = self.unit(focus) else { return (0.0, 0.0) };
                    // Кооператив: одна банда на зону, её сила учитывает машины всех игроков внутри.
                    let player = inside.iter().filter_map(|r| self.unit(r.0)).map(|u| u.schwarz(game)).sum();
                    // Враги в шаре обзора игрока (`GetNearbyObstacles`).
                    let enemies: f32 = (0..self.others.len())
                        .map(Who::Other)
                        .filter_map(|w| self.unit(w))
                        .filter(|u| !u.dead && !u.gone && !u.remote && self.physics.car_transform(&u.car).w_axis.truncate().distance(player_pos) < fu.look_radius + u.radius && self.tolerance(fu.belong, u.belong) <= game::ENEMY)
                        .map(|u| u.schwarz(game))
                        .sum();
                    (player, enemies)
                };
                if debug_ai() && (self.clock * 0.2).fract() < physics::STEP as f64 * 0.2 && zone.contains(player_pos) {
                    let (p, e) = strength();
                    println!("  зона {}: игрок внутри, сила игрока {p:.0}, врагов рядом {e:.0}, банда {:?} ({} машин), {}", zone.name, zone.team, team_vehicles.len(), zone.timer());
                }
                zone.update(physics::STEP, player_pos, wave_active, strength)
            };
            if let Some(zones::Ask::DropOut { rest }) = ask {
                if self.tolerance(zone.belong, self.belong(focus, level)) <= game::ENEMY && self.drop_out(game, level, zone, rest, player_pos, player_dir) {
                    zone.dropped(props);
                    self.zone_waves += 1;
                    engaged.extend(inside.iter().map(|r| r.1));
                }
            }
        }
        self.zones = zones;
    }

    /// Выпустить банду зоны (`InfectionZone::_TryDropOut`, `InfectionTeam::Generate`): банда
    /// заводится при первой надобности; если она пуста и группировка зоны враг игроку — из одной-двух
    /// точек высадки, которые игрок не видит, дальше `MinDistToPlayer` и впереди него, выезжают
    /// машины прототипа банды и генератора на силу `rest`. Возвращает, вышла ли волна.
    /// Видимость точек — камерой любого игрока сети (`cell_visible`, №283).
    fn drop_out(&mut self, game: &Game, level: &Level, zone: &mut zones::Zone, rest: f32, player_pos: Vec3, player_dir: Vec3) -> bool {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return false };
        let team_alive = zone.team.is_some_and(|t| shared.borrow().world.get(t).is_some_and(|e| e.alive));
        if !team_alive {
            let id = {
                let mut sh = shared.borrow_mut();
                let (class, _) = sh.world.class_of(&zone.team_proto);
                if class.is_empty() {
                    return false;
                }
                let parent = sh.world.find(&zone.name);
                self.zone_seq += 1;
                sh.world.add(world::Entity::new(format!("{}_Team{}", zone.name, self.zone_seq), zone.team_proto.clone(), class, Kind::Other, zone.belong, parent))
            };
            if let Some(script) = self.script.as_ref() {
                script.attach_ai(id);
            }
            let mut sh = shared.borrow_mut();
            let state = sh.team_state(id);
            state.assign_tactic = true;
            zone.team = Some(id);
        }
        let Some(team) = zone.team else { return false };
        if !shared.borrow().team_members(team).is_empty() {
            return false;
        }
        // `_GetGoodRandomDropOutPoints`: до двух точек, ближние первыми.
        let mut points: Vec<Vec3> = zone
            .drops
            .iter()
            .map(|d| Vec3::new(d.x, level.terrain.height(d.x, d.y), d.y))
            .filter(|p| !self.cell_visible(level, p.x, p.z))
            .filter(|p| {
                let dist = p.distance(player_pos);
                dist > zone.min_dist && player_dir.dot(*p - player_pos) / (player_dir.length() * dist) > zone.drop_cos
            })
            .collect();
        points.sort_by(|a, b| a.distance_squared(player_pos).total_cmp(&b.distance_squared(player_pos)));
        points.truncate(2);
        let (Some(&first), Some(&last)) = (points.first(), points.last()) else { return false };
        // Машины: сначала перечисленные в прототипе банды, потом от генератора.
        let mut rand = std::mem::replace(&mut shared.borrow_mut().rand, combat::Rand::new(0));
        let chain = game.prototype_chain(&zone.team_proto);
        let fixed: Vec<String> = chain
            .iter()
            .find_map(|p| p.child("Vehicles"))
            .map_or(Vec::new(), |v| v.children_named("Vehicle").flat_map(|x| std::iter::repeat_n(x.attr("PrototypeName").unwrap_or("").to_string(), x.attr("Count").and_then(|c| c.trim().parse().ok()).unwrap_or(0))).collect());
        let kinds = chain.iter().find_map(|p| p.child("Vehicles")).map_or(0, |v| v.children_named("Vehicle").count());
        let fixed_split = kinds > 2 && kinds as f32 * 0.25 > rand.unit();
        let mut wave: Vec<(String, Vec<(String, String)>, Vec<String>, Vec3)> = Vec::new();
        for (n, proto) in fixed.iter().enumerate() {
            let at = if fixed_split && n + 1 > fixed.len() / 2 { last } else { first };
            wave.push((proto.clone(), Vec::new(), Vec::new(), at));
        }
        if let (Some(gen), Some(catalog)) = (game.prototype_attr(&zone.team_proto, "VehiclesGenerator"), self.catalog.as_ref()) {
            let items = shared.borrow().world.items.clone();
            let made = catalog.generate(game, &items, gen, rest, &mut rand);
            let split = made.len() > 2 && made.len() as f32 * 0.25 > rand.unit();
            let half = made.len() / 2;
            for (k, m) in made.into_iter().enumerate() {
                let refit = m.refit(game);
                wave.push((m.proto, refit, m.wares, if split && k > half { last } else { first }));
            }
        }
        shared.borrow_mut().rand = rand;
        if wave.is_empty() {
            return false;
        }
        let mut taken: Vec<(Vec3, f32)> = collect_obstacles(&self.physics, &self.player, &self.others, &self.chests, self.chest_radius, &self.target_obstacles, &self.target_health, &[], &self.settlements, &shared.borrow().world).into_iter().map(|o| (o.pos, o.radius)).collect();
        let mut sh = shared.borrow_mut();
        let team_name = sh.world.get(team).map_or(String::new(), |e| e.name.clone());
        for (n, (proto, refit, wares, at)) in wave.into_iter().enumerate() {
            let radius = game.prototype_f32(&proto, "IntersectionRadius").unwrap_or(3.0);
            let mut pos = self.valid_position(at, radius, &taken).unwrap_or(at);
            pos.y = level.terrain.height(pos.x, pos.z);
            taken.push((pos, radius));
            let (class, kind) = sh.world.class_of(&proto);
            let mut e = world::Entity::new(format!("{team_name}{}", n + 1), proto.clone(), class, kind, zone.belong, Some(team));
            e.pos = pos;
            let id = sh.world.add(e);
            sh.world.created.push(id);
            refit_basket(&mut sh.world, id, &refit);
            for ware in wares {
                sh.world.repo_add_items(id, &ware, 1);
            }
            if !refit.is_empty() {
                self.refits.insert(id, refit);
            }
        }
        let state = sh.team_state(team);
        state.need_adjust = true;
        zone.pending_attack = true;
        let cams = self.net_player_cams().len();
        let others = if cams > 0 { format!(", не видна и {cams} другим игрокам") } else { String::new() };
        println!("зона {}: волна на силу {rest:.0}, точка {:.0} {:.0}{others}", zone.name, first.x, first.z);
        true
    }

    /// Узлы ненастья и молнии. Дождь (`WeatherInclement`): `density` узлов эффекта и узел звука заводятся при смене
    /// погоды (прежние убираются сразу, `TurnOffEffects`) и каждый кадр стоят в `distance` (0…100) от камеры вдоль луча
    /// через середину верха экрана. Молния (`WeatherThunderstorm::Render`): эффект на 95% дальности обзора
    /// (`GetDrawRadiusCells` клеток по 128) по лучу через свой столбец экрана на половине высоты, в 300 над землёй с
    /// постройками (`GetHeightWithCollisions`), доигрывает и убирается сам. Гром — звук эффекта (`S_THUNDER`,
    /// `thunder01.wav` в `sounds.xml`, группа `WEATHER` слышна на 5,5 км): у оригинала он не звучал никогда (в
    /// `servers.xml` карт `S_THUNDER` записан без файла), здесь звуки берутся из `sounds.xml` — по просьбе пользователя
    /// гром звучит.
    fn sync_inclement(&mut self, game: &Game, level: &Level, renderer: &mut Renderer) {
        let rain = self.weather.as_ref().and_then(|w| w.rain()).map(|(inc, share)| (inc.clone(), share));
        let effect = rain.as_ref().map(|(inc, _)| inc.effect.clone());
        if self.rain_for != effect {
            for key in std::mem::take(&mut self.rain_nodes).into_iter().chain(self.rain_sound.take()) {
                renderer.remove_node(key);
            }
            self.rain_for = effect;
        }
        if let Some((inc, share)) = rain {
            let at = renderer.screen_ray(0.5, 0.0).map(|(eye, finger)| Mat4::from_translation(eye + finger * inc.distance.clamp(0.0, 100.0)));
            if self.rain_nodes.is_empty() && self.rain_sound.is_none() {
                let start = at.unwrap_or(Mat4::IDENTITY);
                if renderer.has_effect(&inc.effect) {
                    self.rain_nodes = (0..inc.density).map(|_| renderer.start_node(game, &inc.effect, start)).collect();
                }
                if renderer.has_effect(&inc.sound) {
                    self.rain_sound = Some(renderer.start_node(game, &inc.sound, start));
                }
            }
            // Сила дождя (смена погоды, №279): долей рождения капель и громкостью звука; без смены — 1, как у оригинала.
            for &key in &self.rain_nodes {
                renderer.node_density(key, share);
            }
            if let Some(key) = self.rain_sound {
                renderer.node_volume(key, share);
            }
            if let Some(at) = at {
                for &key in self.rain_nodes.iter().chain(&self.rain_sound) {
                    renderer.move_node(key, at);
                }
            }
        }
        let Some(w) = self.weather.as_mut() else { return };
        w.screen_width = renderer.width();
        let lightning = std::mem::take(&mut w.lightning);
        if lightning.is_empty() {
            return;
        }
        let divider = game.config_f32("lsViewDistanceDivider", 1.0);
        let cells = ((divider * game.config_f32("r_drawDistanceScale", 8.0) + 4.0) as i32).max(4).min(game.config_f32("r_drawDistanceMaxCells", 12.0) as i32);
        let dist = cells as f32 * 128.0 * 0.95;
        let width = w.screen_width.max(1) as f32;
        for (effect, column) in lightning {
            let Some((eye, finger)) = renderer.screen_ray(column as f32 / width, 0.5) else { continue };
            let (x, z) = (eye.x + finger.x * dist, eye.z + finger.z * dist);
            const TOP: f32 = 3000.0;
            let ground = self.physics.static_ray(Vec3::new(x, TOP, z), -Vec3::Y, TOP + 100.0).map_or(level.terrain.height(x, z), |d| TOP - d);
            println!("погода: молния {effect} в {x:.0} {z:.0}, над землёй {ground:.0}");
            self.effects.push((effect, Mat4::from_translation(Vec3::new(x, ground + 300.0, z))));
        }
    }

    /// Погода за шаг: просьбы скриптов (`UpdateWeather` — время суток заново, `SetWeather` — другая
    /// погода и время суток) и шаг самой погоды (ветер, молнии, облака; `UpdateWheatherParticles`).
    fn update_weather(&mut self) {
        let (Some(w), Some(script)) = (self.weather.as_mut(), self.script.as_ref()) else { return };
        let mut sh = script.shared.borrow_mut();
        let sh = &mut *sh;
        let host_weather = sh.net_weather.take();
        let smooth = self.day_cycle && self.day_smooth;
        for ask in std::mem::take(&mut sh.weather) {
            if let Some(i) = ask {
                w.set_active(i);
            }
            let before = w.day_time;
            w.update_day_time(sh.world.time.list());
            if !smooth {
                self.post_asks.extend(w.post_asks());
            }
            self.smooth_posted = None;
            if w.stale || before != w.day_time {
                println!("погода: {} ({}), {}", w.kind().name, w.kind().class, ["восход", "день", "закат", "ночь"][w.day_time]);
            }
        }
        // Сеть: время суток сменяется у всех сразу по общему игровому времени и плавно, не дожидаясь выезда из города
        // (решение пользователя 27.10.2026, issue #20); сообщение — то же, что у оригинала при выезде (`OnLeaveTown`).
        // В одиночной — так же, если включена опция «Динамическая смена времени суток» (№53; выключена — как у
        // оригинала, ступенью при выезде); в сети — всегда (решение пользователя 27.10.2026).
        // По просьбе скрипта вид сразу встаёт на новые часы. В постоянном цикле эти часы задают и смесь постэффектов.
        // Сейв хранит время суток, какое было видно (у оригинала оно сменяется при выезде), — часы могли уйти дальше. При
        // плавной смене загрузка сразу ставит время суток по часам, без перехода и сообщения: иначе сейв в городе под утро
        // начинал с «Наступило утро» и перехода от ночи (№54).
        let dynamic = self.net.is_some() || self.day_cycle;
        // Смена погоды (№279) — у одиночной игры и хоста; гостю погоду шлёт хост (`net_weather`).
        let roll = self.weather_change && self.net.as_ref().is_none_or(|n| n.host);
        if std::mem::take(&mut w.from_save) {
            let changed = dynamic && w.update_day_time(sh.world.time.list());
            // `LoadWeatherStateFromXMLNode`: постэффекты заново и последовательность времени суток сейва — всегда. Без
            // этого оставалась та, что поставила загрузка мира по часам до чтения сейва (ночной сейв r1m2 шёл с
            // восходной тонировкой до следующей смены суток, №75). В городе — плёнка, погоду вернёт выезд.
            if self.in_town.is_none() {
                if !smooth {
                    self.post_asks.extend(w.post_asks());
                }
                self.smooth_posted = None;
            }
            if changed {
                println!("погода после загрузки: {} ({}), {}", w.kind().name, w.kind().class, ["восход", "день", "закат", "ночь"][w.day_time]);
            }
        }
        // «Постоянная смена времени суток» (issue #72): вид по часам между серединами периодов, переход на весь цикл.
        // Флажок доступен только при включённой динамической (в сети она идёт и без флажка — тогда смена обычная).
        let pair = w.smooth().map(|s| (s.a, s.b));
        w.set_smooth(smooth.then(|| sh.world.time.day_seconds()));
        // Смена погоды на весь цикл — на следующей паре опор (не на скачке часов), там вид — опора `a`: за
        // `FADE_SECONDS`, как в плавной смене (`Smooth::blend`).
        let next = pair.zip(w.smooth()).is_some_and(|((a, b), s)| s.a != a && s.a == b);
        if roll && next && w.roll(&mut sh.rand) {
            println!("t={:.1} с: смена погоды на весь цикл: {}", self.clock, w.kinds[w.current].name);
        }
        // Смена опций в настройках — сразу верный вид (решение пользователя 03.11.2026, №122): при динамической — время
        // суток по часам без перехода и сообщения, солнце, лайтмап и постэффекты погоды заново; без неё метка остаётся.
        // Раньше вид доходил до верного только переходом, со сменой суток, въездом в город или загрузкой.
        let mode = (self.day_cycle, self.day_smooth);
        if self.day_mode.replace(mode).is_some_and(|m| m != mode) {
            if dynamic {
                w.update_day_time(sh.world.time.list());
            }
            w.settle();
            if self.in_town.is_none() && w.smooth().is_none() {
                self.post_asks.extend(w.post_asks());
            }
            self.smooth_posted = None;
            println!("t={:.1} с: опции времени суток: динамическая {}, постоянная {} — {}", self.clock, mode.0, mode.1, ["восход", "день", "закат", "ночь"][w.day_time]);
        }
        let day_changed = dynamic && w.fade_day_time(sh.world.time.list());
        // Часы и новая погода могут прийти одним сетевым сообщением. Переход уже хранит прежние время и погоду.
        if let Some(i) = host_weather.filter(|&i| i != w.current) {
            if w.fade_from().is_some() || w.smooth().is_some() {
                w.switch(i);
            } else {
                w.set_active(i);
                self.post_asks.extend(w.post_asks());
            }
            self.smooth_posted = None;
            println!("погода хоста: {}", w.kind().name);
        }
        if day_changed {
            // Смена погоды в плавной смене: переход уже начат от того, что видно, — к новой погоде.
            if roll && w.smooth().is_none() && w.roll(&mut sh.rand) {
                println!("t={:.1} с: смена погоды: {}", self.clock, w.kind().name);
            }
            // Постэффекты погоды — тоже переходом; в городе их не трогать (там плёнка города), при выезде погода
            // перезапускает их сама (`leave_town`). В смене на весь цикл они идут по доле опор (ниже).
            if self.in_town.is_none() && w.smooth().is_none() {
                self.post_asks.push(crate::posteffects::weather_glide(&w.kind().post_effects[w.day_time], weather::FADE_SECONDS));
            }
            let text = ["fm_sunrise", "fm_day", "fm_sunset", "fm_night"][w.day_time];
            println!("t={:.1} с: погода: плавно к {}, часы {:?}, сообщение {text}", self.clock, ["восходу", "дню", "закату", "ночи"][w.day_time], sh.world.time.hms());
            sh.messages.push(Message { important: false, by_id: true, text: text.into(), params: Vec::new() });
        }
        if self.in_town.is_none() {
            Self::post_smooth_weather(w, &mut self.smooth_posted, &mut self.post_asks);
        }
        w.frame(physics::STEP, (self.clock * 1000.0) as i64, &mut sh.rand);
    }

    /// Постэффекты по тем же опорам и доле, что лайтмап и облака. Выезд может поставить их до первого шага физики.
    fn post_smooth_weather(w: &weather::Weather, posted: &mut Option<(((usize, usize), (usize, usize)), f32)>, asks: &mut Vec<crate::posteffects::Ask>) {
        use crate::posteffects::Ask;
        let Some(s) = w.smooth() else { return };
        let (from, to, share) = s.slots();
        let key = (from, to);
        let name = |(k, d): (usize, usize)| &w.kinds[k].post_effects[d];
        match *posted {
            Some((k, t)) if k == key => {
                if (share - t).abs() < 0.002 {
                    return;
                }
            }
            previous => {
                if previous.is_some_and(|((_, b), _)| b == from) {
                    // Даже при скачке часов новая пара начинается точно с опоры, а не с остатка старой смеси.
                    asks.push(Ask::GlideAt(1.0));
                } else {
                    asks.extend(crate::posteffects::weather(name(from)));
                }
                asks.push(Ask::Glide(name(to).clone(), u32::MAX));
            }
        }
        asks.push(Ask::GlideAt(share));
        *posted = Some((key, share));
    }

    /// Погода — рендереру: свет и туман каждый кадр, лайтмап, облака и звёзды — когда сменились.
    fn sync_weather(&mut self, game: &Game, level: &Level, renderer: &mut Renderer) {
        let Some(w) = self.weather.as_mut() else { return };
        // Солнце по опции «Солнце» (№232): из ключей карты или переопределённое — и для теней, лучей, облаков.
        w.sun_override = renderer.graphics.sun_override;
        // Лайтмапы, небеса и звёзды всех погод карты — заранее, фоном (№330: смена погоды читала и разбирала их в кадре).
        if !self.weather_prepared {
            self.weather_prepared = true;
            let mut files = Vec::new();
            for k in 0..w.kinds.len() {
                for d in 0..4 {
                    files.extend(w.lightmap_at(&level.dir, k, d).map(|p| (p, false)));
                    files.extend(w.clouds_at(game, k, d).map(|p| (p, true)));
                }
            }
            files.extend(w.stars(game).map(|p| (p, false)));
            renderer.prepare_weather(files);
        }
        let stale = std::mem::take(&mut w.stale);
        if let Some(s) = w.smooth() {
            // Смена на весь цикл (issue #72): лайтмап и облака опоры `a` — прежние, опоры `b` — новые, их смешивает
            // доля. Следующая пара сдвигает `b` в прежние; иначе (загрузка, другая погода, скачок часов) — обе заново.
            // Пока идёт смена погоды (№279) — опора `a` прежней и новой погоды (`Smooth::slots`).
            let (from, to, _) = s.slots();
            let key = (from, to);
            if self.smooth_drawn != Some(key) {
                let next = self.smooth_drawn.is_some_and(|(_, b)| b == from);
                let dome = w.sky_dome(self.sky_dome_base);
                if !next {
                    if let Some(path) = w.lightmap_at(&level.dir, from.0, from.1) {
                        renderer.set_lightmap(&path);
                    }
                    let profile = render::CloudProfile::from_class(&w.kinds[from.0].class);
                    renderer.set_clouds(w.clouds_at(game, from.0, from.1).as_deref(), profile, dome, false);
                }
                if let Some(path) = w.lightmap_at(&level.dir, to.0, to.1) {
                    renderer.fade_lightmap(&path);
                }
                let profile = render::CloudProfile::from_class(&w.kinds[to.0].class);
                renderer.set_clouds(w.clouds_at(game, to.0, to.1).as_deref(), profile, dome, true);
                self.smooth_drawn = Some(key);
            }
        } else {
            self.smooth_drawn = None;
        }
        if stale && w.smooth().is_some() {
            if let Some(path) = w.stars(game) {
                renderer.set_stars(&path);
            }
        } else if stale {
            // Плавная смена времени суток (сеть): прежние лайтмап и облака остаются для смешивания.
            let fading = w.fade() < 1.0;
            if let Some(path) = w.lightmap(&level.dir) {
                if let Some((kind, day)) = w.fade_from().filter(|_| fading) {
                    if let Some(from) = w.lightmap_at(&level.dir, kind, day) {
                        renderer.set_lightmap(&from);
                    }
                    renderer.fade_lightmap(&path);
                } else {
                    renderer.set_lightmap(&path);
                }
            }
            let profile = render::CloudProfile::from_class(&w.kinds[w.current].class);
            renderer.set_clouds(w.clouds(game).as_deref(), profile, w.sky_dome(self.sky_dome_base), fading);
            if let Some(path) = w.stars(game) {
                renderer.set_stars(&path);
            }
        }
        let (shadows, shadow_transparency) = w.shadow();
        renderer.set_look(&render::Look {
            water_waves: w.water_waves().0,
            water_from: w.water_waves().1,
            sky_dome: w.sky_dome(self.sky_dome_base),
            water_seconds: w.water_seconds,
            sky: w.color(weather::SKY),
            fog: w.color(weather::FOG),
            ambient: w.color(weather::AMBIENT),
            diffuse: w.color(weather::DIFFUSE),
            calm: (w.calm_color(weather::SKY), w.calm_color(weather::DIFFUSE)),
            plant: w.color(weather::PLANT),
            specular: w.color(weather::SPECULAR),
            sun: w.sun_dir(),
            map_sun: w.map_sun_dir(),
            shadows,
            shadow_transparency,
            sky_shadow_transparency: w.sky_shadow_transparency(),
            fog_reduce: w.fog_reduce(),
            clouds_offset: w.clouds_drawn(self.physics.render_alpha),
            stars: w.stars_alpha(),
            fade: w.fade(),
            shadow_presence: w.shadow_presence(),
            lamp_glow: w.lamp_glow(),
            inclement: w.rain().map_or(0.0, |(_, share)| share),
            wet: w.wet(),
        });
        // Фонари горят, когда погода не показывает теней (`ai::UpdateLights` при смене погоды и времени суток); фары
        // машин не под игроком — ночью (`Vehicle::Update`: `ActivateHeadLights(GetCurrentDayTime() == GTP_NIGHT_TIME)`).
        let night = w.day_time == weather::NIGHT;
        renderer.set_lamps(game, w.lamps());
        if let Some(script) = &self.script {
            renderer.sync_town_fog(game, &script.shared.borrow().world);
        }
        // Машины других игроков сети — с фарами владельца (поза, issue #34).
        for u in self.others.iter_mut().filter(|u| !u.dead && !u.remote) {
            u.set_headlights(night);
        }
    }

    /// Машины, которые создали скрипты (`CreateNewObject` + `SetGamePositionOnGround`): как только
    /// у них есть место, они встают в мир — пока на тормозе, без водителя.
    fn spawn_scripted(&mut self, game: &Game, level: &mut Level, renderer: &mut Renderer) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let mut waiting = Vec::new();
        for id in std::mem::take(&mut self.spawn) {
            let (proto, pos, rot, belong, kind) = {
                let sh = shared.borrow();
                // Убранное до того, как встало в мир, не ставится.
                let Some(e) = sh.world.get(id).filter(|e| e.alive) else { continue };
                (e.prototype.clone(), e.pos, e.rot, e.belong, e.kind)
            };
            if pos == Vec3::ZERO && game.prototype_attr(&proto, "Class") != Some("Submarine") {
                waiting.push(id);
                continue;
            }
            if game.prototype_attr(&proto, "Class") == Some("StaticAutoGun") {
                self.spawn_turret(game, level, renderer, &shared, id);
                continue;
            }
            // Ящик (в том числе с тем, что не влезло в машину) — подвижное тело.
            if kind == Kind::Chest {
                let mut pos = pos;
                if shared.borrow_mut().world.place_free.remove(&id) {
                    let taken: Vec<(Vec3, f32)> = {
                        let sh = shared.borrow();
                        collect_obstacles(&self.physics, &self.player, &self.others, &self.chests, self.chest_radius, &self.target_obstacles, &self.target_health, &self.static_obstacles, &self.settlements, &sh.world).into_iter().map(|o| (o.pos, o.radius)).collect()
                    };
                    if let Some(p) = self.valid_position(pos, 1.0, &taken) {
                        pos = Vec3::new(p.x, level.terrain.height(p.x, p.z).max(pos.y), p.z);
                        if let Some(e) = shared.borrow_mut().world.get_mut(id) {
                            e.pos = pos;
                        }
                    }
                }
                let saved = shared.borrow_mut().world.chest_life.remove(&id);
                self.add_chest(game, level, id, &proto, pos, saved);
                continue;
            }
            if game.prototype_attr(&proto, "Class") == Some("BossMetalArm") {
                self.spawn_arm(game, renderer, id, &proto, pos, rot, belong);
                continue;
            }
            if game.prototype_attr(&proto, "Class") == Some("BossMetalArmLoad") {
                self.net_op_spawn(id);
                self.restore_arm_load(game, renderer, id, &proto, pos, rot);
                continue;
            }
            if let Some(class @ ("Boss04" | "Boss04Station" | "Boss04Drone")) = game.prototype_attr(&proto, "Class") {
                self.net_op_spawn(id);
                self.spawn_ufo(game, renderer, id, &proto, pos, rot, belong, class);
                continue;
            }
            if game.prototype_attr(&proto, "Class") == Some("CompositeObj") {
                let node = shared.borrow_mut().world.saved_bosses.remove(&id);
                if !node.is_some_and(|node| self.load_composite(game, renderer, id, &node)) {
                    shared.borrow_mut().world.remove(id);
                }
                continue;
            }
            if game.prototype_attr(&proto, "Class") == Some("JointedObj") {
                let node = shared.borrow_mut().world.saved_bosses.remove(&id);
                match node {
                    Some(node) => self.load_ragdoll(game, renderer, id, &proto, &node),
                    None => shared.borrow_mut().world.remove(id),
                }
                continue;
            }
            if game.prototype_attr(&proto, "Class") == Some("Boss02") {
                self.spawn_platform(game, level, renderer, id, &proto, pos, rot, belong);
                continue;
            }
            if game.prototype_attr(&proto, "Class") == Some("Boss03") {
                self.net_op_spawn(id);
                self.spawn_boss03(game, level, renderer, id, &proto, pos, rot, belong);
                continue;
            }
            // Пустышка или узел с моделью (`DummyObject`, `SgNodeObject`) и ломаемый объект из
            // скрипта: модель встаёт в мир неподвижной и твёрдой.
            if kind != Kind::Vehicle(None) {
                self.net_op_spawn(id);
                let (model, scale, skin) = {
                    let sh = shared.borrow();
                    let e = sh.world.get(id);
                    let model = e.and_then(|e| e.model.clone()).or_else(|| game.prototype_model(&proto).map(str::to_ascii_lowercase));
                    (model, e.map_or(1.0, |e| e.scale), e.map_or(0, |e| e.skin.max(0) as usize))
                };
                // Фонарь (`LightObj`: узел со светом `LS_*` или эффектом `ET_LS_*`) — горит, пока погода гасит тени.
                if game.prototype_attr(&proto, "Class") == Some("LightObj") {
                    if let Some(m) = model.as_ref() {
                        let key = renderer.add_lamp(game, m, Mat4::from_scale_rotation_translation(Vec3::splat(scale), rot, pos));
                        self.placed_lamps.insert(id, key);
                    }
                    continue;
                }
                // Узел — эффект (`SgNodeObject::SetSgNode` с именем из `effects.xml`): постоянный узел частиц и звука на месте.
                if let Some(effect) = model.as_ref().filter(|m| game.model_file(m).is_none()).map(|m| m.to_ascii_uppercase()).filter(|m| renderer.has_effect(m)) {
                    let key = renderer.start_node(game, &effect, Mat4::from_scale_rotation_translation(Vec3::splat(scale), rot, pos));
                    self.placed_nodes.insert(id, key);
                    self.placed += 1;
                    continue;
                }
                let Some(model) = model.filter(|m| game.model_file(m).is_some()) else { continue };
                // Скин пустышки — `SetSkin` скрипта (`CreateNewDummyObject(…, skin)`: Феликс 1, отец 2).
                if let Some(handle) = renderer.add_dynamic_look(game, &model, skin, 0) {
                    renderer.set_dynamic(handle, Mat4::from_scale_rotation_translation(Vec3::splat(scale), rot, pos));
                    let state = shared.borrow().world.walkers.get(&id).filter(|w| w.dead.is_none()).map(|w| w.state);
                    if let Some(state) = state.filter(|&s| s != crate::walkers::WalkState::Stand) {
                        renderer.set_dynamic_action(game, handle, state.action(), true);
                    }
                    if game.prototype_attr(&proto, "Class") == Some("Submarine") {
                        renderer.set_dynamic_next(handle, 0, None);
                        renderer.set_dynamic_next(handle, 1, None);
                    }
                    self.placed_models.insert(id, handle);
                }
                // Пешеход (`PhysicUnit`) без физики (`DisablePhysics`): сквозь него проезжают, а задевают — гибнет; пули
                // его находят.
                if game.prototype_attr(&proto, "Class") == Some("BreakableObject") {
                    let colliders = self.physics.add_scripted_breakable(game, id, &proto, &model, Mat4::from_scale_rotation_translation(Vec3::splat(scale), rot, pos));
                    self.scripted_breakables.insert(id, (model.clone(), colliders));
                } else if !matches!(game.prototype_attr(&proto, "Class"), Some("PhysicUnit" | "Submarine")) {
                    let colliders = self.physics.add_switchable_solid(game, &model, Mat4::from_scale_rotation_translation(Vec3::splat(scale), rot, pos));
                    self.placed_solids.insert(id, colliders);
                    self.placed_at.insert(id, (pos, rot));
                } else if let Some((min, max)) = game.model_file(&model).and_then(|f| crate::formats::gam::Model::load(&f).ok()).and_then(|m| m.visible_bounds()) {
                    let (body, collider) = self.physics.spawn_ghost(Mat4::from_rotation_translation(rot, pos), Vec3::from(min) * scale, Vec3::from(max) * scale);
                    self.walker_bodies.insert(id, body);
                    self.walker_colliders.insert(collider, id);
                }
                self.placed += 1;
                continue;
            }
            // Машина, которую скрипт отдал игроку (`g_Player:AddChild`, `AddPlayerNewVehicle`), — не
            // чужая: её ведёт машина боя игрока (`rebuild_player`). Карта без машины игрока в сцене
            // (`mainmenu`) начинается с машины, найденной пробным прогоном её скриптов (`script_player` в
            // `main.rs`), — та встаёт на место этой.
            if shared.borrow().world.player_vehicle() == Some(id) {
                if self.entities.first() == Some(&None) {
                    let at = Vec3::new(pos.x, pos.y.max(level.terrain.height(pos.x, pos.z) + 1.2), pos.z);
                    self.physics.place_car(self.player.car.body(), at, Some(rot));
                    self.entities[0] = Some(id);
                    if let Some(e) = shared.borrow_mut().world.get_mut(id) {
                        e.kind = Kind::Vehicle(Some(0));
                    }
                    if !proto.eq_ignore_ascii_case(&self.player.prototype) {
                        eprintln!("машина игрока от скрипта {proto}, а бой начат с {}", self.player.prototype);
                    }
                    self.register_player_parts();
                }
                continue;
            }
            let mut refit = self.refits.remove(&id).unwrap_or_default();
            let parts = shared.borrow().world.parts_of(id);
            if shared.borrow().world.left_vehicles.contains(&id) || !parts.is_empty() {
                let sh = shared.borrow();
                refit = generator::slots(game, &proto).iter().map(|s|
                    (s.id.clone(), parts.get(&s.id).and_then(|p| sh.world.get(*p)).map_or(String::new(), |e| e.prototype.clone()))).collect();
            }
            match vehicle::build_with(game, &proto, &refit) {
                Ok(mut spec) => {
                    apply_part_props(game, &mut spec, &shared.borrow().world, &parts);
                    let at = Vec3::new(pos.x, pos.y.max(level.terrain.height(pos.x, pos.z) + 1.2), pos.z);
                    let mut unit = Unit::new(game, renderer, &mut self.physics, &spec, at, rot, belong);
                    if !parts.is_empty() { refit::restore_registry_parts(&mut unit, &shared.borrow().world, id); }
                    if std::env::var_os("EXM_DEBUG_CAR").is_some() {
                        let name = shared.borrow().world.get(id).map(|e| e.name.clone()).unwrap_or_default();
                        println!("машина {name} ({proto}) в бою: орудий {}, переоснащение {refit:?}", unit.guns.len());
                    }
                    if let Some(v) = self.drop_velocity.remove(&id) {
                        self.physics.set_body_velocity(unit.car.body(), v);
                    }
                    // Машина спутника, переехавшая с игроком, — со своим здоровьем (объект тот же, его не создают заново).
                    let sh = shared.borrow();
                    if let Some((h, _)) = sh.world.get(id).filter(|_| sh.world.passed.contains(&id)).and_then(|e| e.health) {
                        unit.health = h.min(unit.max_health);
                    }
                    // Прицеп из сейва (узел `Trailer` тягача, `Vehicle::LoadFromXML`): здоровье, гибель и повреждения — из
                    // его узла, как у машин сцены (№341, #123: загрузка возвращала целым погибший прицеп).
                    drop(sh);
                    let saved = shared.borrow_mut().world.saved_trailers.remove(&id);
                    if let Some(node) = saved {
                        let start = crate::level::vehicle_start(&node, &proto, &[pos.x, pos.y, pos.z]);
                        unit.apply_saved(game, renderer, &mut self.physics, &start);
                    }
                    self.others.push(unit);
                    self.entities.push(Some(id));
                    self.spawned_cars += 1;
                    if let Some(e) = shared.borrow_mut().world.get_mut(id) {
                        e.kind = Kind::Vehicle(Some(self.others.len()));
                    }
                    // Прицеп скрипта или сцены — к своему тягачу (`_AttachExistingTrailer`).
                    let tractor = {
                        let mut sh = shared.borrow_mut();
                        let put = sh.world.new_trailers.remove(&id);
                        sh.world.trailers.iter().find(|(_, &t)| t == id).map(|(&v, _)| (v, put))
                    };
                    if let Some((tractor, put)) = tractor {
                        self.hitch_trailer(tractor, self.others.len() - 1, put);
                    }
                }
                Err(e) => eprintln!("машина скрипта {proto}: {e:#}"),
            }
        }
        self.spawn = waiting;
    }

    /// `StaticAutoGun` из фабрики получает те же части, коллайдеры и цель боя, что дот из сцены.
    fn spawn_turret(&mut self, game: &Game, level: &mut Level, renderer: &mut Renderer, shared: &std::rc::Rc<std::cell::RefCell<Shared>>, id: i32) {
        if self.turret_of.contains_key(&id) {
            return;
        }
        let (proto, name, mut pos, rot, belong, skin) = {
            let sh = shared.borrow();
            let Some(e) = sh.world.get(id) else { return };
            (e.prototype.clone(), e.name.clone(), e.pos, e.rot, e.belong, e.skin.max(0) as usize)
        };
        if !self.net_guest() {
            // `StaticAutoGun::SetPositionSelf` → `GetGroundPos` с коллизиями, верхняя поверхность.
            let top = Vec3::new(pos.x, 3000.0, pos.z);
            pos.y = self.physics.static_ray(top, -Vec3::Y, 3100.0).map_or_else(|| level.terrain.height(pos.x, pos.z), |d| top.y - d);
        }
        let target = level.targets.len();
        let first = level.placements.len();
        crate::level::place_prototype(game, &proto, &name, belong, pos, rot, &mut level.placements, &mut level.targets);
        let Some(t) = level.targets.get(target) else {
            level.placements.truncate(first);
            return;
        };
        for i in t.parts.clone() {
            let p = &mut level.placements[i];
            p.skin = skin;
            self.physics.add_target_part(game, p, i);
            renderer.add_runtime_placement(game, i, p);
        }
        self.physics.refresh_queries(false);
        if let Some(turret) = Turret::new(target, t) {
            self.turrets.push(turret);
        }
        self.target_health.push(t.max_health);
        self.target_obstacles.push((t.pos, t.intersection));
        self.turret_ids.push(Some(id));
        self.turret_of.insert(id, target);
        self.net_keys.add_target(&name);
        if let Some(e) = shared.borrow_mut().world.get_mut(id) {
            (e.pos, e.radius, e.health) = (pos, t.intersection, Some((t.max_health, t.max_health)));
        }
        self.net_op_spawn(id);
    }

    pub fn step(&mut self, game: &Game, level: &Level) {
        self.physics.set_gravity(game.gravity());
        self.exit_shield = (self.exit_shield - physics::STEP).max(0.0);
        if let Some(s) = self.script.as_ref().filter(|_| self.net.is_some()) {
            s.shared.borrow_mut().remote_triggers = self.coop_triggers;
        }
        // Сеть: катсцену запустил другой игрок, а этот — в городе (мир в сети идёт и там): из города он выходит, как по
        // `MotherPanel:LeaveTown` скрипта (issue #34: город не закрывался).
        if self.net.is_some() && self.in_town.is_some() && self.town_ride.is_none() && self.in_cinematic() {
            if let Some(s) = self.script.as_ref() {
                let mut sh = s.shared.borrow_mut();
                if sh.talk.leave_town.is_none() {
                    println!("сеть: катсцена — выхожу из города");
                    sh.talk.leave_town = Some(true);
                }
            }
        }
        self.sync_frozen();
        self.apply_speeds();
        self.step_bosses(level);
        self.step_ufos();
        self.step_platforms(level);
        self.step_arms(game);
        for s in &mut self.splinters {
            s.2 -= physics::STEP;
        }
        self.step_smoke();
        self.step_traps();
        self.notice_enemies();
        self.update_fight();
        self.radio_subscribe();
        let mut clock = std::time::Instant::now();
        // Волны, поднятые на прошлом шаге.
        for wave in std::mem::take(&mut self.waves) {
            self.blast(game, level, wave);
        }

        let mut lap = |slot: usize, prof: &mut [f64; PROF_PARTS]| {
            let now = std::time::Instant::now();
            prof[slot] += (now - clock).as_secs_f64();
            clock = now;
        };
        lap(0, &mut self.prof);
        // `Vehicle::Update` машины игрока: вытащить из ямы (`_GetOutOfDifficlultPlaceInternal`).
        if std::mem::take(&mut self.unstuck) && !self.player.dead {
            self.get_out_of_difficult_place(level);
        }
        // `IM_CAR_TURNTOWHEELS` → `SetTurningToGroundForceAndTorque((1,0,0), (0,1,0), 0)`: сила вверх 5/6 веса.
        if self.turn_to_wheels && !self.player.dead {
            let lift = Vec3::Y * (self.physics.car_mass(&self.player.car) * self.physics.car_gravity(&self.player.car) * 0.833_333_3);
            self.physics.force_car_at(self.player.car.body(), lift, Vec3::ZERO);
        }
        // По пути машину ведёт ИИ, в городе она стоит, в катсцене держит педали.
        self.update_distance_physics(level);
        let input = self.player_input(level, self.input.pedals);
        let mut parked: Vec<&mut physics::Car> = self.others.iter_mut().map(|u| &mut u.car).collect();
        let mut controlled = (!self.player.prototype.is_empty()).then_some((&mut self.player.car, input));
        self.physics.step(controlled.as_mut_slice(), &mut parked);
        self.wheel_splashes(game, level);
        lap(1, &mut self.prof);
        self.tracers.retain_mut(|t| {
            t.2 -= physics::STEP;
            t.2 > 0.0
        });
        for t in &mut self.tracer_fx {
            t.life -= physics::STEP;
        }
        for b in &mut self.bolts {
            b.life -= physics::STEP;
        }
        let chassis = self.physics.car_transform(&self.player.car);

        self.crash(game, level);
        lap(2, &mut self.prof);
        self.water(game, level);
        self.update_lock(game, level);
        // `Player::Update`: объект сведений ищется раз в `InfoObjUpdateTimeout`.
        if self.info_timer >= game.death.info_update_timeout {
            self.info_timer = 0.0;
            // Конус наводится только мышью в режиме игры (`InfoCone::SetVehicleId` → `bIsMousePointing`): в катсцене,
            // и на её затемнении входа тоже, объекта сведений нет.
            self.info = if self.cinematic_mode() { None } else { self.find_info(game, level) };
        } else {
            self.info_timer += physics::STEP;
        }

        // Орудия игрока: доворот к прицелу и огонь по гашетке.
        let alive = !self.player.dead;
        // Целится машина, только пока её ведёт игрок (`playerDrives && !m_bCustomControl` → `_UpdateSeenObjAndWeapons`):
        // на внешнем пути и на управлении скрипта орудия стоят.
        let drives = self.entity_of(Who::Player).is_none_or(|id| !self.ext_paths.contains_key(&id) && !self.custom.contains(&id));
        // Наводит прицел только режим игры (`bIsMousePointing`: `GS_GAME`): в катсцене (`Fly`, `FlyAround`, `FlyLinked`)
        // камера летает сама, а орудия держат прежний угол к корпусу.
        let drives = drives && !self.net_cine_on();
        let pointing = drives && !self.cinematic_mode();
        let scripted = self.script.as_ref().and_then(|s| {
            let sh = s.shared.borrow();
            let id = self.entity_of(Who::Player)?;
            let point = sh.world.fire_points.get(&id).copied().filter(|f| f.0);
            let target = sh.world.custom_fire.get(&id).copied().filter(|f| f.0).and_then(|(_, t)| self.who_of(t).map(|w| self.center(w, level)).or_else(|| sh.world.get(t).map(|e| e.pos)));
            point.map(|(_, p)| p).or(target)
        });
        self.work_guns(game, level, Who::Player, chassis, scripted.filter(|_| alive).or_else(|| (alive && pointing).then_some(self.aim)), alive && (scripted.is_some() || (self.input.firing && drives)), None);
        // `Gun::BeginReCharge` у машины игрока → `PlaySoundOnRechargeWeapon` — на каждое начало, даже если прежняя
        // перезарядка кончилась в этом же шаге.
        for g in &mut self.player.guns {
            if std::mem::take(&mut g.recharge_began) {
                self.recharge_sound = true;
            }
        }
        lap(3, &mut self.prof);

        // Турели (`StaticAutoGun::Update`): раз в 1–1,5 с берут первую живую вражескую машину в
        // шаре обзора — игрока или машину ИИ; между проверками целятся туда, где она была
        // случайные 0…`EnemyShootingDelay` секунд назад (`GetRecollectionPosition`), и стреляют,
        // пока до этой точки есть прямой выстрел.
        for i in 0..self.turrets.len() {
            let target = self.turrets[i].target;
            if self.target_health[target] <= 0.0 {
                // Орудие разрушенной турели уходит в покой, как у остова машины.
                let g = &mut self.turrets[i].gun;
                g.is_firing = false;
                g.step();
                g.update_node_action();
                continue;
            }
            self.turrets[i].timer -= physics::STEP;
            if self.turrets[i].timer <= 0.0 {
                self.turrets[i].timer = uniform(&mut self.seed) * 0.5 + 1.0;
                let turret = &self.turrets[i];
                let (at, look, belong) = (turret.world.w_axis.truncate(), turret.look_radius, turret.belong);
                let found = std::iter::once(Who::Player).chain((0..self.others.len()).map(Who::Other)).find(|&w| {
                    self.unit(w).is_some_and(|u| {
                        !u.dead && !u.gone && self.physics.car_transform(&u.car).w_axis.truncate().distance(at) < look + u.radius && self.tolerance(u.belong, belong) <= game::ENEMY
                    })
                });
                // Сеть: у гостя турели молчат — по нему стреляют турели хоста.
                self.turrets[i].enemy = found.filter(|_| self.net.as_ref().is_none_or(|n| n.host));
            }
            // Турель в дыму завесы (`smoke.rs`, решение пользователя 26.10.2026) цель теряет.
            if self.smoked_turrets.get(i).copied().unwrap_or(false) {
                self.turrets[i].enemy = None;
            }
            let (world, range, enemy) = (self.turrets[i].world, self.turrets[i].gun.spec.firing_range, self.turrets[i].enemy.filter(|&w| self.alive(w)));
            let mut clear = false;
            let mut seen_at = Vec3::ZERO;
            if let Some(w) = enemy {
                let back = uniform(&mut self.seed) * game.difficulty.coeffs().enemy_shooting_delay;
                let center = self.center(w, level);
                seen_at = self.unit(w).map_or(center, |u| u.recollection.at(self.clock - back as f64, center));
                let muzzle = self.turrets[i].gun.fire_point(world);
                // Точка достижима: в пределах дальности, и на пути ничего, кроме самой цели.
                clear = muzzle.distance(seen_at) <= range && self.line_clear(Who::Turret(target), &[w], muzzle, seen_at);
            }
            // Сеть: у гостя турель целится и стреляет, как у хоста (`netturrets.rs`) — вхолостую.
            if let Some((aim, firing)) = self.net_turret(target) {
                (seen_at, clear) = (aim, firing);
            }
            self.turrets[i].firing = clear;
            self.turrets[i].aim = seen_at;
            self.work_guns(game, level, Who::Turret(target), world, clear.then_some(seen_at), clear, None);
        }

        lap(4, &mut self.prof);
        self.fly(game, level);
        lap(5, &mut self.prof);

        // Остовы и обломки доживают своё; ящики исчезают.
        let mut seed = self.seed;
        for unit in std::iter::once(&mut self.player).chain(&mut self.others) {
            unit.dead_step(game, &mut self.physics, &mut seed);
            if unit.health > 0.0 {
                unit.regenerate();
            }
        }
        self.seed = seed;
        for d in &mut self.loose_debris {
            d.life -= physics::STEP;
            if d.life <= 0.0 {
                if let Some(b) = d.body.take() {
                    self.physics.remove_body(b);
                }
            }
        }
        lap(6, &mut self.prof);
        self.clock += physics::STEP as f64;
        if let Some(Some(car)) = self.skip_intro.filter(|_| self.clock >= 1.0 && self.clock - (physics::STEP as f64) < 1.0) {
            self.place_player(level, car);
        }
        let ms = self.clock_ms();
        self.player_hits.retain(|h| ms < h.ms + 1000);
        if !self.player.dead && self.in_town.is_none() {
            if let Some(script) = self.script.as_ref() {
                let d = self.physics.car_velocity(&self.player.car).length() * physics::STEP;
                let mut sh = script.shared.borrow_mut();
                let level = sh.world.level_name.clone();
                sh.world.stats.add_float(crate::stats::PATH_ELAPSED, &level, d);
            }
        }
        let clock = self.clock;
        for who in std::iter::once(Who::Player).chain((0..self.others.len()).map(Who::Other)) {
            let center = self.center(who, level);
            if let Some(u) = self.unit_mut(who).filter(|u| !u.dead) {
                u.recollection.record(clock, center);
            }
        }
        let mut sub = std::time::Instant::now();
        let mut part = |k: usize, prof: &mut [f64; AI_PARTS]| {
            let now = std::time::Instant::now();
            prof[k] += (now - sub).as_secs_f64();
            sub = now;
        };
        self.run_scripts(game, level, physics::STEP);
        self.smoke_blind_drivers();
        part(0, &mut self.ai_prof);
        self.met_targets();
        self.town_cinematic_events(level);
        self.net_exit_end_step();
        self.cinematic_guns();
        self.spawn_convoys(game, level);
        part(4, &mut self.ai_prof);
        self.fight(game, level);
        part(1, &mut self.ai_prof);
        self.infect(game, level);
        part(2, &mut self.ai_prof);
        self.wander(game, level);
        part(3, &mut self.ai_prof);
        self.update_weather();
        part(4, &mut self.ai_prof);
        lap(7, &mut self.prof);
        self.update_chests(level);
        self.chest_hint(game);
        self.update_towns();
        self.update_gates();
        // Товары городов пополняются и расходуются (`Workshop::Update`). Гость сети товары не ведёт — они хоста
        // (`netshop`): иначе их ход у гостя выглядел бы его сделками.
        if let Some(script) = self.script.as_ref().filter(|_| !self.net_guest()) {
            for shop in script.shared.borrow_mut().world.shops.values_mut() {
                for a in shop.articles.values_mut() {
                    a.update(physics::STEP);
                }
            }
        }
    }

    /// Ящики за шаг (`Chest::Update`): реестр узнаёт, где они; выпавший из машины, отживший своё,
    /// исчезает, когда его не видно (клетка вне кадра), — как в оригинале, где ящик в кадре не
    /// пропадает. Ящик, убранный из реестра (скриптом или опустевший), уходит из мира.
    fn update_chests(&mut self, level: &Level) {
        let guest = self.net_chest_moves();
        let shared = self.script.as_ref().map(|s| s.shared.clone());
        for i in 0..self.chests.len() {
            if self.chests[i].gone {
                continue;
            }
            if let Some(life) = self.chests[i].life.as_mut().filter(|_| !guest) {
                *life -= physics::STEP;
            }
            let at = self.physics.body_transform(self.chests[i].body).w_axis.truncate();
            let expired = self.chests[i].life.is_some_and(|l| l < 0.0) && !self.cell_visible(level, at.x, at.z);
            let entity = self.chests[i].entity;
            let mut alive = true;
            if let Some(shared) = &shared {
                let mut sh = shared.borrow_mut();
                if expired {
                    sh.world.remove(entity);
                }
                match sh.world.get_mut(entity) {
                    Some(e) if e.alive => e.pos = at,
                    _ => alive = false,
                }
            } else if expired {
                alive = false;
            }
            if !alive {
                self.chests[i].gone = true;
                self.physics.remove_body(self.chests[i].body);
            }
        }
    }

    /// Вмятина машине (`Unit::dent`); опция выключена — ничего.
    fn dent_unit(&mut self, victim: Who, part: usize, at: Vec3, dir: Vec3, size: crate::deform::Size, project: bool) {
        if self.deform <= 0.0 {
            return;
        }
        // Призрак машины другого игрока мнёт её владелец: вмятины приходят износом (`net::WearPart::dents`, №108).
        if let Who::Other(i) = victim {
            if self.ghosts.iter().any(|g| g.key == 0 && g.slot() == Some(i)) {
                return;
            }
        }
        let unit = match victim {
            Who::Player => &mut self.player,
            Who::Other(i) => match self.others.get_mut(i) {
                Some(u) => u,
                None => return,
            },
            Who::Turret(_) => return,
        };
        if unit.is_boss() || unit.ufo.is_some() {
            return;
        }
        let chassis = self.physics.car_transform(&unit.car);
        let dented = unit.dent(chassis, part, at, dir, size, project);
        if unit.crush_frame(chassis, at, dir, size.crush) && std::env::var_os("EXM_DEBUG_CRASH").is_some() {
            println!("t={:.2} с: смятие рамы {victim:?} {:.0}%", self.clock, size.crush * 100.0);
        }
        if let Some(part) = dented.filter(|_| std::env::var_os("EXM_DEBUG_CRASH").is_some()) {
            let p = &unit.parts[part];
            let deepest = p.dents.list.iter().map(|d| p.dents.offset(d.center).length()).fold(0.0, f32::max);
            println!("t={:.2} с: вмятина {victim:?} часть {part} ({}) глубина {:.3} радиус {:.2} скольжение {:.2} м/с; вмятин {}, глубже всего {deepest:.3} из {:.3}", self.clock, p.model, size.depth, size.radius, size.slide.length(), p.dents.list.len(), p.dents.limit);
            if let Some(c) = unit.parts.iter().find(|c| c.role == Role::Chassis && !c.dents.is_empty()) {
                let deepest = c.dents.list.iter().map(|d| c.dents.offset(d.center).length()).fold(0.0, f32::max);
                println!("  шасси ({}): вмятин {}, глубже всего {deepest:.3} из {:.3}", c.model, c.dents.list.len(), c.dents.limit);
            }
        }
    }

    /// Урон от ударов (`CalcDamageToVehicles`): масса × коэффициент × квадрат скорости сближения
    /// сверх порога; две машины делят удар через приведённую массу. Вид урона — взрыв.
    fn crash(&mut self, game: &Game, level: &Level) {
        let floor = game.config_f32("ai_min_hit_velocity", 40.0) / 3.6;
        // В оригинале коэффициент растёт на коротких кадрах: удар приходится на один кадр.
        let coeff = game.config_f32("ai_min_frame_time", 0.05) / physics::STEP * game.config_f32("ai_clash_coeff", 0.01);
        for impact in std::mem::take(&mut self.physics.impacts) {
            self.crash_effect(game, level, &impact);
            self.crash_dent(&impact);
            let over = (impact.speed - floor).max(0.0);
            let Some((victim, part)) = self.owner_of(impact.collider).filter(|_| over > 0.0) else { continue };
            let Some(mass) = self.unit(victim).map(|u| self.physics.car_mass(&u.car)) else { continue };
            let shared = |other: f32| mass * other / (mass + other);
            let (weight, attacker) = match impact.obstacle {
                physics::Obstacle::Fixed => (mass, None),
                physics::Obstacle::Car(c) => match self.owner_of(c) {
                    Some((other, _)) => (shared(self.unit(other).map_or(mass, |u| self.physics.car_mass(&u.car))), Some(other)),
                    None => (mass, None),
                },
                physics::Obstacle::Loose(other, halved) => (shared(other) * if halved { 0.5 } else { 1.0 }, None),
            };
            let agent = if attacker.is_some() { Agent::Ram } else { Agent::World };
            // Удар быстрее искр оставляет вмятину (`DamageInfo::decalId` — `DC_CLASH`).
            let decal = (impact.speed > crate::decals::CLASH_SPEED).then(|| crate::decals::catalog(game).clash()).flatten();
            let lost = self.hurt_unit(game, level, victim, part, weight * coeff * over * over, BLAST, attacker, agent, false, Some((impact.point, impact.normal, impact.normal, decal)));
            if victim == Who::Player {
                self.crash_damage += lost;
            }
        }
    }

    /// Вмятина от удара корпусом (`deform.rs`): машине доля удара по массам — лёгкая мнётся сильнее тяжёлой.
    fn crash_dent(&mut self, impact: &physics::Impact) {
        if self.deform <= 0.0 || (impact.speed <= crate::deform::CRASH_SPEED
            && impact.slide.length_squared() <= crate::deform::SCRAPE_SPEED.powi(2)) {
            return;
        }
        // Колесо (посадка с прыжка, наезд на бордюр) кузов не мнёт: оно `owner_of` отдаётся шасси, а шасси — ближайшей
        // кабине.
        if self.physics.wheel_owner(impact.collider).is_some() {
            return;
        }
        let Some((victim, part)) = self.owner_of(impact.collider) else { return };
        let Some(unit) = self.unit(victim) else { return };
        let chassis = self.physics.car_transform(&unit.car);
        // Днище о рельеф и дорогу (сел на брюхо, отскок кузовом после удара: касание снизу машины, нормаль — вдоль её
        // «верха») — не вмятина. Нос и бок о склон, крыша при перевороте — вмятина (№125: раньше любое касание шасси с
        // землёй не мяло — и нос в склон после прыжка, а днище кузова о землю вдавливало его пол).
        let ground = matches!(impact.obstacle, physics::Obstacle::Fixed) && impact.breakable.is_none() && impact.surface != physics::Surface::Statics;
        if ground {
            let low = chassis.inverse().transform_point3(impact.middle).y < unit.size.y * 0.5;
            if low && chassis.transform_vector3(Vec3::Y).normalize_or_zero().dot(impact.normal).abs() > 0.75 {
                return;
            }
        }
        let mass = self.physics.car_mass(&unit.car);
        let share = |other: f32| 2.0 * other / (mass + other).max(1e-3);
        let share = match impact.obstacle {
            physics::Obstacle::Fixed => 1.0,
            physics::Obstacle::Car(c) => self.owner_of(c).and_then(|(o, _)| self.unit(o)).map_or(1.0, |u| share(self.physics.car_mass(&u.car))),
            physics::Obstacle::Loose(other, halved) => share(other) * if halved { 0.5 } else { 1.0 },
        };
        let alignment = chassis.transform_vector3(Vec3::Z).normalize_or_zero().dot(impact.normal).abs();
        let full = crate::deform::full_crush_speed(unit.base_speed.max(unit.max_speed), alignment);
        let Some(size) = crate::deform::crash(impact.speed, impact.slide, share, self.deform, full) else { return };
        self.dent_unit(victim, part, impact.middle, -impact.normal, size, false);
    }

    /// Эффект удара машины (`vehiclecolliders.cpp`): о машину и свободное тело — `ET_PS_VEHICLESPARKLE` (до 10 м/с —
    /// `_SLOW`, до 1 м/с — ничего), о постройку — `ET_PS_STATICSSPARKLE`, о дорогу — `ET_PS_ROADSPARKLE`, о рельеф быстрее
    /// 10 м/с — `ET_PS_<брызги грунта>SPARKLE`, об устоявший ломаемый объект быстрее 1 м/с — `ET_PS_<EffectType>VEHICLEHIT`.
    /// У каждой машины эффект удара не чаще раза в 0,1 с (`CanCreateCollisionEffect`); касание разбирается каждый шаг, пока
    /// длится, — таран со скрежетом звучит `_SLOW` (у CR быстрый `ET_PS_VEHICLESPARKLE` переопределён без звука).
    fn crash_effect(&mut self, game: &Game, level: &Level, impact: &physics::Impact) {
        let Some((victim, _)) = self.owner_of(impact.collider) else { return };
        let can = |d: &Drive, w: Who| d.unit(w).is_some_and(|u| d.clock - u.last_fx > 0.1);
        if !can(self, victim) {
            return;
        }
        let (speed, at) = (impact.speed, impact.point);
        let pick = |fast: &str| if speed > 10.0 { fast.to_string() } else { format!("{fast}_SLOW") };
        let name = match impact.obstacle {
            physics::Obstacle::Car(c) => {
                let other = self.owner_of(c).map(|o| o.0);
                if speed <= 1.0 || other.is_some_and(|o| !can(self, o)) {
                    return;
                }
                pick("ET_PS_VEHICLESPARKLE")
            }
            physics::Obstacle::Loose(..) if speed > 1.0 => pick("ET_PS_VEHICLESPARKLE"),
            physics::Obstacle::Fixed => match (impact.breakable, impact.surface) {
                (Some(p), _) if speed > 1.0 => {
                    let t = game.prototype_attr(&level.placements[p].prototype, "EffectType").unwrap_or("").trim();
                    format!("ET_PS_{t}VEHICLEHIT")
                }
                (None, physics::Surface::Land) if speed > 10.0 => format!("ET_PS_{}SPARKLE", self.physics.splash_at(at.x, at.z)),
                (None, physics::Surface::Road) if speed > 1.0 => pick("ET_PS_ROADSPARKLE"),
                (None, physics::Surface::Statics) if speed > 1.0 => pick("ET_PS_STATICSSPARKLE"),
                _ => return,
            },
            _ => return,
        };
        let clock = self.clock;
        if let Some(u) = self.unit_mut(victim) {
            u.last_fx = clock;
        }
        if std::env::var_os("EXM_DEBUG_CRASH").is_some() {
            println!("t={clock:.2} с: удар {:?} — {name}, сближение {speed:.1} м/с", victim);
        }
        self.effect(&name, at);
    }

    /// Вода: силы на корпус и колёса (`CollideVehicleAndWater`, `CollideWheelAndWater` — `Physics::water_forces`), а
    /// ушедшую под воду целиком машину топит (`_TakeWaterIntoAccount`) — пятая часть здоровья шасси в секунду.
    fn water(&mut self, game: &Game, level: &Level) {
        for who in std::iter::once(Who::Player).chain((0..self.others.len()).map(Who::Other)) {
            // Вода топит машины (`Vehicle`), босс — не машина.
            let Some(unit) = self.unit(who).filter(|u| !u.dead && !u.is_boss()) else { continue };
            let (size, drowning) = (unit.size, unit.max_health * physics::STEP * 0.2);
            let at = self.physics.car_transform(&unit.car).w_axis.truncate();
            // Поля по отдельности: машина — из `player`/`others`, сила — в `physics`.
            let car = match who {
                Who::Other(i) => &self.others[i].car,
                _ => &self.player.car,
            };
            let (boxes, wheels) = self.physics.water_forces(car, size);
            if (boxes > 0 || wheels > 0) && std::env::var_os("EXM_DEBUG_WATER").is_some() {
                println!("вода: {who:?} — коробок в воде {boxes}, колёс {wheels}, высота {:.2}", at.y);
            }
            let surface = level.water.level_at(at.x, at.z);
            if surface <= at.y {
                continue;
            }
            if surface > at.y + size.y {
                let lost = self.hurt_unit(game, level, who, 0, drowning, WATER, None, Agent::World, false, None);
                if who == Who::Player {
                    self.water_damage += lost;
                }
            }
        }
    }

    /// Передать рендеру всё, что сдвинулось или сменило вид.
    /// Группировка машины сменилась (`Obj::SetBelong` скрипта): бой, физика и логотип на частях (`Belong` узла).
    fn sync_belongs(&mut self, game: &Game, renderer: &mut Renderer) {
        let Some(script) = self.script.as_ref() else { return };
        let changes: Vec<(usize, i32)> = {
            let sh = script.shared.borrow();
            self.entities
                .iter()
                .enumerate()
                .filter_map(|(n, e)| Some((n, sh.world.get((*e)?)?.belong)))
                .filter(|&(n, b)| self.unit_by_link(n).is_some_and(|u| u.belong != b))
                .collect()
        };
        for (n, belong) in changes {
            let unit = if n == 0 { &mut self.player } else { &mut self.others[n - 1] };
            unit.belong = belong;
            self.physics.set_belong(&unit.car, belong);
            for h in unit.parts.iter().chain(&unit.wheels).filter_map(|p| p.handle) {
                renderer.set_dynamic_logo(game, h, belong);
            }
        }
    }

    /// Первая за запуск машина, чей корпус или колесо ушли в NaN, — в `exm_crash.log` (№281: в сети так глох звук, а
    /// лучи из NaN ловил №280). Кто это (игрок, ИИ, призрак сети), прототип и места колёс — чтобы найти причину.
    fn report_nan_car(&self) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        if ONCE.is_completed() {
            return;
        }
        for (i, u) in std::iter::once(&self.player).chain(&self.others).enumerate() {
            let body = self.physics.car_transform(&u.car).w_axis.truncate();
            let wheels: Vec<Vec3> = self.physics.wheel_transforms(&u.car).iter().map(|m| m.w_axis.truncate()).collect();
            if body.is_finite() && wheels.iter().all(|w| w.is_finite()) {
                continue;
            }
            ONCE.call_once(|| {
                use std::io::Write;
                let who = if i == 0 { "игрок" } else if u.remote { "призрак сети" } else { "ИИ" };
                let text = format!(
                    "=== физика: машина в NaN (№281), t={:.1} с: {who} №{i} {}, убрана {}, мертва {}, скрыта {}; корпус {body:?}, колёса {wheels:?}",
                    self.clock, u.prototype, u.gone, u.dead, u.hidden,
                );
                eprintln!("{text}");
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open("exm_crash.log") {
                    let _ = writeln!(f, "{text}\n");
                }
            });
            return;
        }
    }

    pub fn sync(&mut self, game: &Game, level: &mut Level, renderer: &mut Renderer) {
        let mut clock = std::time::Instant::now();
        let mut lap = |slot: usize, prof: &mut [f64; SYNC_PARTS]| {
            let now = std::time::Instant::now();
            prof[slot] += (now - clock).as_secs_f64();
            clock = now;
        };
        // Молнии — в разовые эффекты до их разбора: картинку ставит `sync_effects`, звук берёт тот же список.
        self.sync_inclement(game, level, renderer);
        self.sync_effects(game, renderer);
        self.sync_loose_debris(game, renderer);
        lap(0, &mut self.sync_prof);
        for p in std::mem::take(&mut self.hidden_placements) {
            renderer.set_placement(p, Mat4::from_scale(Vec3::ZERO));
        }
        self.rebuild_player(game, level, renderer);
        self.rebuild_other_parts(game, renderer);
        self.sync_belongs(game, renderer);
        self.sync_arms(game, renderer);
        lap(1, &mut self.sync_prof);
        self.sync_breakables(game, level, renderer);
        self.sync_composites(level, renderer);
        self.sync_ragdolls(game, level, renderer);
        self.sync_model_changes(game, level, renderer);
        self.spawn_scripted(game, level, renderer);
        for number in std::mem::take(&mut self.pending_turret_deaths) {
            self.net_turret_destroyed(number);
        }
        self.sync_dummy_anims(game, renderer);
        if let Some(script) = &self.script {
            let mut sh = script.shared.borrow_mut();
            for (&id, &handle) in &self.placed_models { sh.world.node_actions.insert(id, renderer.dynamic_real_action(handle)); }
        }
        for h in self.unplaced.drain(..) {
            renderer.set_dynamic(h, Mat4::from_scale(Vec3::ZERO));
            renderer.release_dynamic(h);
        }
        self.sync_weather(game, level, renderer);
        self.sync_smoke(game, renderer);
        lap(2, &mut self.sync_prof);
        // У убитой турели пропадает орудие, а дот сменяется обломками (`DestroyedModel`).
        let hidden = Mat4::from_scale(Vec3::ZERO);
        for kill in self.kills.drain(..) {
            let Kill::Turret { target, wreck } = kill;
            let t = &level.targets[target];
            let wreck = wreck && self.turret_ids[target].is_some();
            for index in t.parts.clone() {
                // Без `DestroyedModel` оригинал оставляет корпус дота, сняв только орудие.
                if wreck && t.wreck.is_none() && t.gun.as_ref().is_none_or(|(_, base, barrel)| index != *base && index != *barrel) {
                    continue;
                }
                self.physics.remove_placement(index);
                renderer.remove_placement(game, index);
            }
            if let Some((handle, colliders)) = self.turret_wrecks.remove(&target) {
                self.physics.remove_colliders(&colliders);
                if let Some(handle) = handle {
                    renderer.release_dynamic(handle);
                }
            }
            if let Some(model) = t.wreck.as_ref().filter(|_| wreck) {
                let at = Mat4::from_rotation_translation(t.rot, t.pos);
                let handle = renderer.add_dynamic(game, model).inspect(|&h| renderer.set_dynamic(h, at));
                let colliders = self.physics.add_switchable_solid(game, model, at);
                self.turret_wrecks.insert(target, (handle, colliders));
            }
        }
        // `Vehicle::_DeadActions`: остов старше минуты убирается (`Remove`), как только его не видно — иначе горящие
        // остовы копятся весь заезд.
        for i in 0..self.others.len() {
            let u = &self.others[i];
            if u.dead && !u.gone && !u.is_boss() && u.since_death > WRECK_LIFE && !renderer.sphere_visible(self.physics.car_transform(&u.car).w_axis.truncate(), u.radius.max(1.0)) {
                self.vanish(i);
            }
        }
        // `IntRandom` дыма разрушенных групп — общий `rand()` боя.
        let shared = self.script.as_ref().map(|s| s.shared.clone());
        let mut rand = || shared.as_ref().and_then(|s| s.try_borrow_mut().ok().map(|mut sh| sh.rand.next())).unwrap_or(0);
        lap(3, &mut self.sync_prof);
        // Приехавшие машины — с повреждениями, с которыми уехали (`Carry::groups`): как только машина с тем номером есть.
        if !self.pending_groups.is_empty() {
            for who in std::iter::once(Who::Player).chain((0..self.others.len()).map(Who::Other)) {
                let Some(groups) = self.entity_of(who).and_then(|id| self.pending_groups.remove(&id)) else { continue };
                if let Some(u) = self.unit_mut(who) {
                    u.load_groups(game, renderer, &groups);
                }
            }
        }
        // Вмятины (`deform.rs`): коробки корпуса — под них.
        let reshape_started = std::time::Instant::now();
        for u in std::iter::once(&mut self.player).chain(self.others.iter_mut()) {
            u.reshape_hull(&mut self.physics);
        }
        self.unit_sync_prof[4] += reshape_started.elapsed().as_secs_f64();
        renderer.clear_decals();
        renderer.clear_vehicle_sky();
        self.player.sync(game, &self.physics, renderer, &mut rand, &mut self.unit_sync_prof);
        // Куб окружения динамических отражений (№208) — над машиной игрока, без неё самой.
        let probe = self.physics.car_transform(&self.player.car).w_axis.truncate() + Vec3::Y * 1.5;
        renderer.set_env_probe((!self.player.hidden).then(|| (probe, self.player.car.body().into_raw_parts().0)));
        // Сумеречные лучи (#102): тень машины игрока в воздухе — короткая.
        renderer.set_rays_player((!self.player.hidden).then(|| (probe - Vec3::Y * 1.5, self.player.radius)));
        for unit in &mut self.others {
            unit.sync(game, &self.physics, renderer, &mut rand, &mut self.unit_sync_prof);
        }
        self.sync_ghosts(game, renderer);
        self.report_nan_car();
        // Приминание травы (№173, решение пользователя 06.11.2026): реальные касания земли — колёсами
        // и любой коробкой корпуса (№193, решение пользователя 08.11.2026).
        // В том числе машины ИИ, прицепы и сетевые машины; скрытые и убранные траву не трогают.
        let grass_contacts = std::iter::once(&self.player).chain(self.others.iter()).filter(|u| !u.hidden && !u.gone)
            .flat_map(|u| {
                let key = u.car.body().into_raw_parts();
                let wheels = self.physics.wheel_touches(&u.car).into_iter().filter(|t| !t.road).map(move |t| crate::render::grasspress::Contact {
                    key: (key, t.wheel), point: t.point,
                    direction: glam::Vec2::new(t.velocity.x, t.velocity.z), width: t.width,
                });
                // Колесо, подпрыгнувшее на кочке, траву под собой не отпускает (№277): иначе колея шла пунктиром.
                let lifted = self.physics.wheels_near_terrain(&u.car, crate::render::grasspress::REACH).into_iter()
                    .map(move |(wheel, point, v, width)| crate::render::grasspress::Contact {
                        key: (key, wheel), point, direction: glam::Vec2::new(v.x, v.z), width,
                    });
                let wheels = wheels.chain(lifted);
                let hull =self.physics.hull_touches(&u.car).into_iter().map(move |t| crate::render::grasspress::Contact {
                    key: (key, usize::MAX - t.spot), point: t.point,
                    direction: glam::Vec2::new(t.velocity.x, t.velocity.z), width: t.width,
                });
                wheels.chain(hull)
            }).collect();
        renderer.press_grass(self.clock as f32, grass_contacts);
        for u in std::iter::once(&mut self.player).chain(self.others.iter_mut()) {
            self.effects.append(&mut u.part_effects);
        }
        self.player.part_broken = false;
        lap(4, &mut self.sync_prof);
        for i in 0..self.others.len() {
            if std::mem::take(&mut self.others[i].part_broken) {
                self.radio_part_broken(i);
            }
        }
        // Снаряды: модель носом по полёту. Ушедший гасит эффекты (узел снят, `ImmediateRemove="0"`: частицы следа
        // доживают своё).
        for (model, handle) in self.retired.drain(..) {
            renderer.set_dynamic_effect_actions(game, handle, &[]);
            renderer.set_dynamic(handle, hidden);
            self.spare.entry(model).or_default().push(handle);
        }
        for p in &mut self.projectiles {
            let Some(model) = &p.model else { continue };
            if p.handle.is_none() {
                p.handle = self.spare.get_mut(model).and_then(Vec::pop).or_else(|| renderer.add_dynamic(game, model));
            }
            let Some(handle) = p.handle else { continue };
            renderer.set_dynamic(handle, Mat4::from_rotation_translation(Quat::from_rotation_arc(Vec3::Z, p.dir), p.pos));
            // Ракета, мина и сгусток рождаются с `SetNodeAction(1)` — `STAND2`: на нём эффекты точек модели (огонь и
            // след `ET_PS_ROCKET_BIG`, `ET_PS_GR`); у ракеты без топлива — `SetNodeAction(8)`, `DEATH1`, без эффектов.
            let action = if matches!(p.flight, Flight::Falling { .. }) { crate::anim::DEATH1 } else { crate::anim::STAND2 };
            if p.action != Some(action) {
                renderer.set_dynamic_action(game, handle, action, true);
                p.action = Some(action);
            }
        }
        for chest in &mut self.chests {
            if chest.gone {
                if let Some(handle) = chest.handle.take() {
                    renderer.release_dynamic(handle);
                }
                continue;
            }
            if chest.handle.is_none() {
                chest.handle = self.chest_model.as_ref().and_then(|m| renderer.add_dynamic(game, m));
            }
            if let Some(handle) = chest.handle {
                renderer.set_dynamic(handle, self.physics.body_transform(chest.body));
            }
        }
        self.chests.retain(|c| !c.gone);
        lap(5, &mut self.sync_prof);
        let physics = &self.physics;
        let textures = &physics.trace_textures;
        renderer.set_wheel_traces(self.traces.strips().map(|(soil, s)| (textures.get(soil as usize).map(|t| game.resolve(t)), s)));
        renderer.set_tracers(self.tracers.iter().map(|&(a, b, _, body)| match body.filter(|&b| physics.has_body(b)) {
            Some(body) => {
                let m = physics.body_transform(body);
                (m.transform_point3(a), b)
            }
            None => (a, b),
        }));
        // Трассеры пуль: новый узел получает две частицы (`Bullet::Update`: дуло и конец луча) и тут же сдвигает вторую в
        // точку попадания (`SpecifyTracer`), пуля уходит — узел отпущен доиграть (`~Bullet`: `CanBeFree`).
        // Лучше оригинала (issue #6): там узел — ребёнок ствола, и в повороте машины, пока ствол доворачивает за
        // прицелом, частицы в осях узла мотаются вместе с ним на метры. Здесь узел стоит в мире, где родился, а частицы
        // каждый кадр ставятся заново: начало — у нынешнего дула (на ходу не отстаёт), конец — в точке попадания.
        let barrels: Vec<Option<Mat4>> = self.tracer_fx.iter().map(|t| self.barrel_now(t.gun)).collect();
        let mut barrels = barrels.into_iter();
        self.tracer_fx.retain_mut(|t| {
            let Some(barrel) = barrels.next().flatten() else { return false };
            let from = barrel.transform_point3(t.from);
            match t.key {
                Some(key) => {
                    if t.life <= 0.0 {
                        return false;
                    }
                    renderer.particles.move_particles(key, &[from, t.at]);
                }
                None => {
                    let key = renderer.start_node(game, &t.effect, barrel * t.local);
                    renderer.particles.add_particles(key, &[from, t.end]);
                    renderer.particles.move_particles(key, &[from, t.at]);
                    renderer.free_node(key);
                    t.key = Some(key);
                }
            }
            true
        });
        // Молнии Зевса (`Thunderbolt::Render`): начало следует за дулом (`GetMatrixForShot` у `m_Origin`), конец — за
        // серединой цели (пропала — последняя точка); каждый кадр те же частицы переставляются в новую ломаную
        // (`PROP_THUNDERBOLT_POINTS_UPDATE`), первый кадр — узел и частицы (`PROP_THUNDERBOLT_POINTS_INIT`).
        let heads: Vec<Option<Vec3>> = self.bolts.iter().map(|b| self.barrel_now(b.gun).map(|m| m.transform_point3(b.from))).collect();
        let ends: Vec<Vec3> = self.bolts.iter().map(|b| if self.alive(b.target) { self.center(b.target, level) } else { b.at }).collect();
        let mut heads = heads.into_iter();
        let mut ends = ends.into_iter();
        let seed = &mut self.seed;
        self.bolts.retain_mut(|b| {
            if let Some(h) = heads.next().flatten() {
                b.head = h;
            }
            if let Some(at) = ends.next() {
                b.at = at;
            }
            if b.life <= 0.0 {
                return false;
            }
            let points = bolt_points(b.head, b.at, b.steps, seed);
            match b.key {
                Some(key) => renderer.particles.move_particles(key, &points),
                None => {
                    let key = renderer.start_node(game, &b.effect, Mat4::from_translation(b.head));
                    renderer.particles.add_particles(key, &points);
                    renderer.particles.move_particles(key, &points);
                    renderer.free_node(key);
                    b.key = Some(key);
                }
            }
            true
        });
        lap(6, &mut self.sync_prof);
        // Ворота городов: модель на месте, анимация — по состоянию, когда оно сменилось (`_SynchronizeGatesState`).
        for t in 0..self.towns.len() {
            let town_at = Mat4::from_rotation_translation(self.towns[t].rot, self.towns[t].pos);
            let Some(g) = self.towns[t].gate.as_mut() else { continue };
            let handle = match self.gate_handles.get(&t) {
                Some(&h) => Some(h),
                None => renderer.add_dynamic(game, &g.model).inspect(|&h| {
                    self.gate_handles.insert(t, h);
                }),
            };
            let Some(h) = handle else { continue };
            renderer.set_dynamic(h, town_at * g.local);
            if std::mem::take(&mut g.dirty) {
                let (action, elapsed) = g.animation();
                renderer.set_dynamic_action(game, h, action, true);
                renderer.set_dynamic_elapsed(h, elapsed);
            }
        }
        for turret in self.turrets.iter_mut() {
            for a in std::mem::take(&mut turret.gun.pending_action) {
                renderer.set_placement_action(game, turret.gun.base, a, true);
                renderer.set_placement_action(game, turret.gun.barrel, a, true);
                // Узел турели становится подвижной с первым действием — тогда же медленному орудию «после MOVE1 — STAND1».
                if turret.gun.slow_anim() && !turret.gun.slow_next_set {
                    turret.gun.slow_next_set = true;
                    for p in [turret.gun.base, turret.gun.barrel] {
                        renderer.set_placement_next(p, crate::anim::MOVE1, Some(crate::anim::STAND1));
                    }
                }
            }
        }
        for turret in self.turrets.iter().filter(|t| self.target_health[t.target] > 0.0) {
            renderer.set_placement(turret.gun.base, turret.gun.base_matrix(turret.world));
            renderer.set_placement(turret.gun.barrel, turret.gun.barrel(turret.world));
        }
        for (placement, transform) in self.physics.moving_breakables() {
            renderer.set_placement(placement, transform * Mat4::from_scale(level.placements[placement].scale));
        }
        renderer.set_contours(self.contours(game, level));
        self.spawn_effects(game, renderer);
        lap(7, &mut self.sync_prof);
        if let Some(script) = &self.script {
            let mut sh = script.shared.borrow_mut();
            self.script_nodes.sync(game, renderer, &mut self.physics, &mut sh);
            for file in std::mem::take(&mut sh.dump_scene) {
                if let Err(e) = renderer.dump_scene_graph(&file) { println!("DumpSceneGraph: {e}"); }
            }
            if sh.dump_sound && !self.collect_effects {
                sh.dump_sound = false;
                println!("********** DUMPING SOUND INFO ********************");
                println!("********** END DUMPING SOUND INFO ****************");
            }
        }

    }

    /// Обводки заново после `Hud::update` того же кадра — снимок `--shot`: его последний `sync` идёт до интерфейса,
    /// и спрятанное окно езды иначе дошло бы до обводок только кадром позже. Окно обходится этой задержкой.
    pub fn sync_contours(&self, game: &Game, level: &Level, renderer: &mut Renderer) {
        renderer.set_contours(self.contours(game, level));
    }

    /// Обводки кадра (`MainGameInterfaceWnd::UpdateContours`): захваченная ракетами цель — `ColorTargetCaptured`, объект
    /// сведений (если это не она) — цветом отношения его группировки к игроку (`GetColorForInfoContour`: враг — `ColorEnemy`,
    /// от нейтрала до своего — `ColorFriend`). Только живые и не убранные машины и турели (`ComplexPhysicObj`, флаги 8 и 2),
    /// все их части и колёса (`Vehicle::_PutContour`); без окна интерфейса езды (катсцена, город, F7) — и обводок.
    fn contours(&self, game: &Game, level: &Level) -> Vec<(Vec<render::ContourNode>, u32, f32)> {
        if self.in_cinematic() || self.player.dead || !self.interface_shown.get() {
            return Vec::new();
        }
        let nodes = |who: Who| -> Vec<render::ContourNode> {
            match who {
                // Дот целиком: все части составной цели (`StaticAutoGun` — `ComplexPhysicObj`, его части и орудие).
                Who::Turret(t) => level.placements.iter().enumerate().filter(|(_, p)| p.owner == Some(t)).map(|(i, _)| render::ContourNode::Placement(i)).collect(),
                _ => self.unit(who).map_or(Vec::new(), |u| u.parts.iter().chain(&u.wheels).filter(|p| p.attached()).filter_map(|p| p.handle).map(render::ContourNode::Dynamic).collect()),
            }
        };
        let valid = |w: Who| w != Who::Player && self.alive(w);
        let d = &game.death;
        let mut out = Vec::new();
        let locked = self.locked.filter(|&w| valid(w));
        if let Some(w) = locked {
            out.push((nodes(w), d.color_captured, d.captured_contour_width));
        }
        if let Some(w) = self.info.filter(|&w| valid(w) && Some(w) != locked) {
            let tolerance = self.tolerance(self.player.belong, self.belong(w, level));
            let color = if tolerance > game::ENEMY && tolerance <= game::OWN { d.color_friend } else { d.color_enemy };
            out.push((nodes(w), color, d.info_contour_width));
        }
        out.retain(|c| !c.0.is_empty());
        out


    }

    /// Машина игрока для интерфейса.
    /// Машины и турели для радара. Остов машины в мире остаётся машиной своей группировки (как в
    /// оригинале, пока его не убрали); разнесённая взрывом пропадает.
    pub fn radar_objects(&self) -> Vec<RadarObject> {
        let aimed = |w: Who| self.info == Some(w) || self.seen == Some(w) || self.locked == Some(w);
        let mut out: Vec<RadarObject> = self
            .others
            .iter()
            .enumerate()
            // Остов на радаре не виден: гибель (`Obj::_SetDeadStatus`) шлёт интерфейсу «объект
            // уничтожен» (66542), и он вычёркивает машину из набора, по которому рисует радар.
            .filter(|(_, u)| !u.gone && !u.dead && !u.is_boss())
            // Сеть: спрятанных (свои машины ИИ гостя, замолчавшие призраки) на радаре нет.
            .filter(|(_, u)| !(u.hidden && self.net.is_some()))
            .map(|(i, u)| RadarObject { pos: self.physics.car_transform(&u.car).w_axis.truncate(), tolerance: self.tolerance(u.belong, self.player.belong), turret: false, targeted: aimed(Who::Other(i)) })
            .collect();
        out.extend(self.turrets.iter().filter(|t| self.target_health.get(t.target).is_some_and(|h| *h > 0.0)).map(|t| RadarObject {
            pos: t.world.w_axis.truncate(),
            tolerance: self.tolerance(t.belong, self.player.belong),
            turret: true,
            targeted: aimed(Who::Turret(t.target)),
        }));
        out
    }

    /// Настройки радара от скриптов.
    /// Точки маршрута карты игрока с местом цели (`GetNavPointsForLevel` + `NavPoint::GetCoordinate`);
    /// точка без места на радар не идёт.
    pub fn radar_nav_points(&self) -> Vec<(crate::journal::NavKind, Vec3)> {
        let Some(script) = self.script.as_ref() else { return Vec::new() };
        script.with_journal(|j, ctx| j.level_points(ctx.level).filter_map(|np| Some((np.kind, j.point_coordinate(ctx, np)?))).collect())
    }

    pub fn radar_settings(&self) -> crate::script::RadarSettings {
        self.script.as_ref().map(|s| s.shared.borrow().radar.clone()).unwrap_or_default()
    }

    /// Рядом с игроком есть ящик (`Vehicle::IntersectWithWorld`).
    pub fn chests_nearby(&self, game: &Game) -> bool {
        !self.chests_in_reach(game).is_empty()
    }

    /// Машина игрока — номер объекта в реестре.
    pub fn player_entity(&self) -> Option<i32> {
        self.entities.first().copied().flatten()
    }

    /// Прототип машины игрока и её стоящие части по гнёздам (`m_vehicleParts`) — для проверки,
    /// подходит ли ей предмет (`help::IsChildObjCompatibleWithVehicle`).
    pub fn player_parts(&self) -> (String, HashMap<String, String>) {
        let parts = self.player.parts.iter().filter(|p| p.attached() && !p.slot.is_empty()).map(|p| (p.slot.clone(), p.slot_prototype().to_string())).collect();
        (self.player.prototype.clone(), parts)
    }

    /// Орудия машины игрока строкой для итога прогона: прототип, гнездо и числа, по которым они
    /// стреляют (с аффиксами).
    pub fn player_gun_summary(&self) -> Vec<String> {
        self.player.guns.iter().filter(|g| self.player.parts[g.base].attached()).map(|g| {
            let s = &g.spec;
            let p = &self.player.parts[g.base];
            let wear = if crate::gunwear::worn(g.wear) {
                format!("; износ: прочность {:.0} из {:.0}, ×{:.3} — урон {:.1}, темп {:.1}/мин, перезарядка {:.2} с", p.durability, p.max_durability, g.wear, s.damage * s.pellets as f32 * g.wear, g.firing_rate(), g.recharging_time())
            } else {
                String::new()
            };
            format!("{} в {}: урон {:.1}, темп {:.1}/мин, дальность {:.0}, разброс {:.3}°, обойма {}, перезарядка {:.2} с{wear}", s.prototype, s.slot, s.damage * s.pellets as f32, s.firing_rate, s.firing_range, s.grouping_angle.to_degrees(), s.charge_size, s.recharging_time)
        }).collect()
    }

    /// Части машины игрока — объекты реестра, как `m_vehicleParts` оригинала: каждая часть в
    /// гнезде — объект своего прототипа, ребёнок машины, с прочностью части; склад машины — по её
    /// кузову. Через них части видят и меняют окна (гнёзда, сведения, мастерская).
    /// Затемнение перед другой картой (`ObjContainer::Update`): идёт по настоящему времени кадра;
    /// прошло `fadingTimeBeforeNextMap` (или переезд без затемнения) — `true`, пора переезжать
    /// (`_PassToMapAfterFading`, `take_carry`).
    pub fn passage_frame(&mut self, dt: f32) -> bool {
        // Сеть: хост ждёт игроков у выезда, гость ждёт или темнеет вслед за хостом (`netpass.rs`).
        if let Some(go) = self.net_pass_frame(dt) {
            return go;
        }
        let Some(script) = self.script.as_ref() else { return false };
        let mut sh = script.shared.borrow_mut();
        let Some(p) = sh.passage.as_mut() else {
            self.god = false;
            return false;
        };
        self.god = !p.immediate;
        p.fading += dt;
        p.immediate || p.fading >= self.fade_before_map
    }

    /// Доля затемнения перед другой картой (`FadePanelBeforeNextMap`): 0…1, `None` — переезда нет.
    pub fn passage_fade(&self) -> Option<f32> {
        if let Some(f) = self.net_pass_fade() {
            return Some(f);
        }
        let sh = self.script.as_ref()?.shared.borrow();
        let p = sh.passage.as_ref().filter(|p| !p.immediate)?;
        Some((p.fading / self.fade_before_map.max(0.001)).clamp(0.0, 1.0))
    }

    /// Ждут ли скрипты ответа окна сообщения (`DoModal`: игра стоит).
    pub fn modal(&self) -> bool {
        // Ответа ждут от другого игрока сети — мир хоста идёт.
        self.script.as_ref().is_some_and(|s| s.waiting() && !s.waiting_remote())
    }

    /// Окно сообщения, о котором просит триггер (одно, забирается один раз).
    pub fn take_ask(&mut self) -> Option<crate::script::Ask> {
        let ask = self.script.as_ref()?.shared.borrow_mut().ask.take()?;
        // Сеть: триггер от лица гостя — спрашивает гостя (`netask.rs`).
        if self.net_ask_out(&ask) {
            return None;
        }
        // `--skip-intro` пропускает и вопрос новой игры об интерактивной помощи (`tr_Tutotial_Start`,
        // строка 90000): «Нет».
        if self.skip_intro.is_some() && ask.id == TUTORIAL_QUESTION {
            println!("проверка: окно {} — «Нет» (--skip-intro)", ask.id);
            self.answer(2);
            return None;
        }
        Some(ask)
    }

    /// Ответ окна сообщения ждущему триггеру.
    pub fn answer(&mut self, r: i32) {
        // Гость: это был вопрос хоста — ответ ему (`netask.rs`).
        if self.net_answer_out(r) {
            return;
        }
        if let Some(s) = self.script.as_mut() {
            s.answer(r);
        }
    }

    /// Уехать с карты (`_PassToMapAfterFading`): неуязвимость снята, скрипты уводят игрока из мира, а
    /// карта, какой её оставили, пишется сценой (`CServer::SaveVisitedMap`): без того, что живёт мгновение
    /// (снаряды, осколки, масло и дым — они не в реестре), без банд зон заражения (`InfectionTeam`) и без
    /// предметов, которых не было на прилавках при загрузке карты (`Workshop::OnSaveVisitedMap`).
    /// Дальше — новая карта с этим `Carry`.
    /// Машины и пешеходы (`CollidePhysicUnitAndVehicle`): задевший пешехода на ходу (быстрее 0,1 м/с) — давит его
    /// (`AT_DEATH2`, `SetState(DEAD)`), стоящая машина его останавливает (`OnCollideWithStandingVehicle`).
    fn run_over_walkers(&mut self) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let mut killed = Vec::new();
        {
            let mut sh = shared.borrow_mut();
            let sh = &mut *sh;
            let walkers: Vec<(i32, Vec3, Option<glam::Vec2>)> = sh.world.walkers.iter().filter(|(_, w)| w.dead.is_none()).filter_map(|(&id, w)| sh.world.get(id).filter(|e| e.alive).map(|e| (id, e.pos, w.heading(e.pos)))).collect();
            for (id, pos, heading) in walkers {
                for n in 0..self.entities.len() {
                    let Some(unit) = (if n == 0 { Some(&self.player) } else { self.others.get(n - 1) }) else { continue };
                    if unit.dead || unit.gone || unit.hidden {
                        continue;
                    }
                    let place = self.physics.car_transform(&unit.car);
                    let inv = place.inverse();
                    let local = inv.transform_point3(pos + Vec3::Y * 0.9);
                    let half = unit.size * 0.5 + Vec3::new(0.3, 0.0, 0.3);
                    if local.y.abs() > half.y + 1.0 {
                        continue;
                    }
                    if local.x.abs() > half.x || local.z.abs() > half.z {
                        // Отступление (просьба пользователя 19.11.2026, №318): у оригинала пешеход встаёт только
                        // касанием и стоит впритык — любое движение машины его давит. Идущий встаёт, если ближайшие
                        // `WALKER_GAP` м его пути входят в машину (стоящую или едущую); уходящий от неё — идёт.
                        if let Some(h) = heading {
                            let step = inv.transform_vector3(Vec3::new(h.x, 0.0, h.y) * crate::walkers::WALKER_GAP);
                            if crate::walkers::segment_hits_rect(glam::Vec2::new(local.x, local.z), glam::Vec2::new(step.x, step.z), glam::Vec2::new(half.x, half.z)) {
                                let rand = &mut sh.rand;
                                if let Some(a) = sh.world.walkers.get_mut(&id).and_then(|w| w.bump(&mut || rand.unit())) {
                                    sh.world.commands.push(crate::world::Command::NodeAction(id, a, true));
                                }
                            }
                        }
                        continue;
                    }
                    if self.physics.car_speed(&unit.car).abs() >= 0.1 {
                        killed.push((id, self.entities[n]));
                    } else {
                        let rand = &mut sh.rand;
                        if let Some(a) = sh.world.walkers.get_mut(&id).and_then(|w| w.bump(&mut || rand.unit())) {
                            sh.world.commands.push(crate::world::Command::NodeAction(id, a, true));
                        }
                    }
                    break;
                }
            }
        }
        // Наехавшую машину кукла не толкает: её расталкивает сам корпус.
        for (id, by) in killed {
            self.kill_walker(id, by, None, crate::anim::DEATH2);
        }
    }

    /// Гибель пешехода (`PhysicUnit::SetState(DEAD)`): событие смерти, у убитого игроком — статистика `PeoplesKilled`;
    /// тело становится куклой (`RagDoll`) с позой этого кадра и толчком `cause` (`m_initVelocities`), пешеход убирается.
    /// Узлу — действие гибели `action` (`SetProperty(8708)`: давят — `AT_DEATH2`, пуля и волна — `AT_DEATH1`): его эффекты
    /// в `animmodels.xml` — крик и стон (`ET_PS_MANDEATH`, `ET_PS_MANDEATH_GUN`).
    fn kill_walker(&mut self, id: i32, by: Option<i32>, cause: Option<(Vec3, f32)>, action: usize) {
        let Some(script) = self.script.as_ref() else { return };
        let mut sh = script.shared.borrow_mut();
        let sh = &mut *sh;
        let Some(w) = sh.world.walkers.get_mut(&id).filter(|w| w.dead.is_none()) else { return };
        w.dead = Some(60.0);
        self.pending_ragdolls.push((id, cause, action));
        let name = sh.world.get(id).map(|e| e.name.clone()).unwrap_or_default();
        if let Some(e) = sh.world.get_mut(id) {
            e.alive = false;
        }
        if by.is_some() && by == sh.world.player_vehicle() {
            let level = sh.world.level_name.clone();
            sh.world.stats.add_int(crate::stats::PEOPLES_KILLED, &level, 1);
        }
        self.dead_names.push(name);
    }

    /// Босс сцены или скрипта (`Boss03`): части по прототипу (`MainPartDescription`), тело без физики, логика с
    /// точками выпуска и стрельбы из сцены (`DronePlaces`, `ShootPlaces` — над землёй), анимации корпуса и отсека
    /// (`Boss03PrototypeInfo::RefreshFromXml`, `_InternalCreateVisualPart`), команда дронов (`CreateChildren`).
    #[allow(clippy::too_many_arguments)]
    fn spawn_boss03(&mut self, game: &Game, level: &Level, renderer: &mut Renderer, id: i32, proto: &str, pos: Vec3, rot: Quat, belong: i32) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let spec = match vehicle::static_parts(game, proto) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("босс {proto}: {e:#}");
                return;
            }
        };
        let mut unit = Unit::new(game, renderer, &mut self.physics, &spec, pos, rot, belong);
        let models: Vec<(usize, crate::formats::gam::Model, Mat4)> = spec
            .parts
            .iter()
            .enumerate()
            .filter(|(_, p)| !matches!(p.role, Role::Gun | Role::Detail) || p.parent.is_none())
            .filter_map(|(i, p)| Some((i, crate::formats::gam::Model::load(&game.model_file(&p.model)?).ok()?, p.local)))
            .collect();
        let refs: Vec<(usize, &crate::formats::gam::Model, Mat4)> = models.iter().map(|(i, m, l)| (*i, m, *l)).collect();
        let shaped = self.physics.make_flyer(&mut unit.car, &refs);
        if std::env::var_os("EXM_DEBUG_BOSS").is_some() {
            println!("босс {proto}: частей с геометрией столкновений {shaped} из {}", refs.len());
        }
        let num = |k: &str, v: f32| game.prototype_f32(proto, k).unwrap_or(v);
        let d = crate::bosses::Props::default();
        let mut props = crate::bosses::Props {
            drones: game.prototype_attr(proto, "DronePrototypes").unwrap_or("").split(|c: char| "(), ;\t".contains(c)).filter(|t| !t.is_empty()).map(str::to_string).collect(),
            max_drones: num("MaxDrones", d.max_drones as f32).max(0.0) as usize,
            max_health: num("MaxHealth", d.max_health),
            max_horiz_ang_vel: num("MaxHorizAngularVelocity", d.max_horiz_ang_vel),
            horiz_ang_acc: num("HorizAngularAcceleration", d.horiz_ang_acc),
            max_vert_ang_vel: num("MaxVertAngularVelocity", d.max_vert_ang_vel),
            vert_ang_acc: num("VertAngularAcceleration", d.vert_ang_acc),
            max_lin_vel: num("MaxLinearVelocity", d.max_lin_vel),
            lin_acc: num("LinearAcceleration", d.lin_acc),
            tilt: num("PathTrackTiltAngle", 0.0) * 0.017_453_292,
            max_shooting_time: num("MaxShootingTime", d.max_shooting_time),
            default_hover: num("DefaultHover", d.default_hover),
            hover_for_drones: num("HoverForPlacingDrones", d.hover_for_drones),
            ..d
        };
        // Точка выпуска на модели отсека (`GetBoneMatrixByName(LP_LOAD01)`).
        if let Some(model) = spec.parts.iter().find(|p| p.slot.eq_ignore_ascii_case(crate::bosses::DRONE_SPAWNER)).and_then(|p| game.model_file(&p.model)).and_then(|f| crate::formats::gam::Model::load(&f).ok()) {
            match model.load_point(crate::bosses::DRONE_LP) {
                Some(m) => {
                    let (_, r, t) = m.to_scale_rotation_translation();
                    (props.drone_pos, props.drone_rot) = (t, r);
                }
                None => println!("Error: LoadPoint not found! lp = {}", crate::bosses::DRONE_LP),
            }
        }
        let key_max = spec.parts.iter().filter(|p| crate::bosses::KEY_PARTS.iter().any(|k| p.slot.eq_ignore_ascii_case(k))).map(|p| p.durability).sum();
        let (path_name, drone_points, shoot_points) = {
            let sh = shared.borrow();
            let src = sh.world.src.get(&id);
            let points = |node: &str, hover: f32| -> Vec<Vec3> {
                src.and_then(|s| s.child(node))
                    .map(|n| {
                        n.children_named("Point")
                            .map(|p| {
                                let v = p.attr_floats("Pos").filter(|v| v.len() >= 3).map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], v[2]));
                                Vec3::new(v.x, level.terrain.height(v.x, v.z) + hover, v.z)
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            };
            (src.and_then(|s| s.attr("PathNameForFlyingWithWings")).unwrap_or("").to_string(), points("DronePlaces", props.hover_for_drones), points("ShootPlaces", props.default_hover))
        };
        let mut boss = crate::bosses::Boss03::new(props, pos, rot, path_name, drone_points, shoot_points, key_max);
        // Из сейва (`Boss03::LoadRuntimeValues`, `Boss03Part::LoadRuntimeValues`): ход, путь облёта, части — слетевшие
        // убираются, у уцелевших прочность и «бьётся ли». Наибольшая прочность ключевых частей — из сейва только у
        // полного (`_InternalPostLoad`: иначе — по прототипу).
        if let Some(node) = shared.borrow_mut().world.saved_bosses.remove(&id) {
            if let Some(rt) = node.child("Runtime") {
                let f = |k: &str, v: f32| rt.attr_f32(k).unwrap_or(v);
                let v = |k: &str, d: Vec3| rt.attr_floats(k).filter(|x| x.len() >= 3).map_or(d, |x| Vec3::new(x[0], x[1], x[2]));
                let i = |k: &str, d: i32| rt.attr(k).and_then(|x| x.trim().parse().ok()).unwrap_or(d);
                boss.health = f("Health", boss.health);
                boss.lin_vel = v("CurLinearVelocity", boss.lin_vel);
                boss.rel_ang_vel = v("CurRelAngularVelocity", boss.rel_ang_vel);
                boss.live = crate::bosses::Live::from_i32(i("LiveStatus", boss.live as i32));
                boss.drone = crate::bosses::Drone::from_i32(i("DroneSpawningStatus", boss.drone as i32));
                boss.drone_timeout = f("DronePlacingTimeout", boss.drone_timeout);
                boss.shooting_timeout = f("ShootingTimeout", boss.shooting_timeout);
                boss.path = crate::bosses::Path::from_i32(i("PathTrackingStatus", boss.path as i32));
                boss.destination = v("DesiredDestination", boss.destination);
                boss.direction = v("DesiredDirection", boss.direction);
                boss.fly_time = f("CurrentFlyTime", boss.fly_time);
                boss.key_max = f("KeyPartsMaxDurability", boss.key_max);
                boss.fly_path = rt.child("CurrentFlyPath").map(crate::cinematic::CameraPath::read);
            }
            let chassis = self.physics.car_transform(&unit.car);
            let mut seed = self.seed;
            for pn in node.child("Parts").map(|p| &p.children[..]).unwrap_or(&[]) {
                let Some(n) = unit.parts.iter().position(|p| p.attached() && p.slot.eq_ignore_ascii_case(&pn.name)) else { continue };
                if pn.attr("present").is_some_and(|v| matches!(v.trim(), "0" | "no" | "false")) {
                    unit.shed(&mut self.physics, n, None, chassis, &mut seed);
                    continue;
                }
                if let Some(d) = pn.attr_f32("Durability") {
                    unit.parts[n].durability = d;
                }
                if pn.child("Runtime").and_then(|r| r.attr("IsDamageable")).is_some_and(|v| matches!(v.trim(), "1" | "true")) {
                    boss.damageable.push(pn.name.clone());
                }
            }
            self.seed = seed;
        }
        unit.boss = Some(Box::new(boss));
        // Корпус крутит винты (`ATTACK1`) по кругу, отсек открывается и закрывается один раз.
        for piece in &mut unit.parts {
            let Some(h) = piece.handle else { continue };
            if piece.slot.eq_ignore_ascii_case(crate::bosses::MAIN) {
                renderer.set_dynamic_next(h, crate::anim::STAND2, Some(crate::anim::STAND2));
                renderer.set_dynamic_next(h, crate::anim::ATTACK1, Some(crate::anim::ATTACK1));
                piece.action = Some(crate::anim::ATTACK1);
            } else if piece.slot.eq_ignore_ascii_case(crate::bosses::DRONE_SPAWNER) {
                renderer.set_dynamic_next(h, crate::anim::MOVE1, None);
                renderer.set_dynamic_next(h, crate::anim::MOVE2, None);
            }
        }
        // Команда дронов — ребёнок босса (`AddChild` команды); нет её — заводится (`CreateChildren`).
        {
            let mut sh = shared.borrow_mut();
            sh.world.boss_max_drones.insert(id, unit.boss.as_ref().map_or(0, |b| b.props.max_drones));
            let has_team = sh.world.entities[id as usize].children.iter().any(|&c| sh.world.get(c).is_some_and(|e| e.alive && crate::script::is_team(&e.class)));
            if !has_team {
                let (class, kind) = sh.world.class_of("settlementTeam");
                let team = world::Entity::new(String::new(), "settlementTeam".into(), class, kind, -1, Some(id));
                sh.world.add(team);
            }
        }
        self.others.push(unit);
        self.entities.push(Some(id));
        let mut sh = shared.borrow_mut();
        if let Some(e) = sh.world.get_mut(id) {
            e.kind = Kind::Vehicle(Some(self.others.len()));
        }
    }

    /// Кран-босс сцены (`BossMetalArm`): модель с анимациями, атаки переходят в `STAND2`, а она встаёт на последнем
    /// кадре (`RefreshFromXml`); тело — геометрия модели; направление покоя — поставленное.
    #[allow(clippy::too_many_arguments)]
    fn spawn_arm(&mut self, game: &Game, renderer: &mut Renderer, id: i32, proto: &str, pos: Vec3, rot: Quat, belong: i32) {
        let Some(model) = game.prototype_model(proto).map(str::to_ascii_lowercase) else { return };
        let Some(gam) = game.model_file(&model).and_then(|f| crate::formats::gam::Model::load(&f).ok()) else { return };
        let props = arm_props(game, proto, "NumExplodedLoadsToDie");
        let handle = renderer.add_dynamic(game, &model);
        if let Some(h) = handle {
            for &(a, _) in &props.attacks {
                renderer.set_dynamic_next(h, a, Some(crate::anim::STAND2));
            }
            renderer.set_dynamic_next(h, crate::anim::STAND2, None);
            renderer.set_dynamic(h, Mat4::from_rotation_translation(rot, pos));
        }
        let mut logic = crate::bosses::MetalArm::new(props, rot * Vec3::Z);
        let (mut action, mut elapsed) = (crate::anim::STAND1, 0);
        // Из сейва (`LoadRuntimeValues`): груз в руке, стадия, бросок, сколько взорвано.
        if let Some(node) = self.script.as_ref().and_then(|s| s.shared.borrow_mut().world.saved_bosses.remove(&id)) {
            if let Some(rt) = node.child("Runtime") {
                let i = |k: &str, d: i32| rt.attr(k).and_then(|x| x.trim().parse().ok()).unwrap_or(d);
                logic.load = Some(i("LoadId", -1)).filter(|&l| l >= 0);
                logic.state = crate::bosses::Attack::from_i32(i("AttackState", 0));
                logic.cur_attack = usize::try_from(i("CurAttackAction", -1)).ok();
                logic.exploded = i("NumExplodedLoads", 0).max(0) as u32;
                logic.cur_exploded = i("CurLoadExploded", 0) != 0;
                // Анимация узла (`PhysicBody::LoadRuntimeValues`: `AnimAction`, потом `CurAnimTime`).
                action = usize::try_from(i("AnimAction", 0)).unwrap_or(0);
                elapsed = i("CurAnimTime", 0);
                if let Some(h) = handle {
                    renderer.set_dynamic_action(game, h, action, true);
                    renderer.set_dynamic_elapsed(h, elapsed);
                }
            }
        }
        let body = self.physics.add_kinematic_model(&gam, pos, rot);
        let mass = game.prototype_f32(proto, "Mass").unwrap_or(1.0);
        self.arms.push(Arm { id, model, handle, body, pos, belong, mass, logic, anim: None, lp: None, pending: None, action, elapsed, dying: false, dead: false, platform: None, load_velocity: Vec3::ZERO, effects: true, effects_pending: false, frame_to: None, net_elapsed: None });
    }

    /// Груз крана (`CreateNewObject` прототипа груза): объект реестра, модель, коробка по её габаритам.
    fn add_arm_load(&mut self, game: &Game, renderer: &mut Renderer, id: i32, proto: &str, pos: Vec3, rot: Quat) -> usize {
        let model = game.prototype_model(proto).map(str::to_ascii_lowercase).unwrap_or_default();
        let half = game.model_file(&model).and_then(|f| crate::formats::gam::Model::load(&f).ok()).map_or(Vec3::splat(0.5), |m| (Vec3::from(m.bbox_max) - Vec3::from(m.bbox_min)) * 0.5);
        let handle = renderer.add_dynamic(game, &model);
        let (body, collider) = self.physics.add_load(half, pos, rot);
        let health = game.prototype_f32(proto, "MaxHealth").unwrap_or(1.0);
        let blast = game.prototype_attr(proto, "BlastWavePrototype").and_then(|b| game.blast(b.trim()));
        let effect = game.prototype_attr(proto, "ExplosionEffect").unwrap_or("").trim().to_string();
        let mass = game.prototype_f32(proto, "Mass").unwrap_or(1.0);
        self.arm_loads.push(ArmLoad { id, handle, body, collider, health, mass, blast, effect, arm: None, mode: LOAD_NONE, velocity: Vec3::ZERO, last_fx: f64::MIN, gone: false });
        self.arm_loads.len() - 1
    }

    /// Груз из сейва: в руке своего крана (`LoadId`) или брошенный (`CollisionMode` 2) — свободным телом. Контейнер
    /// платформы твёрдый (`CollisionMode` 1): брошенный при гибели — свободным телом, иначе — неподвижным.
    fn restore_arm_load(&mut self, game: &Game, renderer: &mut Renderer, id: i32, proto: &str, pos: Vec3, rot: Quat) {
        let l = self.add_arm_load(game, renderer, id, proto, pos, rot);
        let saved = self.script.as_ref().and_then(|s| s.shared.borrow_mut().world.saved_bosses.remove(&id));
        let rt = saved.as_ref().and_then(|n| n.child("Runtime"));
        if let Some(h) = rt.and_then(|r| r.attr_f32("Health")) {
            self.arm_loads[l].health = h;
        }
        let mode = rt.and_then(|r| r.attr("CollisionMode")).and_then(|m| m.trim().parse::<u8>().ok()).unwrap_or(LOAD_NONE);
        let (body, collider, mass) = (self.arm_loads[l].body, self.arm_loads[l].collider, self.arm_loads[l].mass);
        let owner = self.platforms.iter().find(|p| p.logic.container == Some(id));
        if let Some(p) = owner {
            let thrown = p.logic.num_state > p.logic.props.states.len() as i32;
            if mode == LOAD_NORMAL {
                self.physics.solid_load(body, collider);
                if thrown {
                    self.physics.throw_load(body, collider, Vec3::ZERO, mass);
                }
            }
            self.arm_loads[l].mode = mode;
        } else if let Some(a) = self.arms.iter().position(|a| a.logic.load == Some(id)) {
            self.arm_loads[l].arm = Some(a);
        } else if mode == LOAD_EXPLODE {
            self.physics.throw_load(body, collider, Vec3::ZERO, mass);
            self.arm_loads[l].mode = LOAD_EXPLODE;
        }
    }

    /// Шаг кранов (`BossMetalArm::Update`), рук платформ (`BossArm::Update`, потом `Boss02Arm::Update`) и грузов:
    /// поворот, действия, подхват, груз на руке, бросок; брошенный груз взрывается при первом касании
    /// (`CollideBossMetalArmLoadWithObject`, `COLLIDE_EXPLODE`), твёрдый (`COLLIDE_NORMAL`) — искрит.
    fn step_arms(&mut self, game: &Game) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let player = (!self.player.dead).then(|| self.physics.car_transform(&self.player.car).w_axis.truncate());
        let guest = self.net.as_ref().is_some_and(|n| !n.host);
        let mut spawned = Vec::new();
        let network_players = self.net_player_cars();
        for a in 0..self.arms.len() {
            if guest { continue; }
            if self.arms[a].dead || self.arms[a].dying {
                continue;
            }
            // Рука платформы — на её точке `LP_GUN`, в покое смотрит, куда платформа (`GetOwner()->GetRotation()`).
            if let Some(p) = self.arms[a].platform {
                let pl = &self.platforms[p];
                (self.arms[a].pos, self.arms[a].logic.rest_dir) = (pl.gun.map_or(pl.pos, |m| m.w_axis.truncate()), pl.rot * Vec3::Z);
            }
            // Игрок — только враждебный (`CheckTolerance(…) >= RS_NEUTRAL` — кран стоит).
            let arm_pos = self.arms[a].pos;
            let enemy = player.into_iter().chain(network_players.iter().copied()).filter(|_| self.tolerance(self.arms[a].belong, self.player.belong) <= game::ENEMY)
                .min_by(|x, y| x.distance_squared(arm_pos).total_cmp(&y.distance_squared(arm_pos)));
            let (real_action, frame, frames) = self.arms[a].anim_now();
            let arm = &mut self.arms[a];
            let out = {
                let mut sh = shared.borrow_mut();
                let mut ctx = crate::bosses::ArmCtx { player: enemy, pos: arm.pos, real_action, frame, frames, animated: arm.anim.is_some() || arm.pending.is_some(), rand: &mut sh.rand };
                arm.logic.update(physics::STEP, &mut ctx)
            };
            if let Some(act) = out.action {
                arm.pending = Some(act);
            }
            if std::env::var_os("EXM_DEBUG_BOSS").is_some() && (self.clock * 60.0) as u64 % 60 == 0 {
                println!("кран {a}: {:?} бросок {:?} груз {:?} взорвано {} анимация {:?} рыск {:.0} точка руки {:.1?}", arm.logic.state, arm.logic.cur_attack, arm.logic.load, arm.logic.exploded, arm.anim, arm.logic.dir.x.atan2(arm.logic.dir.z).to_degrees(), arm.lp.map(|m| m.w_axis.truncate()));
            }
            let rot = Quat::from_rotation_y(arm.logic.dir.x.atan2(arm.logic.dir.z));
            let (pos, body, belong, lp, platform) = (arm.pos, arm.body, arm.belong, arm.lp, arm.platform);
            self.physics.place_car(body, pos, Some(rot));
            if platform.is_none() {
                if let Some(e) = shared.borrow_mut().world.get_mut(self.arms[a].id) {
                    e.rot = rot;
                }
            }
            // Подхват (`CreateNewObject` + подписка на гибель груза, `DisablePhysics`).
            if let Some(proto) = out.pick_up {
                let at = lp.map_or(pos, |m| m.w_axis.truncate());
                let id = {
                    let mut sh = shared.borrow_mut();
                    let (class, kind) = sh.world.class_of(&proto);
                    let mut e = world::Entity::new(String::new(), proto.clone(), class, kind, belong, None);
                    e.pos = at;
                    sh.world.add(e)
                };
                self.pick_ups.push((a, id, proto));
                self.arms[a].logic.load = Some(id);
                spawned.push(id);
            }
            if out.hold || out.throw_at.is_some() {
                self.hold_on_arm(a);
            }
            // Бросок: 50 м/с прямо в игрока, взрыв при касании; подписка на гибель снята.
            if let Some(target) = out.throw_at {
                if let Some(l) = self.arm_loads.iter().position(|l| l.arm == Some(a) && !l.gone) {
                    let at = self.physics.body_transform(self.arm_loads[l].body).w_axis.truncate();
                    let v = (target - at).normalize_or_zero() * 50.0;
                    let (body, collider, mass) = (self.arm_loads[l].body, self.arm_loads[l].collider, self.arm_loads[l].mass);
                    self.physics.throw_load(body, collider, v, mass);
                    (self.arm_loads[l].arm, self.arm_loads[l].mode) = (None, LOAD_EXPLODE);
                }
            }
            if out.drop {
                self.drop_from_arm(a);
            }
            // Своё действие руки платформы (`Boss02Arm::Update`).
            if let Some(p) = platform {
                let mut pout = crate::bosses::Boss02Out::default();
                {
                    let mut sh = shared.borrow_mut();
                    let pl = &mut self.platforms[p];
                    let mut ctx = crate::bosses::Boss02Ctx { player, pos: pl.pos, rot: pl.rot, frame, rand: &mut sh.rand };
                    pl.logic.update_arm(physics::STEP, &mut self.arms[a].logic, &mut ctx, &mut pout);
                }
                self.apply_platform_out(p, pout);
            }
        }
        for id in spawned { self.net_op_spawn(id); }
        if self.net.as_ref().is_some_and(|n| n.host && !n.guests.is_empty()) && (self.clock / physics::STEP as f64) as u64 % 4 == 0 {
            let mut ops = Vec::new();
            for arm in self.arms.iter().filter(|a| !a.dead && !a.dying) {
                ops.push(crate::net::Op::ArmState { id: arm.id, dir: arm.logic.dir.to_array(), action: arm.pending.unwrap_or(arm.action).min(u16::MAX as usize) as u16, elapsed: if arm.pending.is_some() { 0 } else { arm.elapsed }, exploded: arm.logic.exploded, load: arm.logic.load.unwrap_or(-1) });
            }
            for pl in &self.platforms {
                ops.push(crate::net::Op::PlatformState { id: pl.id, pos: pl.pos.to_array(), rot: pl.rot.to_array(), action: pl.pending.unwrap_or(pl.action).min(u16::MAX as usize) as u16, elapsed: if pl.pending.is_some() { 0 } else { pl.elapsed }, stage: pl.logic.num_state, dead: pl.dead });
            }
            for load in self.arm_loads.iter().filter(|l| !l.gone) {
                let (_, rot, pos) = self.physics.body_transform(load.body).to_scale_rotation_translation();
                ops.push(crate::net::Op::Move { id: load.id, pos: pos.to_array(), rot: rot.to_array() });
            }
            self.net.as_mut().unwrap().ops_out.extend(ops);
        }
        for l in 0..self.arm_loads.len() {
            if self.arm_loads[l].gone {
                continue;
            }
            if guest { continue; }
            match self.arm_loads[l].mode {
                LOAD_EXPLODE if self.physics.touching(self.arm_loads[l].collider) => self.explode_arm_load(game, l),
                // Искры (`CalcContactDeltaSpeed`: скорость сближения по нормали, своя — до шага; не чаще раза в 0,1 с).
                LOAD_NORMAL => {
                    let load = &self.arm_loads[l];
                    if let Some((at, normal, other)) = self.physics.load_contact(load.collider).filter(|_| self.clock - load.last_fx > 0.1) {
                        let speed = (load.velocity - other).dot(normal).abs();
                        if speed > 1.0 {
                            self.arm_loads[l].last_fx = self.clock;
                            self.effect(if speed > 10.0 { "ET_PS_STATICSSPARKLE" } else { "ET_PS_STATICSSPARKLE_SLOW" }, at);
                        }
                    }
                }
                _ => {}
            }
            if let Some(load) = self.arm_loads.get_mut(l).filter(|l| !l.gone) {
                load.velocity = self.physics.body_velocity(load.body);
            }
        }
        // Места грузов — в реестр (сейв).
        let mut sh = shared.borrow_mut();
        for l in self.arm_loads.iter().filter(|l| !l.gone) {
            let (_, r, t) = self.physics.body_transform(l.body).to_scale_rotation_translation();
            if let Some(e) = sh.world.get_mut(l.id) {
                (e.pos, e.rot) = (t, r);
            }
        }
    }

    /// Груз на точке руки (`_PlaceLoadOnLoadpoint`): скорость, с которой его несёт рука, запоминается — с ней он и
    /// уходит из руки (`m_curLoadVelocity`).
    fn hold_on_arm(&mut self, a: usize) {
        let arm = &self.arms[a];
        let load = arm.logic.load.or(self.arm_loads.iter().find(|l| l.arm == Some(a) && !l.gone).map(|l| l.id));
        let (Some(l), Some(m)) = (load.and_then(|id| self.arm_loads.iter().position(|l| l.id == id && !l.gone)), arm.lp) else { return };
        let (_, r, t) = m.to_scale_rotation_translation();
        let old = self.physics.body_transform(self.arm_loads[l].body).w_axis.truncate();
        self.arms[a].load_velocity = (t - old) / physics::STEP;
        self.physics.place_car(self.arm_loads[l].body, t, Some(r));
    }

    /// Груз из руки падает (`_SetAttackState(ATTACK_IDLE)`: `EnablePhysics`, `COLLIDE_EXPLODE`) — и взорвётся, коснувшись
    /// чего-нибудь.
    fn drop_from_arm(&mut self, a: usize) {
        for l in 0..self.arm_loads.len() {
            if self.arm_loads[l].arm == Some(a) && !self.arm_loads[l].gone {
                let (body, collider, mass) = (self.arm_loads[l].body, self.arm_loads[l].collider, self.arm_loads[l].mass);
                self.physics.throw_load(body, collider, Vec3::ZERO, mass);
                (self.arm_loads[l].arm, self.arm_loads[l].mode) = (None, LOAD_EXPLODE);
            }
        }
    }

    /// Платформа-босс сцены (`Boss02`): части прототипа — платформа (`PLATFORM`) и рука (`ARM`, `Boss02Arm`, на точке
    /// `LP_GUN` платформы), тела без физики из геометрии их моделей; стадии — свои у объекта сцены (как есть) или
    /// прототипа (от места объекта, с добавленной пустой). Контейнер — ребёнок-груз; на свежей карте он встаёт на точку
    /// `LP_LOAD01` платформы (`_PlaceContainerToInitialPosition`). Погибший на покинутой карте — в позе гибели, без
    /// контейнера (`_InternalCreateVisualPart`).
    #[allow(clippy::too_many_arguments)]
    fn spawn_platform(&mut self, game: &Game, level: &Level, renderer: &mut Renderer, id: i32, proto: &str, pos: Vec3, rot: Quat, belong: i32) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let parts: Vec<(String, String)> = game
            .prototype_chain(proto)
            .iter()
            .find_map(|p| p.child("Parts"))
            .map(|n| n.children_named("Part").filter_map(|p| Some((p.attr("id")?.trim().to_string(), p.attr("Prototype")?.trim().to_string()))).collect())
            .unwrap_or_default();
        let part = |slot: &str| parts.iter().find(|(s, _)| s.eq_ignore_ascii_case(slot)).map(|(_, p)| p.clone());
        let (Some(platform_proto), Some(arm_proto)) = (part("PLATFORM"), part("ARM")) else {
            eprintln!("босс {proto}: нет частей PLATFORM и ARM");
            return;
        };
        let model_of = |p: &str| {
            let m = game.prototype_model(p)?.to_ascii_lowercase();
            let gam = crate::formats::gam::Model::load(&game.model_file(&m)?).ok()?;
            Some((m, gam))
        };
        let (Some((platform_model, platform_gam)), Some((arm_model, arm_gam))) = (model_of(&platform_proto), model_of(&arm_proto)) else { return };
        // `SetPositionSelf` — на землю (`GetGroundPos`).
        let pos = Vec3::new(pos.x, level.terrain.height(pos.x, pos.z), pos.z);
        let action = |name: &str| crate::anim::ACTIONS.iter().position(|a| a.eq_ignore_ascii_case(name.trim()));
        let read_states = |n: &crate::formats::xml::Element| -> Vec<(Vec<String>, Vec3)> {
            n.children_named("State")
                .map(|s| {
                    let loads = s.attr("LoadPrototypes").unwrap_or("").split(|c: char| "(), ;\t".contains(c)).filter(|t| !t.is_empty()).map(str::to_string).collect();
                    let at = s.attr_floats("RelPos").filter(|v| v.len() >= 3).map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], v[2]));
                    (loads, at)
                })
                .collect()
        };
        let mut states = game.prototype_chain(proto).iter().find_map(|p| p.child("States")).map(read_states).unwrap_or_default();
        states.push((Vec::new(), Vec3::ZERO));
        let prototype_states = states.len();
        let scene = shared.borrow().world.src.get(&id).and_then(|s| s.child("States")).map(read_states);
        let states = match scene {
            Some(s) => s,
            None => states.into_iter().map(|(l, at)| (l, pos + rot * at)).collect(),
        };
        let frame = |k: &str| game.prototype_f32(&arm_proto, k).unwrap_or(0.0).max(0.0) as usize;
        let act = |k: &str| game.prototype_attr(&arm_proto, k).and_then(action).unwrap_or(crate::anim::STAND1);
        let props = crate::bosses::Boss02Props {
            speed: game.prototype_f32(proto, "Speed").unwrap_or(1.0),
            states,
            prototype_states,
            pick_block: frame("FrameToPickUpContainerForBlock"),
            release_block: frame("FrameToReleaseContainerForBlock"),
            pick_die: frame("FrameToPickUpContainerForDie"),
            release_die: frame("FrameToReleaseContainerForDie"),
            action_block: act("ActionForBlock"),
            action_die: act("ActionForDie"),
        };
        let mut logic = crate::bosses::Boss02::new(props);
        let mut arm = crate::bosses::MetalArm::part(arm_props(game, &arm_proto, "CriticalNumExplodedLoads"), rot * Vec3::Z);
        arm.props.loads.clear();
        let container = {
            let sh = shared.borrow();
            sh.world.get(id).and_then(|e| e.children.iter().copied().find(|&c| sh.world.get(c).is_some_and(|x| x.alive && x.class == "BossMetalArmLoad")))
        };
        logic.container = container;
        let handle = renderer.add_dynamic(game, &platform_model);
        let arm_handle = renderer.add_dynamic(game, &arm_model);
        // Анимации руки (`RefreshFromXml`): броски переходят в `STAND2`, она, перегораживание и гибель встают на последнем
        // кадре, езда (`ATTACK2`) — по кругу.
        if let Some(h) = arm_handle {
            for &(a, _) in &arm.props.attacks {
                renderer.set_dynamic_next(h, a, Some(crate::anim::STAND2));
            }
            renderer.set_dynamic_next(h, crate::anim::STAND2, None);
            renderer.set_dynamic_next(h, logic.props.action_block, None);
            renderer.set_dynamic_next(h, logic.props.action_die, None);
            renderer.set_dynamic_next(h, crate::anim::ATTACK2, Some(crate::anim::ATTACK2));
        }
        let place = Mat4::from_rotation_translation(rot, pos);
        let gun = platform_gam.load_point("LP_GUN").map(|m| place * m);
        let arm_pos = gun.map_or(pos, |m| m.w_axis.truncate());
        let (mut arm_action, mut arm_elapsed, mut action, mut elapsed) = (crate::anim::ATTACK2, 0, crate::anim::STAND1, 0);
        let mut effects = true;
        let saved = shared.borrow_mut().world.saved_bosses.remove(&id);
        let dead = shared.borrow().world.src.get(&id).and_then(|s| s.attr("Flags")).and_then(|f| f.trim().parse::<u32>().ok()).is_some_and(|f| f & 8 != 0);
        let runtime = saved.as_ref().and_then(|n| n.child("Runtime"));
        let num = |n: &crate::formats::xml::Element, k: &str, d: i32| n.attr(k).and_then(|x| x.trim().parse().ok()).unwrap_or(d);
        let vec = |n: &crate::formats::xml::Element, k: &str| n.attr_floats(k).filter(|v| v.len() >= 3).map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], v[2]));
        if let Some(rt) = runtime {
            // Полный сейв (`LoadRuntimeValues`): ход платформы, руки и их анимации.
            logic.num_state = num(rt, "NumState", -2);
            logic.moving = num(rt, "MoveState", 0) == 1;
            logic.velocity = vec(rt, "Velocity");
            let parts = saved.as_ref().and_then(|n| n.child("Parts"));
            if let Some(an) = parts.and_then(|p| p.child("ARM")) {
                effects = an.attr("EffectsEnabled").is_none_or(|v| v.trim() != "0");
                if let Some(rt) = an.child("Runtime") {
                    arm.load = Some(num(rt, "LoadId", -1)).filter(|&l| l >= 0);
                    arm.state = crate::bosses::Attack::from_i32(num(rt, "AttackState", 0));
                    arm.cur_attack = usize::try_from(num(rt, "CurAttackAction", -1)).ok();
                    arm.exploded = num(rt, "NumExplodedLoads", 0).max(0) as u32;
                    arm.cur_exploded = num(rt, "CurLoadExploded", 0) != 0;
                    arm.props.loads = rt.attr("LoadPrototypes").unwrap_or("").split(|c: char| "(), ;\t".contains(c)).filter(|t| !t.is_empty()).map(str::to_string).collect();
                    logic.custom = crate::bosses::Custom::from_i32(num(rt, "CustomState", 0));
                    logic.container = Some(num(rt, "ContainerId", -1)).filter(|&c| c >= 0);
                    arm_action = usize::try_from(num(rt, "AnimAction", 0)).unwrap_or(0);
                    arm_elapsed = num(rt, "CurAnimTime", 0);
                }
            }
            if let Some(rt) = parts.and_then(|p| p.child("PLATFORM")).and_then(|p| p.child("Runtime")) {
                action = usize::try_from(num(rt, "AnimAction", 0)).unwrap_or(0);
                elapsed = num(rt, "CurAnimTime", 0);
            }
            logic.effects = effects;
            if let Some(h) = arm_handle {
                if effects {
                    renderer.set_dynamic_action(game, h, arm_action, true);
                } else {
                    // Boss02Arm::_SetCustomNodeAction: при выключенных эффектах восстанавливается только анимация.
                    renderer.set_dynamic_effect_actions(game, h, &[crate::anim::DEATH2]);
                    renderer.set_dynamic_anim_action(h, arm_action, true);
                }
                renderer.set_dynamic_elapsed(h, arm_elapsed);
            }
            if let Some(h) = handle {
                if dead {
                    renderer.set_dynamic_anim_action(h, action, true);
                } else {
                    renderer.set_dynamic_action(game, h, action, true);
                }
                renderer.set_dynamic_elapsed(h, elapsed);
            }
        } else if dead {
            // Погиб, карта покинута (`SetToDeadPose`): гибель руки доиграна, эффекты погашены, контейнера нет.
            logic.num_state = logic.props.states.len() as i32 + 1;
            (logic.effects, effects, arm_action) = (false, false, logic.props.action_die);
            if let Some(h) = arm_handle {
                renderer.set_dynamic_effect_actions(game, h, &[crate::anim::DEATH2]);
                renderer.set_dynamic_anim_action(h, arm_action, true);
                renderer.set_dynamic_frame(h, usize::MAX);
            }
            if let Some(c) = logic.container.take() {
                shared.borrow_mut().world.remove(c);
            }
        } else {
            if let Some(h) = arm_handle {
                renderer.set_dynamic_action(game, h, arm_action, true);
            }
            if let Some(c) = container {
                match platform_gam.load_point("LP_LOAD01") {
                    Some(m) => {
                        let (_, r, t) = (place * m).to_scale_rotation_translation();
                        if let Some(e) = shared.borrow_mut().world.get_mut(c) {
                            (e.pos, e.rot) = (t, r);
                        }
                    }
                    None => println!("Error: LoadPoint not found: LP_LOAD01 for model '{platform_model}'"),
                }
            }
        }
        if let Some(h) = handle {
            renderer.set_dynamic(h, place);
        }
        let body = self.physics.add_kinematic_model(&platform_gam, pos, rot);
        let arm_body = self.physics.add_kinematic_model(&arm_gam, arm_pos, Quat::from_rotation_y(arm.dir.x.atan2(arm.dir.z)));
        let mass = game.prototype_f32(&arm_proto, "Mass").unwrap_or(1.0);
        let p = self.platforms.len();
        self.arms.push(Arm {
            id,
            model: arm_model,
            handle: arm_handle,
            body: arm_body,
            pos: arm_pos,
            belong,
            mass,
            logic: arm,
            anim: None,
            lp: None,
            pending: None,
            action: arm_action,
            elapsed: arm_elapsed,
            dying: false,
            dead: false,
            platform: Some(p),
            load_velocity: Vec3::ZERO,
            effects,
            effects_pending: false,
            frame_to: None,
            net_elapsed: None,
        });
        if let Some(e) = shared.borrow_mut().world.get_mut(id) {
            e.pos = pos;
        }
        self.platforms.push(Platform { id, handle, body, pos, rot, logic, arm: self.arms.len() - 1, gun, pending: None, action, elapsed, net_elapsed: None, dead, protos: (platform_proto, arm_proto) });
    }

    /// Приказ платформе: `NextState` (скрипт и `GE_BOSS_CRITICAL_LOADS_EXPLODED`), `SetJustMovedContainerToBlock`.
    fn platform_order(&mut self, p: usize, order: world::BossOrder) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let a = self.platforms[p].arm;
        let (_, frame, _) = self.arms[a].anim_now();
        let mut out = crate::bosses::Boss02Out::default();
        {
            let mut sh = shared.borrow_mut();
            let pl = &mut self.platforms[p];
            let arm = &mut self.arms[a].logic;
            match order {
                world::BossOrder::NextState => pl.logic.next_state(arm, pl.pos, &mut sh.rand, &mut out),
                world::BossOrder::JustMovedToBlock => pl.logic.just_moved_to_block(arm, frame, pl.pos, &mut sh.rand, &mut out),
                _ => {}
            }
        }
        self.apply_platform_out(p, out);
    }

    /// Платформа в сейв (`Boss02::SaveRuntimeValues`, части — `ComplexPhysicObj::SaveToXML`): стадия, едет ли, куда;
    /// у платформы — анимация, у руки — `BossArm` и `Boss02Arm` (своё действие, контейнер, эффекты). `true` — погибла
    /// (признак гибели во `Flags`).
    fn platform_nodes(&self, p: &Platform) -> (bool, Vec<crate::formats::xml::Element>) {
        use crate::formats::xml::Element;
        let v = |v: Vec3| format!("{:.3} {:.3} {:.3}", v.x, v.y, v.z);
        let arm = &self.arms[p.arm];
        let l = &arm.logic;
        let mut rt = Element::new("Runtime");
        rt.set("NumState", p.logic.num_state).set("MoveState", p.logic.moving as i32).set("Velocity", v(p.logic.velocity));
        let mut parts = Element::new("Parts");
        let anim = |n: &mut Element, action: usize, ms: i32| {
            let r = n.child_or_add("Runtime");
            if action != 0 {
                r.set("AnimAction", action);
            }
            r.set("CurAnimTime", ms);
        };
        let pn = parts.add(Element::new("PLATFORM"));
        pn.set("Belong", arm.belong).set("Prototype", &p.protos.0);
        anim(pn, p.action, p.elapsed);
        let an = parts.add(Element::new("ARM"));
        an.set("Belong", arm.belong).set("Prototype", &p.protos.1);
        if !arm.effects {
            an.set("EffectsEnabled", 0);
        }
        anim(an, arm.action, arm.elapsed);
        let r = an.child_or_add("Runtime");
        r.set("LoadId", l.load.unwrap_or(-1))
            .set("AttackState", l.state as i32)
            .set("CurAttackAction", l.cur_attack.map_or(-1, |c| c as i32))
            .set("NumExplodedLoads", l.exploded)
            .set("CurLoadExploded", l.cur_exploded as i32)
            .set("CurLoadVelocity", v(arm.load_velocity));
        if !l.props.loads.is_empty() {
            r.set("LoadPrototypes", l.props.loads.join(" "));
        }
        r.set("CustomState", p.logic.custom as i32).set("ContainerId", p.logic.container.unwrap_or(-1));
        (p.dead, vec![rt, parts])
    }

    /// Тарелка, её станция или дрон (`Boss04`, `Boss04Station`, `Boss04Drone`): части по прототипу
    /// (`MainPartDescription`), тело без физики. Части тарелки ни с чем не сталкиваются (`CollideBoss04Part…` —
    /// пустые обработчики), пули их находят. Тарелка без станций (не погибшая) заводит три (`_CreateStations`): в
    /// метре от себя через 120°, каждая смотрит наружу.
    #[allow(clippy::too_many_arguments)]
    fn spawn_ufo(&mut self, game: &Game, renderer: &mut Renderer, id: i32, proto: &str, pos: Vec3, rot: Quat, belong: i32, class: &str) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let spec = match vehicle::static_parts(game, proto) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("босс {proto}: {e:#}");
                return;
            }
        };
        let mut unit = Unit::new(game, renderer, &mut self.physics, &spec, pos, rot, belong);
        // `PhysicBody::_ApplyCurrentModelName`: узел каждой части встаёт с действием по умолчанию (`m_animAction`,
        // `m_effectAction` — `STAND1`) и его эффектами точек: выхлоп и гул станций (`ET_PS_BOSS04`), след дрона
        // (`PS_DRONE_TRAIL`), свечение его ствола (`ET_PS_DRONE_FIRE`). Бой машин ставит действия только кабине и
        // кузову (`push_effect_actions`) и стреляющим орудиям, поэтому станции были без эффектов, а след дрона — только
        // в очереди (№212).
        for p in unit.parts.iter_mut().filter(|p| p.action.is_none() && p.effects.is_none()) {
            p.action = Some(crate::anim::STAND1);
        }
        let models: Vec<(usize, crate::formats::gam::Model, Mat4)> = spec
            .parts
            .iter()
            .enumerate()
            .filter(|(_, p)| !matches!(p.role, Role::Gun | Role::Detail) || p.parent.is_none())
            .filter_map(|(i, p)| Some((i, crate::formats::gam::Model::load(&game.model_file(&p.model)?).ok()?, p.local)))
            .collect();
        let refs: Vec<(usize, &crate::formats::gam::Model, Mat4)> = models.iter().map(|(i, m, l)| (*i, m, *l)).collect();
        self.physics.make_flyer(&mut unit.car, &refs);
        if class == "Boss04" {
            self.physics.ghost_car(&unit.car);
        }
        let saved = shared.borrow_mut().world.saved_bosses.remove(&id);
        let rt = saved.as_ref().and_then(|n| n.child("Runtime"));
        let int = |k: &str, d: i32| rt.and_then(|r| r.attr(k)).and_then(|x| x.trim().parse().ok()).unwrap_or(d);
        let role = match class {
            "Boss04" => {
                // Точки выпуска дронов — на модели корпуса (`RefreshFromXml`: часть `MAIN`).
                let main = spec.parts.iter().find(|p| p.slot.eq_ignore_ascii_case("MAIN"));
                let main_model = main.and_then(|p| game.model_file(&p.model)).and_then(|f| crate::formats::gam::Model::load(&f).ok());
                let mut drone_points = Vec::new();
                for lp in tokens(game.prototype_attr(proto, "DroneSpawningLps").unwrap_or("")) {
                    match main_model.as_ref().and_then(|m| m.load_point(&lp)) {
                        Some(m) => {
                            let (_, r, t) = m.to_scale_rotation_translation();
                            drone_points.push((t, r));
                        }
                        None => println!("Error: LoadPoint not found! Model = '{}', lp = {lp}", main.map_or("", |p| p.model.as_str())),
                    }
                }
                let bindings = game
                    .prototype_chain(proto)
                    .iter()
                    .find_map(|p| p.child("StationToPartBindings"))
                    .map(|n| n.children_named("Station").map(|s| tokens(s.attr("Parts").unwrap_or(""))).collect())
                    .unwrap_or_default();
                let between: Vec<f32> = game.prototype_attr(proto, "TimeBetweenDrones").unwrap_or("").split_whitespace().filter_map(|x| x.parse().ok()).collect();
                let paths = shared.borrow().world.src.get(&id).and_then(|s| s.attr("PathNamesForDrones")).map(tokens).unwrap_or_default();
                let props = crate::bosses::Boss04Props {
                    drone: game.prototype_attr(proto, "DronePrototype").unwrap_or("").trim().to_string(),
                    time_between: (between.first().copied().unwrap_or(10.0), between.get(1).copied().unwrap_or(20.0)),
                    max_drones: game.prototype_f32(proto, "MaxDrones").unwrap_or(0.0).max(0.0) as usize,
                    drone_points,
                    bindings,
                    paths,
                };
                let mut logic = crate::bosses::Boss04::new(props);
                logic.state = crate::bosses::Ufo::from_i32(int("Boss04State", 0));
                let dead = logic.state == crate::bosses::Ufo::Dead;
                // Наибольшее здоровье станции (`Boss04StationPartPrototypeInfo::m_maxHealth`) — по её прототипу.
                let station = game.prototype_attr(proto, "StationPrototype").unwrap_or("").trim().to_string();
                let station_part = crate::generator::default_parts(game, &station).get("MAIN").cloned().unwrap_or_default();
                let station_model = game.prototype_model(&station_part).unwrap_or("").to_string();
                let station_max = station_groups(game, &station_model, &station_part, game.prototype_f32(&station_part, "Durability").unwrap_or(0.0)).1;
                let mut sh = shared.borrow_mut();
                let has = sh.world.get(id).is_some_and(|e| e.children.iter().any(|&c| sh.world.get(c).is_some_and(|x| x.alive && x.class == "Boss04Station")));
                if !dead && !has && !station.is_empty() {
                    for k in 0..3 {
                        let r = Quat::from_rotation_y(k as f32 * 2.094_395_2);
                        let (class, kind) = sh.world.class_of(&station);
                        let mut e = world::Entity::new(String::new(), station.clone(), class, kind, belong, Some(id));
                        (e.pos, e.rot) = (pos + r * Vec3::Z, r);
                        let s = sh.world.add(e);
                        sh.world.created.push(s);
                    }
                }
                UfoRole::Ship { logic, dead, station_max }
            }
            "Boss04Station" => {
                let main = spec.parts.iter().find(|p| p.slot.eq_ignore_ascii_case("MAIN"));
                let (critical, max) = main.map_or((Vec::new(), 0.0), |p| station_groups(game, &p.model, &p.prototype, p.durability));
                UfoRole::Station { critical, max, destroyed: int("IsDestroyed", 0) != 0 }
            }
            _ => {
                let path = rt.and_then(|r| r.attr("FlyPathName")).map(str::to_string).or_else(|| self.drone_paths.remove(&id)).unwrap_or_default();
                let mut d = crate::bosses::Boss04Drone::new(path, game.prototype_f32(proto, "MaxLinearVelocity").unwrap_or(0.0));
                if let Some(rt) = rt {
                    d.fly_time = rt.attr_f32("CurrentFlyTime").unwrap_or(0.0);
                    d.custom = int("CustomControl", 0) != 0;
                    d.fly_path = rt.child("CurrentFlyPath").map(crate::cinematic::CameraPath::read);
                }
                UfoRole::Drone(d)
            }
        };
        // Части из сейва: слетевшие — убираются, прочность, повреждения мешей.
        if let Some(node) = saved.as_ref() {
            let chassis = self.physics.car_transform(&unit.car);
            let mut seed = self.seed;
            let mut groups = Vec::new();
            for pn in node.child("Parts").map(|p| &p.children[..]).unwrap_or(&[]) {
                let Some(n) = unit.parts.iter().position(|p| p.attached() && p.slot.eq_ignore_ascii_case(&pn.name)) else { continue };
                if pn.attr("present").is_some_and(|v| matches!(v.trim(), "0" | "no" | "false")) {
                    unit.shed(&mut self.physics, n, None, chassis, &mut seed);
                    continue;
                }
                // `MaxDurability` — свойство части, отличное от прототипа (`Obj::SaveToXML`): у машин ИИ его задают скрипты
                // (`GetCabin():SetProperty`, №162).
                if let Some(m) = pn.attr_f32("MaxDurability") {
                    unit.parts[n].max_durability = m.max(0.0);
                }
                if let Some(d) = pn.attr_f32("Durability") {
                    unit.parts[n].durability = d;
                }
                if let Some(r) = pn.child("Runtime").filter(|r| r.attr("MpHealth0").is_some()) {
                    let health: Vec<Option<f32>> = (0..).map_while(|i| r.attr(&format!("MpHealth{i}")).map(|v| v.trim().parse().ok())).collect();
                    let cfg = r.attr("Cfg").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
                    groups.push((pn.name.clone(), health, cfg, Vec::new(), Vec::new(), Default::default()));
                }
            }
            self.seed = seed;
            unit.load_groups(game, renderer, &groups);
        }
        unit.ufo = Some(Box::new(role));
        self.others.push(unit);
        self.entities.push(Some(id));
        let mut sh = shared.borrow_mut();
        if let Some(e) = sh.world.get_mut(id) {
            e.kind = Kind::Vehicle(Some(self.others.len()));
        }
    }

    /// Станции или дроны тарелки по порядку (`m_stations`, `m_drones`: дети объекта, как их добавляли), что ещё в бою.
    fn ufo_children(&self, ship: i32, class: &str) -> Vec<usize> {
        let Some(script) = self.script.as_ref() else { return Vec::new() };
        let ids: Vec<i32> = {
            let sh = script.shared.borrow();
            sh.world.get(ship).map(|e| e.children.iter().copied().filter(|&c| sh.world.get(c).is_some_and(|x| x.alive && x.class == class)).collect()).unwrap_or_default()
        };
        ids.into_iter()
            .filter_map(|c| match self.who_of(c) {
                Some(Who::Other(i)) if !self.others[i].gone => Some(i),
                _ => None,
            })
            .collect()
    }

    /// Шаг тарелок (`Boss04::Update`, `Boss04StationPart::Update`, `Boss04Drone::Update`): станции ездят за корпусом
    /// (`SetPosition`, `SetRotation`), дроны выпускаются по таймеру, летят своим путём и бьют по игроку; сломанная
    /// станция роняет свои части; сбитый дрон разваливается.
    fn step_ufos(&mut self) {
        if self.net.as_ref().is_some_and(|n| !n.host) { return; }
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let player = (!self.player.dead).then(|| self.physics.car_transform(&self.player.car).w_axis.truncate());
        for i in 0..self.others.len() {
            if self.others[i].gone {
                continue;
            }
            let Some(mut role) = self.others[i].ufo.take() else { continue };
            let Some(id) = self.entity_of(Who::Other(i)) else {
                self.others[i].ufo = Some(role);
                continue;
            };
            let place = self.physics.car_transform(&self.others[i].car);
            let (_, rot, pos) = place.to_scale_rotation_translation();
            let mut broken = false;
            match role.as_mut() {
                // Станции за корпусом двигает сам `SetPosition`/`SetRotation` тарелки (`Boss04::SetPosition`).
                UfoRole::Ship { logic, .. } => {
                    let stations = self.ufo_children(id, "Boss04Station");
                    let drones = self.ufo_children(id, "Boss04Drone").len();
                    let out = logic.update(physics::STEP, drones, &mut shared.borrow_mut().rand);
                    // Дрон (`_SpawnDrone`): в точке выпуска корпуса, путь — случайный из путей объекта.
                    if let Some((rel_pos, rel_rot, path)) = out.drone {
                        let mut sh = shared.borrow_mut();
                        let proto = logic.props.drone.clone();
                        let (class, kind) = sh.world.class_of(&proto);
                        let mut e = world::Entity::new(String::new(), proto, class, kind, self.others[i].belong, Some(id));
                        (e.pos, e.rot) = (pos + rot * rel_pos, rot * rel_rot);
                        let d = sh.world.add(e);
                        sh.world.created.push(d);
                        drop(sh);
                        self.drone_paths.insert(d, path);
                    }
                    if std::env::var_os("EXM_DEBUG_BOSS").is_some() && (self.clock * 60.0) as u64 % 60 == 0 {
                        let health: Vec<String> = stations.iter().map(|&k| format!("{:.0}", self.station_health(k).1)).collect();
                        println!("тарелка {i}: {:?} место {pos:.1?} станции [{}] дронов {drones} до дрона {:.1}", logic.state, health.join(", "), logic.timeout);
                    }
                }
                UfoRole::Station { critical, destroyed, .. } => {
                    // `Boss04StationPart::Update`: все критические группы разбиты — станция сломана (`EvaluateToDead`).
                    if !*destroyed && self.station_broken(i, critical) {
                        (*destroyed, broken) = (true, true);
                    }
                }
                UfoRole::Drone(d) => {
                    let unit = &self.others[i];
                    let main = unit.parts.iter().position(|p| p.attached() && p.slot.eq_ignore_ascii_case("MAIN"));
                    if main.is_none_or(|n| unit.parts[n].durability <= 0.0) {
                        // Прочность главной части на нуле: остов, часть отлетает (`Flow` без скорости), дрон убран.
                        let mut seed = self.seed;
                        let unit = &mut self.others[i];
                        unit.skin_pending = Some(crate::skins::WRECK);
                        if let Some(n) = main {
                            unit.shed(&mut self.physics, n, Some(0.0), place, &mut seed);
                        }
                        self.seed = seed;
                        (unit.dead, unit.gone, unit.boss_aim) = (true, true, false);
                        self.physics.disable_car(&unit.car);
                        shared.borrow_mut().world.remove(id);
                    } else {
                        let out = {
                            let mut sh = shared.borrow_mut();
                            let sh = &mut *sh;
                            let root = sh.cine_root.clone();
                            let cine = &mut sh.cine;
                            let mut fly_path = |name: &str| cine.path_copy(name, &root);
                            d.update(physics::STEP, pos, rot, player, &mut fly_path)
                        };
                        // `AimAndFireFromWeapons(this, true, …)` по машине игрока — пока дрон не под рукой скрипта.
                        self.others[i].boss_aim = out.is_some() && player.is_some();
                        if std::env::var_os("EXM_DEBUG_BOSS").is_some() && (self.clock * 60.0) as u64 % 60 == 0 {
                            let u = &self.others[i];
                            println!("дрон {i}: орудий {} дальность {:.0} бьёт {} до игрока {:.0}", u.guns.len(), u.max_range(), u.boss_aim, player.map_or(-1.0, |p| p.distance(pos)));
                        }
                        if let Some((at, dir)) = out {
                            let r = dir.filter(|d| d.length_squared() > 1e-6).map_or(rot, look_rotation);
                            self.physics.fly_to(self.others[i].car.body(), at, r);
                        }
                    }
                }
            }
            self.others[i].ufo = Some(role);
            if broken {
                self.station_destroyed(id);
            }
        }
    }

    /// Критические группы станции разбиты все (`numDestroyed == m_prevMeshGroupInfos.size()`; без групп — сразу).
    fn station_broken(&self, i: usize, critical: &[usize]) -> bool {
        let p = self.others[i].parts.iter().find(|p| p.slot.eq_ignore_ascii_case("MAIN"));
        match p.and_then(|p| p.groups.as_ref()) {
            Some(g) => critical.iter().all(|&n| g.health.get(n).is_none_or(|h| *h < 1e-4)),
            None => critical.is_empty(),
        }
    }

    /// Здоровье станции (`Boss04StationPart::GetHealth`): наибольшее и сейчас — сумма её критических групп мешей.
    fn station_health(&self, i: usize) -> (f32, f32) {
        let Some(UfoRole::Station { critical, max, .. }) = self.others[i].ufo.as_deref() else { return (0.0, 0.0) };
        let p = self.others[i].parts.iter().find(|p| p.slot.eq_ignore_ascii_case("MAIN"));
        let cur = p.and_then(|p| p.groups.as_ref()).map_or(*max, |g| critical.iter().filter_map(|&n| g.health.get(n)).sum());
        (*max, cur)
    }

    /// Станция сломана (`GE_BOSS04_STATION_DESTROYED` → `_OnBoss04StationDestroyed`): у тарелки отлетают части,
    /// привязанные к станции по её порядку (`Flow` без скорости); сломаны все — гибель. Погибшая тарелка станций не
    /// держит — ей до них дела нет.
    fn station_destroyed(&mut self, station: i32) {
        let Some(ship) = self.script.as_ref().and_then(|s| s.shared.borrow().world.get(station).and_then(|e| e.parent)) else { return };
        let Some(Who::Other(s)) = self.who_of(ship) else { return };
        let stations = self.ufo_children(ship, "Boss04Station");
        let index = stations.iter().position(|&k| self.entity_of(Who::Other(k)) == Some(station));
        let all = stations.iter().all(|&k| matches!(self.others[k].ufo.as_deref(), Some(UfoRole::Station { destroyed: true, .. })));
        let Some(UfoRole::Ship { logic, dead: false, .. }) = self.others[s].ufo.as_deref_mut() else { return };
        let Some(index) = index else { return };
        let (parts, dead) = logic.station_destroyed(index, all);
        let mut seed = self.seed;
        let unit = &mut self.others[s];
        let chassis = self.physics.car_transform(&unit.car);
        for slot in parts {
            if let Some(n) = unit.parts.iter().position(|p| p.attached() && p.slot.eq_ignore_ascii_case(&slot)) {
                unit.shed(&mut self.physics, n, Some(0.0), chassis, &mut seed);
            }
        }
        self.seed = seed;
        if dead {
            self.ufo_die(s);
        }
    }

    /// Гибель тарелки (`_SetState(STATE_DEAD)`): станции отпущены (`RemoveChild`), дроны сбиты (урон 10⁹ по `MAIN`) и
    /// отпущены, `GE_OBJECT_DIE` (`_SetDeadStatus`); сама тарелка остаётся в мире — её ещё ведёт ролик.
    fn ufo_die(&mut self, s: usize) {
        let Some(UfoRole::Ship { logic, dead, .. }) = self.others[s].ufo.as_deref_mut() else { return };
        if *dead {
            return;
        }
        (*dead, logic.state) = (true, crate::bosses::Ufo::Dead);
        let Some(id) = self.entity_of(Who::Other(s)) else { return };
        for d in self.ufo_children(id, "Boss04Drone") {
            if let Some(p) = self.others[d].parts.iter_mut().find(|p| p.attached() && p.slot.eq_ignore_ascii_case("MAIN")) {
                p.durability = 0.0;
            }
        }
        let Some(script) = self.script.as_ref() else { return };
        let mut sh = script.shared.borrow_mut();
        let w = &mut sh.world;
        let kids: Vec<i32> = w.get(id).map(|e| e.children.iter().copied().filter(|&c| w.get(c).is_some_and(|x| matches!(x.class.as_str(), "Boss04Station" | "Boss04Drone"))).collect()).unwrap_or_default();
        for &c in &kids {
            if let Some(e) = w.get_mut(c) {
                e.parent = None;
            }
        }
        if let Some(e) = w.get_mut(id) {
            e.children.retain(|c| !kids.contains(c));
            if !e.name.is_empty() {
                self.dead_names.push(e.name.clone());
            }
        }
    }

    /// Урон тарелке, станции или дрону: прочность частей тарелки не бьётся (`Boss04Part::m_bIsDamageable` никто не
    /// включает); станция только ломает меши (`Boss04Station::InflictDamage` → `BreakModel` на весь урон); у дрона
    /// прочность задетой части — на весь урон, и меши ломаются (`Boss04Drone::InflictDamage`).
    fn hurt_ufo(&mut self, i: usize, part: usize, raw: f32, kind: usize, hit: Option<HitAt>) -> f32 {
        let raw = raw * std::env::var("EXM_DEBUG_BOSS_DAMAGE").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
        let unit = &mut self.others[i];
        if unit.gone || raw < 0.01 || unit.parts.is_empty() {
            return 0.0;
        }
        let mut part = part.min(unit.parts.len() - 1);
        while unit.parts[part].role == Role::Detail && part != 0 {
            part = unit.parts[part].parent.unwrap_or(0);
        }
        let (station, drone) = match unit.ufo.as_deref() {
            Some(UfoRole::Station { .. }) => (true, false),
            Some(UfoRole::Drone(_)) => (false, true),
            _ => return 0.0,
        };
        let piece = &mut unit.parts[part];
        let before = piece.durability;
        if drone {
            piece.durability = (before - raw).max(0.0);
        }
        if let (true, Some(hit)) = (station || drone, hit.filter(|_| kind != WATER)) {
            unit.breaks.push((part, hit, Some(raw)));
        }
        before - unit.parts[part].durability
    }

    /// Здоровье тарелки (`Boss04::GetHealth`, `GetMaxHealth`): у станций, что она держит, — сумма их здоровья; наибольшее
    /// — три наибольших здоровья станции.
    fn ufo_health(&self, i: usize) -> Option<(f32, f32)> {
        let Some(UfoRole::Ship { station_max, .. }) = self.others[i].ufo.as_deref() else { return None };
        let id = self.entity_of(Who::Other(i))?;
        let cur = self.ufo_children(id, "Boss04Station").into_iter().map(|k| self.station_health(k).1).sum();
        Some((station_max * 3.0, cur))
    }

    /// Тарелка, станция или дрон в сейв (`SaveRuntimeValues`: `Boss04State`; `IsDestroyed`; путь дрона); части — слетевшие
    /// `present="0"`, у станции — повреждения мешей (`MpHealth<i>`, `Cfg`), у дрона — прочность. `true` — тарелка погибла.
    fn ufo_nodes(&self, game: &Game, i: usize) -> (bool, Vec<crate::formats::xml::Element>) {
        use crate::formats::xml::Element;
        let unit = &self.others[i];
        let mut rt = Element::new("Runtime");
        let mut dead = false;
        match unit.ufo.as_deref() {
            Some(UfoRole::Ship { logic, dead: d, .. }) => {
                rt.set("Boss04State", logic.state as i32);
                dead = *d;
            }
            Some(UfoRole::Station { destroyed, .. }) => {
                rt.set("IsDestroyed", *destroyed as i32);
            }
            Some(UfoRole::Drone(d)) => {
                rt.set("FlyPathName", &d.path_name).set("CurrentFlyTime", format!("{:.3}", d.fly_time)).set("CustomControl", d.custom as i32);
                if let Some(p) = &d.fly_path {
                    p.save_xml(rt.add(Element::new("CurrentFlyPath")));
                }
            }
            None => {}
        }
        let mut parts = Element::new("Parts");
        let mut seen = HashSet::new();
        for p in unit.parts.iter().filter(|p| !p.slot.is_empty() && p.role != Role::Detail && seen.insert(p.slot.to_ascii_uppercase())) {
            let pn = parts.add(Element::new(&p.slot));
            pn.set("present", p.attached() as i32);
            if !p.attached() {
                continue;
            }
            pn.set("Belong", unit.belong).set("Prototype", &p.prototype).set("Durability", format!("{:.3}", p.durability));
            if (p.max_durability - game.prototype_f32(&p.prototype, "Durability").unwrap_or(0.0)).abs() > 0.001 {
                pn.set("MaxDurability", format!("{:.3}", p.max_durability));
            }
            let r = pn.add(Element::new("Runtime"));
            let Some(model) = crate::breakage::model(game, &p.model) else { continue };
            if let Some(g) = p.groups.clone().or_else(|| crate::breakage::Groups::new(game, &model, &p.prototype, p.max_durability)) {
                let cfg = g.cfg(&model);
                if cfg != 0 {
                    r.set("Cfg", cfg);
                }
                for (n, h) in g.health.iter().enumerate() {
                    r.set(&format!("MpHealth{n}"), format!("{h:.3}"));
                }
            }
        }
        (dead, vec![rt, parts])
    }

    /// Шаг платформ (`Boss02::Update`): ждут игрока, едут к точке стадии — по земле, без поворота.
    fn step_platforms(&mut self, level: &Level) {
        if self.net.as_ref().is_some_and(|n| !n.host) { return; }
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let player = (!self.player.dead).then(|| self.physics.car_transform(&self.player.car).w_axis.truncate());
        let network_players = self.net_player_cars();
        for p in 0..self.platforms.len() {
            if self.platforms[p].dead {
                continue;
            }
            let a = self.platforms[p].arm;
            let origin = self.platforms[p].pos;
            let player = player.into_iter().chain(network_players.iter().copied()).min_by(|a, b| a.distance_squared(origin).total_cmp(&b.distance_squared(origin)));
            let (_, frame, _) = self.arms[a].anim_now();
            let mut out = {
                let mut sh = shared.borrow_mut();
                let pl = &mut self.platforms[p];
                let mut ctx = crate::bosses::Boss02Ctx { player, pos: pl.pos, rot: pl.rot, frame, rand: &mut sh.rand };
                pl.logic.update(physics::STEP, &mut self.arms[a].logic, &mut ctx)
            };
            if let Some(to) = out.step_to.take() {
                let pl = &mut self.platforms[p];
                pl.pos = Vec3::new(to.x, level.terrain.height(to.x, to.z), to.z);
                self.physics.place_car(pl.body, pl.pos, Some(pl.rot));
                if let Some(e) = shared.borrow_mut().world.get_mut(pl.id) {
                    e.pos = pl.pos;
                }
            }
            self.apply_platform_out(p, out);
            if std::env::var_os("EXM_DEBUG_BOSS").is_some() && (self.clock * 60.0) as u64 % 60 == 0 {
                let pl = &self.platforms[p];
                println!("платформа {p}: стадия {} едет {} своё {:?} рука {:?} груз {:?} взорвано {} кадр {frame} место {:.1?}", pl.logic.num_state, pl.logic.moving, pl.logic.custom, self.arms[a].logic.state, self.arms[a].logic.load, self.arms[a].logic.exploded, pl.pos);
            }
        }
    }

    /// Веления платформы: себе и руке — действия, руке — уронить груз, прыгнуть на кадр, погасить эффекты; контейнеру —
    /// в руку твёрдым без физики (`COLLIDE_NORMAL`, `DisablePhysics`), держать, бросить с размаха (`EnablePhysics`);
    /// гибель (`_SetDeadStatus` → `GE_OBJECT_DIE`: объект остаётся в мире).
    fn apply_platform_out(&mut self, p: usize, out: crate::bosses::Boss02Out) {
        let a = self.platforms[p].arm;
        if let Some(act) = out.platform_action {
            self.platforms[p].pending = Some(act);
        }
        if let Some(act) = out.arm.action {
            self.arms[a].pending = Some(act);
        }
        if out.arm.drop {
            self.drop_from_arm(a);
        }
        let container = self.platforms[p].logic.container.and_then(|id| self.arm_loads.iter().position(|l| l.id == id && !l.gone));
        if let Some(l) = container {
            let (body, collider, mass) = (self.arm_loads[l].body, self.arm_loads[l].collider, self.arm_loads[l].mass);
            if out.pick_container {
                self.physics.solid_load(body, collider);
                self.arm_loads[l].mode = LOAD_NORMAL;
            }
            if out.hold_container {
                self.hold_on_arm(a);
            }
            if out.throw_container {
                let v = self.arms[a].load_velocity;
                self.physics.throw_load(body, collider, v, mass);
            }
        }
        if out.effects_off {
            (self.arms[a].effects, self.arms[a].effects_pending) = (false, true);
        }
        if let Some(f) = out.arm_frame {
            self.arms[a].frame_to = Some(f);
        }
        if out.dead && !self.platforms[p].dead {
            self.platforms[p].dead = true;
            let id = self.platforms[p].id;
            let name = self.script.as_ref().and_then(|s| s.shared.borrow().world.get(id).map(|e| e.name.clone())).unwrap_or_default();
            if !name.is_empty() {
                self.dead_names.push(name);
            }
        }
    }

    /// Урон грузу (`hp`): на нуле — взрыв. Груз в руке — то, через что бьют босса: `EXM_DEBUG_BOSS_DAMAGE` множит и его.
    fn hurt_arm_load(&mut self, game: &Game, l: usize, damage: f32) {
        let damage = damage * std::env::var("EXM_DEBUG_BOSS_DAMAGE").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
        let load = &mut self.arm_loads[l];
        if load.gone || damage <= 0.0 {
            return;
        }
        load.health = (load.health - damage).max(0.0);
        if load.health <= 0.0 {
            self.explode_arm_load(game, l);
        }
    }

    /// Взрыв груза (`BossMetalArmLoad::Explode`): эффект, волна, объект убирается. В руке крана — кран засчитывает его
    /// (`_OnObjectDie`), хватит — гибнет.
    fn explode_arm_load(&mut self, _game: &Game, l: usize) {
        let load = &mut self.arm_loads[l];
        if load.gone {
            return;
        }
        load.gone = true;
        let at = self.physics.body_transform(load.body).w_axis.truncate();
        let (effect, blast, arm, id, body) = (load.effect.clone(), load.blast, load.arm, load.id, load.body);
        if let Some(net) = self.net.as_mut().filter(|n| n.host) { net.ops_out.push(crate::net::Op::Kill { id }); }
        self.effect(&effect, at);
        if let Some(blast) = blast {
            self.waves.push(Wave { at, blast, attacker: None, gun: None });
        }
        self.physics.remove_body(body);
        if let Some(script) = self.script.as_ref() {
            if let Some(e) = script.shared.borrow_mut().world.get_mut(id) {
                e.alive = false;
            }
        }
        if let Some(a) = arm {
            if self.arms[a].logic.load_exploded() {
                match self.arms[a].platform {
                    // `GE_BOSS_CRITICAL_LOADS_EXPLODED` → `Boss02::NextState`.
                    Some(p) => self.platform_order(p, world::BossOrder::NextState),
                    None => self.arm_die(a),
                }
            }
        }
    }

    /// Гибель крана (`BossMetalArm::Die`): эффект взрыва, объект убирается (`GE_OBJECT_DIE`), модель — эффекты гибели
    /// (`SetNodeEffectAction(DEATH1)`) и обломки (`CreateBrokenObj` своей же модели) — в `sync`.
    fn arm_die(&mut self, a: usize) {
        let arm = &mut self.arms[a];
        if arm.dead || arm.dying {
            return;
        }
        arm.dying = true;
        let (pos, effect, id, body) = (arm.pos, arm.logic.props.explosion_effect.clone(), arm.id, arm.body);
        if let Some(net) = self.net.as_mut().filter(|n| n.host) { net.ops_out.push(crate::net::Op::Kill { id }); }
        self.effect(&effect, pos);
        self.physics.remove_body(body);
        if let Some(script) = self.script.as_ref() {
            let mut sh = script.shared.borrow_mut();
            if let Some(e) = sh.world.get_mut(id) {
                e.alive = false;
                if !e.name.is_empty() {
                    self.dead_names.push(e.name.clone());
                }
            }
        }
    }

    /// Краны, платформы, грузы и обломки — рендеру: место, действия, ход анимации и точки (руки, `LP_GUN`
    /// платформы) — обратно в бой.
    fn sync_arms(&mut self, game: &Game, renderer: &mut Renderer) {
        for pl in self.platforms.iter_mut() {
            let Some(h) = pl.handle else { continue };
            renderer.set_dynamic(h, Mat4::from_rotation_translation(pl.rot, pl.pos));
            if let Some(act) = pl.pending.take() {
                renderer.set_dynamic_action(game, h, act, true);
                pl.action = act;
            }
            if let Some(ms) = pl.net_elapsed.take() { renderer.set_dynamic_elapsed(h, ms.max(0)); }
            pl.elapsed = renderer.dynamic_elapsed(h);
            pl.gun = renderer.dynamic_lp_pose(h, "LP_GUN").or(pl.gun);
        }
        if self.net.as_ref().is_some_and(|n| !n.host) {
            for arm in &mut self.arms {
                if let Some(pl) = arm.platform.and_then(|i| self.platforms.get(i)) {
                    arm.pos = pl.gun.map_or(pl.pos, |m| m.w_axis.truncate());
                    let rot = Quat::from_rotation_y(arm.logic.dir.x.atan2(arm.logic.dir.z));
                    self.physics.place_car(arm.body, arm.pos, Some(rot));
                }
            }
        }
        for (a, proto) in std::mem::take(&mut self.pick_ups).into_iter().map(|(a, id, p)| ((a, id), p)) {
            let (a, id) = a;
            let at = self.arms[a].lp.unwrap_or(Mat4::from_translation(self.arms[a].pos));
            let (_, r, t) = at.to_scale_rotation_translation();
            let l = self.add_arm_load(game, renderer, id, &proto, t, r);
            self.arm_loads[l].arm = Some(a);
        }
        for a in 0..self.arms.len() {
            let arm = &mut self.arms[a];
            let Some(h) = arm.handle else { continue };
            if arm.dead {
                continue;
            }
            let rot = Quat::from_rotation_y(arm.logic.dir.x.atan2(arm.logic.dir.z));
            let world = Mat4::from_rotation_translation(rot, arm.pos);
            renderer.set_dynamic(h, world);
            if let Some(act) = arm.pending.take() {
                if arm.effects {
                    renderer.set_dynamic_action(game, h, act, false);
                } else {
                    renderer.set_dynamic_anim_action(h, act, false);
                }
                arm.action = act;
            }
            if std::mem::take(&mut arm.effects_pending) {
                renderer.set_dynamic_effect_actions(game, h, &[crate::anim::DEATH2]);
            }
            if let Some(f) = arm.frame_to.take() {
                renderer.set_dynamic_frame(h, f);
            }
            if let Some(ms) = arm.net_elapsed.take() { renderer.set_dynamic_elapsed(h, ms.max(0)); }
            arm.anim = renderer.dynamic_anim(h);
            arm.elapsed = renderer.dynamic_elapsed(h);
            arm.lp = renderer.dynamic_lp_pose(h, &arm.logic.props.load_point);
            if arm.dying {
                arm.dead = true;
                renderer.set_dynamic_effect_actions(game, h, &[crate::anim::DEATH1]);
                let (model, mass) = (arm.model.clone(), arm.mass);
                self.spawn_composite(game, renderer, &model, Some(h), world, mass, None);
            }
        }
        for load in self.arm_loads.iter_mut() {
            let Some(h) = load.handle else { continue };
            if load.gone {
                renderer.release_dynamic(h);
                load.handle = None;
                continue;
            }
            renderer.set_dynamic(h, self.physics.body_transform(load.body));
        }
        self.arm_loads.retain(|l| !l.gone || l.handle.is_some());
    }

    /// Кукла (`JointedObj::Init`): объект реестра `proto`, узел `handle` (взят у погибшего — с его позой) или новый
    /// узел модели. Тело на каждую геометрию кости — доля массы по объёму, на месте кости; якорь на каждый корень; шарнир
    /// `Universal` к ближайшей вверх кости с геометрией (или к якорю корня) с упорами из пределов костей. Провод
    /// (`as_rope`) вытянут по Z в `stretch` раз, его звено на корне ни с чем не сталкивается (держит провод), кости между
    /// звеньями идут по сплайну. `None` — у модели нет геометрий костей.
    #[allow(clippy::too_many_arguments)]
    fn spawn_ragdoll(&mut self, game: &Game, renderer: &mut Renderer, proto: &str, model: &str, handle: Option<usize>, world: Mat4, mass: f32, stretch: f32, as_rope: bool, id: Option<i32>) -> Option<usize> {
        use crate::ragdoll::{self, Link};
        let gam = game.model_file(model).and_then(|f| crate::formats::gam::Model::load(&f).ok());
        let handle = handle.or_else(|| renderer.add_dynamic_look(game, model, 0, 0));
        let pose = handle.and_then(|h| renderer.dynamic_pose(h));
        let (Some(gam), Some(handle), Some(mut pose)) = (gam.filter(|g| !g.hier_geoms.is_empty()), handle, pose) else {
            if let Some(h) = handle {
                renderer.release_dynamic(h);
            }
            return None;
        };
        if (stretch - 1.0).abs() > 1e-5 {
            for m in &mut pose {
                m.w_axis.z *= stretch;
            }
        }
        let (_, rot, pos) = world.to_scale_rotation_translation();
        let world = Mat4::from_rotation_translation(rot, pos);
        let bone_at = |b: usize| pose.get(b).copied().unwrap_or(Mat4::IDENTITY);
        let total: f32 = gam.hier_geoms.iter().map(|(g, _)| g.sizes[0] * g.sizes[1] * g.sizes[2]).sum::<f32>().max(1e-6);
        let mut members = Vec::new();
        for i in 0..gam.hier_geoms.len() {
            let (bone, geom, size) = ragdoll::geom_offset(&gam, i);
            let solid = !(as_rope && !ragdoll::has_parent(&gam, bone));
            let body = self.physics.spawn_ragdoll_member(world * bone_at(bone) * geom, size, size.x * size.y * size.z / total * mass, as_rope, solid, true);
            members.push((body, true));
        }
        let extras: Vec<(usize, physics::RigidBodyHandle)> = ragdoll::roots(&gam)
            .into_iter()
            .map(|r| (r, self.physics.spawn_ragdoll_member(Mat4::from_translation((world * bone_at(r)).w_axis.truncate()), Vec3::splat(0.1), 1.0, as_rope, false, false)))
            .collect();
        for (i, &(member, _)) in members.iter().enumerate() {
            let (bone, geom, _) = ragdoll::geom_offset(&gam, i);
            let other = match ragdoll::link(&gam, i) {
                Link::Geom(j) => Some(members[j].0),
                Link::Root(r) => extras.iter().find(|e| e.0 == r).map(|e| e.1),
            };
            let Some(other) = other else { continue };
            let anchor = (world * bone_at(bone)).w_axis.truncate();
            match ragdoll::parent(&gam, bone) {
                // Оси — Y и Z кости в позе покоя под нынешним родителем, тело на время установки — в этой позе.
                Some(p) => {
                    let b = &gam.bones[bone];
                    let rest = world * bone_at(p) * Mat4::from_rotation_translation(Quat::from_array(b.rotation), Vec3::from(b.translation));
                    let (_, r, _) = rest.to_scale_rotation_translation();
                    self.physics.universal_joint(other, member, Mat4::from_rotation_translation(r, anchor), rest * geom, Some(ragdoll::limits(&gam, bone)));
                }
                // Кость-корень: оси ODE по умолчанию (X и Y мира), без упоров.
                None => {
                    let frame = Mat4::from_cols(Vec3::Z.extend(0.0), Vec3::X.extend(0.0), Vec3::Y.extend(0.0), anchor.extend(1.0));
                    let now = self.physics.body_transform(member);
                    self.physics.universal_joint(other, member, frame, now, None);
                }
            }
        }
        if std::env::var_os("EXM_DEBUG_RAGDOLL").is_some() {
            for i in 0..gam.hier_geoms.len() {
                let (bone, _, size) = ragdoll::geom_offset(&gam, i);
                println!("  кукла {model}: геометрия {i} кость {} ({bone}) размер {size:.2?} к {:?} упоры {:.2?}", gam.bones[bone].name, ragdoll::link(&gam, i), ragdoll::limits(&gam, bone));
            }
        }
        let splines = if as_rope {
            let jointed: Vec<usize> = gam.hier_geoms.iter().map(|(_, b)| *b as usize).collect();
            ragdoll::spline_neighbours(&gam, &jointed)
        } else {
            Vec::new()
        };
        let id = match id {
            Some(id) => id,
            None => {
                let script = self.script.as_ref()?;
                let mut sh = script.shared.borrow_mut();
                let (class, kind) = sh.world.class_of(proto);
                let mut e = world::Entity::new(String::new(), proto.to_string(), class, kind, -1, None);
                (e.pos, e.rot) = (pos, rot);
                sh.world.add(e)
            }
        };
        self.ragdolls.push(Ragdoll {
            id,
            handle,
            model: std::sync::Arc::new(gam),
            model_name: model.to_string(),
            members,
            extras,
            externals: Vec::new(),
            splines,
            origin: world,
            mass,
            stretch,
            as_rope,
            enabled: true,
            dies_at: None,
            test_visibility: false,
        });
        Some(self.ragdolls.len() - 1)
    }

    /// `JointedObj::AddExternalJoint`: тело на кости-точке `lp` (первая её геометрия) висит в точке мира `at` на теле
    /// `attach` или, без него, на мире.
    fn add_external_joint(&mut self, r: usize, attach: Option<physics::RigidBodyHandle>, at: Vec3, lp: &str) {
        let rg = &self.ragdolls[r];
        let Some(bone) = rg.model.bones.iter().position(|b| b.name.eq_ignore_ascii_case(lp)) else { return };
        let Some(i) = rg.model.hier_geoms.iter().position(|(_, b)| *b as usize == bone) else { return };
        let member = rg.members[i].0;
        let joint = self.physics.ball_joint(attach, member, at);
        self.ragdolls[r].externals.push((joint, at, lp.to_string(), attach.is_none()));
    }

    /// Кукла из сейва (`JointedObj::_InternalPostLoad`): собрана заново из модели в начале координат, тела — на
    /// записанные места со своими скоростями, внешние шарниры — к миру (как у оригинала), таймеры — оставшиеся.
    fn load_ragdoll(&mut self, game: &Game, renderer: &mut Renderer, id: i32, proto: &str, node: &crate::formats::xml::Element) {
        let Some(rt) = node.child("Runtime") else { return };
        let f = |k: &str, d: f32| rt.attr_f32(k).unwrap_or(d);
        let flag = |k: &str| rt.attr(k).is_some_and(|v| matches!(v.trim(), "1" | "true"));
        let vec = |k: &str| rt.attr_floats(k).filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2]));
        let quat = |k: &str| rt.attr_floats(k).filter(|v| v.len() >= 4).map(|v| Quat::from_xyzw(v[0], v[1], v[2], v[3]).normalize());
        let Some(model) = rt.attr("ModelName").map(|m| m.trim().to_ascii_lowercase()).filter(|m| !m.is_empty()) else { return };
        let Some(r) = self.spawn_ragdoll(game, renderer, proto, &model, None, Mat4::IDENTITY, f("Mass", 10.0), f("Strech", 1.0), flag("AsRope"), Some(id)) else { return };
        let state = |prefix: String| Some((vec(&format!("{prefix}_Pos"))?, quat(&format!("{prefix}_Rot"))?, vec(&format!("{prefix}_LinVel")).unwrap_or_default(), vec(&format!("{prefix}_Ang_vel")).unwrap_or_default()));
        let members: Vec<physics::RigidBodyHandle> = self.ragdolls[r].members.iter().map(|m| m.0).collect();
        for (i, body) in members.into_iter().enumerate() {
            if let Some((p, q, v, w)) = state(format!("Member_{i}")) {
                self.physics.set_body_state(body, p, q, v, w);
            }
        }
        for n in 0..rt.attr("ESize").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0) {
            let bone = rt.attr(&format!("EMember_{n}_Idx")).and_then(|v| v.trim().parse::<usize>().ok());
            let body = bone.and_then(|b| self.ragdolls[r].extras.iter().find(|e| e.0 == b)).map(|e| e.1);
            if let (Some(body), Some((p, q, v, w))) = (body, state(format!("EMember_{n}"))) {
                self.physics.set_body_state(body, p, q, v, w);
            }
        }
        for i in 0..rt.attr("EJSize").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0) {
            let (Some(at), Some(lp)) = (vec(&format!("EJoint_{i}_Pos")), rt.attr(&format!("EJoint_{i}_LpName"))) else { continue };
            self.add_external_joint(r, None, at, lp.trim());
            if let Some(x) = self.ragdolls[r].externals.last_mut() {
                x.3 = flag(&format!("EJoint_{i}_Static"));
            }
        }
        if flag("DeadTimeActive") {
            (self.ragdolls[r].dies_at, self.ragdolls[r].test_visibility) = (Some(self.clock + f("DeadTimer", 0.0) as f64), flag("TestVisibility"));
        }
        if rt.attr("Enabled").is_some_and(|v| matches!(v.trim(), "0" | "false")) {
            let rg = &mut self.ragdolls[r];
            rg.enabled = false;
            let bodies: Vec<physics::RigidBodyHandle> = rg.members.iter().map(|m| m.0).chain(rg.extras.iter().map(|e| e.1)).collect();
            for b in bodies {
                self.physics.set_body_enabled(b, false);
            }
        }
    }

    /// Ход куклы для сейва (`JointedObj::SaveRuntimeValues`).
    fn ragdoll_nodes(&self, rg: &Ragdoll) -> (bool, Vec<crate::formats::xml::Element>) {
        let v = |v: Vec3| format!("{:.3} {:.3} {:.3}", v.x, v.y, v.z);
        let mut rt = crate::formats::xml::Element::new("Runtime");
        let left = rg.dies_at.map(|t| (t - self.clock).max(0.0));
        rt.set("DeadTimeActive", left.is_some() as i32);
        if let Some(t) = left {
            rt.set("DeadTimer", format!("{t:.3}")).set("TestVisibility", rg.test_visibility as i32);
        }
        rt.set("DisableTimeActive", 0)
            .set("AsRope", rg.as_rope as i32)
            .set("Enabled", rg.enabled as i32)
            .set("ModelName", &rg.model_name)
            .set("Mass", format!("{:.3}", rg.mass))
            .set("Size", rg.members.len())
            .set("ESize", rg.extras.len());
        let mut put = |rt: &mut crate::formats::xml::Element, prefix: String, body: physics::RigidBodyHandle| {
            let (_, q, p) = self.physics.body_transform(body).to_scale_rotation_translation();
            let (lin, ang) = self.physics.body_velocities(body);
            rt.set(&format!("{prefix}_Pos"), v(p))
                .set(&format!("{prefix}_Rot"), format!("{:.3} {:.3} {:.3} {:.3}", q.x, q.y, q.z, q.w))
                .set(&format!("{prefix}_LinVel"), v(lin))
                .set(&format!("{prefix}_Ang_vel"), v(ang));
        };
        for (i, m) in rg.members.iter().enumerate() {
            put(&mut rt, format!("Member_{i}"), m.0);
        }
        for (n, (bone, body)) in rg.extras.iter().enumerate() {
            put(&mut rt, format!("EMember_{n}"), *body);
            rt.set(&format!("EMember_{n}_Idx"), *bone);
        }
        rt.set("Strech", format!("{:.3}", rg.stretch));
        if !rg.externals.is_empty() {
            rt.set("EJSize", rg.externals.len());
            for (i, (_, at, lp, statics)) in rg.externals.iter().enumerate() {
                rt.set(&format!("EJoint_{i}_Pos"), v(*at)).set(&format!("EJoint_{i}_LpName"), lp).set(&format!("EJoint_{i}_Static"), *statics as i32);
            }
        }
        (false, vec![rt])
    }

    /// Ломаемый объект расстановки `placement` сорван (`keep_end`) или убран: провода на нём рвутся (`RopeObj::BreakOff`)
    /// — модель провода прячется, вместо неё — кукла-верёвка `brokenRope` из модели обрыва, вытянутая так же, концы
    /// (`LP_PART01`, `LP_PART02`) — на точках привязки: на этом объекте, если он сорван, на мире — у другого столба
    /// (и у опор статики); на убранном объекте конец свободен. Уже оборванные провода, висевшие на этом объекте как на
    /// мире, переходят на его тело (`ReattachExternalJoint`).
    fn break_ropes(&mut self, game: &Game, level: &Level, renderer: &mut Renderer, placement: usize, keep_end: bool) {
        let p = &level.placements[placement];
        let name = &p.object;
        if name.is_empty() {
            return;
        }
        let body = if keep_end { self.physics.breakable_body(placement) } else { None };
        for rope in self.rope_links.remove(&name.to_ascii_lowercase()).unwrap_or_default() {
            let Some(r) = self.ragdolls.iter().position(|x| x.id == rope) else { continue };
            // В сейве оба конца могут стать креплениями к миру. Переносим ближний к этому столбу конец.
            let Some(end) = self.ragdolls[r].externals.iter_mut().filter(|e| e.3)
                .min_by(|a, b| a.1.distance_squared(p.pos).total_cmp(&b.1.distance_squared(p.pos))) else { continue };
            if let Some(new) = body.and_then(|body| self.physics.reattach_ball_joint(end.0, body)) {
                end.0 = new;
                end.3 = false;
            }
        }
        let wires: Vec<usize> = (0..level.wires.len()).filter(|w| !self.broken_wires.contains(w) && level.wires[*w].posts.iter().any(|p| p.0.eq_ignore_ascii_case(name))).collect();
        for w in wires {
            let wire = &level.wires[w];
            let Some(model) = wire.broken_model.clone() else { continue };
            self.broken_wires.insert(w);
            let p = &level.placements[wire.placement];
            renderer.set_placement(wire.placement, Mat4::from_scale(Vec3::ZERO));
            self.remove_wire_object(wire);
            let Some(r) = self.spawn_ragdoll(game, renderer, "brokenRope", &model, None, Mat4::from_rotation_translation(p.rot, p.pos), 1.0, p.scale.z, true, None) else { continue };
            let id = self.ragdolls[r].id;
            for (j, (post, at)) in wire.posts.iter().enumerate() {
                let this = post.eq_ignore_ascii_case(name);
                if this && !keep_end {
                    continue;
                }
                self.add_external_joint(r, if this { body } else { None }, *at, &format!("LP_PART0{}", j + 1));
                if !this && !post.is_empty() {
                    self.rope_links.entry(post.to_ascii_lowercase()).or_default().push(id);
                }
            }
            (self.ragdolls[r].dies_at, self.ragdolls[r].test_visibility) = (Some(self.clock + 60.0), true);
        }
    }

    /// Объект провода в реестре (`RopeObj::BreakOff` → `Remove`): узнаётся по точке привязки первого столба — в сейв он
    /// больше не попадает.
    fn remove_wire_object(&mut self, wire: &crate::level::Wire) {
        let Some(script) = self.script.as_ref() else { return };
        let mut sh = script.shared.borrow_mut();
        let tie = wire.posts[0].1;
        let found = sh.world.entities.iter().find(|e| {
            e.alive && e.class == "RopeObj" && sh.world.src.get(&e.id).and_then(|n| n.children_named("Post").next()).and_then(|p| p.attr_floats("PostTiePos")).is_some_and(|v| v.len() >= 3 && Vec3::new(v[0], v[1], v[2]).distance(tie) < 0.01)
        });
        if let Some(id) = found.map(|e| e.id) {
            sh.world.remove(id);
        }
    }

    /// `JointedObj::InitImpulses`: каждое тело — прочь от `from` по линии к середине куклы, вверх всегда (взрыв сверху
    /// не вбивает тело в землю).
    fn ragdoll_impulse(&mut self, r: usize, from: Vec3, force: f32) {
        let rg = &self.ragdolls[r];
        let mut dir = (rg.origin.w_axis.truncate() - from).normalize_or_zero();
        dir.y = dir.y.abs();
        if std::env::var_os("EXM_DEBUG_RAGDOLL").is_some() {
            println!("кукла {r}: толчок {force:.1} по {dir:.2?}");
        }
        let bodies: Vec<physics::RigidBodyHandle> = rg.members.iter().map(|m| m.0).chain(rg.extras.iter().map(|e| e.1)).collect();
        for b in bodies {
            self.physics.push_body(b, dir * force);
        }
    }

    /// Куклы (`JointedObj::Update`): погибшие пешеходы становятся куклами; кости — за телами; тело, снесённое за край
    /// карты, выключается; улёгшаяся на землю кукла (кроме провода) выключается целиком (`CheckDisablePhysics`); по
    /// таймеру — убирается, а с проверкой видимости — только когда её не видно.
    fn sync_ragdolls(&mut self, game: &Game, level: &Level, renderer: &mut Renderer) {
        if let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) {
            let sh = shared.borrow();
            for id in std::mem::take(&mut self.placed_moves) {
                let (Some(&h), Some(e)) = (self.placed_models.get(&id), sh.world.get(id)) else { continue };
                let at = Mat4::from_scale_rotation_translation(Vec3::splat(e.scale), e.rot, e.pos);
                renderer.set_dynamic(h, at);
                if let Some(&body) = self.walker_bodies.get(&id) {
                    self.physics.place_car(body, e.pos, Some(e.rot));
                }
                if let Some((model, colliders)) = self.scripted_breakables.get_mut(&id) {
                    self.physics.remove_colliders(colliders);
                    *colliders = self.physics.add_scripted_breakable(game, id, &e.prototype, model, at);
                }
                // Твёрдая пустышка поехала: её геометрия переходит с неподвижного мира на своё кинематическое тело.
                if let Some(&body) = self.moving_solids.get(&id) {
                    self.physics.place_car(body, e.pos, Some(e.rot));
                } else if self.placed_at.get(&id).is_some_and(|&(p, r)| p.distance(e.pos) > 0.01 || r.angle_between(e.rot) > 0.001) {
                    let colliders = self.placed_solids.remove(&id).unwrap_or_default();
                    self.physics.remove_colliders(&colliders);
                    let model = e.model.clone().or_else(|| game.prototype_model(&e.prototype).map(str::to_ascii_lowercase));
                    if let Some(m) = model.and_then(|m| game.model_file(&m)).and_then(|f| crate::formats::gam::Model::load(&f).ok()) {
                        let body = self.physics.add_kinematic_model(&m, e.pos, e.rot);
                        self.moving_solids.insert(id, body);
                    }
                }
            }
            // Пешеход убран (конец ли пути, скрипт ли) — его тела больше нет.
            let gone: Vec<i32> = self.walker_bodies.keys().copied().filter(|&id| !sh.world.get(id).is_some_and(|e| e.alive)).collect();
            drop(sh);
            for id in gone {
                if let Some(body) = self.walker_bodies.remove(&id) {
                    self.physics.remove_body(body);
                }
                self.walker_colliders.retain(|_, w| *w != id);
            }
        }
        for (id, cause, action) in std::mem::take(&mut self.pending_ragdolls) {
            let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { break };
            let Some((pos, rot, proto, model)) = shared.borrow().world.get(id).map(|e| (e.pos, e.rot, e.prototype.clone(), e.model.clone())) else { continue };
            let model = model.or_else(|| game.prototype_model(&proto).map(str::to_ascii_lowercase));
            // Узел пешехода переходит кукле (`m_physicBody->m_Node = nullptr`), пешеход убирается.
            if let (Some(model), Some(handle)) = (model, self.placed_models.remove(&id)) {
                let mass = game.prototype_f32(&proto, "Mass").unwrap_or(1.0);
                renderer.set_dynamic_effect_actions(game, handle, &[action]);
                if let Some(r) = self.spawn_ragdoll(game, renderer, "RagDoll", &model, Some(handle), Mat4::from_rotation_translation(rot, pos), mass, 1.0, false, None) {
                    if let Some((at, force)) = cause {
                        self.ragdoll_impulse(r, at, force);
                    }
                    (self.ragdolls[r].dies_at, self.ragdolls[r].test_visibility) = (Some(self.clock + 60.0), true);
                }
            }
            let mut sh = shared.borrow_mut();
            sh.world.walkers.remove(&id);
            sh.world.commands.push(Command::Kill(id));
        }
        let size = level.terrain.world_size();
        let mut gone = Vec::new();
        for (r, rg) in self.ragdolls.iter_mut().enumerate() {
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            let mut bodies = Vec::with_capacity(rg.members.len());
            for m in rg.members.iter_mut() {
                let at = self.physics.body_transform(m.0);
                let p = at.w_axis.truncate();
                if m.1 && (p.x < 0.0 || p.z < 0.0 || p.x >= size || p.z >= size || p.y <= -1000.0 || p.y >= 10000.0) {
                    m.1 = false;
                    self.physics.set_body_enabled(m.0, false);
                }
                bodies.push(m.1.then_some(at));
                if m.1 {
                    (lo, hi) = (lo.min(p), hi.max(p));
                }
            }
            let center = if lo.x <= hi.x { (lo + hi) * 0.5 } else { rg.origin.w_axis.truncate() };
            if std::env::var_os("EXM_DEBUG_RAGDOLL").is_some() && (self.clock * 60.0).round() as u64 % 60 == 0 {
                let ground = level.terrain.height(center.x, center.z);
                // Наибольшая скорость звена и самое глубокое под рельефом (№251: провода «летают»).
                let (mut fast, mut deep) = (0.0f32, 0.0f32);
                for m in rg.members.iter().filter(|m| m.1) {
                    let p = self.physics.body_transform(m.0).w_axis.truncate();
                    fast = fast.max(self.physics.body_velocities(m.0).0.length());
                    deep = deep.max(level.terrain.height(p.x, p.z) - p.y);
                }
                println!("кукла {r} ({}): середина {center:.2?} над землёй {:.2} размах {:.2?} тел {} якорей {} включена {} быстрейшее звено {fast:.1} м/с глубже всех под землёй {deep:.2}", rg.model_name, center.y - ground, hi - lo, rg.members.len(), rg.extras.len(), rg.enabled);
            }
            if rg.enabled {
                let pose = crate::ragdoll::pose(&rg.model, &bodies, rg.origin, &rg.splines);
                let base = Mat4::from_translation(center);
                let inv = base.inverse();
                renderer.set_dynamic(rg.handle, base);
                renderer.set_dynamic_pose(rg.handle, pose.into_iter().map(|m| inv * m).collect());
                // Улеглась: каждое тело почти стоит и лежит у земли — физика выключается (провод держат шарниры).
                if !rg.as_rope {
                    let resting = rg.members.iter().filter(|m| m.1).all(|m| {
                        let (v, w) = self.physics.body_velocities(m.0);
                        let p = self.physics.body_transform(m.0).w_axis.truncate();
                        v.length_squared() <= 0.01 && w.length_squared() <= 0.2 && (p.y - level.terrain.height(p.x, p.z)).abs() <= 0.2
                    });
                    if resting {
                        rg.enabled = false;
                        for b in rg.members.iter().map(|m| m.0).chain(rg.extras.iter().map(|e| e.1)) {
                            self.physics.set_body_enabled(b, false);
                        }
                    }
                }
            }
            if rg.dies_at.is_some_and(|t| self.clock >= t) && !(rg.test_visibility && renderer.sphere_visible(center, (hi - lo).length().max(1.0) * 0.5 + 1.0)) {
                gone.push(r);
            }
        }
        for r in gone.into_iter().rev() {
            let rg = self.ragdolls.remove(r);
            for b in rg.members.iter().map(|m| m.0).chain(rg.extras.iter().map(|e| e.1)) {
                self.physics.remove_body(b);
            }
            renderer.release_dynamic(rg.handle);
            if let Some(s) = self.script.as_ref() {
                s.shared.borrow_mut().world.remove(rg.id);
            }
        }
    }

    /// Разобрать модель на обломки (`CreateBrokenObj` → `CompositeObj::Init`): объект `BrokenModel` реестра (`id` — из
    /// сейва), узел `handle` (взят у хозяина — с его позой) или новый узел модели; каждая геометрия кости — коробка своей
    /// доли массы (по объёму) на месте кости в нынешней позе, обломки друг друга не задевают; модель дальше рисуется по
    /// ним. Лежит минуту и убирается, когда её не видно (`SetDeadTimer(60000, true)`). `None` — у модели нет геометрий
    /// костей (`Remove`).
    #[allow(clippy::too_many_arguments)]
    fn spawn_composite(&mut self, game: &Game, renderer: &mut Renderer, model: &str, handle: Option<usize>, world: Mat4, mass: f32, id: Option<i32>) -> Option<usize> {
        let gam = game.model_file(model).and_then(|f| crate::formats::gam::Model::load(&f).ok());
        // Узел хозяина — с его позой костей; новый узел (`CreateEffectNode`) до первого хода стоит в позе покоя модели
        // (`m_curMatrix` костей): ключи анимации обломков (у забора — все кости в начале модели) ещё не приложены.
        let fresh = handle.is_none();
        let handle = handle.or_else(|| renderer.add_dynamic(game, model));
        let pose = handle.and_then(|h| renderer.dynamic_pose(h)).map(|p| if fresh { gam.as_ref().map_or(p.clone(), |g| (0..p.len()).map(|i| g.bone_matrix(i)).collect()) } else { p });
        let (Some(gam), Some(handle), Some(pose)) = (gam.filter(|g| !g.hier_geoms.is_empty()), handle, pose) else {
            if let Some(h) = handle {
                renderer.release_dynamic(h);
            }
            return None;
        };
        let (_, rot, pos) = world.to_scale_rotation_translation();
        let total: f32 = gam.hier_geoms.iter().map(|(g, _)| g.sizes[0] * g.sizes[1] * g.sizes[2]).sum::<f32>().max(1e-6);
        let mut members = Vec::new();
        for (g, bone) in &gam.hier_geoms {
            let bone = usize::try_from(*bone).unwrap_or(0);
            let bone_pose = pose.get(bone).copied().unwrap_or(Mat4::IDENTITY);
            let [x, y, z, w] = g.rotation;
            let r = Quat::from_xyzw(x, y, z, w);
            let r = if r.length_squared() > 1e-6 { r.normalize() } else { Quat::IDENTITY };
            let geom = Mat4::from_rotation_translation(r, Vec3::from(g.translation));
            let size = Vec3::from(g.sizes);
            let share = size.x * size.y * size.z / total * mass;
            let bone_world = world * bone_pose;
            let (scale, rotation, position) = (bone_world * geom).to_scale_rotation_translation();
            let body_world = Mat4::from_rotation_translation(rotation, position);
            if std::env::var_os("EXM_DEBUG_BREAK").is_some() {
                println!("  обломок кости {bone} ({}): {:.1} {:.1} {:.1}, масштаб {:.2?}", gam.bones.get(bone).map_or("", |b| b.name.as_str()), position.x, position.y, position.z, scale);
            }
            let body = self.physics.spawn_member(body_world, size * scale.abs() * 0.5, share);
            members.push(CompositeMember { body, bone, bone_from_body: body_world.inverse() * bone_world, mass: share, off: false, lost: false });
        }
        let id = match id {
            Some(id) => id,
            None => {
                let script = self.script.as_ref()?;
                let mut sh = script.shared.borrow_mut();
                let (class, kind) = sh.world.class_of("BrokenModel");
                let mut e = world::Entity::new(String::new(), "BrokenModel".to_string(), class, kind, -1, None);
                (e.pos, e.rot) = (pos, rot);
                sh.world.add(e)
            }
        };
        if std::env::var_os("EXM_DEBUG_BREAK").is_some() {
            println!("обломки {model} ({id}): геометрий {}, костей {}, масса {mass:.1}, место {pos:.2?}", gam.hier_geoms.len(), gam.bones.len());
        }
        renderer.set_dynamic(handle, world);
        self.composites.push(Composite { id, handle, model: std::sync::Arc::new(gam), model_name: model.to_string(), members, origin: world, mass, dies_at: Some(self.clock + 60.0), test_visibility: true, born: self.clock });
        Some(self.composites.len() - 1)
    }

    /// `CompositeObj::InitImpulses`: каждый обломок — прочь от причины `from` силой `force` (вверх — всегда), и вращение
    /// со скоростью «сила / масса обломка» вокруг случайной оси (`rand()` трижды — все её части положительны).
    fn composite_impulse(&mut self, c: usize, from: Vec3, force: f32) {
        let shared = self.script.as_ref().map(|s| s.shared.clone());
        let rand = || shared.as_ref().map_or(0, |s| s.borrow_mut().rand.next()) as f32;
        for m in &self.composites[c].members {
            let p = self.physics.body_transform(m.body).w_axis.truncate();
            let dir = (p - from).normalize_or_zero();
            self.physics.push_body(m.body, Vec3::new(dir.x * force, dir.y.abs() * force, dir.z * force));
            let axis = Vec3::new(rand(), rand(), rand()).normalize_or_zero();
            self.physics.set_body_angvel(m.body, axis * (force / m.mass.max(1e-3)));
        }
        if std::env::var_os("EXM_DEBUG_BREAK").is_some() {
            println!("обломки {}: толчок {force:.1} от {from:.2?}", self.composites[c].model_name);
        }
    }

    /// Обломки (`CompositeObj::Update`): кости с геометрией — за своими коробками, прочие — в позе покоя под родителем,
    /// корни — где модель стояла. Обломок за краем карты выключается и не входит в габарит (`RecalcBoundBox`); улёгшийся
    /// (почти стоит и не вертится) у земли выключается, над землёй — засыпает до касания (`CheckDisablePhysics`). По
    /// таймеру — убираются, с проверкой видимости — только когда их не видно.
    fn sync_composites(&mut self, level: &Level, renderer: &mut Renderer) {
        let size = level.terrain.world_size();
        let mut gone = Vec::new();
        for (k, c) in self.composites.iter_mut().enumerate() {
            // `CheckDisablePhysics` у оригинала идёт в `Update` после шага мира, когда новый обломок уже падает. Здесь
            // обломок можно увидеть раньше первого шага — с нулевой скоростью он уснул бы в воздухе (мост r1m3,
            // незадетые куски столба).
            let stepped = self.clock > c.born;
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            let mut world = vec![None; c.model.bones.len()];
            for m in c.members.iter_mut() {
                // Рельеф оригинала выталкивает тело только вверх (глубина касания — по высоте над точкой), а рельеф
                // rapier тело, чья середина ушла под поверхность, выталкивает вниз — сквозь землю. У вкопанной модели
                // (бочка стоит в земле на треть метра) так проваливаются нижние обломки: они встают на поверхность.
                if !m.off {
                    let p = self.physics.body_transform(m.body).w_axis.truncate();
                    let ground = level.terrain.height(p.x, p.z);
                    if p.y < ground {
                        self.physics.lift_body(m.body, ground);
                    }
                }
                let at = self.physics.body_transform(m.body);
                let p = at.w_axis.truncate();
                if !m.lost && (p.x < 0.0 || p.z < 0.0 || p.x >= size || p.z >= size || p.y <= -1000.0 || p.y >= 10000.0) {
                    (m.lost, m.off) = (true, true);
                    self.physics.set_body_enabled(m.body, false);
                }
                if let Some(w) = world.get_mut(m.bone) {
                    *w = Some(at * m.bone_from_body);
                }

                if !m.lost {
                    (lo, hi) = (lo.min(p), hi.max(p));
                }
                if m.off || !stepped || !self.physics.body_awake(m.body) {
                    continue;
                }
                let (v, w) = self.physics.body_velocities(m.body);
                if v.length_squared() >= 0.008 || w.length_squared() >= 0.2 {
                    continue;
                }
                if (p.y - level.terrain.height(p.x, p.z)).abs() >= 0.2 {
                    self.physics.sleep_body(m.body);
                } else {
                    m.off = true;
                    self.physics.set_body_enabled(m.body, false);
                }
            }
            fn resolve(i: usize, model: &crate::formats::gam::Model, origin: Mat4, world: &mut [Option<Mat4>], depth: usize) -> Mat4 {
                if let Some(m) = world[i] {
                    return m;
                }
                let b = &model.bones[i];
                let local = Mat4::from_rotation_translation(Quat::from_array(b.rotation), Vec3::from(b.translation));
                let parent = usize::try_from(b.parent).ok().filter(|&p| p < world.len() && p != i && depth < 64);
                let m = match parent {
                    Some(p) => resolve(p, model, origin, world, depth + 1) * local,
                    None => origin * local,
                };
                world[i] = Some(m);
                m
            }
            let center = if lo.x <= hi.x { (lo + hi) * 0.5 } else { c.origin.w_axis.truncate() };
            let base = Mat4::from_translation(center);
            let inv = base.inverse();
            let pose: Vec<Mat4> = (0..c.model.bones.len()).map(|i| inv * resolve(i, &c.model, c.origin, &mut world, 0)).collect();
            renderer.set_dynamic(c.handle, base);
            renderer.set_dynamic_pose(c.handle, pose);
            let radius = if lo.x <= hi.x { (hi - lo).length() * 0.5 } else { 0.0 } + 1.0;
            if c.dies_at.is_some_and(|t| self.clock >= t) && !(c.test_visibility && renderer.sphere_visible(center, radius)) {
                gone.push(k);
            }
        }
        for k in gone.into_iter().rev() {
            let c = self.composites.remove(k);
            for m in &c.members {
                self.physics.remove_body(m.body);
            }
            renderer.release_dynamic(c.handle);
            if let Some(s) = self.script.as_ref() {
                s.shared.borrow_mut().world.remove(c.id);
            }
        }
    }

    /// Ход обломков для сейва (`CompositeObj::SaveRuntimeValues`).
    fn composite_nodes(&self, c: &Composite) -> (bool, Vec<crate::formats::xml::Element>) {
        let v = |v: Vec3| format!("{:.3} {:.3} {:.3}", v.x, v.y, v.z);
        let q = |q: Quat| format!("{:.3} {:.3} {:.3} {:.3}", q.x, q.y, q.z, q.w);
        let mut rt = crate::formats::xml::Element::new("Runtime");
        let left = c.dies_at.map(|t| (t - self.clock).max(0.0));
        rt.set("DeadTimeActive", left.is_some() as i32);
        if let Some(t) = left {
            rt.set("DeadTimer", format!("{t:.3}")).set("TestVisibility", c.test_visibility as i32);
        }
        let (scale, rot, pos) = c.origin.to_scale_rotation_translation();
        if !scale.abs_diff_eq(Vec3::ONE, 1e-5) {
            rt.set("InitialNodeScale", v(scale));
        }
        rt.set("Enabled", 1)
            .set("ModelName", &c.model_name)
            .set("Mass", format!("{:.3}", c.mass))
            .set("Size", c.members.len())
            .set("InitialNodePos", v(pos))
            .set("InitialNodeRot", q(rot));
        for (i, m) in c.members.iter().enumerate() {
            let (_, r, p) = self.physics.body_transform(m.body).to_scale_rotation_translation();
            let (lin, ang) = self.physics.body_velocities(m.body);
            rt.set(&format!("Member_{i}_Pos"), v(p)).set(&format!("Member_{i}_Rot"), q(r)).set(&format!("Member_{i}_LinVel"), v(lin)).set(&format!("Member_{i}_Ang_vel"), v(ang));
        }
        (false, vec![rt])
    }

    /// Обломки из сейва (`CompositeObj::_InternalPostLoad`): собраны заново из модели, где она стояла, обломки — на
    /// записанные места со своими скоростями, таймер — оставшийся. `false` — собрать нечего.
    fn load_composite(&mut self, game: &Game, renderer: &mut Renderer, id: i32, node: &crate::formats::xml::Element) -> bool {
        let Some(rt) = node.child("Runtime") else { return false };
        let flag = |k: &str| rt.attr(k).is_some_and(|v| matches!(v.trim(), "1" | "true"));
        let vec = |k: &str| rt.attr_floats(k).filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2]));
        let quat = |k: &str| rt.attr_floats(k).filter(|v| v.len() >= 4).map(|v| Quat::from_xyzw(v[0], v[1], v[2], v[3]).normalize());
        let Some(model) = rt.attr("ModelName").map(|m| m.trim().to_ascii_lowercase()).filter(|m| !m.is_empty()) else { return false };
        let origin = Mat4::from_scale_rotation_translation(vec("InitialNodeScale").unwrap_or(Vec3::ONE), quat("InitialNodeRot").unwrap_or(Quat::IDENTITY), vec("InitialNodePos").unwrap_or_default());
        let Some(c) = self.spawn_composite(game, renderer, &model, None, origin, rt.attr_f32("Mass").unwrap_or(1.0), Some(id)) else { return false };
        let bodies: Vec<physics::RigidBodyHandle> = self.composites[c].members.iter().map(|m| m.body).collect();
        for (i, body) in bodies.into_iter().enumerate() {
            let (Some(p), Some(r)) = (vec(&format!("Member_{i}_Pos")), quat(&format!("Member_{i}_Rot"))) else { continue };
            self.physics.set_body_state(body, p, r, vec(&format!("Member_{i}_LinVel")).unwrap_or_default(), vec(&format!("Member_{i}_Ang_vel")).unwrap_or_default());
        }
        let c = &mut self.composites[c];
        c.dies_at = flag("DeadTimeActive").then(|| self.clock + rt.attr_f32("DeadTimer").unwrap_or(0.0) as f64);
        c.test_visibility = flag("TestVisibility");
        true
    }

    /// Волна взрывоопасного ломаемого объекта расстановки (`BreakableObject::CreateBlastWave`: прототип `BlastWave`, в
    /// месте объекта); засчитывается она никому.
    fn breakable_wave(&mut self, game: &Game, level: &Level, placement: usize) -> Option<Blast> {
        let blast = game.prototype_attr(&level.placements[placement].prototype, "BlastWave").and_then(|b| game.blast(b.trim()))?;
        let at = self.physics.breakable_place(placement).map_or(level.placements[placement].pos, |m| m.w_axis.truncate());
        self.waves.push(Wave { at, blast, attacker: None, gun: None });
        Some(blast)
    }

    /// Сорванные машиной и `SetEnabled` (из физики) и снесённые объекты меняют состояние; ломаемые объекты из скрипта —
    /// тоже. Сбитый машиной взрывоопасный уничтожимый объект взрывается (`CollideVehicleAndBreakableObject`): его волна —
    /// сразу, он убран с толчком обломкам от неё.
    fn sync_breakables(&mut self, game: &Game, level: &Level, renderer: &mut Renderer) {
        for (placement, by_car) in self.physics.take_broken() {
            let destroyable = level.placements[placement].breakable.is_some_and(|b| b.destroyable);
            if by_car && destroyable {
                if let Some(blast) = self.breakable_wave(game, level, placement) {
                    let at = self.waves.last().map_or(level.placements[placement].pos, |w| w.at);
                    self.breaks.push(BreakEvent { placement, removed: true, cause: Some((at, blast.force_at(0.0))), removing: None });
                    continue;
                }
            }
            self.breaks.push(BreakEvent { placement, removed: false, cause: None, removing: None });
        }
        for ev in std::mem::take(&mut self.breaks) {
            self.net_op_placement(ev.placement, ev.removed);
            self.set_breakable_state(game, level, renderer, ev);
        }
        for id in self.physics.take_scripted_rams() {
            if let Some((proto, _)) = self.scripted_breakable_at(id) {
                let explosive = game.prototype_attr(&proto, "BlastWave").and_then(|b| game.blast(b.trim())).is_some();
                self.scripted_breaks.push((id, explosive));
            }
        }
        for (id, destroyed) in std::mem::take(&mut self.scripted_breaks) {
            self.break_scripted(game, renderer, id, destroyed);
        }
    }

    /// `BreakableObject::SetState` объекта расстановки (физика уже сменила его состояние). Сорван: уничтожимый сменяется
    /// обломками `BrokenModel`, у любого — эффект `BreakEffect` в середине коробки, провода рвутся, концы остаются на
    /// нём. Убран: уничтожимый — обломками `DestroyedModel` (с толчком, если был), `BreakEffect` и своей волной
    /// (`CreateBlastWave`), неуничтожимый — эффектом убранного; провода рвутся, концы свободны.
    fn set_breakable_state(&mut self, game: &Game, level: &Level, renderer: &mut Renderer, ev: BreakEvent) {
        let p = &level.placements[ev.placement];
        let Some(b) = p.breakable else { return };
        let proto = p.prototype.clone();
        let place = self.physics.breakable_place(ev.placement).unwrap_or_else(|| Mat4::from_rotation_translation(p.rot, p.pos));
        let (_, rot, _) = place.to_scale_rotation_translation();
        // `GetGeometricCenter`: середина коробки столкновений.
        let center = Mat4::from_rotation_translation(rot, place.transform_point3(Vec3::new(0.0, b.size.y * p.scale.y * 0.5, 0.0)));
        let model = |attr: &str| game.prototype_attr(&proto, attr).map(|m| m.trim().to_ascii_lowercase()).filter(|m| !m.is_empty());
        let effect = game.prototype_attr(&proto, "BreakEffect").map(|e| e.trim().to_string()).filter(|e| !e.is_empty());
        let hidden = Mat4::from_scale(Vec3::ZERO);
        if std::env::var_os("EXM_DEBUG_BREAK").is_some() {
            println!("ломаемый {} ({proto}): {} уничтожимый {} толчок {:?}", p.object, if ev.removed { "убран" } else { "сорван" }, b.destroyable, ev.cause);
        }
        if ev.removed {
            self.destroyed[2] += 1;
            renderer.set_placement(ev.placement, hidden);
        }
        if b.destroyable {
            renderer.set_placement(ev.placement, hidden);
            let scaled_place = place * Mat4::from_scale(p.scale);
            let c = model(if ev.removed { "DestroyedModel" } else { "BrokenModel" }).and_then(|m| self.spawn_composite(game, renderer, &m, None, scaled_place, b.mass, None));
            if let (Some(c), Some((at, force))) = (c, ev.cause) {
                self.composite_impulse(c, at, force);
            }
        }
        if !ev.removed || b.destroyable {
            if let Some(e) = effect {
                self.effects.push((e, center));
            }
        }
        if ev.removed && b.destroyable {
            self.breakable_wave(game, level, ev.placement);
        }
        if let Some(e) = ev.removing.filter(|_| ev.removed && !b.destroyable) {
            self.effects.push((e, center));
        }
        self.break_ropes(game, level, renderer, ev.placement, !ev.removed);
        let owner = self.script.as_ref().and_then(|s| s.shared.borrow().world.find(&p.object));
        if let Some(owner) = owner.filter(|_| !p.object.is_empty()) {
            self.stifle_lights(renderer, owner);
        }
    }

    /// `BreakableObject::_StifleChildLights`: фонари сорванного или снесённого столба гаснут насовсем (`Remove`).
    fn stifle_lights(&mut self, renderer: &mut Renderer, owner: i32) {
        let Some(script) = self.script.as_ref() else { return };
        let mut sh = script.shared.borrow_mut();
        let children = sh.world.get(owner).map(|e| e.children.clone()).unwrap_or_default();
        for c in children {
            if sh.world.get(c).is_some_and(|e| e.alive && e.class == "LightObj") {
                sh.world.remove(c);
                if let Some(key) = self.placed_lamps.remove(&c) {
                    renderer.remove_lamp(key);
                }
            }
        }
    }

    fn scripted_breakable_at(&self, id: i32) -> Option<(String, Vec3)> {
        let sh = self.script.as_ref()?.shared.borrow();
        let e = sh.world.get(id).filter(|e| e.alive)?;
        Some((e.prototype.clone(), e.pos))
    }

    /// Смена состояния ломаемого объекта из скрипта. Уничтожимый уходит из мира (`Remove`)
    /// и сменяется обломками — `BrokenModel` или `DestroyedModel`, с
    /// `BreakEffect`, убранный — и со своей волной; неуничтожимый убранный просто уходит. Сорвать неуничтожимый объект из
    /// скрипта нельзя: таких в данных нет.
    fn break_scripted(&mut self, game: &Game, renderer: &mut Renderer, id: i32, destroyed: bool) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let Some((proto, name, pos, rot, scale)) = shared.borrow().world.get(id).filter(|e| e.alive).map(|e| (e.prototype.clone(), e.name.clone(), e.pos, e.rot, e.scale)) else { return };
        let destroyable = game.prototype_f32(&proto, "Destroyable").unwrap_or(0.0) > 0.0;
        if !destroyed && !destroyable {
            return;
        }
        if let Some((_, colliders)) = self.scripted_breakables.remove(&id) {
            self.physics.remove_colliders(&colliders);
        }
        if let Some(h) = self.placed_models.remove(&id) {
            renderer.set_dynamic(h, Mat4::from_scale(Vec3::ZERO));
            renderer.release_dynamic(h);
        }
        shared.borrow_mut().world.remove(id);
        self.dead_names.push(name);
        if std::env::var_os("EXM_DEBUG_BREAK").is_some() {
            println!("ломаемый из скрипта {id} ({proto}): {} уничтожимый {destroyable}", if destroyed { "убран" } else { "сорван" });
        }
        if !destroyable {
            return;
        }
        let place = Mat4::from_scale_rotation_translation(Vec3::splat(scale), rot, pos);
        let model = game.prototype_attr(&proto, if destroyed { "DestroyedModel" } else { "BrokenModel" }).map(|m| m.trim().to_ascii_lowercase()).filter(|m| !m.is_empty());
        if let Some(m) = model {
            self.spawn_composite(game, renderer, &m, None, place, game.prototype_f32(&proto, "Mass").unwrap_or(1.0), None);
        }
        let height = game.prototype_attr(&proto, "Size").and_then(|s| s.split_whitespace().nth(1).and_then(|v| v.parse::<f32>().ok())).unwrap_or(0.0);
        if let Some(e) = game.prototype_attr(&proto, "BreakEffect").map(|e| e.trim().to_string()).filter(|e| !e.is_empty()) {
            self.effects.push((e, Mat4::from_rotation_translation(rot, pos + rot * Vec3::new(0.0, height * 0.5, 0.0))));
        }
        if let Some(blast) = game.prototype_attr(&proto, "BlastWave").and_then(|b| game.blast(b.trim())).filter(|_| destroyed) {
            self.waves.push(Wave { at: pos, blast, attacker: None, gun: None });
        }
        self.stifle_lights(renderer, id);
    }

    /// Команда дронов босса и сколько в ней живых машин (`m_droneTeam->GetNumVehicles`).
    fn boss_team(&self, i: usize) -> (Option<i32>, usize) {
        let (Some(id), Some(script)) = (self.entity_of(Who::Other(i)), self.script.as_ref()) else { return (None, 0) };
        let sh = script.shared.borrow();
        let Some(team) = sh.world.get(id).and_then(|e| e.children.iter().copied().find(|&c| sh.world.get(c).is_some_and(|t| t.alive && crate::script::is_team(&t.class)))) else { return (None, 0) };
        let n = sh.world.entities[team as usize].children.iter().filter(|&&c| sh.world.get(c).is_some_and(|e| e.alive && matches!(e.kind, Kind::Vehicle(_)))).count();
        (Some(team), n)
    }

    /// Шаг боссов (`Boss03::Update`): место и поворот — с тела и обратно, велят частям, выпускают дронов, гибнут.
    fn step_bosses(&mut self, level: &Level) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        // `MainGameInterfaceWnd::UpdateBossMode`: босса больше нет — окно снимается.
        {
            let mut sh = shared.borrow_mut();
            let boss = sh.boss_indicator;
            if boss != -1 && !self.boss_indicator_valid(&sh.world, boss) {
                sh.boss_indicator = -1;
            }
        }
        let player = (!self.player.dead).then(|| self.physics.car_transform(&self.player.car).w_axis.truncate());
        for i in 0..self.others.len() {
            if self.others[i].dead || self.others[i].hidden || self.others[i].remote {
                continue;
            }
            let Some(mut boss) = self.others[i].boss.take() else { continue };
            let (team, drones) = self.boss_team(i);
            let unit = &self.others[i];
            let place = self.physics.car_transform(&unit.car);
            let (_, rot, pos) = place.to_scale_rotation_translation();
            (boss.pos, boss.rot) = (pos, rot);
            // Отсек, которому только что велено действие, его и играет: рендер возьмёт его в `sync`.
            let spawner = unit.parts.iter().find(|p| p.attached() && p.slot.eq_ignore_ascii_case(crate::bosses::DRONE_SPAWNER));
            let spawner_action = spawner.and_then(|p| p.action).or(unit.boss_anim);
            let has_part = |slot: &str| unit.parts.iter().any(|p| p.attached() && p.slot.eq_ignore_ascii_case(slot));
            let out = {
                let mut sh = shared.borrow_mut();
                let sh = &mut *sh;
                let root = sh.cine_root.clone();
                let cine = &mut sh.cine;
                let mut fly_path = |name: &str| cine.path_copy(name, &root);
                let mut ctx = crate::bosses::Ctx { player, has_part: &has_part, drones, spawner_action, rand: &mut sh.rand, fly_path: &mut fly_path };
                boss.update(physics::STEP, &mut ctx)
            };
            if std::env::var_os("EXM_DEBUG_BOSS").is_some() && (self.clock * 60.0) as u64 % 60 == 0 {
                let parts: Vec<String> = self.others[i].parts.iter().filter(|p| p.attached() && p.role != Role::Detail).map(|p| format!("{} {:.0}", p.slot, p.durability)).collect();
                println!("босс {i}: {:?} {:?} {:?} место {:.1?} рыск {:.0} дронов {drones} отсек {spawner_action:?} стреляет {} части [{}]", boss.live, boss.drone, boss.path, boss.pos, (boss.rot * Vec3::Z).x.atan2((boss.rot * Vec3::Z).z).to_degrees(), out.aim, parts.join(", "));
            }
            let (pos, rot, belong) = (boss.pos, boss.rot, self.others[i].belong);
            let drone_place = (boss.props.drone_pos, boss.props.drone_rot);
            self.others[i].boss = Some(boss);
            self.physics.place_car(self.others[i].car.body(), pos, Some(rot));
            self.apply_boss_out(i, &out);
            if let (Some(proto), Some(team)) = (out.drone.as_ref(), team) {
                self.spawn_boss_drone(level, i, proto, team, belong, drone_place);
            }
            if out.dead {
                self.boss_die(i);
            }
        }
    }

    /// Веления логики босса частям: действия анимации и их остановка.
    fn apply_boss_out(&mut self, i: usize, out: &crate::bosses::Out) {
        let unit = &mut self.others[i];
        unit.boss_aim = out.aim;
        for &(slot, action) in &out.actions {
            if let Some(p) = unit.parts.iter_mut().find(|p| p.attached() && p.slot.eq_ignore_ascii_case(slot)) {
                p.action = Some(action);
            }
        }
        for &(slot, stop) in &out.stopped {
            if let Some(p) = unit.parts.iter_mut().find(|p| p.attached() && p.slot.eq_ignore_ascii_case(slot)) {
                p.stop = Some(stop);
            }
        }
    }

    /// Дрон из отсека (`_SpawnDroneNow`): в точке выпуска отсека, ровно по горизонту, падает вниз со скоростью 2 м/с,
    /// входит в команду дронов.
    fn spawn_boss_drone(&mut self, level: &Level, i: usize, proto: &str, team: i32, belong: i32, (rel_pos, rel_rot): (Vec3, Quat)) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let unit = &self.others[i];
        let chassis = self.physics.car_transform(&unit.car);
        let Some(n) = unit.parts.iter().position(|p| p.attached() && p.slot.eq_ignore_ascii_case(crate::bosses::DRONE_SPAWNER)) else { return };
        let (_, spawner_rot, spawner_pos) = unit.part_matrix(n, chassis).to_scale_rotation_translation();
        let pos = spawner_pos + spawner_rot * rel_pos;
        let dir = (spawner_rot * rel_rot) * Vec3::Z;
        let flat = Vec3::new(dir.x, 0.0, dir.z).normalize_or(Vec3::Z);
        let rot = Quat::from_rotation_y(flat.x.atan2(flat.z));
        let mut sh = shared.borrow_mut();
        let (class, kind) = sh.world.class_of(proto);
        let mut e = world::Entity::new(String::new(), proto.to_string(), class, kind, belong, Some(team));
        (e.pos, e.rot) = (pos, rot);
        let id = sh.world.add(e);
        sh.world.created.push(id);
        let _ = level;
        self.drop_velocity.insert(id, Vec3::new(0.0, -2.0, 0.0));
    }

    /// Гибель босса (`_SetLiveStatus(LIVE_DEAD)`): орудия молчат, остов, все части разлетаются (`Flow` на 15 м/с),
    /// объект убирается (`Remove` → `GE_OBJECT_DIE`).
    fn boss_die(&mut self, i: usize) {
        let mut seed = self.seed;
        let unit = &mut self.others[i];
        unit.skin_pending = Some(crate::skins::WRECK);
        let chassis = self.physics.car_transform(&unit.car);
        for p in 0..unit.parts.len() {
            if unit.parts[p].role != Role::Detail && unit.parts[p].attached() {
                unit.shed(&mut self.physics, p, Some(15.0), chassis, &mut seed);
            }
        }
        self.seed = seed;
        (unit.dead, unit.gone, unit.boss_aim) = (true, true, false);
        self.physics.disable_car(&unit.car);
        self.deaths.push(Who::Other(i));
        if let (Some(id), Some(script)) = (self.entity_of(Who::Other(i)), self.script.as_ref()) {
            if let Some(e) = script.shared.borrow_mut().world.get_mut(id) {
                e.alive = false;
            }
        }
    }

    /// Урон боссу (`Boss03::InflictDamage`): прочность задетой части — на весь урон; часть босса бьётся, только
    /// когда стадия это разрешила (`Boss03Part::m_bIsDamageable`), и на нуле отлетает со всем, что на ней стоит
    /// (`Flow` и `FlowUnattachableParts` на 10 м/с). Здоровье самого босса бьётся только у малого вертолёта.
    fn hurt_boss(&mut self, i: usize, part: usize, raw: f32, kind: usize, hit: Option<HitAt>) -> f32 {
        let mut seed = self.seed;
        let unit = &mut self.others[i];
        if unit.dead || raw <= 0.0 {
            return 0.0;
        }
        // Проверка боя целиком за разумное время прогона: урон по боссу × `EXM_DEBUG_BOSS_DAMAGE`.
        let raw = raw * std::env::var("EXM_DEBUG_BOSS_DAMAGE").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
        let mut part = part.min(unit.parts.len() - 1);
        while unit.parts[part].role == Role::Detail && part != 0 {
            part = unit.parts[part].parent.unwrap_or(0);
        }
        // Меши и декали — на весь урон, кроме воды и волны, уязвима часть или нет (`Boss03::InflictDamage` →
        // `BreakModel`).
        if let (Some(hit), true) = (hit, unit.parts[part].attached() && kind != WATER && kind != BLAST) {
            unit.breaks.push((part, hit, Some(raw)));
        }
        let Some(boss) = unit.boss.as_mut() else { return 0.0 };
        let piece = &unit.parts[part];
        if !piece.attached() || (piece.role != Role::Gun && !boss.is_damageable(&piece.slot)) {
            return 0.0;
        }
        if boss.live == crate::bosses::Live::SmallHelicopter {
            boss.health = (boss.health - raw).max(0.0);
        }
        let piece = &mut unit.parts[part];
        let before = piece.durability;
        piece.durability = (piece.durability - raw).max(0.0);
        if piece.role != Role::Gun && piece.durability <= 0.0 && before > 0.0 {
            let chassis = self.physics.car_transform(&unit.car);
            unit.shed(&mut self.physics, part, Some(10.0), chassis, &mut seed);
            unit.shed_orphans(&mut self.physics, 10.0, chassis, &mut seed);
        }
        self.seed = seed;
        before - unit.parts[part].durability
    }

    /// Приказ боссу из скрипта.
    fn boss_order(&mut self, id: i32, order: world::BossOrder) {
        if let Some(p) = self.platforms.iter().position(|p| p.id == id) {
            self.platform_order(p, order);
            return;
        }
        // Тарелка (`Boss04::NextState`) и её дрон (`Boss04Drone::SetCustomControl`).
        if let Some(Who::Other(i)) = self.who_of(id).filter(|w| matches!(w, Who::Other(i) if self.others[*i].ufo.is_some())) {
            let shared = self.script.as_ref().map(|s| s.shared.clone());
            let mut died = false;
            match (self.others[i].ufo.as_deref_mut(), &order) {
                (Some(UfoRole::Ship { logic, .. }), world::BossOrder::NextState) => {
                    if let Some(sh) = shared {
                        died = logic.next_state(&mut sh.borrow_mut().rand).dead;
                    }
                }
                (Some(UfoRole::Drone(d)), world::BossOrder::CustomControl(on)) => d.custom = *on,
                _ => {}
            }
            if died {
                self.ufo_die(i);
            }
            return;
        }
        if let (Some(a), world::BossOrder::Die) = (self.arms.iter().position(|a| a.id == id), &order) {
            self.arm_die(a);
            return;
        }
        let Some(Who::Other(i)) = self.who_of(id) else { return };
        let (_, drones) = self.boss_team(i);
        let Some(boss) = self.others[i].boss.as_mut() else { return };
        let mut out = crate::bosses::Out::default();
        match order {
            world::BossOrder::NoticePlayer => boss.notice_player(),
            world::BossOrder::StartPlacingDrone => {
                boss.start_placing_drone(drones, &mut out);
            }
            world::BossOrder::StartMoving(to, dir) => boss.start_moving(to, dir),
            _ => {}
        }
        let aim = self.others[i].boss_aim;
        self.apply_boss_out(i, &out);
        self.others[i].boss_aim = aim;
    }

    /// Середина объекта по имени (`--aim-at` прогона): машина или босс боя — середина её тела, кран — груз в руке (по
    /// нему его и бьют), тарелка — ближайшая к игроку целая критическая группа мешей целых станций (начало
    /// станции — внутри корпуса, туда пули не долетают), прочее — место в реестре.
    pub fn entity_center(&self, game: &Game, name: &str) -> Option<Vec3> {
        let sh = self.script.as_ref()?.shared.borrow();
        let id = sh.world.find(name)?;
        let pos = sh.world.get(id).filter(|e| e.alive)?.pos;
        drop(sh);
        if let Some(a) = self.arms.iter().position(|a| a.id == id) {
            let held = self.arm_loads.iter().find(|l| l.arm == Some(a) && !l.gone);
            let pos = self.arms[a].platform.map_or(pos, |p| self.platforms[p].pos);
            return Some(held.map_or(pos, |l| self.physics.body_transform(l.body).w_axis.truncate()));
        }
        // Тарелка — ближайшая к игроку целая критическая группа целых станций (бьют только их).
        if self.who_of(id).is_some_and(|w| matches!(w, Who::Other(i) if matches!(self.others[i].ufo.as_deref(), Some(UfoRole::Ship { .. })))) {
            let me = self.physics.car_transform(&self.player.car).w_axis.truncate();
            let mut best: Option<Vec3> = None;
            for k in self.ufo_children(id, "Boss04Station") {
                let u = &self.others[k];
                let Some(UfoRole::Station { critical, destroyed: false, .. }) = u.ufo.as_deref() else { continue };
                let Some(n) = u.parts.iter().position(|p| p.slot.eq_ignore_ascii_case("MAIN")) else { continue };
                let p = &u.parts[n];
                let Some(model) = crate::breakage::model(game, &p.model) else { continue };
                let at = u.part_matrix(n, self.physics.car_transform(&u.car));
                for &g in critical.iter().filter(|&&g| p.groups.as_ref().is_none_or(|h| h.health.get(g).is_some_and(|x| *x >= 1e-4))) {
                    // Вершина группы у её средней точки (середина габарита куска кольца бывает в пустоте), на сетке
                    // столкновений (видимый меш выше упрощённой сетки).
                    let Some(group) = model.groups.get(g) else { continue };
                    let points: Vec<Vec3> = group.meshes.iter().filter_map(|&m| model.meshes.get(m as usize)).flat_map(|m| m.vertices.iter().map(|v| Vec3::from(v.pos))).collect();
                    let mean = points.iter().sum::<Vec3>() / points.len().max(1) as f32;
                    let Some(near) = points.into_iter().min_by(|a, b| a.distance_squared(mean).total_cmp(&b.distance_squared(mean))) else { continue };
                    let near = at.transform_point3(near);
                    let near = self.physics.nearest_on_car(&u.car, near).unwrap_or(near);
                    if best.is_none_or(|b| near.distance_squared(me) < b.distance_squared(me)) {
                        best = Some(near);
                    }
                }
            }
            if best.is_some() {
                return best;
            }
        }
        match self.who_of(id).and_then(|w| self.unit(w)) {
            Some(u) => Some(self.physics.car_transform(&u.car).w_axis.truncate()),
            None => Some(pos),
        }
    }

    /// Окно босса (`BossIndicatorWnd`): босс, которого держит скрипт (`SetupForBoss`), пока он в мире (`GetBoss`: не
    /// убран, не в складе): прототип (для значка), имя объекта и здоровье.
    pub fn boss_status(&self) -> Option<BossStatus> {
        if let Some(net) = self.net.as_ref().filter(|n| !n.host) { return net.boss_bar.clone(); }
        let sh = self.script.as_ref()?.shared.borrow();
        let id = sh.boss_indicator;
        if !self.boss_indicator_valid(&sh.world, id) {
            return None;
        }
        let e = sh.world.get(id).filter(|e| e.alive && crate::script::is_boss(&e.class))?;
        let (prototype, name) = (e.prototype.clone(), e.name.clone());
        drop(sh);
        let (max, cur) = self.boss_health(id).unwrap_or((0.0, 0.0));
        Some(BossStatus { prototype, name, health: (cur, max) })
    }

    /// `MainGameInterfaceWnd::GetBoss`: погибший (Flags & 8), убранный (Flags & 2) или в складе — без плашки.
    /// Платформа после гибели остаётся объектом реестра: её живость хранит бой, а не `Entity::alive`.
    fn boss_indicator_valid(&self, world: &world::World, id: i32) -> bool {
        world.get(id).is_some_and(|e| e.alive && e.holder.is_none() && crate::script::is_boss(&e.class))
            && !world.src.get(&id).and_then(|s| s.attr("Flags")).and_then(|f| f.trim().parse::<u32>().ok()).is_some_and(|f| f & 10 != 0)
            && !self.platforms.iter().any(|p| p.id == id && p.dead)
            && !self.arms.iter().any(|a| a.id == id && a.platform.is_none() && a.dead)
            && !self.who_of(id).is_some_and(|w| self.unit(w).is_some_and(|u| u.dead || u.gone || u.hidden))
    }

    /// Здоровье босса для окна (`BossIndicatorWnd::GetBossHealth`): наибольшее и сейчас; не босс или убран — `None`.
    pub fn boss_health(&self, id: i32) -> Option<(f32, f32)> {
        if let Some(Who::Other(i)) = self.who_of(id).filter(|w| matches!(w, Who::Other(i) if self.others[*i].ufo.is_some())) {
            return self.ufo_health(i);
        }
        if let Some(p) = self.platforms.iter().find(|p| p.id == id) {
            let (cur, max) = p.logic.health(&self.arms[p.arm].logic);
            return Some((max, cur));
        }
        if let Some(a) = self.arms.iter().find(|a| a.id == id && !a.dead && a.platform.is_none()) {
            let (cur, max) = a.logic.health();
            return Some((max, cur));
        }
        let Some(Who::Other(i)) = self.who_of(id) else { return None };
        let u = &self.others[i];
        let boss = u.boss.as_ref().filter(|_| !u.gone)?;
        let durability = |slot: &str| u.parts.iter().find(|p| p.attached() && p.slot.eq_ignore_ascii_case(slot)).map(|p| p.durability);
        let (cur, max) = boss.health_of(&durability);
        Some((max, cur))
    }

    /// Снять орудия машины (`Vehicle::TakeOffAllGuns`): у машины боя — части орудий слетают с глаз и
    /// орудий больше нет, у машины из реестра (игрок) — части орудий уходят из гнёзд.
    fn take_off_guns(&mut self, id: i32) {
        let Some(who) = self.who_of(id) else { return };
        if let Some(script) = self.script.as_ref() {
            let mut sh = script.shared.borrow_mut();
            let guns: Vec<i32> = sh.world.parts_of(id).values().copied().filter(|&p| sh.world.get(p).is_some_and(|e| e.class.ends_with("Launcher") || e.class == "CompoundGun")).collect();
            if !guns.is_empty() {
                for g in guns {
                    sh.world.remove(g);
                }
                sh.world.parts_changed.insert(id);
                return;
            }
        }
        let Some(u) = self.unit_mut(who) else { return };
        let pieces: Vec<usize> = u.guns.iter().flat_map(|g| [g.base, g.barrel]).collect();
        for p in pieces {
            if let Some(piece) = u.parts.get_mut(p) {
                piece.fate = Fate::Gone;
            }
        }
        u.guns.clear();
    }

    /// Город с условным выездом (`MotherPanel::Hide` без `bForce`): игрок не уезжает, город получает
    /// `GE_TOWN_CONDITIONAL_CLOSING` и решает сам. `true` — выезд задержан.
    pub fn town_closing_held(&self) -> bool {
        let (Some(t), Some(script)) = (self.in_town, self.script.as_ref()) else { return false };
        let town = &self.towns[t];
        let mut sh = script.shared.borrow_mut();
        let level = sh.world.level_name.clone();
        if !sh.conditional_closing.iter().any(|(t, l)| t.eq_ignore_ascii_case(&town.name) && l.eq_ignore_ascii_case(&level)) {
            return false;
        }
        sh.world.raise("GE_TOWN_CONDITIONAL_CLOSING", town.entity);
        println!("город {}: выезд по условию (GE_TOWN_CONDITIONAL_CLOSING)", town.name);
        true
    }

    /// Скрипт просил меню гибели (`ShowDeathMenu`).
    pub fn take_death_menu(&self) -> bool {
        self.script.as_ref().is_some_and(|s| std::mem::take(&mut s.shared.borrow_mut().death_menu))
    }

    /// Масштаб времени игры (`SetGameSpeed`).
    pub fn time_scale(&self) -> f32 {
        self.script.as_ref().map_or(1.0, |s| s.shared.borrow().time_scale.max(0.0))
    }

    pub fn take_carry(&mut self, game: &Game, renderer: &Renderer) -> Option<Carry> {
        let passage = self.script.as_ref()?.shared.borrow_mut().passage.take()?;
        self.forget_remote();
        let mut script = self.script.take()?;
        self.god = false;
        let passed = script.leave_map(&passage.map);
        {
            let mut sh = script.shared.borrow_mut();
            let gangs: Vec<i32> = sh.world.entities.iter().filter(|e| e.alive && TRANSIENT_CLASSES.contains(&e.class.as_str())).map(|e| e.id).collect();
            for t in gangs {
                let vehicles: Vec<i32> = sh.world.entities.iter().filter(|e| e.alive && matches!(e.kind, Kind::Vehicle(_))).map(|e| e.id).filter(|&v| sh.team_of(v) == Some(t)).collect();
                for v in vehicles {
                    sh.world.remove(v);
                }
                sh.world.remove(t);
            }
            sh.world.clear_non_original_stock();
        }
        let anims = self.part_anims(renderer);
        let scene = {
            let triggers = script.trigger_states();
            let sh = script.shared.borrow();
            let snapshot = self.snapshot(game, &script, &sh, triggers, (Vec3::ZERO, 0.0, 0.0), &anims, true);
            crate::save::visited_scene(&snapshot, script.next_id())
        };
        script.store_visited(scene);
        let leaving: HashSet<i32> = passed.as_ref().map(|p| p.entities.iter().map(|e| e.id).collect()).unwrap_or_default();
        let groups = std::iter::once(Who::Player)
            .chain((0..self.others.len()).map(Who::Other))
            .filter_map(|who| {
                let id = self.entity_of(who).filter(|id| who == Who::Player || leaving.contains(id))?;
                let u = self.unit(who).filter(|u| !u.gone)?;
                Some((id, u.part_groups(game).into_iter().map(|(s, h, c, j, d, v)| (s, h.into_iter().map(Some).collect(), c, j, d, v)).collect()))
            })
            .collect();
        Some(Carry { script, net_players: self.net_players.take(), passed, passage, revisit: false, camera: (self.rho, self.desired), headlights: self.player.headlights(), groups })
    }

    /// Машина игрока на новой карте (`PassageData::SetPositionToPlayerVehicle`): в локации прибытия, на
    /// земле, без скорости; курс -1 — прочь от парной локации выезда, иначе — ось X, повёрнутая на
    /// угол вокруг вертикали (`FromAxisAngle`): (cos a, 0, −sin a).
    fn arrive(&mut self, game: &Game, level: &Level, map_dir: &std::path::Path, p: &crate::script::Passage) {
        let Some(script) = self.script.as_ref() else { return };
        let found = {
            let sh = script.shared.borrow();
            let w = &sh.world;
            w.find(&p.location).filter(|&id| w.get(id).is_some_and(|e| e.kind == Kind::Location)).map(|id| {
                let pair = w.exit_locations.get(&id).and_then(|n| w.find(n)).filter(|&c| c != id).and_then(|c| w.get(c)).map(|e| e.pos);
                (w.get(id).unwrap().pos, pair)
            })
        };
        let Some((at, pair)) = found else {
            // Без локации (`/nextmap`: `LoadMap` без данных переезда) машина остаётся на старте карты.
            if !p.location.is_empty() {
                eprintln!("Error: invalid location name '{}' in passage data ({})", p.location, map_dir.display());
            }
            return;
        };
        let dir = if p.angle == -1 {
            pair.map(|c| Vec3::new(at.x - c.x, 0.0, at.z - c.z)).filter(|d| d.length() > 1e-3).map(Vec3::normalize)
        } else {
            let a = (p.angle as f32).to_radians();
            Some(Vec3::new(a.cos(), 0.0, -a.sin()))
        };
        let place = self.physics.car_transform(&self.player.car);
        let dir = dir.unwrap_or(place.z_axis.truncate());
        let yaw = dir.x.atan2(dir.z);
        // Свободное место у локации (`GetValidPosition` по шару машины), потом `SetGamePositionOnGround(pos, true)`:
        // земля лучом с постройками и дорогами, над ней — высота колеса. Раньше машина вставала на рельеф + 1,2 м и
        // на r1m3 у выезда с r1m2 (опора на метр выше рельефа) сидела корпусом в земле.
        let radius = game.prototype_f32(&self.player.prototype, "IntersectionRadius").unwrap_or(0.0);
        let taken: Vec<pilot::Obstacle> = {
            let sh = script.shared.borrow();
            collect_obstacles(&self.physics, &self.player, &self.others, &self.chests, self.chest_radius, &self.target_obstacles, &self.target_health, &self.static_obstacles, &self.settlements, &sh.world)
                .into_iter()
                .filter(|o| o.owner != Some(0))
                .collect()
        };
        let spot = self.valid_position_obstacles(level, at, radius, &taken, true).unwrap_or(at);
        let body = self.player.car.body();
        self.physics.place_car(body, Vec3::new(spot.x, level.terrain.height(spot.x, spot.z) + 50.0, spot.z), Some(Quat::from_rotation_y(yaw)));
        self.put_on_ground(level, 0, spot);
        let pos = self.physics.car_transform(&self.player.car).w_axis.truncate();
        self.clear_camera_turn();
        self.orbit_yaw = yaw.to_degrees();
        self.look_from = pos;
        self.aim = pos + dir * 300.0;
        println!("New position is set to passed vehicle: ({:.1}, {:.1}, {:.1}), курс {:.0}", pos.x, pos.y, pos.z, yaw.to_degrees().rem_euclid(360.0));
        self.arrive_companions(game, level, pos, dir);
    }

    /// Машины спутников, переехавшие с игроком, встают в бой (как машины скриптов). Первая машина
    /// контроллера — рядом с игроком (`GetValidPosition` по её `IntersectionRadius`, иначе в 10 м позади);
    /// остальные машины её команды стоят там, где были (у оригинала так же).
    fn arrive_companions(&mut self, game: &Game, level: &Level, at: Vec3, dir: Vec3) {
        let Some(script) = self.script.as_ref() else { return };
        let shared = script.shared.clone();
        let (vehicles, first) = {
            let sh = shared.borrow();
            let w = &sh.world;
            let mine = w.player_vehicle();
            let mut vehicles: Vec<i32> = w.passed.iter().copied().filter(|&id| Some(id) != mine && w.get(id).is_some_and(|e| e.alive && matches!(e.kind, Kind::Vehicle(_)))).collect();
            vehicles.sort_unstable();
            let first = w.controllers.values().map(|c| c.vehicle).find(|v| vehicles.contains(v));
            (vehicles, first)
        };
        if vehicles.is_empty() {
            return;
        }
        let place = first.map(|v| {
            let proto = shared.borrow().world.get(v).map(|e| e.prototype.clone()).unwrap_or_default();
            let radius = game.prototype_f32(&proto, "IntersectionRadius").unwrap_or(0.0);
            let taken = collect_obstacles(&self.physics, &self.player, &self.others, &self.chests, self.chest_radius, &self.target_obstacles, &self.target_health, &self.static_obstacles, &self.settlements, &shared.borrow().world);
            let mut p = self.valid_position_obstacles(level, at, radius, &taken, false).unwrap_or(at - dir * 10.0);
            p.y = level.terrain.height(p.x, p.z);
            (v, p)
        });
        let mut sh = shared.borrow_mut();
        for &v in &vehicles {
            if let Some(e) = sh.world.get_mut(v) {
                e.kind = Kind::Vehicle(None);
                if let Some((_, p)) = place.filter(|&(f, _)| f == v) {
                    e.pos = p;
                }
            }
            self.spawn.push(v);
        }
        println!("спутники переехали: {}", vehicles.iter().filter_map(|&v| sh.world.get(v).map(|e| e.name.clone())).collect::<Vec<_>>().join(", "));
    }

    /// Части машины игрока в реестре — из сейва (`Vehicle::LoadFromXML`): части `Outfit` собрали машину боя и в реестр
    /// не идут. Раньше `register_player_parts` ставил вместо загруженных свежие по прототипам — каждая загрузка сейва
    /// снимала с частей аффиксы, свойства и прочность.
    pub fn forget_outfit(&mut self) {
        self.outfit_parts.clear();
        self.replace_outfit = false;
    }

    /// Игрок пересел в машину боя `others[k]` (`Player::AddChild` существующей машины): юниты меняются местами — новая
    /// машина становится первой, прежняя занимает её место среди чужих со своим телом и стоит, где стояла. Ссылки боя на
    /// машины (`Who`) перенумеровываются, реестр узнаёт новые места (`Kind::Vehicle`).
    fn swap_player(&mut self, k: usize, shared: &std::rc::Rc<std::cell::RefCell<Shared>>) {
        std::mem::swap(&mut self.player, &mut self.others[k]);
        // Машина игрока не бывает замороженной: у гостя сети его машины ИИ заморожены (`sync_frozen`), и пересадка в
        // одну из них местным триггером (№346) оставила бы его стоять невидимкой.
        if self.player.frozen {
            self.player.frozen = false;
            self.player.hidden = self.player.script_hidden;
            self.physics.enable_car(&self.player.car);
        }
        if self.physics.own_active(self.player.car.body()) {
            self.physics.set_body_updating(self.player.car.body(),true);
        }
        self.entities.swap(0, k + 1);
        let swap = |w: &mut Who| {
            *w = match *w {
                Who::Player => Who::Other(k),
                Who::Other(i) if i == k => Who::Player,
                o => o,
            }
        };
        for w in [&mut self.seen, &mut self.info, &mut self.locked].into_iter().chain(self.met_prev.iter_mut()).flatten() {
            swap(w);
        }
        for t in &mut self.turrets {
            t.enemy.as_mut().map(swap);
        }
        for p in &mut self.projectiles {
            swap(&mut p.shot.who);
            if let Flight::Rocket { target: Some(t), .. } = &mut p.flight {
                swap(t);
            }
        }
        for w in &mut self.waves {
            w.attacker.as_mut().map(swap);
        }
        self.deaths.iter_mut().for_each(swap);
        for (a, b) in &mut self.under_fire {
            swap(a);
            swap(b);
        }
        if let Some(r) = self.radio_near.get_mut(k) {
            *r = false;
        }
        let (new, old) = (self.entities[0], self.entities[k + 1]);
        {
            let mut sh = shared.borrow_mut();
            if let Some(e) = new.and_then(|v| sh.world.get_mut(v)) {
                e.kind = Kind::Vehicle(Some(0));
            }
            if let Some(e) = old.and_then(|v| sh.world.get_mut(v)) {
                e.kind = Kind::Vehicle(Some(k + 1));
            }
            // `SetMoveStatus(MOVE_IDLE)`: своя дорога у новой машины игрока кончается.
            if let Some(v) = new {
                // Просьбу о пересборке не снимать: реестр мог измениться после сборки боем (части, заведённые при
                // пересадке, с гаджетами сцены; `SetMaxSpeed` скрипта — машина гаража мода nekto, №325).
                // Оставленная машина из сейва ездила собранной по сцене — собрать по реестру: аффиксы, прочность (№63).
                if sh.world.left_vehicles.remove(&v) {
                    sh.world.parts_changed.insert(v);
                }
            }
        }
        if let Some(v) = new {
            self.ext_paths.remove(&v);
            self.throttles.remove(&v);
        }
        println!("игрок пересел в машину боя: {} (камера: высота {}, дальность до {})", self.player.prototype, self.player.camera.0, self.player.camera.1);
        // Чужие машины частей в реестре не имеют — у новой машины игрока они заводятся по собранной машине.
        let bare = new.is_some_and(|v| shared.borrow().world.parts_of(v).is_empty());
        if bare {
            self.register_player_parts();
        }
    }

    fn register_player_parts(&mut self) {
        let (Some(script), Some(&Some(v))) = (self.script.as_ref(), self.entities.first()) else { return };
        let mut sh = script.shared.borrow_mut();
        let w = &mut sh.world;
        let replace = std::mem::take(&mut self.replace_outfit);
        let registered = w.parts_of(v);
        if let Some(e) = w.get_mut(v) {
            e.prototype = self.player.prototype.clone();
        }
        // Части уже в реестре (сейв, машина игрока из сцены карты): машина боя пересоберётся по ним — с прочностью,
        // патронами, здоровьем и баком из реестра. Части прогона (`--part`) встают и в реестр.
        if !replace && !registered.is_empty() {
            for (slot, proto) in std::mem::take(&mut self.outfit_parts) {
                let obj = w.create(&proto);
                if let Some(old) = w.set_part(v, &slot, Some(obj)) {
                    w.remove(old);
                }
            }
            w.parts_changed.insert(v);
            return;
        }
        self.outfit_parts.clear();
        let mut seen = HashSet::new();
        for p in &self.player.parts {
            if p.slot.is_empty() || p.prototype.is_empty() || !seen.insert(p.slot.to_ascii_uppercase()) {
                continue;
            }
            // Составное орудие — один объект гнезда, прочность — сумма половинок (`CompoundVehiclePart::GetDurability`).
            let obj = w.create(p.slot_prototype());
            let (now, max) = slot_durability(&self.player, &p.slot);
            if max > 0.0 {
                if let Some(e) = w.get_mut(obj) {
                    e.health = Some((now, max));
                }
            }
            if let Some(old) = w.set_part(v, &p.slot, Some(obj)) {
                w.remove(old);
            }
        }
        // У новой машины могут отсутствовать гнёзда прежней. Кузов в общем гнезде уже заменён, чтобы
        // склад перенёс содержимое напрямую при `set_part`.
        for slot in registered.keys().filter(|s| !seen.contains(&s.to_ascii_uppercase())) {
            if let Some(old) = w.set_part(v, slot, None) {
                w.remove(old);
            }
        }
        // Склад уже по кузову, а машина собрана такой — пересобирать нечего.
        w.parts_changed.remove(&v);
    }

}

/// Прочность того, что стоит в гнезде, и наибольшая: у составного орудия — суммы по половинкам
/// (`CompoundVehiclePart::GetDurability`, `GetMaxDurability`), у прочих — сама часть.
fn slot_durability(unit: &Unit, slot: &str) -> (f32, f32) {
    unit.parts
        .iter()
        .filter(|p| p.attached() && p.slot == slot && p.max_durability > 0.0)
        .fold((0.0, 0.0), |(now, max), p| (now + p.durability.max(0.0), max + p.max_durability))
}

/// Прочность частей и патроны орудий машины — в их объекты (окна читают их оттуда).
fn store_parts(unit: &Unit, w: &mut world::World, vehicle: i32) {
    let parts = w.parts_of(vehicle);
    for p in unit.parts.iter().filter(|p| p.attached() && !p.slot.is_empty() && p.max_durability > 0.0) {
        if let Some(e) = parts.get(&p.slot).and_then(|&o| w.get_mut(o)) {
            e.health = Some(slot_durability(unit, &p.slot));
        }
    }
    for (i, g) in unit.guns.iter().enumerate() {
        let Some(&obj) = parts.get(&g.spec.slot) else { continue };
        // Патроны составного орудия — первой половинки (`CompoundGun::_GetFirstGun`).
        if unit.guns[..i].iter().any(|o| o.spec.slot == g.spec.slot) {
            continue;
        }
        let full = g.shells == g.spec.charge_size && g.pool == g.spec.pool;
        let scripted_pool = w.props.get(&obj).and_then(|p| p.shells).map(|s| s.0);
        let shells = (!full || scripted_pool.is_some()).then(|| (g.pool.or(scripted_pool).unwrap_or_else(|| crate::affix::default(w, &g.spec.prototype, crate::affix::SHELLS_IN_POOL).map_or(0, |v| v.0 as u32)), g.shells));
        if shells.is_some() || g.charging.is_some() || w.props.contains_key(&obj) {
            let p = w.props.entry(obj).or_default();
            p.shells = shells;
            p.charging = g.charging;
            p.gun_state = Some((g.charge_state(), g.charging.unwrap_or(g.saved_charge_time)));
        }
    }
}

impl Drive {
    /// Пересобрать машину игрока по реестру, если её части сменились (`SetPartByName` →
    /// `_Construct`) или игрок пересел на другую машину (`ChangeVehicleByExisting` при покупке в
    /// мастерской): прототип — машины игрока в реестре, гнёзда — по объектам-частям, числа частей — по
    /// их свойствам (аффиксы), прочность частей и патроны — по объектам, здоровье и бак — по машине.
    /// Тело встаёт на прежнее место.
    fn rebuild_player(&mut self, game: &Game, level: &Level, renderer: &mut Renderer) {
        let (Some(script), Some(&old)) = (self.script.as_ref(), self.entities.first()) else { return };
        // Машина, заранее найденная `script_player` для главного меню, связывается в `spawn_scripted`.
        let observer = self.player.prototype.is_empty();
        if old.is_none() && !observer { return; }
        let shared = script.shared.clone();
        // Игрок сел в машину, которая уже ездит в бою (`g_Player:AddChild` брошенного Scout на r3m2): у оригинала это та
        // же машина с тем же телом (`Player::AddChild` лишь меняет `m_vehicleObjId`), прежняя остаётся стоять на своём
        // месте. Юниты меняются местами, а не собираются заново.
        let taken = shared.borrow().world.player_vehicle().filter(|&v| Some(v) != old).and_then(|v| self.entities.iter().skip(1).position(|e| *e == Some(v)));
        if let Some(k) = taken {
            self.swap_player(k, &shared);
            if observer { self.follow_first_vehicle(); }
            return;
        }
        let (v, parts) = {
            let mut sh = shared.borrow_mut();
            let Some(v) = sh.world.player_vehicle().or(old) else { return };
            if !sh.world.parts_changed.remove(&v) && Some(v) == old {
                return;
            }
            (v, sh.world.parts_of(v))
        };
        let sh = shared.borrow();
        let w = &sh.world;
        let proto = w.get(v).map_or_else(|| self.player.prototype.clone(), |e| e.prototype.clone());
        // Новая машина от скрипта (`AddPlayerNewVehicle`: `CreateNewObject` + `g_Player:AddChild`) частей в реестре ещё не
        // имеет — у оригинала их заводит создание объекта по прототипу; собрать по прототипу и завести их в реестр.
        let same = Some(v) == old;
        let fresh = !same && parts.is_empty();
        let refit: Vec<(String, String)> = if fresh {
            Vec::new()
        } else {
            generator::slots(game, &proto)
                .iter()
                .map(|s| (s.id.clone(), parts.get(&s.id).and_then(|&o| w.get(o)).map_or(String::new(), |e| e.prototype.clone())))
                .collect()
        };
        let mut spec = match vehicle::build_with(game, &proto, &refit) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("машина игрока не пересобралась: {e:#}");
                return;
            }
        };
        apply_part_props(game, &mut spec, w, &parts);
        // Та же машина пересобирается на своём месте в бою; новая встаёт там, где её оставили в
        // мире (`Player::AddChild` лишь меняет `m_vehicleObjId`, машина не едет под игрока): личная
        // машина гонок r4m1 ждёт на парковке, а не на месте снятой с гонки (issue #66). В мастерской
        // её мир уже поставили на место прежней (`change_player_vehicle_of`) — выходит то же место.
        let parked = (!same).then(|| w.get(v)).flatten();
        let (mut pos, rot) = parked.map(|e| (e.pos, e.rot)).unwrap_or_else(|| {
            let place = self.physics.car_transform(&self.player.car);
            let (_, rot, pos) = place.to_scale_rotation_translation();
            (pos, rot)
        });
        if observer { pos.y = pos.y.max(level.terrain.height(pos.x, pos.z) + 1.2); }
        let fuel = w.fuel.get(&v).map_or(if observer { spec.engine.max_fuel } else { self.player.car.fuel }, |f| f.0);
        let health = w.get(v).and_then(|e| e.health);
        let motion = self.physics.motion(&self.player.car);
        self.physics.remove_car(&self.player.car);
        // Дым разрушенных групп — узлы сцены части: переезжают на пересобранную часть, а не рождаются заново.
        let mut carried: HashMap<usize, Vec<(u64, Mat4)>> = HashMap::new();
        for (i, piece) in self.player.parts.iter().enumerate() {
            if let Some(h) = piece.handle.filter(|_| !piece.jaded_keys.is_empty()) {
                carried.insert(i, renderer.take_attached(h));
            }
        }
        for piece in self.player.parts.iter().chain(&self.player.wheels) {
            if let Some(h) = piece.handle {
                renderer.release_dynamic(h);
            }
        }
        let belong = if observer { parked.map_or(self.player.belong, |e| e.belong) } else { self.player.belong };
        let mut unit = Unit::new(game, renderer, &mut self.physics, &spec, pos, rot, belong);
        unit.set_headlights(self.player.headlights());
        unit.car.fuel = if spec.engine.max_fuel > 0.0 { fuel.min(spec.engine.max_fuel) } else { fuel };
        if let Some((now, max)) = health {
            unit.health = now;
            unit.max_health = max.max(1.0);
        }
        // Прочность составного орудия делится поровну между половинками (`CompoundVehiclePart::SetDurability`).
        let shares: HashMap<String, f32> = unit.parts.iter().filter(|p| !p.compound.is_empty()).fold(HashMap::new(), |mut m, p| {
            *m.entry(p.slot.clone()).or_default() += 1.0;
            m
        });
        for piece in unit.parts.iter_mut().filter(|p| !p.slot.is_empty() && p.role != Role::Detail) {
            if let Some((now, max)) = parts.get(&piece.slot).and_then(|&o| w.get(o)).and_then(|e| e.health) {
                let n = shares.get(&piece.slot).copied().unwrap_or(1.0);
                piece.durability = now / n;
                piece.max_durability = max / n;
            }
        }
        for g in &mut unit.guns {
            let props = parts.get(&g.spec.slot).and_then(|o| w.props.get(o));
            if let Some((pool, shells)) = props.and_then(|p| p.shells) {
                g.shells = shells.min(g.spec.charge_size);
                if g.pool.is_some() {
                    g.pool = Some(pool);
                }
            }
            // Перезарядка, застигнутая сейвом или пересборкой, идёт дальше (`Gun::LoadRuntimeValues`: `ChargeState`,
            // `CurrentReChargingTime`); без неё пустая обойма не стреляла до ручной перезарядки (issue #19).
            g.charging = props.and_then(|p| p.charging).filter(|_| g.spec.with_charging);
            if let Some((state, elapsed)) = props.and_then(|p| p.gun_state) {
                g.saved_charge_time = elapsed;
                g.set_script_state(world::GunProperty::State, state);
            }

        }
        // Ремонт вмятин (решение пользователя 02.11.2026, у оригинала их нет): мастерская чинит сперва здоровье машины
        // (`GarageWnd::Repair`), а удары бьют именно его — вмятина остаётся на ту долю, что осталась от недостачи
        // здоровья машины или прочности части, что меньше; полный ремонт — гладко (issue #73: ремонт их не снимал).
        let lack = |now: f32, max: f32| (max - now).max(0.0);
        let mended = |old: f32, new: f32| if new < old - 0.01 { new / old } else { 1.0 };
        let keep_health = mended(lack(self.player.health, self.player.max_health), lack(unit.health, unit.max_health));
        // Повреждения мешей — с той же части в том же гнезде той же машины (купленная машина — другие объекты);
        // выросшая прочность (ремонт) лечит каждую группу на прирост (`_OnDurabilityValueAfterChange`).
        for piece in unit.parts.iter_mut().filter(|p| !p.slot.is_empty() && same) {
            let Some(oi) = self.player.parts.iter().position(|o| o.slot.eq_ignore_ascii_case(&piece.slot) && o.prototype == piece.prototype && o.model == piece.model) else { continue };
            let old = &self.player.parts[oi];
            // Декали едут с частью; ремонт (прочность выросла) снимает все (`_OnDurabilityValueAfterChange`).
            piece.decals = if piece.durability > old.durability { Vec::new() } else { old.decals.clone() };
            if !old.dents.is_empty() {
                piece.dents = old.dents.clone();
                let keep_part = mended(lack(old.durability, old.max_durability), lack(piece.durability, piece.max_durability));
                piece.dents.relax(keep_health.min(keep_part));
                piece.dents_dirty = true;
            }
            let Some(mut groups) = old.groups.clone() else { continue };
            let Some(model) = crate::breakage::model(game, &piece.model) else { continue };
            let repaired = groups.repair(&model, piece.durability - old.durability);
            // Дым группы, сменившей вариант при ремонте, гаснет (`RemoveNode`), остальной едет на новую часть.
            let nodes = carried.remove(&oi).unwrap_or_default();
            for &(g, k) in &old.jaded_keys {
                match (nodes.iter().find(|(n, _)| *n == k), piece.handle) {
                    (Some(&(_, local)), Some(h)) if !repaired.contains(&g) => {
                        renderer.reattach(h, k, local);
                        piece.jaded_keys.push((g, k));
                    }
                    _ => renderer.detach_effect(usize::MAX, k),
                }
            }
            if let Some(h) = piece.handle {
                renderer.set_dynamic_cfg(game, h, groups.cfg(&model));
            }
            piece.groups = Some(groups);
        }
        // Детям мятых частей — мятые точки крепления, корпусу — ужатые коробки.
        unit.place_children();
        unit.hull_dirty = true;
        if same {
            // Сохраняем ход подвески относительно креплений после ремонта и пересборки.
            unit.reshape_hull(&mut self.physics);
            self.physics.set_motion(&mut unit.car, &motion, true);
        }
        // Части, которых больше нет, уносят свой дым.
        for (k, _) in carried.into_values().flatten() {
            renderer.detach_effect(usize::MAX, k);
        }
        // Прицеп той же машины цепляется к пересобранной (`LP_TRAIL01` кузова, иначе шасси); прежняя машина уносит свой
        // на прилавок (`swap_player_trailers` ниже, №333: иначе он ехал за новой, а скрипт цеплял ей второй).
        let old_body = self.player.car.body();
        let on_tractor = spec.hitch_basket.or(spec.hitch_chassis).unwrap_or(Vec3::new(0.0, 1.0, -spec.size().z * 0.5));
        for other in self.others.iter_mut().filter(|_| same) {
            self.physics.retow(old_body, &unit.car, &mut other.car, on_tractor);
        }
        self.player = unit;
        if observer { self.follow_first_vehicle(); }
        if !same {
            // Новая машина игрока — первая в бою; прежняя стоит на прилавке мастерской.
            self.entities[0] = Some(v);
            println!("игрок пересел: {proto}");
        }
        println!("машина игрока пересобрана: частей {}, орудий {}", spec.parts.len(), spec.guns.len());
        for g in &spec.guns {
            let affixes = parts.get(&g.slot).map(|&o| crate::affix::names(w, o).join(" ")).unwrap_or_default();
            println!("  орудие {} [{affixes}] в {}: урон {:.1}, темп {:.1}/мин, дальность {:.0}, разброс {:.3}°, обойма {}, перезарядка {:.2} с", g.prototype, g.slot, g.damage * g.pellets as f32, g.firing_rate, g.firing_range, g.grouping_angle.to_degrees(), g.charge_size, g.recharging_time);
        }
        drop(sh);
        // Машина боя — первая (`Kind::Vehicle(Some(0))`): по ней её видят локации и прочее «кто где»; прежняя ушла из боя.
        if !same {
            let mut sh = shared.borrow_mut();
            if let Some(e) = old.and_then(|id| sh.world.get_mut(id)).filter(|e| e.kind == Kind::Vehicle(Some(0))) {
                e.kind = Kind::Vehicle(None);
            }
            if let Some(e) = sh.world.get_mut(v) {
                e.kind = Kind::Vehicle(Some(0));
            }
            drop(sh);
            self.swap_player_trailers(old_body, v, &shared);
        }
        if fresh {
            self.register_player_parts();
        }
    }

    fn follow_first_vehicle(&mut self) {
        let forward = self.physics.car_transform(&self.player.car).z_axis;
        let distance = CAMERA_DISTANCE.min(self.player.camera.1);
        self.clear_camera_turn();
        self.camera_mode = CameraMode::Follow;
        self.orbit_yaw = forward.x.atan2(forward.z).to_degrees();
        self.orbit_pitch = -12.0;
        self.rho = distance;
        self.desired = distance;
    }

    /// Ящики, которые задевает шар подбора машины игрока (`TakingRadius` прототипа против
    /// `IntersectionRadius` ящика), по номерам объектов.
    pub fn chests_in_reach(&self, game: &Game) -> Vec<i32> {
        if self.player.dead {
            return Vec::new();
        }
        let taking = game.prototype_f32(&self.player.prototype, "TakingRadius").unwrap_or(1.0);
        let at = self.physics.car_transform(&self.player.car).w_axis.truncate();
        let sh = self.script.as_ref().map(|s| s.shared.borrow());
        let mut out: Vec<i32> = self
            .chests
            .iter()
            .filter(|c| !c.gone)
            .filter(|c| {
                let radius = sh.as_ref().and_then(|sh| sh.world.get(c.entity)).and_then(|e| game.prototype_f32(&e.prototype, "IntersectionRadius")).unwrap_or(self.chest_radius);
                self.physics.body_transform(c.body).w_axis.truncate().distance(at) <= taking + radius
            })
            .map(|c| c.entity)
            .collect();
        out.sort_unstable();
        out
    }

    /// Подобрать груз из ящиков рядом (`MotherPanel::PickUpItemsFromGround`): всё, что влезло, — в
    /// кузов, о каждом предмете — сообщение; не влезло что-то — подсказка, какой клавишей открыть
    /// окно снаряжения. `false` — поднимать нечего или ничего не влезло: тогда клавиша открывает окно.
    pub fn pick_up(&mut self, game: &Game) -> bool {
        let chests = self.chests_in_reach(game);
        let (Some(script), Some(&Some(vehicle))) = (self.script.as_ref(), self.entities.first()) else { return false };
        if chests.is_empty() {
            return false;
        }
        let mut sh = script.shared.borrow_mut();
        let (original, added) = sh.world.pick_up(game, vehicle, &chests);
        if original == 0 || added.is_empty() {
            return false;
        }
        // `GetFullDescriptionWithAffixes`: имя поднятого предмета — с приставками и окончаниями аффиксов.
        for obj in &added {
            sh.messages.push(Message { important: false, by_id: true, text: "fm_item_pickup".into(), params: vec![MsgParam::Obj(*obj)] });
        }
        if original != added.len() {
            sh.messages.push(Message { important: false, by_id: true, text: "fm_items_remained_on_ground".into(), params: vec![MsgParam::Str("IM_UI_INVENTORY".into())] });
        }
        println!("подобрано {} из {}", added.len(), original);
        true
    }

    /// Подсказка о грузе (`_CheckForNearbyChests`): когда рядом впервые появился ящик —
    /// «Нажмите (клавиша), чтобы поднять груз.».
    fn chest_hint(&mut self, game: &Game) {
        let count = self.chests_in_reach(game).len();
        if count > 0 && self.nearby_chests == 0 {
            if let Some(script) = self.script.as_ref() {
                script.shared.borrow_mut().messages.push(Message { important: false, by_id: true, text: "fm_take_chest_hint".into(), params: vec![MsgParam::Str("IM_UI_INVENTORY".into())] });
            }
        }
        self.nearby_chests = count;
    }

    /// Орудия игрока, что стоят на машине.
    pub fn player_guns(&self) -> Vec<GunStatus> {
        let u = &self.player;
        let groups = self.script.as_ref().map(|s| s.shared.borrow().world.weapon_groups.clone()).unwrap_or_default();
        u.guns
            .iter()
            .filter(|g| u.parts[g.base].attached())
            .map(|g| {
                let p = &u.parts[g.base];
                let durable = p.max_durability <= 0.0 || p.durability > 0.0;
                GunStatus {
                    slot: g.spec.slot.clone(),
                    prototype: g.spec.prototype.clone(),
                    can_fire: g.can_fire(durable),
                    ready: !g.spec.with_charging || g.charging.is_none(),
                    charge_size: g.spec.charge_size,
                    shells: g.shells,
                    recharging_time: g.recharging_time(),
                    recharging: g.charging.unwrap_or(0.0),
                    with_charging: g.spec.with_charging,
                    pool: g.pool,
                    group: groups.group_of(&g.spec.slot),
                }
            })
            .fold(Vec::<GunStatus>::new(), |mut list, g| {
                // Составное орудие (`CompoundGun`: боковые установки, по орудию на сторону) — одна строка, как одна часть
                // гнезда у оригинала (`WeaponInfoList::CreateItems`, issue #32): значок — части гнезда (`hailSideGun`), заряд
                // и запас — первой половинки (`_GetFirstGun`), стрелять можно, если может любая (`CompoundGun::CanFire`).
                match list.iter_mut().find(|o| o.slot == g.slot) {
                    Some(o) => o.can_fire |= g.can_fire,
                    None => {
                        let compound = u.parts.iter().find(|p| p.slot == g.slot && !p.compound.is_empty()).map(|p| p.compound.clone());
                        list.push(GunStatus { prototype: compound.unwrap_or(g.prototype.clone()), ..g });
                    }
                }
                list
            })
    }

    /// Где камера и куда смотрит по рыску (градусы, 0 — север, по часовой).
    pub fn camera_view(&self) -> (Vec3, f32) {
        (self.camera_pos, self.orbit_yaw)
    }

    /// Захват цели ракетами для прицела (`GetToBeLockedObjId`, `GetTimeToLockTarget`): сколько
    /// секунд игрок держит на прицеле ещё не захваченного врага.
    pub fn capturing(&self) -> Option<f32> {
        self.seen.map(|_| self.seen_for)
    }

    /// Мс с начала прогона.
    pub fn clock_ms(&self) -> u64 {
        (self.clock * 1000.0) as u64
    }

    pub fn player_status(&self) -> PlayerStatus {
        let u = &self.player;
        let part = |role: Role| u.parts.iter().find(|p| p.role == role && p.attached()).map(|p| (p.durability.max(0.0), p.max_durability));
        let place = self.physics.car_transform(&u.car);
        PlayerStatus {
            alive: !u.dead,
            health: (u.health.max(0.0), u.max_health),
            fuel: (u.car.fuel, u.car.max_fuel()),
            velocity: self.physics.car_velocity(&u.car),
            forward: place.z_axis.truncate(),
            max_speed: u.max_speed,
            cabin: part(Role::Cabin),
            basket: part(Role::Basket),
            position: place.w_axis.truncate(),
            look: u.look.clone(),
        }
    }

    /// Сколько снарядов сейчас в полёте.
    pub fn flying(&self) -> usize {
        self.projectiles.len()
    }

    /// Следующий режим камеры (`OnGameSwitchCamera`, если в `config.cfg` `g_switchCameraAllow`):
    /// за машиной → с бампера → свободная (смотрит на восток, `lookAt(origin + x)`) → за машиной.
    pub fn switch_camera(&mut self, game: &Game) {
        if self.player.prototype.is_empty() || !game.config_str("g_switchCameraAllow").is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes")) {
            return;
        }
        self.clear_camera_turn();
        self.camera_mode = match self.camera_mode {
            CameraMode::Follow => {
                self.bumper = None;
                CameraMode::Bumper
            }
            CameraMode::Bumper => {
                self.fly = (self.camera_pos, 90.0, 0.0);
                CameraMode::Fly
            }
            CameraMode::Fly => CameraMode::Follow,
        };
        println!("камера: {:?}", self.camera_mode);
    }

    pub fn turn_camera(&mut self, dx: f32, dy: f32) {
        // Бамперную камеру мышь не вращает, свободную — вращает сама по себе.
        let (pitch, limit) = match self.camera_mode {
            CameraMode::Bumper => return,
            CameraMode::Fly => (self.fly.2, 89.0),
            CameraMode::Follow => (self.orbit_pitch, FOLLOW_PITCH_LIMIT),
        };
        self.mouse_turn.push(Vec2::new(dx, -dy) * MOUSE_SENSITIVITY, pitch, limit);
    }

    pub fn clear_camera_turn(&mut self) {
        self.mouse_turn = crate::camera::MouseTurn::default();
    }

    pub fn zoom_camera(&mut self, steps: f32) {
        // Свободная камера: колесо — скорость полёта, ×1,25 за щелчок (#84, просьба тестировщика; у оригинала колесо
        // и в полёте меняет только дальность камеры следования, а скорость — `camSpeed` консолью).
        if self.camera_mode == CameraMode::Fly {
            self.fly_speed = (self.fly_speed * 1.25f32.powf(steps)).clamp(1.0, 5000.0);
            println!("камера: скорость полёта {:.0} м/с", self.fly_speed);
            return;
        }
        self.desired = crate::cpp::limit(self.desired - steps * 2.0, 3.0, self.player.camera.1);
    }

    /// Дальность из сейва (`CMiracle3d::Player::LoadFromXml`): у оригинала она — только та, к которой камера идёт;
    /// нынешняя доезжает до неё сама, предел машины прижимает обе (`UpdateCameraPosition`).
    pub fn set_desired_distance(&mut self, d: f32) {
        self.desired = d;
    }

    /// Камера не за машиной: прицел — по её же лучу взгляда.
    fn camera_at(&mut self, pos: Vec3, dir: Vec3) -> (Vec3, Vec3) {
        let reach = self.physics.aim_distance(&self.player.car, pos, dir, AIM_REACH).unwrap_or(AIM_REACH);
        self.aim = pos + dir * reach;
        (self.look_from, self.look_dir) = (pos, dir);
        self.camera_pos = pos;
        (pos, pos + dir)
    }

    /// Куда встать камере следования и куда смотреть. Камера стоит на луче взгляда позади
    /// точки над машиной; если между ними преграда — подтягивается к машине, в воду не уходит.
    pub fn chase(&mut self, dt: f32, level: &Level) -> (Vec3, Vec3) {
        // Катсцена ведёт камеру (или держит её на месте, пока ролик не начался).
        if let Some(view) = self.cinematic_camera() {
            self.clear_camera_turn();
            return view;
        }
        let delta = self.mouse_turn.advance(dt);
        if delta != Vec2::ZERO {
            let (yaw, pitch, limit) = match self.camera_mode {
                CameraMode::Fly => (&mut self.fly.1, &mut self.fly.2, 89.0),
                _ => (&mut self.orbit_yaw, &mut self.orbit_pitch, FOLLOW_PITCH_LIMIT),
            };
            *yaw = (*yaw + delta.x).rem_euclid(360.0);
            *pitch = (*pitch + delta.y).clamp(-limit, limit);
        }
        let (pos, target) = self.game_camera(dt, level);
        // Катсцена начинается с той камеры, что была (`m_curCamera`).
        if let Some(script) = self.script.as_ref() {
            let rot = crate::cinematic::view_rotation(target - pos, Vec3::Y);
            script.shared.borrow_mut().cine.cam = crate::cinematic::Cam { pos, rot, zoom: 1.0 };
        }
        (pos, target)
    }

    /// Камера катсцены: место и точка взгляда; верх и увеличение — в `camera_up`, `camera_zoom`.
    /// Кончилась — камера игры смотрит туда же, куда смотрела катсцена (поза камеры у оригинала
    /// одна), и скрипты могут развернуть её за машину (`SetCameraBehindPlayerVehicle`) или к объекту
    /// (`SetCameraDirectionToObj`).
    fn cinematic_camera(&mut self) -> Option<(Vec3, Vec3)> {
        if let Some((pos, rot, zoom)) = self.net_cine_cam() {
            let (forward, up) = crate::cinematic::view_dirs(rot);
            self.cine_owned = true;
            self.camera_up = up;
            self.camera_zoom = zoom;
            return Some(self.camera_at(pos, forward));
        }
        let script = self.script.as_ref()?;
        let (owned, cam, behind, to, angle) = {
            let mut sh = script.shared.borrow_mut();
            let owned = sh.cine.owns_camera();
            let to = sh.camera_to.take().and_then(|id| sh.world.get(id).filter(|e| e.alive).map(|e| e.pos));
            let angle = sh.camera_angle.take();
            if let Some(angle) = angle {
                let (_, pitch, roll) = sh.cine.cam.rot.to_euler(glam::EulerRot::YXZ);
                sh.cine.cam.rot = Quat::from_euler(glam::EulerRot::YXZ, angle.to_radians(), pitch, roll);
            }
            (owned, sh.cine.cam, std::mem::take(&mut sh.camera_behind), to, angle)
        };
        let (forward, up) = crate::cinematic::view_dirs(cam.rot);
        // Гость сетевой игры погиб, облёт остова кончился (решение пользователя 26.10.2026): камера остаётся там, где он
        // кончился. У оригинала меню гибели держит мир, а в сети мир идёт, и камера «за машиной» вокруг перевёрнутого
        // остова смотрела в небо, пока гость ждёт «Возродиться».
        let guest_dead = self.game_over && self.net.as_ref().is_some_and(|n| !n.host);
        if owned || guest_dead {
            self.cine_owned = true;
            self.camera_up = up;
            self.camera_zoom = cam.zoom;
            let (pos, target) = self.camera_at(cam.pos, forward);
            return Some((pos, target));
        }
        if std::mem::take(&mut self.cine_owned) {
            self.orbit_yaw = forward.x.atan2(forward.z).to_degrees().rem_euclid(360.0);
            self.orbit_pitch = forward.y.clamp(-1.0, 1.0).asin().to_degrees().clamp(-FOLLOW_PITCH_LIMIT, FOLLOW_PITCH_LIMIT);
        }
        self.camera_up = Vec3::Y;
        self.camera_zoom = 1.0;
        if angle.is_some() || (self.camera_mode == CameraMode::Follow && (behind || to.is_some())) {
            self.clear_camera_turn();
        }
        if let Some(angle) = angle { self.orbit_yaw = (-angle).rem_euclid(360.0); }
        if self.camera_mode == CameraMode::Follow {
            let car = self.physics.car_transform(&self.player.car);
            if behind {
                let d = car.z_axis.truncate();
                self.orbit_yaw = d.x.atan2(d.z).to_degrees().rem_euclid(360.0);
            }
            if let Some(at) = to {
                let d = at - car.w_axis.truncate();
                self.orbit_yaw = d.x.atan2(d.z).to_degrees().rem_euclid(360.0);
            }
        }
        None
    }

    /// Камера следования упирается в преграды (`CMiracle3d::CollideCamera`): сперва поднимается над водой на
    /// `радиус + 0,1`, потом двоичным поиском между точкой взгляда и желаемым местом ищется самое дальнее, где луч к
    /// точке взгляда ничего не задевает и шар камеры (радиус `camcolradius`, центр на `радиус − 0,1` ближе к точке
    /// взгляда) ни во что не входит; до 21 пробы, конец — шаг меньше 1 см. Найденное расстояние становится нынешней
    /// дальностью (`m_gameCameraRho`) — после преграды камера отъезжает обратно со скоростью колеса, а не скачком.
    fn collide_camera(&mut self, level: &Level, aim: Vec3, mut pos: Vec3) -> Vec3 {
        let radius = self.camera_radius;
        let water = level.water.level_at(pos.x, pos.z) + radius + 0.1;
        if water > pos.y {
            pos.y = water;
        }
        let dist = (pos - aim).length();
        if dist < 1e-4 {
            self.rho = 0.0;
            return pos;
        }
        let back = (pos - aim) / dist;
        // Луч от точки взгляда один на все пробы: проба на расстоянии `d` заслонена, если он упёрся ближе.
        let ray = self.physics.camera_ray(&self.player.car, aim, back, dist);
        let blocked = |d: f32| ray.is_some_and(|hit| hit < d) || self.physics.camera_sphere_blocked(&self.player.car, aim + back * (d - (radius - 0.1)), radius);
        let (mut alt, mut left, mut right) = (dist, 0.0f32, dist);
        let mut at = alt;
        for _ in 0..=20 {
            at = alt;
            if blocked(alt) {
                right = alt;
                alt = (left + alt) * 0.5;
            } else {
                left = alt;
                alt = (right + alt) * 0.5;
                if (at - alt).abs() <= 0.01 {
                    break;
                }
            }
        }
        self.rho = at;
        // Совсем вплотную к точке взгляда направление взгляда не определено: не ближе 10 см.
        aim + back * at.max(0.1)
    }

    /// Камера игры: в городе, с бампера, свободная или за машиной.
    /// Камера игры: в городе, с бампера, свободная или за машиной.
    fn game_camera(&mut self, dt: f32, level: &Level) -> (Vec3, Vec3) {
        let car = self.physics.car_transform(&self.player.car).w_axis.truncate();
        // В городе камера стоит в его точке и смотрит на машину (`CM_CONST`); на пути въезда и
        // выезда — летит по точкам катсцены.
        if let Some(t) = self.in_town.and_then(|t| self.towns.get(t)) {
            return (t.pos + t.pov, car);
        }
        match self.camera_mode {
            // С бампера (`CM_BUMPER`): точка бампера (`Unit::bumper`); место догоняет её с
            // отставанием не больше 2 м,
            // поворот — так же (`SLerp` на 5 × время кадра).
            CameraMode::Bumper => {
                let place = self.physics.car_transform(&self.player.car);
                let (_, rot, _) = place.to_scale_rotation_translation();
                let org = place.transform_point3(self.player.bumper);
                let k = (dt * 5.0).min(1.0);
                let (old, old_rot) = self.bumper.unwrap_or((org, rot));
                let lag = ((org - old) * k + old - org).clamp_length_max(2.0);
                let pos = org + lag;
                let r = old_rot.slerp(rot, k);
                self.bumper = Some((pos, r));
                let dir = r * Vec3::Z;
                return self.camera_at(pos, dir);
            }
            // Свободная (`CM_FLYCAMERA`): стрелки ведут её со скоростью `camSpeed` в осях взгляда.
            CameraMode::Fly => {
                let dir = render::look_dir(self.fly.1, self.fly.2);
                let right = Vec3::Y.cross(dir).normalize_or_zero();
                let up = dir.cross(right);
                let m = self.fly_move;
                self.fly.0 += (right * m.x + up * m.y + dir * m.z) * self.fly_speed * dt;
                return self.camera_at(self.fly.0, dir);
            }
            CameraMode::Follow => {}
        }
        // Камера следования, как в оригинале: висит на луче взгляда позади точки над машиной, углы задаёт мышь,
        // дистанцию — колесо. Предел дальности — машины, за которой камера сейчас (`CM_FOLLOWMODE` каждый кадр
        // прижимает `m_gameCameraRho` и `m_desiredDistance` к `GetCameraMaxDist()`): пересел — новый предел.
        let (height, max_dist) = self.player.camera;
        // `CameraMaxDist` машины — из прототипа как есть; порядок проверок оригинала (№328).
        self.rho = crate::cpp::limit(self.rho, 0.0, max_dist);
        self.desired = crate::cpp::limit(self.desired, 0.0, max_dist);
        let target = car + Vec3::Y * height;
        let step = CAMERA_DISTANCE_SPEED * dt;
        self.rho += (self.desired - self.rho).clamp(-step, step);
        let back = -render::look_dir(self.orbit_yaw, self.orbit_pitch);
        let pos = self.collide_camera(level, target, target + back * self.rho);
        // Прицел — то, во что упирается луч взгляда камеры; в небе — точка вдалеке.
        let reach = self.physics.aim_distance(&self.player.car, target, -back, AIM_REACH).unwrap_or(AIM_REACH);
        self.aim = target - back * reach;
        (self.look_from, self.look_dir) = (target, -back);
        self.camera_pos = pos;
        (pos, target)
    }
}

/// Мир для менеджера странников (`wanderers::Host`): видимость, постановка команд и их машин,
/// команды движения.
struct Wander<'a> {
    drive: &'a mut Drive,
    game: &'a Game,
    level: &'a Level,
    shared: std::rc::Rc<std::cell::RefCell<Shared>>,
    /// Группировка и объект реестра менеджера, чьи команды заводятся.
    belong: i32,
    parent: Option<i32>,
    /// Убранные команды: менеджер о них забудет (`GE_OBJECT_DIE`).
    gone: Vec<i32>,
}

impl wanderers::Host for Wander<'_> {
    fn visible(&self, at: glam::Vec2) -> bool {
        self.drive.cell_visible(self.level, at.x, at.y)
    }

    fn rand(&mut self) -> u32 {
        self.shared.borrow_mut().rand.next()
    }

    fn spawn(&mut self, manager: usize, prototype: &str, kind: wanderers::Kind, at: glam::Vec2) -> Option<i32> {
        self.drive.spawn_wanderers(self.game, self.level, manager, prototype, kind, at, self.belong, self.parent)
    }

    fn send(&mut self, team: i32, to: glam::Vec2) {
        // Машины только что заведённой команды встают в мир при ближайшей синхронизации, а в
        // оригинале они есть сразу: до тех пор команда ждёт (иначе её ИИ ищет путь без машин).
        let waiting = Drive::members(&self.shared.borrow(), team).iter().any(|&v| self.shared.borrow().world.get(v).is_some_and(|e| e.kind == Kind::Vehicle(None)));
        if waiting {
            self.drive.wander_pending.insert(team, to);
            return;
        }
        self.drive.wander_pending.remove(&team);
        if let Some(ai) = self.shared.borrow_mut().ais.get_mut(&team) {
            ai.put_command(1, vec![crate::ai::Param::Vec(Vec3::new(to.x, 0.0, to.y))]);
        }
    }

    fn remove(&mut self, team: i32) {
        self.drive.remove_team(team);
        self.gone.push(team);
    }

    fn set_waiting(&mut self, team: i32) {
        if let Some(t) = self.drive.wander_teams.get_mut(&team) {
            t.waiting = true;
        }
    }

    fn kind(&self, team: i32) -> Option<wanderers::Kind> {
        self.drive.wander_teams.get(&team).map(|t| t.kind)
    }
}

impl Drive {
    /// Машины команды, которые есть в мире или вот-вот встанут: живые дети-машины (`GetVehicles`).
    fn members(sh: &Shared, team: i32) -> Vec<i32> {
        sh.world.get(team).map_or(Vec::new(), |t| t.children.iter().copied().filter(|&c| sh.world.get(c).is_some_and(|e| e.alive && matches!(e.kind, Kind::Vehicle(_)))).collect())
    }

    /// Машина переходит в команду (`RemoveChild` + `AddChild`): берёт её группировку
    /// (`LinkToParent`), обе команды пересматривают бой.
    fn join_team(sh: &mut Shared, team: i32, vehicle: i32) {
        let old = sh.world.get(vehicle).and_then(|e| e.parent);
        sh.world.adopt(team, vehicle);
        let belong = sh.world.get(team).map_or(-1, |t| t.belong);
        if let Some(e) = sh.world.get_mut(vehicle) {
            e.belong = belong;
        }
        for t in old.into_iter().chain([team]) {
            if crate::script::is_team(&sh.world.get(t).map_or(String::new(), |e| e.class.clone())) {
                sh.team_state(t).need_adjust = true;
            }
        }
    }

    /// Машины генератора странников у точки (`WanderersGenerator::GenerateAndPlace`): каждая встаёт
    /// на ближайшее свободное место. Пока без команды и группировки.
    fn generate_wanderers(&mut self, game: &Game, level: &Level, generator: &str, count: i32, at: Vec3, taken: &mut Vec<(Vec3, f32)>) -> Vec<i32> {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return Vec::new() };
        let gen = self.wander_gens.entry(generator.to_ascii_lowercase()).or_insert_with(|| {
            let g = generator::Wanderers::load(game, generator);
            if g.is_none() {
                println!("странники: нет генератора {generator}");
            }
            g
        });
        let Some(gen) = gen.as_ref() else { return Vec::new() };
        let made = {
            let mut sh = shared.borrow_mut();
            gen.generate(count, &mut sh.rand)
        };
        let mut ids = Vec::new();
        for (proto, refit) in made {
            let radius = game.prototype_f32(&proto, "IntersectionRadius").unwrap_or(3.0);
            let mut pos = self.valid_position(at, radius, taken).unwrap_or(at);
            pos.y = level.terrain.height(pos.x, pos.z);
            taken.push((pos, radius));
            let mut sh = shared.borrow_mut();
            let (class, kind) = sh.world.class_of(&proto);
            let mut e = world::Entity::new("Wanderer".into(), proto, class, kind, -1, None);
            e.pos = pos;
            let id = sh.world.add(e);
            sh.world.created.push(id);
            refit_basket(&mut sh.world, id, &refit);
            // `ComplexPhysicObjPrototypeInfo::CreateObject`: `SetRandomSkin`.
            let sh = &mut *sh;
            random_skin(game, &mut sh.world, &mut sh.rand, id, &refit);
            if !refit.is_empty() {
                self.refits.insert(id, refit);
            }
            ids.push(id);
        }
        ids
    }

    /// Команда странника и её машины (`CreateNewObject` + `CaravanTeam::GenerateAndPlace`,
    /// `VagabondTeam::GenerateAndPlace`). Караван: торговцы (каждому 1–3 случайного товара из
    /// `WaresPrototypes` команды), потом охрана. Бродяга: одна машина генератора и товар. На
    /// случайный скин `rand()` тратится, как в оригинале (скинов пока нет).
    #[allow(clippy::too_many_arguments)]
    fn spawn_wanderers(&mut self, game: &Game, level: &Level, manager: usize, proto: &str, kind: wanderers::Kind, at: glam::Vec2, belong: i32, parent: Option<i32>) -> Option<i32> {
        let shared = self.script.as_ref()?.shared.clone();
        let team = {
            let mut sh = shared.borrow_mut();
            let (class, _) = sh.world.class_of(proto);
            if class.is_empty() {
                println!("странники: нет прототипа команды {proto}");
                return None;
            }
            sh.world.add(world::Entity::new(String::new(), proto.to_string(), class, Kind::Other, belong, parent))
        };
        if let Some(script) = self.script.as_ref() {
            script.attach_ai(team);
        }
        shared.borrow_mut().team_state(team);
        // Свободное место ищется среди шаров на высоте рельефа: точка выезда — тоже на ней.
        let start = Vec3::new(at.x, level.terrain.height(at.x, at.y), at.y);
        let mut taken: Vec<(Vec3, f32)> = collect_obstacles(&self.physics, &self.player, &self.others, &self.chests, self.chest_radius, &self.target_obstacles, &self.target_health, &[], &self.settlements, &shared.borrow().world).into_iter().map(|o| (o.pos, o.radius)).collect();
        let wares: Vec<String> = generator::tokens(game.prototype_attr(proto, "WaresPrototypes").unwrap_or(""), "(), ;\t").map(str::to_string).collect();
        let attr = |name: &str| game.prototype_attr(proto, name).map(str::trim).filter(|g| !g.is_empty()).map(str::to_string);
        let mut members = Vec::new();
        let mut guards = Vec::new();
        let ware = |shared: &std::rc::Rc<std::cell::RefCell<Shared>>, vehicle: i32| {
            // `rand() % size` — какой товар, `rand() % 3 + 1` — сколько; при пустом списке оригинал
            // делит на ноль.
            if !wares.is_empty() {
                let mut sh = shared.borrow_mut();
                let which = sh.rand.next() as usize % wares.len();
                let amount = (sh.rand.next() % 3 + 1) as i32;
                sh.world.vehicle_add_items(vehicle, &wares[which], amount);
            }
        };
        match kind {
            wanderers::Kind::Caravan => {
                if let Some(g) = attr("TradersVehiclesGeneratorName") {
                    let traders = self.generate_wanderers(game, level, &g, -1, start, &mut taken);
                    for &t in &traders {
                        ware(&shared, t);
                    }
                    members.extend(traders);
                }
                if let Some(g) = attr("GuardVehiclesGeneratorName") {
                    guards = self.generate_wanderers(game, level, &g, -1, start, &mut taken);
                    members.extend(guards.iter().copied());
                }
            }
            wanderers::Kind::Vagabond => {
                // В команду идёт только первая машина генератора: остальные (если генератор без
                // `DesiredCount` дал больше одной) остаются стоять без команды.
                if let Some(g) = attr("VehicleGeneratorPrototype") {
                    members.extend(self.generate_wanderers(game, level, &g, 1, start, &mut taken).into_iter().take(1));
                }
            }
        }
        {
            let mut sh = shared.borrow_mut();
            let sh = &mut *sh;
            for &v in &members {
                // `CaravanTeam::GenerateAndPlace`, `VagabondTeam`: `SetRandomSkin`.
                let refit = self.refits.get(&v).cloned().unwrap_or_default();
                random_skin(game, &mut sh.world, &mut sh.rand, v, &refit);
                Self::join_team(sh, team, v);
            }
        }
        if kind == wanderers::Kind::Vagabond && !members.is_empty() {
            ware(&shared, members[0]);
        }
        let remove_when_empty = kind == wanderers::Kind::Vagabond && game.prototype_attr(proto, "RemoveWhenChildrenDead").is_none_or(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "0"));
        self.wander_teams.insert(team, wanderers::Team { kind, manager, remove_when_empty, waiting: false, guard_team: None, guards, attacker: None });
        Some(team)
    }

    /// Убрать команду с машинами (`Team::Remove`), у каравана — и его охрану (`CaravanTeam::Remove`).
    fn remove_team(&mut self, team: i32) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let guard = self.wander_teams.get(&team).and_then(|t| t.guard_team);
        for t in std::iter::once(team).chain(guard) {
            let members = Self::members(&shared.borrow(), t);
            for v in members {
                match self.who_of(v) {
                    Some(Who::Other(i)) => self.vanish(i),
                    _ => {
                        if let Some(e) = shared.borrow_mut().world.get_mut(v) {
                            e.alive = false;
                        }
                    }
                }
                shared.borrow_mut().roles.remove(&v);
            }
            let mut sh = shared.borrow_mut();
            if let Some(e) = sh.world.get_mut(t) {
                e.alive = false;
            }
            sh.ais.remove(&t);
            sh.teams.remove(&t);
        }
        self.wander_teams.remove(&team);
        self.wander_pending.remove(&team);
    }

    /// Подбитый караван (`CaravanTeam::_DoUnderAttack`): запоминает обидчика; охрана, что ещё едет
    /// с ним, уходит отдельной командой (`guardTeam`, заводится один раз) и нападает.
    fn caravan_under_attack(&mut self, team: i32, attacker: i32) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let Some(t) = self.wander_teams.get_mut(&team) else { return };
        let first_hit = t.attacker.is_none();
        t.attacker = Some(attacker);
        let members = Self::members(&shared.borrow(), team);
        let guards: Vec<i32> = members.iter().copied().filter(|v| t.guards.contains(v)).collect();
        if guards.is_empty() {
            if first_hit {
                let sh = shared.borrow();
                let proto = sh.world.get(team).map_or(String::new(), |e| e.prototype.clone());
                let away: Vec<String> = t.guards.iter().filter_map(|g| sh.world.get(*g).filter(|e| e.alive).map(|e| format!("{g} у {:.0} {:.0}", e.pos.x, e.pos.z))).collect();
                println!("странники: караван {team} ({proto}) подбит, охраны при нём нет (охрана по прототипу: {}, живая вне каравана: {away:?}) — стреляет по {attacker} сам", t.guards.len());
            }
            return;
        }
        let guard = match t.guard_team {
            Some(g) => g,
            None => {
                let g = {
                    let mut sh = shared.borrow_mut();
                    let (class, _) = sh.world.class_of("guardTeam");
                    let belong = sh.world.get(team).map_or(-1, |e| e.belong);
                    sh.world.add(world::Entity::new(String::new(), "guardTeam".into(), class, Kind::Other, belong, None))
                };
                if let Some(script) = self.script.as_ref() {
                    script.attach_ai(g);
                }
                if let Some(t) = self.wander_teams.get_mut(&team) {
                    t.guard_team = Some(g);
                }
                g
            }
        };
        let mut sh = shared.borrow_mut();
        for v in guards {
            Self::join_team(&mut sh, guard, v);
        }
        // `Team::AttackNow`.
        combat::adjust_roles(&mut sh, guard, attacker);
        if let Some(ai) = sh.ais.get_mut(&guard) {
            ai.ins_command(2, vec![crate::ai::Param::Id(attacker)]);
        }
        let who = sh.world.get(attacker).map_or(String::new(), |e| format!("{} ({}, {})", e.name, e.prototype, e.belong));
        println!("странники: караван {team} подбит, охрана ({guard}) нападает на {attacker} {who}");
    }

    /// Машины караванов поручений (`Town::SpawnCaravanToLocation` → `Settlement::_SpawnVehicle`):
    /// машина из `Vehicles` города со случайными частями в пустых гнёздах на свободном месте у
    /// локации развёртывания; когда она встала в мир, команда едет к цели (`SetDestination`).
    fn spawn_convoys(&mut self, game: &Game, level: &Level) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let asks = std::mem::take(&mut shared.borrow_mut().world.dynamic.caravans);
        for ask in asks {
            let radius = game.prototype_f32(&ask.vehicle, "IntersectionRadius").unwrap_or(3.0);
            let taken: Vec<(Vec3, f32)> = collect_obstacles(&self.physics, &self.player, &self.others, &self.chests, self.chest_radius, &self.target_obstacles, &self.target_health, &[], &self.settlements, &shared.borrow().world).into_iter().map(|o| (o.pos, o.radius)).collect();
            let at = Vec3::new(ask.deploy.x, level.terrain.height(ask.deploy.x, ask.deploy.z), ask.deploy.z);
            let Some(mut pos) = self.valid_position(at, radius, &taken) else {
                println!("поручение: машине каравана {} нет места", ask.vehicle);
                continue;
            };
            pos.y = level.terrain.height(pos.x, pos.z) + 2.0;
            let (refit, skin) = {
                let mut sh = shared.borrow_mut();
                random_parts(game, &mut sh, &ask.vehicle)
            };
            let mut sh = shared.borrow_mut();
            let (class, kind) = sh.world.class_of(&ask.vehicle);
            let mut e = world::Entity::new(String::new(), ask.vehicle.clone(), class, kind, ask.belong, None);
            e.pos = pos;
            e.skin = skin.unwrap_or(0);
            let id = sh.world.add(e);
            sh.world.created.push(id);
            refit_basket(&mut sh.world, id, &refit);
            if !refit.is_empty() {
                self.refits.insert(id, refit);
            }
            Self::join_team(&mut sh, ask.team, id);
            println!("поручение: машина каравана {} ({id}) у {:.0} {:.0}, едет к {:.0} {:.0}", ask.vehicle, pos.x, pos.z, ask.dest.x, ask.dest.z);
            self.convoy_pending.insert(ask.team, ask.dest);
        }
        let mut pending: Vec<(i32, Vec3)> = self.convoy_pending.iter().map(|(&t, &p)| (t, p)).collect();
        pending.sort_unstable_by_key(|p| p.0);
        for (team, to) in pending {
            let mut sh = shared.borrow_mut();
            let members = Self::members(&sh, team);
            if members.is_empty() || members.iter().any(|&v| sh.world.get(v).is_some_and(|e| e.kind == Kind::Vehicle(None))) {
                continue;
            }
            if let Some(ai) = sh.ais.get_mut(&team) {
                ai.put_command(1, vec![crate::ai::Param::Vec(to)]);
            }
            self.convoy_pending.remove(&team);
        }
    }

    /// Караваны и бродяги за шаг: события их команд, въезд в локации точек, шаг караванов
    /// (`CaravanTeam::_TeamUpdate`) и менеджеров (`WanderersManager::Update`).
    fn wander(&mut self, game: &Game, level: &Level) {
        if self.wanderers.is_empty() {
            return;
        }
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let mut managers = std::mem::take(&mut self.wanderers);
        let player = (!self.player.dead).then(|| self.physics.car_transform(&self.player.car).w_axis.truncate());
        // Хост сети: и машины других игроков (`net_player_cars`, №283).
        let players: Vec<Vec3> = player.into_iter().chain(self.net_player_cars()).collect();
        let (hits, destroyed, reached) = {
            let mut sh = shared.borrow_mut();
            sh.forced_fire.clear();
            (std::mem::take(&mut sh.caravan_hits), std::mem::take(&mut sh.enemy_destroyed), std::mem::take(&mut sh.reached))
        };
        for (team, attacker) in hits {
            if self.wander_teams.contains_key(&team) {
                self.caravan_under_attack(team, attacker);
            }
        }
        // Въезд машины в локацию точки (шар 30 м на земле против шара машины): если это конец
        // пути её команды — команда дошла (`_OnObjectEntersLocation`).
        let vehicles: Vec<(i32, Vec3, f32)> = (0..self.others.len())
            .filter(|&i| !self.others[i].dead)
            .filter_map(|i| Some((self.entity_of(Who::Other(i))?, self.physics.car_transform(&self.others[i].car).w_axis.truncate(), self.others[i].radius)))
            .collect();
        let mut entered = Vec::new();
        for (mi, m) in managers.iter().enumerate() {
            for (pi, p) in m.points.iter().enumerate() {
                let center = Vec3::new(p.pos.x, level.terrain.height(p.pos.x, p.pos.y), p.pos.y);
                for &(v, at, r) in &vehicles {
                    let key = (mi, pi, v);
                    if at.distance(center) < wanderers::WAYPOINT_RADIUS + r {
                        if self.wander_inside.insert(key) {
                            entered.push(key);
                        }
                    } else {
                        self.wander_inside.remove(&key);
                    }
                }
            }
        }
        let mut host = Wander { drive: self, game, level, shared: shared.clone(), belong: -1, parent: None, gone: Vec::new() };
        let mut pending: Vec<(i32, glam::Vec2)> = host.drive.wander_pending.iter().map(|(&t, &p)| (t, p)).collect();
        pending.sort_unstable_by_key(|p| p.0);
        for (team, to) in pending {
            wanderers::Host::send(&mut host, team, to);
        }
        // Охрана покончила с обидчиком (`_OnEnemyDestroyed`): её машины возвращаются в караван; если
        // торговцев не осталось, менеджер даёт каравану цель (`GE_LOST_GUARDS_NEED_DIRECTION`).
        for guard in destroyed {
            let caravans: Vec<i32> = host.drive.wander_teams.iter().filter(|(_, t)| t.guard_team == Some(guard)).map(|(&id, _)| id).collect();
            for caravan in caravans {
                let (own, back) = {
                    let sh = shared.borrow();
                    (Self::members(&sh, caravan), sh.team_vehicles(guard))
                };
                if own.is_empty() && !back.is_empty() {
                    if let Some(m) = host.drive.wander_teams.get(&caravan).map(|t| t.manager) {
                        managers[m].lost_guards(caravan, &mut host);
                    }
                    if let Some(t) = host.drive.wander_teams.get_mut(&caravan) {
                        t.waiting = false;
                    }
                }
                println!("странники: охрана {guard} покончила с обидчиком, {} машин вернулись в караван {caravan}", back.len());
                let mut sh = shared.borrow_mut();
                for v in back {
                    sh.roles.remove(&v);
                    combat::set_attacking(&mut sh, v, false);
                    Self::join_team(&mut sh, caravan, v);
                }
            }
        }
        // Команда дошла до точки пути: менеджер подписан на её `GE_TARGET_REACHED` и вдобавок
        // получает его как родитель — оригинал обрабатывает событие дважды.
        for team in reached {
            if let Some(m) = host.drive.wander_teams.get(&team).map(|t| t.manager) {
                for _ in 0..2 {
                    managers[m].target_reached(team, None, &mut host);
                }
            }
        }
        for (mi, pi, v) in entered {
            let team = shared.borrow().team_of(v);
            if let Some(team) = team.filter(|&t| managers[mi].end_of(t) == Some(pi)) {
                managers[mi].target_reached(team, Some(pi), &mut host);
            }
        }
        // Шаг команд: караван ждёт, пока игрок отъедет, потом убирает машины; без машин (и без
        // охраны) убирается сам; пока обидчик есть — все его машины стреляют по нему. Бродяга без
        // машин убирается (`RemoveWhenChildrenDead`).
        let mut teams: Vec<i32> = host.drive.wander_teams.keys().copied().collect();
        teams.sort_unstable();
        if debug_ai() && (std::env::var_os("EXM_DEBUG_WANDER").is_some() || (host.drive.clock * 0.5).fract() < physics::STEP as f64 * 0.5) {
            let sh = shared.borrow();
            for &team in &teams {
                let t = &host.drive.wander_teams[&team];
                let state = sh.ais.get(&team).map(|a| (a.state_names(&sh.matrices), a.commands.iter().map(|c| c.num).collect::<Vec<_>>(), a.cur_command));
                let form = sh.teams.get(&team).map(|s| (s.formation.pos.x as i32, s.formation.pos.z as i32, s.formation.point, s.formation.path.as_ref().map(|p| p.iter().map(|q| (q.x as i32, q.y as i32)).collect::<Vec<_>>())));
                println!("  странник {team} ({:?}): машин {} в мире {}, ждёт {}, обидчик {:?}, ИИ {state:?}, строй {form:?}", t.kind, Self::members(&sh, team).len(), sh.team_vehicles(team).len(), t.waiting, t.attacker);
                if let Some(g) = t.guard_team {
                    let gs = sh.ais.get(&g).map(|a| (a.state_names(&sh.matrices), a.commands.iter().map(|c| c.num).collect::<Vec<_>>()));
                    let attacking: Vec<bool> = sh.team_vehicles(g).iter().map(|v| sh.fighters.get(v).is_some_and(|f| f.attacking)).collect();
                    println!("    охрана {g}: машин {}, ИИ {gs:?}, в бою {attacking:?}", sh.team_vehicles(g).len());
                }
            }
        }
        for team in teams {
            let Some(t) = host.drive.wander_teams.get(&team) else { continue };
            let (kind, waiting, guard, attacker, remove_when_empty) = (t.kind, t.waiting, t.guard_team, t.attacker, t.remove_when_empty);
            let members = Self::members(&shared.borrow(), team);
            if kind == wanderers::Kind::Vagabond {
                if members.is_empty() && remove_when_empty {
                    wanderers::Host::remove(&mut host, team);
                }
                continue;
            }
            // Отъехал ли игрок (`DistanceFromPlayerToMoveout`) — все игроки сети (№283, issue #116: караван исчезал у гостя на
            // глазах, когда отъезжал хост).
            let near = |v: &i32| shared.borrow().world.get(*v).map_or(f32::MAX, |e| players.iter().map(|p| e.pos.distance(*p)).fold(f32::MAX, f32::min));
            let far = members.iter().map(near).fold(1.0e10f32, f32::min) > host.drive.moveout;
            if waiting && (players.is_empty() || far) {
                for &v in &members {
                    match host.drive.who_of(v) {
                        Some(Who::Other(i)) => host.drive.vanish(i),
                        _ => {
                            if let Some(e) = shared.borrow_mut().world.get_mut(v) {
                                e.alive = false;
                            }
                        }
                    }
                }
            }
            let members = Self::members(&shared.borrow(), team);
            let guards_left = guard.is_some_and(|g| !Self::members(&shared.borrow(), g).is_empty());
            if members.is_empty() && !guards_left {
                wanderers::Host::remove(&mut host, team);
                continue;
            }
            if let Some(a) = attacker {
                let alive = shared.borrow().world.get(a).is_some_and(|e| e.alive);
                if alive {
                    let mut sh = shared.borrow_mut();
                    for v in sh.team_vehicles(team) {
                        sh.forced_fire.insert(v, a);
                    }
                } else if let Some(t) = host.drive.wander_teams.get_mut(&team) {
                    t.attacker = None;
                }
            }
        }
        for (mi, m) in managers.iter_mut().enumerate() {
            host.belong = m.belong;
            host.parent = shared.borrow().world.find(&m.name);
            m.update(mi, physics::STEP, &mut host);
        }
        let gone = std::mem::take(&mut host.gone);
        for team in gone {
            for m in managers.iter_mut() {
                m.team_gone(team);
            }
        }
        self.wanderers = managers;
    }
}

/// Генератор сменил машине кузов — склад меняет поле (`_UpdateRepositoryOnChangeBasket`); пустой
/// прототип — кузов снят.
/// Части машины, созданной `CreateRandomTargetObject`: каждое гнездо без части прототипа, куда
/// часть встанет, получает случайный прототип, чей тип ресурса подходит гнезду (по номерам
/// прототипов, `rand() * (n - 1) / 32767 + 0,5`); гнёзда обходятся стеком, как в оригинале. Скин —
/// случайный (`SetRandomSkin` в `CreateObject`). Возвращает отличия от частей прототипа и скин.
fn random_parts(game: &Game, sh: &mut Shared, vehicle: &str) -> (Vec<(String, String)>, Option<i32>) {
    let slots = generator::slots(game, vehicle);
    let mut parts = generator::default_parts(game, vehicle);
    let fixed: HashSet<String> = parts.keys().cloned().collect();
    let mut refit = Vec::new();
    let items = sh.world.items.clone();
    let mut stack = if slots.is_empty() { Vec::new() } else { vec![0usize] };
    while let Some(d) = stack.pop() {
        for c in (0..slots.len()).filter(|&c| slots[c].parent == Some(d)) {
            let slot = &slots[c];
            if !fixed.contains(&slot.id) && generator::can_attach(game, &slots, &parts, &slot.id) {
                let candidates: Vec<&String> = game.prototype_order().iter().filter(|p| items.resource_of(p).is_some_and(|r| items.resources.kind_of(r, &slot.resource))).collect();
                if candidates.is_empty() {
                    println!("Error: no candidates for resource {}", slot.resource);
                } else {
                    let last = (candidates.len() as f64 - 1.0) as f32;
                    let i = (sh.rand.next() as f64 * last as f64 * 0.000_030_518_509_f32 as f64 + 0.5) as usize;
                    let name = game.prototype(candidates[i]).and_then(|p| p.attr("Name")).unwrap_or(candidates[i]).to_string();
                    parts.insert(slot.id.clone(), name.clone());
                    refit.push((slot.id.clone(), name));
                }
            }
            if slots.iter().any(|s| s.parent == Some(c)) {
                stack.push(c);
            }
        }
    }
    let models = crate::skins::proto_parts(game, vehicle, &refit);
    let skin = crate::skins::random(game, &sh.world.skins_to_load, &models, &mut sh.rand);
    (refit, skin)
}

/// Баррикады реестра (`Barricade`: заготовка с детьми-турелями), по номерам.
fn barricades(game: &Game, world: &world::World) -> Vec<i32> {
    world.entities.iter().filter(|e| !e.name.is_empty() && game.prototype_attr(&e.prototype, "Class") == Some("Barricade")).map(|e| e.id).collect()
}

/// `Barricade::LoadFromXML`: `rand() / 32767 > Probability` — баррикады нет. `true` — стоит.
/// Числа руки (`BossMetalArmPrototypeInfo`, `BossArmPrototypeInfo`): поворот, кадр подхвата, точка груза, броски,
/// грузы, сколько взорванных грузов — достаточно (`die_key`: у крана `NumExplodedLoadsToDie`, у руки платформы
/// `CriticalNumExplodedLoads`), эффект взрыва.
fn arm_props(game: &Game, proto: &str, die_key: &str) -> crate::bosses::ArmProps {
    let action = |name: &str| crate::anim::ACTIONS.iter().position(|a| a.eq_ignore_ascii_case(name.trim()));
    let attacks: Vec<(usize, usize)> = game
        .prototype_chain(proto)
        .iter()
        .find_map(|p| p.child("AttackActions"))
        .map(|n| n.children_named("Attack").map(|a| (a.attr("Action").and_then(action).unwrap_or(0), a.attr("FrameToReleaseLoad").and_then(|v| v.trim().parse().ok()).unwrap_or(0))).collect())
        .unwrap_or_default();
    crate::bosses::ArmProps {
        turning_speed: game.prototype_f32(proto, "TurningSpeed").unwrap_or(0.5),
        frame_to_pick_up: game.prototype_f32(proto, "FrameToPickUpLoad").unwrap_or(0.0).max(0.0) as usize,
        load_point: game.prototype_attr(proto, "LoadPointForLoad").unwrap_or("").trim().to_string(),
        attacks,
        loads: game.prototype_attr(proto, "LoadPrototypes").unwrap_or("").split(|c: char| "(), ;\t".contains(c)).filter(|t| !t.is_empty()).map(str::to_string).collect(),
        loads_to_die: game.prototype_f32(proto, die_key).unwrap_or(1.0).max(1.0) as u32,
        explosion_effect: game.prototype_attr(proto, "ExplosionEffect").unwrap_or("").trim().to_string(),
    }
}

/// Слова списка атрибута (`Tokenize` по `"(), ;\t"`).
fn tokens(v: &str) -> Vec<String> {
    v.split(|c: char| "(), ;\t".contains(c)).filter(|t| !t.is_empty()).map(str::to_string).collect()
}

/// Критические группы мешей части станции (`CriticalMeshGroups`, имена — точно) и их наибольшее здоровье
/// (`Boss04StationPartPrototypeInfo::m_maxHealth` — сумма их `GroupsHealth`).
fn station_groups(game: &Game, model: &str, part_proto: &str, durability: f32) -> (Vec<usize>, f32) {
    let names = tokens(game.prototype_attr(part_proto, "CriticalMeshGroups").unwrap_or(""));
    let Some(m) = crate::breakage::model(game, model) else { return (Vec::new(), 0.0) };
    let critical: Vec<usize> = m.groups.iter().enumerate().filter(|(_, g)| names.iter().any(|n| *n == g.name)).map(|(i, _)| i).collect();
    let max = crate::breakage::Groups::new(game, &m, part_proto, durability).map_or(0.0, |g| critical.iter().map(|&i| g.max[i]).sum());
    (critical, max)
}

/// Поворот «вперёд — по `dir`, верх — мировой» (`SetDirection`).
fn look_rotation(dir: Vec3) -> Quat {
    let z = dir.normalize();
    let x = Vec3::Y.cross(z).normalize_or(Vec3::X);
    Quat::from_mat3(&Mat3::from_cols(x, z.cross(x), z))
}

fn roll_barricade(game: &Game, world: &world::World, id: i32, rand: &mut combat::Rand) -> bool {
    let e = &world.entities[id as usize];
    let p = world.src.get(&id).and_then(|n| n.attr_f32("Probability")).or_else(|| game.prototype_f32(&e.prototype, "Probability")).unwrap_or(1.0);
    rand.next() as f32 * 0.000_030_518_509 <= p
}

/// `Vehicle::SetRandomSkin` машине реестра: части — из реестра, а у машин без частей в реестре — прототипа с
/// заменами `refit`. Нет кабины — скин прежний.
fn random_skin(game: &Game, world: &mut world::World, rand: &mut combat::Rand, id: i32, refit: &[(String, String)]) {
    let Some(proto) = world.get(id).filter(|e| matches!(e.kind, Kind::Vehicle(_))).map(|e| e.prototype.clone()) else { return };
    let mut parts = crate::skins::world_parts(game, world, id);
    if parts.is_empty() {
        parts = crate::skins::proto_parts(game, &proto, refit);
    }
    if let Some(s) = crate::skins::random(game, &world.skins_to_load, &parts, rand) {
        if let Some(e) = world.get_mut(id) {
            e.skin = s;
        }
    }
}

fn refit_basket(world: &mut world::World, id: i32, refit: &[(String, String)]) {
    if let Some((_, basket)) = refit.iter().find(|(slot, _)| slot == "BASKET") {
        world.set_basket(id, Some(basket.as_str()).filter(|b| !b.is_empty()));
    }
}

/// Числа частей машины — по свойствам их объектов (`GetPropertyById`): у орудий урон (у дроби — на
/// пулю, `BulletLauncher::GetDamage`), темп, дальность, разброс по точности (только у пулемётов,
/// `BulletLauncher::SetPropertyById`), обойма, перезарядка; у кабины — мощность, скорость,
/// управление, расход. Меняются только изменённые свойства (аффиксы): прочие уже посчитаны по
/// прототипу при сборке.
fn apply_part_props(game: &Game, spec: &mut vehicle::VehicleSpec, w: &world::World, parts: &std::collections::BTreeMap<String, i32>) {
    apply_part_values(game, spec, |slot, id| parts.get(slot).and_then(|obj| w.props.get(obj)).and_then(|p| p.values.get(&id)).copied());
}

#[cfg(test)]
mod bolt_tests {
    use super::*;

    /// Ломаная молнии (`ThunderboltSegment::SegmentFinding`): концы без сдвига, звеньев — `steps`,
    /// середина сдвинута от прямой не дальше длины звена по каждой оси.
    #[test]
    fn bolt_points_jittered_between_ends() {
        let (a, b) = (Vec3::new(0.0, 1.0, 0.0), Vec3::new(10.0, 1.0, 0.0));
        let mut seed = 42;
        let points = bolt_points(a, b, 5, &mut seed);
        assert_eq!(points.len(), 6);
        assert_eq!(points.first(), Some(&a));
        assert_eq!(points.last(), Some(&b));
        for (i, p) in points[1..5].iter().enumerate() {
            let base = a + (b - a) * ((i + 1) as f32 / 5.0);
            assert!((*p - base).abs().max_element() <= 2.0, "{p:?}");
        }
        assert_eq!(bolt_points(a, b, 0, &mut seed), vec![a, b]);
    }
}

#[cfg(test)]
mod water_entry_tests {
    use super::*;

    #[test]
    fn bullet_ray_stops_at_water_surface() {
        // Вода на 10 м только в тайле (1, 0): 32…64 м по x.
        let mut levels = vec![0u16; 16];
        levels[1] = (10.0 / crate::level::WATER_STEP).round() as u16;
        let water = crate::level::Water { side: 4, levels };
        let level = water.level_at(40.0, 10.0);
        // Сверху вниз под углом: входит в воду во втором тайле, на уровне воды.
        let dir = Vec3::new(1.0, -0.2, 0.0).normalize();
        let from = Vec3::new(20.0, level + 6.0, 10.0);
        let t = water_entry(&water, from, dir, 100.0).unwrap();
        let at = from + dir * t;
        assert!((at.y - level).abs() < 1e-3 && at.x > 32.0 && at.x < 64.0, "{at:?}");
        // Попадание раньше воды — воды нет; луч вверх и над тайлом без воды — тоже.
        assert!(water_entry(&water, from, dir, t - 0.5).is_none());
        assert!(water_entry(&water, from, -dir, 100.0).is_none());
        assert!(water_entry(&water, Vec3::new(20.0, level + 1.0, 10.0), Vec3::new(-1.0, -0.5, 0.0).normalize(), 30.0).is_none());
        // Над водой в первом тайле уже ниже уровня, но воды там нет: вход — на краю тайла с водой не сверху — не вход.
        assert!(water_entry(&water, Vec3::new(20.0, level - 1.0, 10.0), Vec3::new(1.0, -0.01, 0.0).normalize(), 40.0).is_none());
    }
}

#[cfg(test)]
mod reload_gadget_tests {
    use super::*;

    #[test]
    fn cooling_reaches_both_compound_guns_in_combat_spec() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let mut w = world::World::load(&game, &game.root.join("data/maps/r1m1"), "r1m1", 4096.0);
        let v = w.player_vehicle().unwrap();
        for (slot, proto) in generator::default_parts(&game, "Ural01") {
            let part = w.create(&proto);
            w.set_part(v, &slot, Some(part));
        }
        let gun = w.create("hailSideGun");
        w.set_part(v, "BASKET_SIDE_GUN_0", Some(gun));
        let gadget = w.create("cooling_system_explosion");
        let slot = crate::gadgets::valid_slot(&w, v, gadget, None).unwrap();
        assert!(crate::gadgets::add(&mut w, v, gadget, slot));
        let mut spec = vehicle::build_with(&game, "Ural01", &[("BASKET_SIDE_GUN_0".into(), "hailSideGun".into())]).unwrap();
        let before: Vec<f32> = spec.guns.iter().filter(|g| g.slot == "BASKET_SIDE_GUN_0").map(|g| g.recharging_time).collect();
        assert_eq!(before.len(), 2);
        apply_part_props(&game, &mut spec, &w, &w.parts_of(v));
        for (gun, base) in spec.guns.iter().filter(|g| g.slot == "BASKET_SIDE_GUN_0").zip(before) {
            assert!((gun.recharging_time - base * 0.8).abs() < 0.001);
        }
    }

    /// Шторм (темп 20 в минуту — 3 с, обойма 1, перезарядка 3 с) с гаджетом на −20% перезарядки стреляет раз в 2,4 с,
    /// а не по темпу (решение пользователя 04.11.2026); без гаджета — как прежде, раз в 3 с.
    #[test]
    fn first_shot_after_reload_ignores_firing_rate() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let spec = vehicle::build_with(&game, "Bug01", &[("CABIN_SMALL_GUN".into(), "storm01".into())]).unwrap();
        let storm = spec.guns.iter().find(|g| g.prototype == "storm01").unwrap_or_else(|| panic!("{:?}", spec.guns.iter().map(|g| (&g.slot, &g.prototype)).collect::<Vec<_>>()));
        assert_eq!((storm.charge_size, storm.firing_rate, storm.recharging_time), (1, 20.0, 3.0));
        let shots = |recharge: f32| {
            let mut g = storm.clone();
            g.recharging_time = recharge;
            let mut gun = Gun::new(&g, 0, 0);
            let mut at = Vec::new();
            for i in 0..(10.0 / physics::STEP) as usize {
                gun.step();
                if gun.can_fire(true) && gun.fire(Mat4::IDENTITY).is_some() {
                    at.push(i as f32 * physics::STEP);
                }
            }
            at
        };
        let gaps = |at: Vec<f32>| at.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>();
        for gap in gaps(shots(2.4)) {
            assert!((gap - 2.4).abs() < 0.05, "{gap}");
        }
        for gap in gaps(shots(3.0)) {
            assert!((gap - 3.0).abs() < 0.05, "{gap}");
        }
    }

    /// №253: при зажатом огне Шторм кончает перезарядку и начинает новую в одном шаге — число перезаряжающихся орудий
    /// не растёт, но каждая новая перезарядка отмечена (`recharge_began`) и звук `S_RECHARGE_WEAPON` просится.
    #[test]
    fn held_fire_marks_every_reload() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let spec = vehicle::build_with(&game, "Bug01", &[("CABIN_SMALL_GUN".into(), "storm01".into())]).unwrap();
        let mut g = spec.guns.iter().find(|g| g.prototype == "storm01").unwrap().clone();
        g.recharging_time = 2.4;
        let mut gun = Gun::new(&g, 0, 0);
        let (mut shots, mut marks, mut same_step) = (0, 0, 0);
        for _ in 0..(10.0 / physics::STEP) as usize {
            let before = gun.charging.is_some();
            gun.step();
            if gun.can_fire(true) && gun.fire(Mat4::IDENTITY).is_some() {
                shots += 1;
                same_step += usize::from(before && gun.charging.is_some());
            }
            marks += usize::from(std::mem::take(&mut gun.recharge_began));
        }
        assert!(same_step > 0, "перезарядка не перекрылась в шаге — тест ничего не проверяет");
        assert_eq!(marks, shots);
    }

    /// №238: изношенное орудие (k = 0,75 при половине прочности) стреляет реже и перезаряжается дольше. Шторм: у
    /// целого — раз в 3 с, у изношенного — раз в 4 с; пулемёт без перезарядки в обойме — промежуток 60/(темп·k).
    #[test]
    fn worn_gun_fires_slower_and_reloads_longer() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let k = crate::gunwear::factor(50.0, 100.0);
        assert_eq!(k, 0.75);
        let gaps = |proto: &str, wear: f32| {
            let spec = vehicle::build_with(&game, "Bug01", &[("CABIN_SMALL_GUN".into(), proto.into())]).unwrap();
            let g = spec.guns.iter().find(|g| g.prototype == proto).unwrap().clone();
            let mut gun = Gun::new(&g, 0, 0);
            gun.wear = wear;
            let mut at = Vec::new();
            for i in 0..(12.0 / physics::STEP) as usize {
                gun.step();
                if gun.can_fire(true) && gun.fire(Mat4::IDENTITY).is_some() {
                    at.push(i as f32 * physics::STEP);
                }
            }
            (g, at.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>())
        };
        let (_, whole) = gaps("storm01", 1.0);
        let (_, worn) = gaps("storm01", k);
        assert!(whole.iter().all(|g| (g - 3.0).abs() < 0.05), "{whole:?}");
        assert!(worn.iter().all(|g| (g - 4.0).abs() < 0.05), "{worn:?}");
        let (maxim, worn) = gaps("pkt01", k);
        let first = worn[0];
        assert!((first - 60.0 / (maxim.firing_rate * k)).abs() < 0.02, "{first} при темпе {}", maxim.firing_rate);
    }

    #[test]
    fn lua_gun_state_controls_fire_and_reload_timer() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let spec = vehicle::build_with(&game, "Bug01", &[("CABIN_SMALL_GUN".into(), "hornet01".into())]).unwrap();
        let spec = spec.guns.iter().find(|g| g.prototype == "hornet01").unwrap();
        let mut g = Gun::new(spec, 0, 0);
        g.set_script_state(world::GunProperty::Charge, -1);
        assert_eq!(g.shells, spec.charge_size, "unsigned argument clamps to charge size");
        g.set_script_state(world::GunProperty::State, 7);
        assert!(!g.can_fire(true));
        g.step();
        assert_eq!(g.charge_state(), 7);
        g.set_script_state(world::GunProperty::State, 0);
        assert!(g.can_fire(true));
        g.set_script_state(world::GunProperty::Charge, 0);
        g.set_script_state(world::GunProperty::Pool, 5);
        g.set_script_state(world::GunProperty::State, 1);
        for _ in 0..10 { g.step(); }
        let elapsed = g.charging.unwrap();
        g.set_script_state(world::GunProperty::State, 0);
        g.set_script_state(world::GunProperty::State, 1);
        assert_eq!(g.charging, Some(elapsed), "SetChargeState does not reset CurrentReChargingTime");
        for _ in 0..(spec.recharging_time / physics::STEP + 2.0) as usize { g.step(); }
        assert_eq!(g.charge_state(), 0);
        assert!(g.shells > 0 && g.can_fire(true));
    }
}

/// Свойства частей, которые меняют числа машины (`apply_part_values`): их шлёт сеть призраку (`net::Outfit::props`).
pub(crate) const PART_PROPS: [u8; 10] = [crate::affix::DAMAGE, crate::affix::FIRING_RATE, crate::affix::FIRING_RANGE, crate::affix::ACCURACY, crate::affix::CHARGE_SIZE, crate::affix::RECHARGING_TIME, crate::affix::MAX_TORQUE, crate::affix::CONTROL, crate::affix::FUEL_CONSUMPTION, crate::affix::MAX_SPEED];

/// `apply_part_props` по значениям: `changed(гнездо, свойство)` — изменённое свойство части в этом гнезде.
fn apply_part_values(game: &Game, spec: &mut vehicle::VehicleSpec, changed: impl Fn(&str, u8) -> Option<f32>) {
    use crate::affix::{ACCURACY, CHARGE_SIZE, CONTROL, DAMAGE, FIRING_RANGE, FIRING_RATE, FUEL_CONSUMPTION, MAX_SPEED, MAX_TORQUE, RECHARGING_TIME};
    if let Some(max) = changed("CHASSIS", crate::affix::MAX_HEALTH) { spec.max_health = max.max(0.0); }
    if let Some(max) = changed("CHASSIS", crate::affix::MAX_FUEL) { spec.engine.max_fuel = max.max(0.0); }
    for g in &mut spec.guns {
        let slot = g.slot.clone();
        if let Some(v) = changed(&slot, DAMAGE) {
            g.damage = v / if g.kind == GunKind::Bullet { g.pellets.max(1) as f32 } else { 1.0 };
        }
        if let Some(v) = changed(&slot, FIRING_RATE) {
            g.firing_rate = v.max(0.01);
        }
        if let Some(v) = changed(&slot, FIRING_RANGE) {
            g.firing_range = v;
        }
        if let (Some(v), GunKind::Bullet) = (changed(&slot, ACCURACY), g.kind) {
            let max = game.death.max_grouping_angle;
            g.grouping_angle = crate::cpp::clamp(max - max * v * 0.009_999_999_8, 0.0, max);
        }
        if let Some(v) = changed(&slot, CHARGE_SIZE) {
            g.charge_size = (v as u32).max(1);
        }
        if let Some(v) = changed(&slot, RECHARGING_TIME) {
            g.recharging_time = v;
        }
    }
    let cabin = spec.parts.iter().find(|p| p.role == Role::Cabin).map(|p| p.slot.clone());
    if let Some(slot) = cabin {
        if let Some(v) = changed(&slot, MAX_TORQUE) {
            spec.engine.max_torque = v;
        }
        if let Some(v) = changed(&slot, CONTROL) {
            spec.engine.control = v.clamp(0.0, 100.0);
        }
        if let Some(v) = changed(&slot, FUEL_CONSUMPTION) {
            spec.engine.fuel_consumption = v;
        }
        // Свойство — в м/с, как `GetMaxSpeed`; у машины предел — в км/ч.
        if let Some(v) = changed(&slot, MAX_SPEED) {
            spec.max_speed = v / 0.277_777_8;
        }
    }
}

/// Тип взрыва 0 (`m_rocketExplosionType` волны не от орудия): первый, что завёл `DynamicScene::GetExplosionType`, — у
/// первого по порядку загрузки прототипа с `ExplosionType`.
fn first_explosion_type(game: &Game) -> String {
    game.prototype_order().iter().find_map(|p| game.prototype_attr(p, "ExplosionType")).unwrap_or("").trim().to_string()
}
