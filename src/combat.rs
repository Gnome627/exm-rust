//! Бой ИИ по оригиналу (`server/roles/`, `weaponfirer.cpp`, бой в `team.cpp`).
//!
//! Команда, заметив врага или попав под огонь, переходит в состояние «Attack» своей матрицы и
//! выбирает тактику (`TeamTacticManager`): из всех прототипов с `ResourceType="TEAMTACTIC"` — ту,
//! чьи роли лучше всего подходят её машинам, если скрипт не назвал тактику сам
//! (`TeamTacticPrototype`). Каждая машина получает роль (`VehicleRole…`); роль на каждом шаге
//! говорит, куда ехать и в кого стрелять. Стреляет машина очередями (`FireFromWeaponAI`), целясь
//! туда, где цель была недавно (`VehicleRecollection`, `GetSmoothTargetPointForObj`).
//!
//! Здесь — числа и правила, которые не зависят от физики: прототипы ролей и тактик, оценки, выбор
//! тактики, поведение ролей (через `View` — взгляд на мир, который даёт `drive.rs`), память о
//! положении цели, уход с линии огня своих (`CombatMastermind`).

use crate::ai::{Ai, Matrix, Param};
use crate::formats::xml;
use crate::meridian::roles;
use crate::script::{Notice, Shared};
use crate::world::Kind;
use glam::{Quat, Vec2, Vec3};
use std::collections::VecDeque;
use std::path::Path;

/// `rand()` библиотеки MSVC: все случайности боя оригинал берёт из него.
#[derive(Clone)]
pub struct Rand(u32);

/// Затравка `rand()`, с которой начинается каждый мир. Окно засевает её временем (`std::srand(std::time(nullptr))` в
/// `view32.cpp`: случайные скины машин, в том числе машины игрока, и всё прочее в каждой игре свои); прогоны без окна
/// остаются на 1 — их результат повторяется.
static SEED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// Засеять `rand()` временем, как окно оригинала при запуске.
pub fn seed_with_time() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_secs() as u32);
    SEED.store(now, std::sync::atomic::Ordering::Relaxed);
}

impl Rand {
    pub fn new(seed: u32) -> Self {
        Rand(seed)
    }

    /// Генератор нового мира — с затравкой запуска (`seed_with_time`).
    pub fn start() -> Self {
        Rand(SEED.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// Целое от 0 до 32767.
    pub fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(214_013).wrapping_add(2_531_011);
        (self.0 >> 16) & 0x7FFF
    }

    /// `rand() * 0.000030518509` оригинала: от 0 до 1.
    pub fn unit(&mut self) -> f32 {
        self.next() as f32 * 0.000_030_518_509
    }

    /// `2 * rand() / 0x8000 ? 1 : -1`.
    fn sign(&mut self) -> f32 {
        if 2 * self.next() / 0x8000 != 0 { 1.0 } else { -1.0 }
    }
}

/// Числа боя из `globalproperties.xml`.
#[derive(Clone, Copy)]
pub struct Props {
    /// Очередь длится от `min_burst` до `max_burst` мс, между очередями — `between_bursts` мс.
    pub min_burst: u32,
    pub max_burst: u32,
    pub between_bursts: u32,
    /// Дальность стрельбы машины ИИ — доля дальности её орудий (`VehicleAIFiringRangeMult`).
    pub range_mult: f32,
    /// Раз в столько секунд машина заново выбирает точку прицела (`TimeOutForReAimGuns`).
    pub reaim: f32,
    /// Во сколько раз игровое время быстрее настоящего (`GameTimeMult`).
    pub game_time_mult: f32,
    /// Гистерезис физики машин и ходьбы пешеходов из секции Physics.
    pub walk_dist: (f32, f32),
}

impl Props {
    pub fn load(path: &Path) -> Self {
        let mut p = Props { min_burst: 1000, max_burst: 4000, between_bursts: 500, range_mult: 1.0, reaim: 0.3, game_time_mult: 60.0, walk_dist: (300.0, 320.0) };
        let Ok(doc) = xml::load(path) else { return p };
        fn find<'a>(el: &'a xml::Element, attr: &str) -> Option<&'a str> {
            el.attr(attr).or_else(|| el.children.iter().find_map(|c| find(c, attr)))
        }
        let num = |attr: &str| find(&doc, attr).and_then(|v| v.trim().parse::<f32>().ok());
        p.min_burst = num("MinBurstTime").map_or(p.min_burst, |v| v as u32);
        p.max_burst = num("MaxBurstTime").map_or(p.max_burst, |v| v as u32);
        p.between_bursts = num("TimeBetweenBursts").map_or(p.between_bursts, |v| v as u32);
        p.range_mult = num("VehicleAIFiringRangeMult").unwrap_or(p.range_mult);
        p.reaim = num("TimeOutForReAimGuns").unwrap_or(p.reaim);
        p.game_time_mult = num("GameTimeMult").unwrap_or(p.game_time_mult);
        p.walk_dist = (num("DistToTurnOnPhysics").unwrap_or(p.walk_dist.0), num("DistToTurnOffPhysics").unwrap_or(p.walk_dist.1));
        p
    }
}

/// Вид роли машины в бою.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RoleKind {
    Meridian(roles::Kind),
    /// «Мясо»: кружит вокруг цели или выписывает восьмёрку и стреляет.
    Meat,
    /// Снайпер: ищет самое высокое место, откуда достаёт цель, и стреляет оттуда.
    Sniper,
    /// Давит сбоку: держится в точке `shift` от цели (поперёк и вдоль её хода).
    Oppressor { shift: Vec2 },
    /// Барьер: встаёт на пути цели в 10 м перед ней.
    Barrier,
    /// Трус: удирает, пока цель достаёт его.
    Coward,
    /// Обманщик: то идёт рядом, то обгоняет, то режет путь.
    Cheater,
    /// Маятник: качается по эллипсу с полуосями `a`, `b` вокруг цели.
    Pendulum { a: f32, b: f32 },
}

pub struct RoleProto {
    pub name: String,
    pub kind: RoleKind,
    /// Доля дальности стрельбы машины с этой ролью (`FiringRangeCoeff`).
    pub range_coeff: f32,
}

pub struct Tactic {
    pub name: String,
    /// Роли по порядку прототипа (номера в `Tactics::roles`).
    pub roles: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Assignment {
    Team(usize),
    AllowedRoles,
}

/// Прототипы ролей и тактик в порядке загрузки: от него зависит, какая из равных тактик выиграет.
#[derive(Default)]
pub struct Tactics {
    pub roles: Vec<RoleProto>,
    pub tactics: Vec<Tactic>,
}

/// Что известно о машине для боя: оценка урона (`EstimateDamageAI`), предел скорости
/// (`GetMaxSpeed`, м/с), дальность стрельбы ИИ (`GetMaxFiringRangeAI`), радиус препятствия.
#[derive(Clone, Copy, Default, Debug)]
pub struct Fighter {
    pub damage: f32,
    pub max_speed: f32,
    pub range: f32,
    pub radius: f32,
    /// `m_attackStatus == ATTACK_ATTACKING`.
    pub attacking: bool,
}

/// Против чего подбирается тактика: машины или другого объекта (турели).
#[derive(Clone, Copy, PartialEq)]
pub enum Against {
    Vehicle,
    Obj,
}

/// Прототипы в порядке `gameobjects.xml` (`Folder File=…` раскрывается на месте).
fn walk(dir: &Path, el: &xml::Element, out: &mut Vec<xml::Element>, depth: u32) {
    for c in &el.children {
        if c.name.eq_ignore_ascii_case("Prototype") {
            let class = c.attr("Class").unwrap_or("");
            if class.starts_with("VehicleRole") || class == "TeamTacticWithRoles" {
                out.push(c.clone());
            }
        } else if c.name.eq_ignore_ascii_case("Folder") && depth < 8 {
            if let Some(file) = c.attr("File") {
                let want = file.to_ascii_lowercase();
                let found = std::fs::read_dir(dir).ok().and_then(|d| d.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase() == want)));
                if let Some(doc) = found.and_then(|p| xml::load(&p).ok()) {
                    walk(dir, &doc, out, depth + 1);
                }
            }
            walk(dir, c, out, depth + 1);
        }
    }
}

impl Tactics {
    pub fn load(root: &Path) -> Self {
        let dir = root.join("data/gamedata/gameobjects");
        let mut protos = Vec::new();
        if let Ok(doc) = xml::load(&dir.join("gameobjects.xml")) {
            walk(&dir, &doc, &mut protos, 0);
        }
        let mut t = Tactics::default();
        for p in &protos {
            let class = p.attr("Class").unwrap_or("");
            let shift = || p.attr_floats("OppressionShift").filter(|v| v.len() >= 2).map_or(Vec2::ZERO, |v| Vec2::new(v[0], v[1]));
            let kind = match class {
                "VehicleRoleMeat" => RoleKind::Meat,
                "VehicleRoleSniper" => RoleKind::Sniper,
                "VehicleRoleOppressor" => RoleKind::Oppressor { shift: shift() },
                "VehicleRoleBarrier" => RoleKind::Barrier,
                "VehicleRoleCoward" => RoleKind::Coward,
                "VehicleRoleCheater" => RoleKind::Cheater,
                "VehicleRolePendulum" => RoleKind::Pendulum { a: p.attr_f32("A").unwrap_or(0.0), b: p.attr_f32("B").unwrap_or(0.0) },
                _ => match roles::parse(p) { Some(kind) => kind, None => continue },
            };
            // Трус по умолчанию стреляет на 0,3 своей дальности, остальные — на всю.
            let default = if kind == RoleKind::Coward { 0.3 } else { 1.0 };
            t.roles.push(RoleProto { name: p.attr("Name").unwrap_or("").to_string(), kind, range_coeff: p.attr_f32("FiringRangeCoeff").unwrap_or(default) });
        }
        for p in protos.iter().filter(|p| p.attr("Class") == Some("TeamTacticWithRoles")) {
            if !p.attr("ResourceType").is_some_and(|r| r.trim().eq_ignore_ascii_case("TEAMTACTIC")) {
                continue;
            }
            let roles = p
                .children_named("Role")
                .filter_map(|r| {
                    let name = r.attr("Prototype")?;
                    let found = t.roles.iter().position(|x| x.name.eq_ignore_ascii_case(name));
                    if found.is_none() {
                        eprintln!("тактика {}: нет роли {name}", p.attr("Name").unwrap_or(""));
                    }
                    found
                })
                .collect();
            t.tactics.push(Tactic { name: p.attr("Name").unwrap_or("").to_string(), roles });
        }
        t
    }

    /// Насколько роль подходит машине (`VehicleRole…PrototypeInfo::FitAgainst…`).
    pub fn fit(&self, role: usize, me: &Fighter, against: Against) -> f32 {
        let (d, s) = (me.damage, me.max_speed);
        match self.roles[role].kind {
            RoleKind::Meat | RoleKind::Oppressor { .. } | RoleKind::Cheater | RoleKind::Meridian(_) => d + s,
            RoleKind::Sniper => d,
            RoleKind::Barrier if against == Against::Obj => 0.0,
            RoleKind::Barrier => s * 0.1,
            RoleKind::Coward => 0.0,
            RoleKind::Pendulum { .. } => 2.0,
        }
    }

    /// Роли тактики на `n` машин (`GetRolePrototypeIdsEx`): список ролей повторяется, пока его
    /// хватает на всех, лишнее перемешивается (`std::random_shuffle`) и отрезается. У тактики без
    /// ролей оригинал зависает в бесконечном цикле; здесь она просто не даёт ролей.
    pub fn draw(&self, tactic: usize, n: usize, rand: &mut Rand) -> Vec<usize> {
        let roles = &self.tactics[tactic].roles;
        let mut ids = Vec::new();
        if roles.is_empty() {
            return ids;
        }
        while n > ids.len() {
            ids.extend_from_slice(roles);
        }
        if n < ids.len() {
            for index in 2..=ids.len() {
                let r = rand.next() as usize;
                ids.swap(index - 1, r % index);
            }
            ids.truncate(n);
        }
        ids
    }

    /// Сумма оценок при лучшей раздаче ролей машинам (`getMaxValuedMatching`).
    fn value(&self, roles: &[usize], team: &[Fighter], against: Against) -> f32 {
        let n = team.len().min(roles.len());
        let w: Vec<Vec<f32>> = team.iter().take(n).map(|v| roles.iter().take(n).map(|&r| self.fit(r, v, against)).collect()).collect();
        best_matching(&w)
    }

    /// Тактика команды и роли её машин по порядку (`TeamTacticManager::Assign…`): названная
    /// скриптом или лучшая. Выбирая лучшую, оригинал меряет каждую тактику на случайно вытянутых
    /// ролях, а победителю тянет роли заново — так и здесь.
    pub fn choose(&self, named: Option<&str>, team: &[Fighter], against: Against, rand: &mut Rand) -> Option<(usize, Vec<usize>)> {
        let tactic = match named.filter(|n| !n.is_empty()) {
            Some(name) => self.tactics.iter().position(|t| t.name.eq_ignore_ascii_case(name))?,
            None => {
                let mut best = None;
                let mut max = -1.0;
                for t in 0..self.tactics.len() {
                    let roles = self.draw(t, team.len(), rand);
                    let value = self.value(&roles, team, against);
                    if value > max {
                        (best, max) = (Some(t), value);
                    }
                }
                best?
            }
        };
        Some((tactic, self.draw(tactic, team.len(), rand)))
    }
}

/// Наибольшая сумма весов `w[машина][роль]` при раздаче «каждой машине — своя роль»: перебор по
/// подмножествам ролей (команды малы); для больших команд — жадно.
fn best_matching(w: &[Vec<f32>]) -> f32 {
    let n = w.len();
    if n == 0 {
        return 0.0;
    }
    if n > 16 {
        let mut used = vec![false; n];
        let mut sum = 0.0;
        for row in w {
            let j = (0..n).filter(|&j| !used[j]).max_by(|&a, &b| row[a].total_cmp(&row[b])).unwrap_or(0);
            used[j] = true;
            sum += row[j];
        }
        return sum;
    }
    let mut dp = vec![f32::NEG_INFINITY; 1 << n];
    dp[0] = 0.0;
    for mask in 0..(1usize << n) {
        let i = mask.count_ones() as usize;
        if i >= n || dp[mask] == f32::NEG_INFINITY {
            continue;
        }
        for j in (0..n).filter(|j| mask & (1 << j) == 0) {
            let next = mask | (1 << j);
            dp[next] = dp[next].max(dp[mask] + w[i][j]);
        }
    }
    dp[(1 << n) - 1]
}

/// Взгляд роли на мир: всё, что ей нужно знать о машинах и рельефе. Объекты — номера реестра.
pub trait View {
    fn alive(&self, id: i32) -> bool;
    /// `a` враждует с `b` (`bIsEnemyWith`).
    fn enemies(&self, a: i32, b: i32) -> bool;
    fn pos(&self, id: i32) -> Option<Vec3>;
    /// Середина корпуса (`GetGeometricCenter`).
    fn center(&self, id: i32) -> Option<Vec3>;
    fn velocity(&self, id: i32) -> Vec3;
    /// Куда смотрит нос (`GetDirection`).
    fn forward(&self, id: i32) -> Vec3;
    fn size(&self, id: i32) -> Vec3;
    /// `GetMaxSpeed`, м/с.
    fn max_speed(&self, id: i32) -> f32;
    /// Дальность стрельбы цели (`GetMaxFiringRangeAI` машины или турели).
    fn range(&self, id: i32) -> Option<f32>;
    fn turret_radius(&self, id: i32) -> Option<f32>;
    /// Высота земли с постройками и дорогами (`GetHeightWithCollisions`).
    fn height(&self, x: f32, z: f32) -> f32;
    /// Сторона карты, м.
    fn land(&self) -> f32;
    /// Игровое время, секунды игры (`GetGameTimeDiff`): идёт в `GameTimeMult` раз быстрее.
    fn game_time(&self) -> f64;
    /// Сколько урона орудия `me` нанесли бы по точке `at` — с места (`EstimateDamageAI`) или из
    /// `from` (`EstimateDamageFromPositionAI`); объекты `except` линию огня не закрывают.
    fn damage_at(&self, me: i32, from: Option<Vec3>, at: Vec3, except: &[i32]) -> f32;
    /// Машины команды `me`.
    fn team_of(&self, me: i32) -> Vec<i32>;
}

/// Как роль «мясо» или «обманщик» держится у цели (`ChaseMotionTactics…`).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Chase {
    /// Ещё не выбрано: выберется на ближайшем шаге.
    Pending,
    Circle { radius: f32, sign: f32 },
    Eight { radius: f32, sign: f32, angle: f32 },
    Ram { distance: f32, active: bool },
    /// Фазы: 0 — рядом, 1 — обгоняет, 2 — режет путь; каждая длится `period` секунд.
    Cheater { phase: u8, elapsed: f32, period: f32 },
}

impl Chase {
    pub(crate) fn eight(size: f32, rand: &mut Rand) -> Self {
        let radius = (rand.next() as f32 * 0.000_152_592_55 + 5.0) * size;
        Self::Eight { radius, sign: rand.sign(), angle: 0.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SniperState {
    Idle,
    MovingToPeak,
    Firing,
}

/// Роль машины в бою (`VehicleRole`): прототип, цель и своё состояние.
#[derive(Clone, Debug)]
pub struct Role {
    pub proto: usize,
    pub target: i32,
    chase: Chase,
    sniper: SniperState,
    peak: Vec3,
    turret_position: Option<Vec3>,
    denied_height: f32,
    last_change: f64,
    swing_dir: Vec2,
    swing_angle: f32,
}

/// Что роль велит машине на этом шаге.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    /// Цель пропала или больше не враг: машина встаёт, команда бросает тактику.
    Drop,
    /// Остановиться на огневой позиции и продолжать стрельбу.
    Hold { fire: i32 },
    /// Куда ехать (`SetExternalDestination`; нет — ехать, куда ехала) и в кого стрелять (нет — не стрелять).
    Go { to: Option<Vec3>, fire: Option<i32> },
}

fn heading_of(view: &dyn View, target: i32) -> (f32, f32) {
    let mut heading = view.velocity(target);
    if heading.length() < 5.0 {
        heading = view.forward(target);
    }
    let len_sq = heading.x * heading.x + heading.z * heading.z;
    let (mut fx, mut fz) = (0.0, 0.0);
    if len_sq > 0.000_01 {
        let inv = 1.0 / len_sq.sqrt();
        (fx, fz) = (heading.x * inv, heading.z * inv);
    }
    if (fx * fx + fz * fz).sqrt() < 0.01 {
        (fx, fz) = (1.0, 0.0);
    }
    (fx, fz)
}

/// `clampIntoLandscape`: не ближе 5 м к краю карты.
fn clamp_land(view: &dyn View, x: f32, z: f32) -> (f32, f32) {
    let max = view.land() - 5.0;
    (x.max(5.0).min(max), z.max(5.0).min(max))
}

impl Role {
    pub fn ram_target(&self) -> Option<i32> {
        matches!(self.chase, Chase::Ram { active: true, .. }).then_some(self.target)
    }

    pub fn new(proto: usize, target: i32) -> Self {
        Role { proto, target, chase: Chase::Pending, sniper: SniperState::Idle, peak: Vec3::ZERO, turret_position: None, denied_height: 10_000.0, last_change: 0.0, swing_dir: Vec2::X, swing_angle: 0.0 }
    }

    pub fn kind<'a>(&self, tactics: &'a Tactics) -> &'a RoleProto {
        &tactics.roles[self.proto]
    }

    /// Шаг роли (`VehicleRole…::UpdateVehicle`) для машины `me`.
    pub fn update(&mut self, me: i32, tactics: &Tactics, dt: f32, view: &dyn View, rand: &mut Rand) -> Order {
        let target = self.target;
        if !(view.alive(target) && view.enemies(target, me)) {
            return Order::Drop;
        }
        let my_pos = view.pos(me).unwrap_or(Vec3::ZERO);
        let fire = Some(target);
        let Some(target_pos) = view.pos(target) else { return Order::Drop };
        if let Some(radius) = view.turret_radius(target) {
            return self.attack_turret(me, my_pos, target_pos, radius, view);
        }
        let to = match tactics.roles[self.proto].kind {
            RoleKind::Meat | RoleKind::Cheater | RoleKind::Meridian(_) => {
                if matches!(self.chase, Chase::Pending) {
                    self.chase = self.new_chase(me, tactics, view, rand);
                }
                Some(self.chase_point(me, dt, view))
            }
            RoleKind::Oppressor { shift } => {
                let (fx, fz) = heading_of(view, target);
                Some(Vec3::new(shift.x * fx - shift.y * fz + target_pos.x, target_pos.y, shift.x * fz + shift.y * fx + target_pos.z))
            }
            RoleKind::Barrier => {
                let (fx, fz) = heading_of(view, target);
                let (ax, az) = (fx * 10.0, fz * 10.0);
                // Насколько барьер уже впереди цели: дальше 10 м — едет прямо на неё.
                let ahead = -target_pos.x * ax - target_pos.z * az + ax * my_pos.x + az * my_pos.z;
                let mut at = target_pos;
                if ahead <= 10.0 {
                    at.x += ax;
                    at.z += az;
                }
                Some(at)
            }
            RoleKind::Coward => {
                let range = view.range(target).unwrap_or(100.0);
                Some(if range * 1.5 > my_pos.distance(target_pos) { my_pos * 2.0 - target_pos } else { my_pos })
            }
            RoleKind::Pendulum { a, b } => {
                let sin_a = self.swing_angle.sin() * a;
                let cos_b = self.swing_angle.cos() * b;
                let dx = sin_a * self.swing_dir.x - cos_b * self.swing_dir.y;
                let dz = cos_b * self.swing_dir.x + sin_a * self.swing_dir.y;
                let scaled = dt / (b * b + a * a).sqrt();
                self.swing_angle += view.max_speed(me) * scaled * 0.3;
                if self.swing_angle > 18.849_556 {
                    self.swing_angle = 0.0;
                    // Первое число идёт в y.
                    let y = rand.next() as f32 - 16_383.5;
                    let x = rand.next() as f32 - 16_383.5;
                    self.swing_dir = Vec2::new(x, y).normalize_or(Vec2::X);
                }
                let (x, z) = clamp_land(view, target_pos.x + dx, target_pos.z + dz);
                Some(Vec3::new(x, target_pos.y, z))
            }
            RoleKind::Sniper => return self.snipe(me, view),
        };
        Order::Go { to, fire }
    }

    /// Бой с дотом (#149): занять позицию в дальности оружия и стрелять оттуда.
    fn attack_turret(&mut self, me: i32, pos: Vec3, turret: Vec3, radius: f32, view: &dyn View) -> Order {
        let fire = Some(self.target);
        let aim = view.center(self.target).unwrap_or(turret);
        let size = view.size(me);
        let clearance = radius + Vec2::new(size.x, size.z).length() * 0.5;
        let offset = Vec2::new(pos.x - turret.x, pos.z - turret.z);
        let range = view.range(me).unwrap_or(0.0);
        let except = [self.target];
        let can_fire = pos.distance(aim) < range && view.damage_at(me, None, aim, &except) > 0.0;
        if offset.length() >= clearance && (range <= clearance || can_fire) {
            self.turret_position = None;
            return Order::Hold { fire: self.target };
        }
        let firing_position = self.turret_position.get_or_insert_with(|| {
            let away = offset.try_normalize().unwrap_or(Vec2::X);
            let side = away.perp();
            // Та же доля дальности, что у штатного поиска позиции снайпера.
            let distance = (range * (2.0 / 3.0)).max(clearance);
            let muzzle_height = view.center(me).map_or(0.0, |p| (p.y - pos.y).max(0.0));
            let positions = [away, side, -side, -away].map(|dir| {
                let (x, z) = clamp_land(view, turret.x + dir.x * distance, turret.z + dir.y * distance);
                Vec3::new(x, view.height(x, z), z)
            });
            positions.into_iter()
                .filter(|p| Vec2::new(p.x - turret.x, p.z - turret.z).length() >= clearance)
                .filter(|p| view.damage_at(me, Some(*p + Vec3::Y * muzzle_height), aim, &except) > 0.0)
                .min_by(|a, b| a.distance_squared(pos).total_cmp(&b.distance_squared(pos)))
                .or_else(|| positions.into_iter().find(|p| Vec2::new(p.x - turret.x, p.z - turret.z).length() >= clearance))
                .unwrap_or(pos)
        });
        Order::Go { to: Some(*firing_position), fire }
    }

    /// `CreateChaseMotionTactic`: «мясо» кружит на 2–5 своих размеров или выписывает восьмёрку на
    /// 5–10, «обманщик» меняет фазы через случайные 0–60 с.
    fn new_chase(&self, me: i32, tactics: &Tactics, view: &dyn View, rand: &mut Rand) -> Chase {
        if tactics.roles[self.proto].kind == RoleKind::Cheater {
            return Chase::Cheater { phase: 0, elapsed: 0.0, period: rand.unit() * 60.0 };
        }
        let size = view.size(me).length();
        if let RoleKind::Meridian(kind) = tactics.roles[self.proto].kind {
            return roles::start(kind, size, rand);
        }
        if rand.next() % 2 == 1 {
            let radius = (rand.next() as f32 * 0.000_091_555_53 + 2.0) * size;
            Chase::Circle { radius, sign: rand.sign() }
        } else {
            Chase::eight(size, rand)
        }
    }

    /// Точка погони (`EvaluateCurrentChasePoint`).
    fn chase_point(&mut self, me: i32, dt: f32, view: &dyn View) -> Vec3 {
        let target = self.target;
        let (Some(target_pos), Some(my_pos)) = (view.pos(target), view.pos(me)) else { return Vec3::ZERO };
        match &mut self.chase {
            Chase::Pending => Vec3::ZERO,
            Chase::Ram { distance, active } => roles::ram(my_pos, target_pos, *distance, active),
            // На 30° дальше по окружности вокруг цели от того места, где машина сейчас.
            Chase::Circle { radius, sign } => {
                let rel = Quat::from_rotation_y(*sign * 0.523_598_8) * (my_pos - target_pos);
                target_pos + rel.normalize_or_zero() * *radius
            }
            // Восьмёрка в осях цели: первая петля — первые 2π угла, зеркальная — следующие.
            Chase::Eight { radius, sign, angle } => {
                let center = view.center(target).unwrap_or(target_pos);
                let mut vel = view.velocity(target);
                if vel.length() < 5.0 {
                    vel = view.forward(target);
                }
                let heading = Vec2::new(vel.x, vel.z).normalize_or(Vec2::Y);
                let mut a = *sign * *angle;
                let c = if *angle <= 6.283_185_5 {
                    a.cos()
                } else {
                    a = -a - std::f32::consts::PI;
                    a.cos() + 2.0
                };
                let along = c * *radius;
                let across = a.sin() * *radius;
                let at = Vec3::new(heading.x * along - heading.y * across + center.x, center.y, heading.y * along + heading.x * across + center.z);
                if *angle > 12.566_371 {
                    *angle = 0.0;
                }
                *angle += view.max_speed(me) * dt * 0.03;
                at
            }
            Chase::Cheater { phase, elapsed, period } => {
                *elapsed += dt;
                let vel = view.velocity(target);
                let center = view.center(target).unwrap_or(target_pos);
                let next = *elapsed > *period;
                if next {
                    *phase = (*phase + 1) % 3;
                    *elapsed = 0.0;
                }
                // Фаза считается до перехода: переход виден со следующего шага.
                match (*phase + if next { 2 } else { 0 }) % 3 {
                    0 => my_pos + Vec3::new(vel.z, 0.0, -vel.x) * 100.0,
                    1 => vel * dt * 100.0 + my_pos,
                    _ => vel * dt * 100.0 + center,
                }
            }
        }
    }

    /// Снайпер (`VehicleRoleSniper::UpdateVehicle`): едет на самую высокую точку, откуда достаёт
    /// цель; не доехал за 300 игровых секунд — такая высота больше не пробуется.
    fn snipe(&mut self, me: i32, view: &dyn View) -> Order {
        let mut to = None;
        match self.sniper {
            SniperState::Idle => {
                self.peak = self.peak(me, view);
                to = Some(self.peak);
                self.last_change = view.game_time();
                self.sniper = SniperState::MovingToPeak;
            }
            SniperState::MovingToPeak => {
                let pos = view.pos(me).unwrap_or(Vec3::ZERO);
                if view.game_time() - self.last_change <= 300.0 || view.velocity(me).length() >= 0.1 {
                    if self.peak.distance(pos) < 2.0 {
                        self.sniper = SniperState::Firing;
                    }
                } else {
                    self.denied_height = pos.y - 1.0;
                    self.sniper = SniperState::Idle;
                }
            }
            SniperState::Firing => {
                if self.position_bad(me, None, view) {
                    self.sniper = SniperState::Idle;
                }
            }
        }
        // Стреляет по ближайшей живой цели; цель у снайпера одна.
        let fire = view.alive(self.target).then_some(self.target);
        Order::Go { to, fire }
    }

    /// Плохо ли стоять здесь (или в `from`): цели не получат отсюда и 3 урона.
    fn position_bad(&self, me: i32, from: Option<Vec3>, view: &dyn View) -> bool {
        let mut except = vec![self.target];
        except.extend(view.team_of(me));
        let Some(at) = view.pos(self.target) else { return true };
        view.damage_at(me, from, at, &except) < 3.0
    }

    /// `getPeakPosition`: квадрат в две трети дальности стрельбы вокруг цели, поиск от грубого шага к
    /// мелкому.
    fn peak(&self, me: i32, view: &dyn View) -> Vec3 {
        let Some(center) = view.pos(self.target) else { return view.pos(me).unwrap_or(Vec3::ZERO) };
        let seek = view.range(me).unwrap_or(0.0) * 0.666_666_7;
        let lb = clamp_land(view, center.x - seek, center.z - seek);
        let rt = clamp_land(view, center.x + seek, center.z + seek);
        let (x, z) = self.peak_in(me, view, lb, rt, seek * 0.2);
        Vec3::new(x, view.height(x, z), z)
    }

    fn peak_in(&self, me: i32, view: &dyn View, lb: (f32, f32), rt: (f32, f32), step: f32) -> (f32, f32) {
        let mut best = ((lb.0 + rt.0) * 0.5, (lb.1 + rt.1) * 0.5);
        if step <= 1.0 {
            return best;
        }
        let mut max = -1.0;
        let mut x = lb.0;
        while x <= rt.0 {
            let mut z = lb.1;
            while z <= rt.1 {
                let h = view.height(x, z);
                if h > max && self.denied_height > h && !self.position_bad(me, Some(Vec3::new(x, h, z)), view) {
                    max = h;
                    best = (x, z);
                }
                z += step;
            }
            x += step;
        }
        self.peak_in(me, view, (best.0 - step, best.1 - step), (best.0 + step, best.1 + step), step * 0.5)
    }
}

/// Машина начала или бросила бой (`SetAttackStatus`); бросившая перестаёт стрелять.
pub fn set_attacking(sh: &mut Shared, vehicle: i32, attacking: bool) {
    sh.fighters.entry(vehicle).or_default().attacking = attacking;
}

/// Тактика команды (`Team::SetTeamTactic`): без тактики роли у машин отбираются
/// (`TeamRoleManager::ClearRoles`), и машина без роли выходит из боя (`~VehicleRole` —
/// `SetAttackStatus(ATTACK_IDLE)`); новая тактика роли не трогает — их раздают следом.
pub fn set_tactic(sh: &mut Shared, team: i32, tactic: Option<Assignment>) {
    if tactic.is_none() {
        for v in sh.team_vehicles(team) {
            if sh.roles.remove(&v).is_some() {
                set_attacking(sh, v, false);
            }
        }
    }
    sh.team_state(team).tactic = tactic;
}

/// Пересмотреть бой (`Team::_AdjustBehaviour`): в атаке — раздать роли против цели атаки,
/// иначе бросить тактику.
pub fn adjust_behaviour(sh: &mut Shared, matrices: &[Matrix], team: i32, ai: &Ai) {
    if ai.state_names(matrices).0 == "Attack" {
        let target = ai.state_param(0).id();
        adjust_roles(sh, team, target);
    } else {
        set_tactic(sh, team, None);
    }
}

/// Роли против цели (`Team::_AdjustRoles`): тактика — названная скриптом или лучшая, каждой
/// машине — роль по порядку. Цель пропала или не враг — машины выходят из боя.
pub fn adjust_roles(sh: &mut Shared, team: i32, target: i32) {
    let state = sh.team_state(team);
    if !state.assign_tactic {
        set_tactic(sh, team, None);
        return;
    }
    let named = state.tactic_name.clone();
    let vehicles = sh.team_vehicles(team);
    let mut attacking = false;
    if sh.world.enemies(target, team) {
        attacking = true;
        // Против команды оригинал считает оценки иначе (снайпер × число машин); цели-команды
        // здесь пока не бывает: замечают и бьют машины.
        let against = if sh.world.get(target).is_some_and(|e| e.class == "Vehicle") { Against::Vehicle } else { Against::Obj };
        let facts: Vec<Fighter> = vehicles.iter().map(|v| sh.fighters.get(v).copied().unwrap_or_default()).collect();
        let choice = if sh.tactics.tactics.is_empty() && named.is_empty() {
            let roles: Option<Vec<_>> = vehicles.iter().map(|&id| {
                let proto = &sh.world.get(id)?.prototype;
                sh.world.allowed_roles.choose(proto, &sh.tactics.roles, &mut sh.rand)
            }).collect();
            roles.map(|roles| (Assignment::AllowedRoles, roles))
        } else {
            sh.tactics.choose(Some(&named), &facts, against, &mut sh.rand).map(|(i, roles)| (Assignment::Team(i), roles))
        };
        if let Some((tactic, roles)) = choice {
            // В лог — первый бой команды (с `EXM_DEBUG_AI` — каждая смена тактики).
            let first = !std::mem::replace(&mut sh.team_state(team).fought, true);
            let retarget = vehicles.iter().find_map(|v| sh.roles.get(v)).is_none_or(|r| r.target != target);
            if first || (std::env::var_os("EXM_DEBUG_AI").is_some() && (retarget || sh.teams.get(&team).is_none_or(|t| t.tactic != Some(tactic)))) {
                let names: Vec<&str> = roles.iter().map(|&r| sh.tactics.roles[r].name.as_str()).collect();
                // Безымянные объекты (команды странников и их охрана) — по прототипу и номеру.
                let name = |id: i32| sh.world.get(id).map_or(String::new(), |e| if e.name.is_empty() { format!("{} #{id}", e.prototype) } else { e.name.clone() });
                let label = match tactic {
                    Assignment::Team(i) => sh.tactics.tactics[i].name.as_str(),
                    Assignment::AllowedRoles => "AllowedRoles",
                };
                println!("бой: команда {} против {} — тактика {}, роли {}", name(team), name(target), label, names.join(", "));
            }
            set_tactic(sh, team, Some(tactic));
            for (&v, r) in vehicles.iter().zip(roles) {
                sh.roles.insert(v, Role::new(r, target));
            }
        }
    }
    for v in vehicles {
        set_attacking(sh, v, attacking);
    }
}

/// Сколько секунд команда держит цель, которая её бьёт, против попаданий других (№167).
pub const KEEP_TARGET_S: f64 = 5.0;

/// Остаться ли команде на нынешней цели, когда её бьёт `attacker` (№167, отступление по решению пользователя
/// 05.11.2026). У оригинала каждое попадание врага — `AttackNow` → `_AdjustRoles`: роли заводятся заново против
/// последнего обидчика. Под огнём двух машин цель менялась с каждым попаданием, башни не успевали довернуться
/// (`isLookAtPoint` — синус 0,02), и команда не стреляла ни в кого — у оригинала так же. Теперь: попадание
/// нынешней цели ролей не трогает, а другой обидчик забирает команду, только если нынешняя цель пропала, не враг
/// или не била команду `KEEP_TARGET_S` секунд.
fn keeps_target(sh: &mut Shared, team: i32, attacker: i32) -> bool {
    let now = sh.world.clock;
    sh.team_state(team).hits.insert(attacker, now);
    let vehicles = sh.team_vehicles(team);
    let Some(current) = vehicles.iter().find_map(|v| sh.roles.get(v).map(|r| r.target)) else { return false };
    if current == attacker {
        return true;
    }
    let valid = sh.world.get(current).is_some_and(|e| e.alive) && sh.world.enemies(current, team);
    let recent = sh.team_state(team).hits.get(&current).is_some_and(|&t| now - t < KEEP_TARGET_S);
    valid && recent
}

/// События боя за шаг: заметивший врага зовёт команду в атаку, если она ещё не в атаке
/// (`_DoNoticeEnemy`); подбитая машина поднимает команду на обидчика сразу (`AttackNow`).
pub fn take_notices(sh: &mut Shared) {
    let matrices = std::mem::take(&mut sh.matrices);
    for notice in std::mem::take(&mut sh.notices) {
        match notice {
            Notice::Seen { team, enemy } => {
                // Караван и бродяга замеченных врагов не трогают (`_DoNoticeEnemy` пустой).
                if sh.world.get(team).is_some_and(|t| matches!(t.class.as_str(), "CaravanTeam" | "VagabondTeam")) {
                    continue;
                }
                let Some(ai) = sh.ais.get_mut(&team) else { continue };
                if ai.state_names(&matrices).0 != "Attack" {
                    ai.ins_command(2, vec![Param::Id(enemy)]);
                }
                sh.team_state(team).need_adjust = true;
            }
            Notice::Hit { team, attacker } => {
                if !sh.ais.contains_key(&team) || !sh.world.enemies(team, attacker) {
                    continue;
                }
                // Подбитый караван решает сам (`CaravanTeam::_DoUnderAttack`, `wanderers.rs`).
                if sh.world.get(team).is_some_and(|t| t.class == "CaravanTeam") {
                    sh.caravan_hits.push((team, attacker));
                    continue;
                }
                if keeps_target(sh, team, attacker) {
                    continue;
                }
                adjust_roles(sh, team, attacker);
                if let Some(ai) = sh.ais.get_mut(&team) {
                    ai.ins_command(2, vec![Param::Id(attacker)]);
                }
            }
        }
    }
    sh.matrices = matrices;
}

/// Середина целей ролей команды (`_GetAggregatedTargetsPos`); без тактики целей нет.
pub fn targets_center(sh: &Shared, team: i32) -> Vec3 {
    if sh.teams.get(&team).is_none_or(|t| t.tactic.is_none()) {
        return Vec3::ZERO;
    }
    let points: Vec<Vec3> = sh.team_vehicles(team).iter().filter_map(|v| sh.roles.get(v)).filter_map(|r| sh.world.get(r.target)).map(|e| e.pos).collect();
    if points.is_empty() { Vec3::ZERO } else { points.iter().sum::<Vec3>() / points.len() as f32 }
}

/// Состояние «AttackOrder» (`TeamAIOnAttackOrder`): бой кончен, когда все машины вышли из него;
/// без тактики она пересматривается; ушли от целей дальше 250 м — догонять; иначе машины уходят с
/// линии огня друг друга.
pub fn attack_order(sh: &mut Shared, team: i32) -> Param {
    let vehicles = sh.team_vehicles(team);
    let idle = |v: &i32| !sh.fighters.get(v).is_some_and(|f| f.attacking);
    if vehicles.iter().all(idle) {
        return Param::Id(1);
    }
    if sh.team_state(team).tactic.is_none() {
        sh.team_state(team).need_adjust = true;
    } else {
        let positions: Vec<Vec3> = vehicles.iter().filter_map(|v| sh.world.get(*v)).map(|e| e.pos).collect();
        let center = positions.iter().sum::<Vec3>() / positions.len().max(1) as f32;
        let chasing = vehicles.iter().filter_map(|v| sh.roles.get(v)).any(|r| sh.world.get(r.target).is_some_and(|e| e.class != "StaticAutoGun"));
        if chasing && (center - targets_center(sh, team)).length() > 250.0 {
            // Догонять — дело команды, только если её машин не ведёт ничто другое: спутник
            // (`GetNpcMotionControllerId`) или внешний путь (`bIsMovingAlongExternalPath`).
            let driven = vehicles.iter().any(|&v| sh.world.controller_of(v).is_some() || sh.on_paths.contains(&v));
            if !driven {
                sh.team_state(team).must_move = true;
            }
            return Param::Id(0);
        }
    }
    // Цель для линии огня — первая живая вражеская машина или турель во всём мире (`GetTarget`),
    // а не цель роли; силы раздаются по порядку машин с целью — как в оригинале.
    let candidates: Vec<i32> = sh.world.entities.iter().filter(|e| e.alive && (matches!(e.kind, Kind::Vehicle(Some(_))) || e.class == "StaticAutoGun")).map(|e| e.id).collect();
    let mut aims = Vec::new();
    for &v in &vehicles {
        let Some(me) = sh.world.get(v) else { continue };
        let Some(target) = candidates.iter().filter_map(|&c| sh.world.get(c)).find(|t| sh.world.relations.borrow().tolerance(me.belong, t.belong) <= crate::game::ENEMY) else { continue };
        let radius = sh.fighters.get(&v).map_or(0.0, |f| f.radius);
        aims.push(Aim { center: Vec2::new(me.pos.x, me.pos.z), radius, target: Vec2::new(target.pos.x, target.pos.z) });
    }
    let forces = line_of_fire_forces(&aims);
    let state = sh.team_state(team);
    state.steering.clear();
    for (i, f) in forces.into_iter().enumerate() {
        state.steering.insert(vehicles[i], f);
    }
    Param::Id(0)
}

/// Где машина была недавно (`VehicleRecollection`): середина корпуса раз в 0,3 с за последние 3 с.
#[derive(Default, Clone)]
pub struct Recollection {
    items: VecDeque<(f64, Vec3)>,
}

impl Recollection {
    /// Записи (время, середина корпуса) — для сейва.
    pub fn items(&self) -> Vec<(f64, Vec3)> {
        self.items.iter().copied().collect()
    }

    /// Записи из сейва.
    pub fn set_items(&mut self, items: Vec<(f64, Vec3)>) {
        self.items = items.into();
    }

    /// Записать положение на момент `time` (секунды настоящего времени).
    pub fn record(&mut self, time: f64, center: Vec3) {
        while self.items.front().is_some_and(|f| time - 3.0 > f.0) {
            self.items.pop_front();
        }
        if self.items.back().is_none_or(|b| time > b.0 + 0.3) {
            self.items.push_back((time, center));
        }
    }

    /// Где машина была в момент `time`: между двумя записями — по прямой, за краями — продолжая
    /// крайнюю пару.
    pub fn at(&self, time: f64, now: Vec3) -> Vec3 {
        let lerp = |a: (f64, Vec3), b: (f64, Vec3)| a.1 + (b.1 - a.1) * ((time - a.0) / (b.0 - a.0)) as f32;
        let n = self.items.len();
        match n {
            0 => now,
            1 => self.items[0].1,
            _ => {
                if let Some(i) = (1..n).find(|&i| (self.items[i - 1].0..=self.items[i].0).contains(&time)) {
                    lerp(self.items[i - 1], self.items[i])
                } else if self.items[0].0 > time {
                    lerp(self.items[0], self.items[1])
                } else {
                    lerp(self.items[n - 2], self.items[n - 1])
                }
            }
        }
    }
}

/// Разброс прицела (`GetSmoothTargetPointForObj`): растёт с расстоянием и относительной скоростью.
pub fn aim_spread(relative_speed: f32, distance: f32) -> f32 {
    1.0 - (-(relative_speed * 0.1 + distance * 0.033_333_335).sqrt()).exp() + 0.2
}

/// Сдвиг прицела по одной оси: сумма пяти равномерных чисел × 0,4 − 1 (от −1 до 1, чаще около 0).
pub fn aim_offset(rand: &mut Rand) -> f32 {
    let mut sum = 0.0;
    for _ in 0..5 {
        sum += rand.unit();
    }
    sum * 0.4 - 1.0
}

/// Линия огня одной машины на плоскости: её круг и цель (`AimInfo`).
pub struct Aim {
    pub center: Vec2,
    pub radius: f32,
    pub target: Vec2,
}

impl Aim {
    fn dir(&self) -> Vec2 {
        self.target - self.center
    }

    /// Проходит ли линия огня через круг `c` радиуса `r` (`bIntersectsCircle`).
    fn crosses(&self, c: Vec2, r: f32) -> bool {
        let (r2, own2) = (r * r, self.radius * self.radius);
        if own2 > c.distance_squared(self.center) || r2 > self.center.distance_squared(c) || r2 > self.target.distance_squared(c) {
            return true;
        }
        let dir = self.dir();
        let to = c - self.center;
        let d = dir.perp_dot(to);
        if d * d / dir.dot(dir) > r2 {
            return false;
        }
        let mut side = if dir.dot(to) <= 0.0 { 1 } else { -1 };
        if dir.dot(c - self.target) > 0.0 {
            side = -side;
        }
        side < 0
    }
}

/// Силы ухода с линии огня своих (`CombatMastermind::GenerateLineOfFireAvoidanceSteeringForces`):
/// машина считает товарищей, чья линия огня проходит через неё, слева (+1) и справа (−1) от своей
/// линии и уходит поперёк неё в ту сторону, куда перевесило. Сила не нормирована — её длина равна
/// расстоянию до цели, как в оригинале.
pub fn line_of_fire_forces(aims: &[Aim]) -> Vec<Vec3> {
    aims.iter()
        .enumerate()
        .map(|(i, own)| {
            let mut balance: i32 = 0;
            for (k, other) in aims.iter().enumerate() {
                if k == i || !own.crosses(other.center, other.radius) {
                    continue;
                }
                balance += if own.dir().perp_dot(other.center - own.center) >= 0.0 { 1 } else { -1 };
            }
            let d = own.dir();
            let side = Vec3::new(-d.y, 0.0, d.x);
            match balance.signum() {
                1 => side,
                -1 => -side,
                _ => Vec3::ZERO,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tactics() -> Tactics {
        let root = crate::test_snapshot();
        Tactics::load(&root)
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn loads_tactics_in_file_order() {
        let t = tactics();
        assert_eq!(t.tactics.first().map(|t| t.name.as_str()), Some("PendulumTeamTactic"));
        assert!(t.tactics.iter().any(|x| x.name == "TeamTacticTerroristsR1M1" && x.roles.len() == 2));
        let coward = t.roles.iter().find(|r| r.name == "CowardRole").expect("трус");
        assert_eq!(coward.range_coeff, 0.3);
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn armed_vehicle_takes_a_fighting_tactic() {
        let t = tactics();
        let mut rand = Rand::new(1);
        let team = [Fighter { damage: 20.0, max_speed: 90.0, ..Default::default() }];
        let (tactic, roles) = t.choose(None, &team, Against::Vehicle, &mut rand).expect("тактика");
        assert_eq!(roles.len(), 1);
        // Лучшая оценка — 110 (урон + скорость): маятник (2), трус (0) и снайпер (20) её не дают.
        let first_best = t.tactics.iter().position(|x| x.name == "TestTeamTactic" || x.name == "MeatTeamTactic").expect("тактика");
        assert!(tactic >= first_best, "{}", t.tactics[tactic].name);
    }

    #[test]
    fn matching_takes_best_pairs() {
        assert_eq!(best_matching(&[vec![1.0, 5.0], vec![4.0, 1.0]]), 9.0);
    }

    #[test]
    fn recollection_lerps_between_records() {
        let mut r = Recollection::default();
        r.record(0.0, Vec3::ZERO);
        r.record(0.5, Vec3::new(10.0, 0.0, 0.0));
        assert!((r.at(0.25, Vec3::ZERO).x - 5.0).abs() < 1e-4);
        assert!((r.at(1.0, Vec3::ZERO).x - 20.0).abs() < 1e-4);
    }

    #[test]
    fn line_of_fire_pushes_aside() {
        // Вторая машина стоит на линии огня первой, чуть левее (по ходу её взгляда на +Z).
        let aims = [Aim { center: Vec2::ZERO, radius: 2.0, target: Vec2::new(0.0, 100.0) }, Aim { center: Vec2::new(-1.0, 30.0), radius: 2.0, target: Vec2::new(0.0, 100.0) }];
        let f = line_of_fire_forces(&aims);
        assert_ne!(f[0], Vec3::ZERO);
    }
}
