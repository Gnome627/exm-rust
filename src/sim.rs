//! Шаг мира одним местом. Окно (`App::update`), прогон `--shot` и стенд `EXM_BENCH` ведут мир через `step` и `advance`,
//! а не зовут `Drive::step` каждый по-своему: до шага и после него здесь стоят точки сети — до шага призраки других
//! игроков встают на позы (`Drive::move_ghosts`), после шага уходит своя поза. Без сети порядок вызовов и числа те же,
//! что были до сети.

use crate::drive::{ghost_send_every, Drive};
use crate::game::Game;
use crate::level::Level;
use crate::net;
use crate::physics;
use crate::weapongroups::GROUPS;
use std::time::{Duration, Instant};

/// Ввод игрока одной структурой: что он нажимает на этом шаге. Пишут `App::update` (раскладка клавиш и мыши) и режим
/// `--shot` (аргументы), читает шаг мира; по сети этот же набор будет ходить между машинами.
#[derive(Clone, Copy, Default)]
pub struct PlayerInput {
    /// Педали, руль и ручник (`Vehicle::Update` игрока).
    pub pedals: physics::Input,
    /// Нажаты ли импульсы групп оружия (`IM_CAR_FIRE_0`…`4` или `IM_CAR_FIRE_ALL`).
    pub fire_groups: [bool; GROUPS],
    /// Гашетка нажата.
    pub firing: bool,
}

/// Сетевая сессия игры (`--host`/`--join`) и её часы: живёт весь запуск, карта за картой.
pub struct Net {
    pub session: net::Session,
    started: Instant,
    /// Шагов мира с начала сессии: номер шага в позе (по нему приёмник выстраивает позы во времени).
    steps: u32,
    /// События, принятые, пока боя ещё нет (`--net-wait`): отдаются бою первым кадром.
    queued: Vec<net::Event>,
    /// Прогон `--shot`: когда пошёл шаг 0 (шаги привязаны к настоящему времени, иначе позы не успевают).
    paced: Option<Instant>,
}

impl Net {
    pub fn new(session: net::Session) -> Net {
        Net { session, started: Instant::now(), steps: 0, queued: Vec::new(), paced: None }
    }

    /// Часы сессии, секунды.
    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    /// Принять пакеты и напечатать события в лог; в бой они идут из `frame`.
    fn poll(&mut self, map: &str) {
        let now = self.now();
        for event in self.session.poll() {
            log_event(&event, map, now);
            self.queued.push(event);
        }
    }

    /// Каждый кадр окна и каждый шаг прогона, и в паузе: принять пакеты (на них держится связь — `Ping`, тайм-ауты) и
    /// отдать события бою.
    pub fn frame(&mut self, drive: &mut Drive, map: &str) {
        self.poll(map);
        let now = self.now();
        for event in std::mem::take(&mut self.queued) {
            drive.net_event(event, now, map);
        }
        for g in drive.ghosts.iter_mut().filter(|g| g.nick.is_empty()) {
            if let Some(p) = self.session.players().find(|p| p.id == g.id) {
                g.nick = p.nick.clone();
            }
        }
    }

    /// `--net-wait`: до начала прогона ждать подключения (хост — первого игрока, клиент — `Welcome` или отказа).
    pub fn wait(&mut self, map: &str, seconds: f32) {
        if seconds <= 0.0 {
            return;
        }
        let started = Instant::now();
        while started.elapsed().as_secs_f32() < seconds && !self.session.connected() && !matches!(self.session.state(), net::State::Rejected | net::State::Closed) {
            self.poll(map);
            std::thread::sleep(Duration::from_millis(5));
        }
        self.poll(map);
        println!("сеть: ожидание {:.1} с, подключено: {}", started.elapsed().as_secs_f32(), if self.session.connected() { "да" } else { "нет" });
    }

    /// Прогон `--shot`: шаг `i` — не раньше `i × STEP` настоящего времени от шага 0.
    pub fn pace(&mut self, i: usize) {
        let start = *self.paced.get_or_insert_with(Instant::now);
        let due = start + Duration::from_secs_f64(i as f64 * physics::STEP as f64);
        let now = Instant::now();
        if due > now {
            std::thread::sleep(due - now);
        }
    }

    /// Итог прогона: игроки сессии и призраки с последней позой.
    pub fn report(&self, drive: &Drive) {
        let players: Vec<String> = self.session.players().map(|p| format!("{} ({}, слот {})", p.nick, p.id, p.slot)).collect();
        println!("сеть: {}, игроки: {}", if self.session.connected() { "на связи" } else { "нет связи" }, players.join(", "));
        println!("сеть: призраков {}", drive.ghosts.iter().filter(|g| g.shown()).count());
        for g in &drive.ghosts {
            if let Some(p) = g.last() {
                println!("  призрак {} ({}): {} в ({:.1} {:.1} {:.1}), шаг {}, здоровье {:.0}{}", g.nick, g.id, p.proto, p.pos[0], p.pos[1], p.pos[2], p.step, p.health, if p.alive { "" } else { ", остов" });
            }
        }
    }
}

/// Событие сети — в лог.
fn log_event(event: &net::Event, map: &str, now: f64) {
    let who = |p: &net::PlayerInfo| format!("{} ({}, слот {})", p.nick, p.id, p.slot);
    match event {
        net::Event::Connected { slot, map: theirs, players } => {
            println!("сеть {now:.1} с: хост принял, слот {slot}, карта хоста {theirs}, игроков {}", players.len());
            if theirs != map {
                println!("сеть {now:.1} с: карта хоста {theirs}, а у нас {map} — машины других игроков показываться не будут");
            }
        }
        net::Event::Joined(p) => println!("сеть {now:.1} с: присоединился {}", who(p)),
        net::Event::Left(p) => println!("сеть {now:.1} с: {} отключился", who(p)),
        net::Event::Rejected(text) => println!("сеть {now:.1} с: хост отказал: {text}"),
        net::Event::Disconnected(why) => println!("сеть {now:.1} с: связь потеряна: {why}"),
        // `EXM_DEBUG_NET=1`: каждая принятая поза.
        net::Event::Pose(p) if std::env::var("EXM_DEBUG_NET").is_ok() => println!("сеть {now:.2} с: поза {} шаг {} {} ({:.1} {:.1} {:.1})", p.id, p.step, p.proto, p.pos[0], p.pos[1], p.pos[2]),
        net::Event::Pose(_) => {}
    }
}

/// Перед шагом мира: ввод уже лежит в `Drive::input`; призраки встают на позы к концу шага.
fn before_step(drive: &mut Drive, net: Option<&mut Net>) {
    if let Some(net) = net {
        drive.move_ghosts(net.now());
    }
}

/// После шага мира: своя поза — каждый `SEND_EVERY`-й шаг (30 в секунду).
fn after_step(drive: &mut Drive, net: Option<&mut Net>, level: &Level) {
    let Some(net) = net else { return };
    net.steps = net.steps.wrapping_add(1);
    if net.steps % ghost_send_every() == 0 {
        let pose = drive.net_pose(net.session.id(), net.steps, &level.name);
        if std::env::var("EXM_DEBUG_NET").is_ok() && net.steps % 60 == 0 {
            println!("сеть {:.2} с: своя поза шаг {} ({:.1} {:.1} {:.1}), связь {:?}", net.now(), pose.step, pose.pos[0], pose.pos[1], pose.pos[2], net.session.state());
        }
        net.session.send_pose(&pose);
    }
}

/// Один шаг мира (`physics::STEP`) с педалями `pedals`.
pub fn step(drive: &mut Drive, mut net: Option<&mut Net>, pedals: physics::Input, game: &Game, level: &Level) {
    drive.input.pedals = pedals;
    before_step(drive, net.as_deref_mut());
    drive.step(game, level);
    after_step(drive, net, level);
}

/// Шаги мира, пока накопленного времени `pending` хватает на шаг; остаток остаётся в `pending`.
pub fn advance(drive: &mut Drive, mut net: Option<&mut Net>, pending: &mut f32, pedals: physics::Input, game: &Game, level: &Level) {
    while *pending >= physics::STEP {
        step(drive, net.as_deref_mut(), pedals, game, level);
        *pending -= physics::STEP;
    }
}
