//! Машины других игроков и ИИ хоста по сети (призраки). Каждый считает свою машину сам и шлёт позы (`net::Pose`); хост
//! шлёт ещё и позы своих машин ИИ рядом с другими игроками (`key` — номер в `Drive::entities`), а гость своих машин ИИ
//! не показывает (`sync_frozen` их прячет): противники у всех — хоста.
//!
//! Призрак — обычный `Unit` в `Drive::others` с `remote`: собран по снаряжению владельца (`net::Outfit`,
//! `vehicle::build_with`), тело динамическое — его ведёт к позе скорость (`Physics::drive_remote`), колёса катятся
//! сами с рулём владельца (`Car::remote`). Так в него врезаются как в машину, а не в стену. Орудия наводятся в точку
//! владельца и жмут спуск по его маске — снаряды летят и у нас, но урон считает только тот, чья машина: урон по
//! призраку уходит владельцу (`net::Damage`, `net_hurt`), урон от снарядов призрака по своей машине не идёт — его
//! пришлёт владелец призрака. Гибель — по позе (`alive`), тем же эффектом и разлётом, что у своих машин.
//!
//! Катсцены идут у хоста: гость свои заканчивает сразу (кроме въезда в город), а камеру, панель, затемнение, портрет и
//! голос сообщения берёт из `net::Cine` хоста и стоит, пока она идёт; пропустить её может только хост. Машины не-хостов
//! на время катсцены хоста спрятаны у всех (`MULTYPLAYER-TODO.md`, «Сюжет и катсцены»): в кадре только то, что ставит
//! сюжет, и машина хоста на пути скрипта не упрётся в невидимую чужую.

use super::{Agent, Drive, Unit, Who, WRECK_LIFE};
use crate::game::Game;
use crate::level::Level;
use crate::net;
use crate::physics;
use crate::render::Renderer;
use crate::script::Message;
use crate::strings::{tr, trf};
use crate::vehicle;
use glam::{Mat4, Quat, Vec3};
use std::collections::{HashMap, VecDeque};

/// Задержка показа: призрак рисуется на столько позади последней позы — между двумя принятыми, а не догадкой вперёд.
const DELAY: f64 = 0.15;
/// Сколько поз помнить.
const KEEP: usize = 40;
/// Дальше последней позы призрак ведётся по её скорости не больше этого, потом стоит.
const EXTRAPOLATE: f64 = 0.25;
/// Отстал от позы дальше этого (м) — телепорт, а не путь.
/// Ближе этого призрак после скачка (своего или его) проходим, пока машины не разъедутся на `PASS + 2`.
const PASS: f32 = 8.0;
const JUMP: f32 = 6.0;
/// Поз нет дольше этого (с) — живой призрак прячется (владелец уехал из зоны хоста, машина ИИ убрана).
const STALE: f64 = 2.0;
/// Спрятанный призрак без поз дольше этого (с) освобождает место в `others`.
const FORGET: f64 = 30.0;
/// Позы своей машины — каждый второй шаг (30 в секунду), машин ИИ хоста — каждый четвёртый.
pub const SEND_EVERY: u32 = 2;
pub(super) const AI_EVERY: u32 = 4;
/// Машины ИИ хоста ближе этого (м) к другому игроку шлются каждые `AI_EVERY` шагов, дальше — до конца тумана
/// (`AI_FAR_RANGE`, видны) — каждые `AI_EVERY * AI_FAR_EVERY` (№283, issue #116: до того дальше 450 м не шлись вовсе, и у
/// гостя машины возникали и пропадали на глазах).
pub(super) const AI_RANGE: f32 = 450.0;
pub(super) const AI_FAR_RANGE: f32 = crate::render::FOG_END;
pub(super) const AI_FAR_EVERY: u32 = 3;
/// Остов машины ИИ шлётся ещё столько секунд после гибели (чтобы гибель дошла).
const AI_DEAD_SEND: f32 = 3.0;
/// Снаряжение повторяется раз в столько шагов (пакет мог потеряться).
const OUTFIT_EVERY: u32 = 120;

/// Износ своей машины сверяется раз в столько шагов (сменился — уходит сразу, иначе — повтором раз в `OUTFIT_EVERY`).
const WEAR_EVERY: u32 = 6;
/// Катсцена хоста старше этого (с) — кончилась (связь пропала).
const CINE_FRESH: f64 = 1.0;
/// Камера катсцены хоста у гостя (№289) рисуется на столько позади принятой — между двумя позами, а не скачком на пакет.
const CINE_DELAY: f64 = 0.1;
/// Скачок камеры между соседними позами дальше стольких метров — склейка кадров: не сглаживать.
const CINE_CUT: f32 = 25.0;
/// Сколько секунд у гостя в панели катсцены висит «пропустить может только хост» после Esc или пробела.
const SKIP_HINT: f64 = 3.0;
/// Ключ стрелка «не машина» (турель, взрыв без стрелка).
const NOBODY: u32 = u32::MAX;

/// Сеть в бою: кто мы, урон наружу и внутрь, катсцена хоста, свободные места призраков.
pub struct NetRole {
    pub host: bool,
    pub me: net::NetId,
    /// Часы сессии, секунды (ставит `sim::Net`).
    pub now: f64,
    /// Урон по чужим машинам — отправить владельцам.
    pub outbox: Vec<net::Damage>,
    /// Урон по своим машинам от чужих — применить в начале шага.
    inbox: Vec<net::Damage>,
    /// Идёт применение пришедшего урона: `net_hurt` пропускает.
    pub(super) applying: bool,
    /// Катсцена хоста и когда пришла.
    cine: Option<(net::Cine, f64)>,
    /// Позы камеры катсцены хоста по его времени (№289): время (свои часы), место, поворот, увеличение.
    cine_cams: std::collections::VecDeque<(f64, Vec3, Quat, f32)>,
    /// Свои часы минус время хоста по его шагам (наименьшая задержка пакета): `шаг · STEP + сдвиг` — свои часы.
    cine_offset: Option<f64>,
    /// Места в `others`, освобождённые ушедшими призраками.
    free: Vec<usize>,
    /// Снаряжение, отправленное по ключу: свёртка и шаг; износ своей машины — так же.
    sent_outfit: HashMap<u32, (u32, u32)>,
    sent_wear: Option<(u32, u32)>,
    /// Хост: машины ИИ, разнесённые взрывом (`gone` от гибели `BLAST` — волна, таран, ракета), по ключу — шаг, когда
    /// увидели. У такой нет остова и `since_death` не идёт, а гибель гостям слать надо (№224): `AI_DEAD_SEND` секунд.
    blown: HashMap<u32, u32>,
    /// Где своя машина была на прошлом шаге (скачок — `PASS`).
    own: Option<Vec3>,
    /// Гость: идентификатор хоста (слот 0 списка игроков сессии, ставит `sim::Net::frame`) и встал ли уже рядом с ним на этой карте.
    pub host_id: Option<net::NetId>,
    /// Гость: машина хоста погибла — ждём, пока он загрузит игру или начнёт сначала (issue #34): своя машина
    /// закреплена и неуязвима.
    pub host_dead: bool,
    /// Гость стоит у хоста или на своём месте (`netsave::personalize` — место из мира хоста): `join_near_host` не нужен.
    pub near_host: bool,
    /// Машины не-хостов спрятаны катсценой хоста.
    cine_hide: bool,
    /// Гость: сообщение панели хоста, чей голос уже запрошен (-1 — нет).
    voice_msg: i32,
    /// Гость: когда жал пропуск катсцены хоста.
    skip_asked: Option<f64>,
    /// Переезд вместе (`netpass.rs`): у хоста — гости на связи; ожидание у выезда; гость в круге закреплён; сколько
    /// секунд темнеет экран гостя после `go`; когда давали подсказку.
    pub guests: Vec<net::NetId>,
    pub pass: Option<net::PassWait>,
    /// Хост: вопрос гостю от лица его машины (`netask.rs`) и номер последнего; гость: показанный вопрос, последний
    /// отвеченный, ответы и отмена своего переезда — хосту.
    pub ask_out: Option<super::netask::AskOut>,
    pub ask_seq: u32,
    pub ask_in: Option<u32>,
    pub ask_done: Option<u32>,
    pub answers_out: Vec<(u32, i32)>,
    /// Гость: машины мира хоста, в которые он пересел местным триггером, — отправить хосту (№346).
    pub took_out: Vec<i32>,
    pub pass_cancel_out: bool,
    pub pass_pinned: bool,
    pub pass_fade: f32,
    pub pass_hint: f64,
    /// Безопасная расстановка (`netplace.rs`): свой слот в сессии (ставит `sim::Net::frame`); у хоста — пора
    /// расставить гостей (`Some(true)` — и далёких, `Some(false)` — только вплотную) и места к отправке; у гостя —
    /// присланное место, курс и когда пришло.
    pub slot: u8,
    pub place_due: Option<bool>,
    pub place_out: Vec<(net::NetId, [f32; 3], f32)>,
    /// Хост: места, что поставили скрипты (`netask::net_remote_move`) — уходят с `forced`.
    pub place_forced: Vec<(net::NetId, [f32; 3], f32)>,
    pub place_in: Option<(Vec3, f32, f64)>,
    /// Действия скриптов (`netops.rs`): у хоста — собранные за шаг; у гостя — свои поломки ломаемых объектов хосту,
    /// пришедшие по сети (обратно не идут), номера объектов хоста -> свои и сколько объектов было в снимке (их номера
    /// общие).
    pub ops_out: Vec<net::Op>,
    pub broke_out: Vec<(u32, bool)>,
    pub remote_breaks: std::collections::HashSet<(usize, bool)>,
    pub op_ids: HashMap<i32, i32>,
    pub op_base: i32,
    pub boss_indicator_sent: Option<i32>,
    pub boss_bar: Option<super::BossStatus>,
    pub boss_bar_sent: Option<super::BossStatus>,
    pub boss_bar_at: f64,
    pub arm_anim_received: HashMap<i32, (u16, i32)>,
    pub platform_anim_received: HashMap<i32, (u16, i32)>,
    /// Гость: турели хоста рядом (`netturrets.rs`) — что прислано и когда.
    pub turrets: HashMap<usize, (net::TurretState, f64)>,
}

impl NetRole {
    /// Поза камеры катсцены хоста (№289) — в буфер по времени хоста. Шаги хоста пошли заново (его новый мир) — буфер с
    /// начала. Сдвиг часов — наименьшая задержка, медленно догоняющая выросшую (иначе один ранний пакет держал бы её).
    fn cine_in(&mut self, c: &net::Cine, now: f64) {
        let host_t = c.step as f64 * crate::physics::STEP as f64;
        let q = Quat::from_array(c.rot);
        if !(c.active && c.zoom > 0.0 && q.is_finite() && q.length_squared() > 1e-6) {
            self.cine_cams.clear();
            return;
        }
        let est = now - host_t;
        let offset = match self.cine_offset {
            Some(o) if est < o || (est - o) > 1.0 => est,
            Some(o) => o + (est - o) * 0.02,
            None => est,
        };
        if self.cine_offset.is_some_and(|o| (o - offset).abs() > 1.0) {
            self.cine_cams.clear();
        }
        self.cine_offset = Some(offset);
        let t = host_t + offset;
        if self.cine_cams.back().is_some_and(|b| t <= b.0) {
            return;
        }
        self.cine_cams.push_back((t, Vec3::from_array(c.pos), q.normalize(), c.zoom));
        while self.cine_cams.len() > 2 && self.cine_cams[1].0 < now - 1.0 {
            self.cine_cams.pop_front();
        }
    }

    /// Камера катсцены хоста на свои часы `t`: между двумя позами — плавно; склейка кадров (скачок дальше `CINE_CUT`) —
    /// без перехода. Поз нет — `None`.
    fn cine_cam_at(&self, t: f64) -> Option<(Vec3, Quat, f32)> {
        let cams = &self.cine_cams;
        let last = *cams.back()?;
        let i = cams.iter().position(|c| c.0 > t);
        let (a, b) = match i {
            None => return Some((last.1, last.2, last.3)),
            Some(0) => return Some((cams[0].1, cams[0].2, cams[0].3)),
            Some(i) => (cams[i - 1], cams[i]),
        };
        if a.1.distance(b.1) > CINE_CUT {
            return Some((a.1, a.2, a.3));
        }
        let k = ((t - a.0) / (b.0 - a.0).max(1e-6)).clamp(0.0, 1.0) as f32;
        Some((a.1.lerp(b.1, k), a.2.slerp(b.2, k).normalize(), a.3 + (b.3 - a.3) * k))
    }

    pub fn new(host: bool, me: net::NetId) -> NetRole {
        NetRole { host, me, now: 0.0, outbox: Vec::new(), inbox: Vec::new(), applying: false, cine: None, cine_cams: Default::default(), cine_offset: None, free: Vec::new(), sent_outfit: HashMap::new(), sent_wear: None, blown: HashMap::new(), own: None, host_id: None, near_host: false, cine_hide: false, voice_msg: -1, skip_asked: None, guests: Vec::new(), pass: None, host_dead: false, ask_out: None, ask_seq: 0, ask_in: None, ask_done: None, answers_out: Vec::new(), took_out: Vec::new(), pass_cancel_out: false, pass_pinned: false, pass_fade: 0.0, pass_hint: f64::MIN, slot: 0, place_due: None, place_out: Vec::new(), place_forced: Vec::new(), place_in: None, ops_out: Vec::new(), broke_out: Vec::new(), remote_breaks: Default::default(), op_ids: HashMap::new(), op_base: 0, boss_indicator_sent: None, boss_bar: None, boss_bar_sent: None, boss_bar_at: f64::MIN, arm_anim_received: HashMap::new(), platform_anim_received: HashMap::new(), turrets: HashMap::new() }
    }
}

/// Что отправить после шага.
#[derive(Default)]
pub struct NetOut {
    pub poses: Vec<net::Pose>,
    pub outfits: Vec<net::Outfit>,
    pub cine: Option<net::Cine>,
    pub damages: Vec<net::Damage>,
    /// Износ своей машины.
    pub wears: Vec<net::Wear>,
    /// Хост: безопасная расстановка гостей.
    pub place: Vec<(net::NetId, [f32; 3], f32)>,
    /// Хост: турели рядом с гостями (`netturrets.rs`).
    pub turrets: Vec<net::TurretState>,
    /// Хост: места, что поставили скрипты (`Place::forced`).
    pub forced: Vec<(net::NetId, [f32; 3], f32)>,
}

/// Место машины игрока по его позе — в места карты `map` (`netsave::Places`): поза с другой карты не в счёт, места
/// другой карты — прочь; мёртвый — места нет (войдёт к хосту, как возродившийся).
fn merge_place(places: &mut crate::netsave::Places, map: &str, p: &net::Pose) {
    if !p.map.eq_ignore_ascii_case(map) {
        return;
    }
    if !places.map.eq_ignore_ascii_case(map) {
        *places = crate::netsave::Places { map: map.to_string(), cars: Vec::new() };
    }
    if p.alive {
        places.set(p.id.as_str(), p.pos, p.rot);
    } else {
        places.cars.retain(|c| c.0 != p.id.as_str());
    }
}

pub struct Ghost {
    pub id: net::NetId,
    /// Какая машина владельца: 0 — его машина игрока, иначе машина ИИ хоста.
    pub key: u32,
    pub nick: String,
    /// Место в `Drive::others`.
    slot: Option<usize>,
    /// С каким прототипом и свёрткой снаряжения собран юнит.
    built: Option<(String, u32)>,
    /// Последнее снаряжение владельца и износ (ещё не наложенный на юнит — `wear_dirty`).
    outfit: Option<net::Outfit>,
    wear: Option<net::Wear>,
    wear_dirty: bool,
    /// Надетый скин владельца (`Outfit::skin`).
    skin: Option<i32>,
    /// Принятые позы со временем владельца (номер шага × `STEP`) по возрастанию.
    poses: VecDeque<(f64, net::Pose)>,
    /// Время владельца минус наше время приёма: наименьшее (самый быстрый пакет), медленно ползёт вверх — так часы
    /// владельца переводятся в наши без синхронизации.
    offset: Option<f64>,
    /// Тело уже стоит на позе (иначе первая поза — телепортом).
    placed: bool,
    /// Спрятан катсценой хоста (`cine_hide_cars`), а не молчанием.
    cine_hid: bool,
    /// Проходим: возник внутри своей машины (общий старт, телепорт скрипта) — коллайдеры выключены, пока не разъедутся;
    /// иначе две машины в одном месте разлетаются с ударом насмерть.
    pass: bool,
    /// Когда пришла последняя поза (наши часы).
    heard: f64,
    /// Ушёл: место освобождается в `sync_ghosts`.
    pub(super) gone: bool,
    /// У хоста: объект реестра машины другого игрока (его видят ИИ и скрипты).
    pub(super) entity: Option<i32>,
}

impl Ghost {
    fn new(id: net::NetId, key: u32) -> Ghost {
        Ghost { id, key, nick: String::new(), slot: None, built: None, outfit: None, wear: None, wear_dirty: false, skin: None, poses: VecDeque::new(), offset: None, placed: false, cine_hid: false, pass: false, heard: 0.0, gone: false, entity: None }
    }

    pub fn last(&self) -> Option<&net::Pose> {
        self.poses.back().map(|p| &p.1)
    }

    pub fn shown(&self) -> bool {
        self.slot.is_some() && !self.gone
    }

    /// Место в `Drive::others`, если юнит собран.
    pub(super) fn slot(&self) -> Option<usize> {
        self.slot
    }
}

/// Позиция и поворот позы.
fn place_of(p: &net::Pose) -> (Vec3, Quat) {
    let q = Quat::from_array(p.rot);
    (Vec3::from_array(p.pos), if q.length_squared() > 1e-6 && q.is_finite() { q.normalize() } else { Quat::IDENTITY })
}

/// Числа позы годятся (не NaN и не за краем мира): пакет с мусором не должен уронить физику.
fn sane(p: &net::Pose) -> bool {
    p.pos.iter().chain(&p.rot).chain(&p.vel).chain(&p.ang).chain(p.aim.iter().flatten()).all(|v| v.is_finite() && v.abs() < 1.0e6) && p.steer.is_finite()
}

fn agent_code(a: Agent) -> u8 {
    match a {
        Agent::Shell => 0,
        Agent::Wave => 1,
        Agent::Ram => 2,
        Agent::World => 3,
    }
}

fn agent_of(c: u8) -> Agent {
    match c {
        0 => Agent::Shell,
        1 => Agent::Wave,
        2 => Agent::Ram,
        _ => Agent::World,
    }
}

/// Части машины по гнёздам — как их собирает `vehicle::build_with`.
fn outfit_parts(u: &Unit) -> Vec<(String, String)> {
    // Составное орудие — одним гнездом, как его собирает `build_with` (`vehicle::Part::compound`).
    let mut seen = std::collections::HashSet::new();
    let mut parts: Vec<(String, String)> = u.parts.iter().filter(|p| p.attached() && !p.slot.is_empty() && !p.prototype.is_empty() && seen.insert(p.slot.clone())).map(|p| (p.slot.clone(), p.slot_prototype().to_string())).collect();
    parts.truncate(net::MAX_PARTS);
    parts
}

/// Вмятина для сети: координаты в миллиметрах, коэффициенты в тысячных. Знак складок отмечает смятие рамы.
fn dent_code(d: &crate::deform::Dent) -> [i16; 14] {
    let mm = |v: f32| (v * 1000.0).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
    let fold = if d.crush { -mm(d.fold).max(1) } else { mm(d.fold) };
    [mm(d.center.x), mm(d.center.y), mm(d.center.z), mm(d.push.x), mm(d.push.y), mm(d.push.z), mm(d.radius), fold, mm(d.stretch.x), mm(d.stretch.y), mm(d.stretch.z), mm(d.crush_up.x), mm(d.crush_up.y), mm(d.crush_up.z)]
}

/// Вмятина из сети (`dent_code`).
fn dent_of(c: &[i16; 14]) -> crate::deform::Dent {
    let m = |v: i16| v as f32 / 1000.0;
    crate::deform::Dent {
        center: Vec3::new(m(c[0]), m(c[1]), m(c[2])),
        push: Vec3::new(m(c[3]), m(c[4]), m(c[5])),
        radius: m(c[6]).max(0.01),
        fold: m(c[7]).abs(),
        stretch: crate::deform::bounded_stretch(Vec3::new(m(c[8]), m(c[9]), m(c[10]))),
        crush: c[7] < 0,
        crush_up: Vec3::new(m(c[11]), m(c[12]), m(c[13])).normalize_or_zero(),
    }
}

/// Броня для позы (№216): прочность кабин и кузовов машины.
fn armor_of(u: &Unit) -> [f32; 2] {
    let mut a = [0.0; 2];
    for p in u.parts.iter().filter(|p| p.attached()) {
        match p.role {
            vehicle::Role::Cabin => a[0] += p.durability,
            vehicle::Role::Basket => a[1] += p.durability,
            _ => {}
        }
    }
    a
}

/// Броня владельца — призраку (`armor_of`): прочность кабины и кузова делится по их частям долей наибольшей.
fn set_armor(u: &mut Unit, armor: [f32; 2]) {
    for (k, role) in [vehicle::Role::Cabin, vehicle::Role::Basket].into_iter().enumerate() {
        let max: f32 = u.parts.iter().filter(|p| p.attached() && p.role == role).map(|p| p.max_durability.max(0.0)).sum();
        if max <= 0.0 {
            continue;
        }
        let share = (armor[k] / max).clamp(0.0, 1.0);
        for p in u.parts.iter_mut().filter(|p| p.attached() && p.role == role) {
            p.durability = p.max_durability.max(0.0) * share;
        }
    }
}

/// Свёртка FNV-1a байт (износ: перемена — отправить).
fn fnv(b: &[u8]) -> u32 {
    b.iter().fold(0x811C_9DC5u32, |h, &x| (h ^ x as u32).wrapping_mul(0x0100_0193))
}

/// Износ владельца — на юнит призрака: прочность частей, варианты групп мешей (разбитые меши), дым разрушенных групп
/// (появился — вешается на часть, починили — снимается).
fn apply_wear(game: &Game, renderer: &mut Renderer, unit: &mut Unit, wear: &net::Wear, deform: bool) {
    // Вмятины владельца (№108). Смятие рамы определяет положение физических колёс у всех участников.
    let mut dented = false;
    for piece in unit.parts.iter_mut().filter(|p| !p.slot.is_empty()) {
        let list = wear.parts.iter().find(|w| w.slot.eq_ignore_ascii_case(&piece.slot)).map_or(Vec::new(), |w| {
            w.dents.iter().map(dent_of).filter(|d| deform || d.crush).collect()
        });
        if piece.dents.list != list {
            piece.dents.list = list;
            piece.dents_dirty = true;
            dented = true;
        }
    }
    if dented {
        unit.place_children();
        unit.hull_dirty = true;
    }
    for piece in unit.parts.iter_mut().filter(|p| !p.slot.is_empty()) {
        let Some(wp) = wear.parts.iter().find(|w| w.slot.eq_ignore_ascii_case(&piece.slot)) else { continue };
        let durability = wp.durability.clamp(0.0, piece.max_durability.max(0.0));
        // Владелец починил часть — дырки на призраке тоже уходят (`_OnDurabilityValueAfterChange`).
        if durability > piece.durability {
            piece.decals.clear();
        }
        piece.durability = durability;
        let Some(model) = crate::breakage::model(game, &piece.model) else { continue };
        // Декали владельца, которых призрак ещё не видел (по номеру): и от чужих стрелков, и от своих.
        let cat = crate::decals::catalog(game);
        let seen = piece.decal_log.seq;
        for &(seq, id, mesh, d) in wp.decals.iter().filter(|d| d.0 > seen) {
            let s = crate::decals::Source::new(Vec3::new(d[0], d[1], d[2]), Vec3::new(d[3], d[4], d[5]));
            let put = crate::decals::stamp(&cat, &mut piece.decals, id, s, &model, mesh as usize);
            piece.decal_log.seq = piece.decal_log.seq.max(seq);
            if std::env::var("EXM_DEBUG_BREAK").is_ok() {
                println!("декаль владельца №{seq} на призраке {} меш {mesh}: {}", piece.model, if put { "поставлена" } else { "не встала" });
            }
        }
        // Номер владельца меньше принятого — он начал заново (новая машина, загрузка): дальше считать от его номера.
        if wp.decal_seq < piece.decal_log.seq {
            piece.decal_log.seq = wp.decal_seq;
        }
        if piece.groups.is_none() {
            piece.groups = crate::breakage::Groups::new(game, &model, &piece.prototype, piece.max_durability);
        }
        let Some(g) = piece.groups.as_mut() else { continue };
        let before = g.cfg(&model);
        let old_variants = g.variants.clone();
        for (i, &v) in wp.variants.iter().enumerate() {
            if let Some(x) = g.variants.get_mut(i) {
                *x = v as usize;
            }
        }
        // Сменился вариант группы — декали её прежних мешей на новый (`_RecalcDecals`; меш попадания неизвестен).
        let changed: Vec<(usize, usize)> = old_variants.iter().enumerate().filter(|&(gi, was)| g.variants.get(gi) != Some(was)).map(|(gi, &was)| (gi, was)).collect();
        for (gi, was) in changed {
            let group = &model.groups[gi];
            for &k in group.variants.get(was).map_or(&[][..], |v| &v[..]) {
                if let Some(&old_mesh) = group.meshes.get(k as usize) {
                    Unit::recalc_decals(game, piece, &model, gi, old_mesh as usize);
                }
            }
        }
        let Some(g) = piece.groups.as_mut() else { continue };
        if let Some(h) = piece.handle.filter(|_| g.cfg(&model) != before) {
            renderer.set_dynamic_cfg(game, h, g.cfg(&model));
        }
        for i in 0..g.jaded.len() {
            match (wp.jaded.iter().find(|j| j.0 as usize == i), g.jaded[i].is_some()) {
                (Some((_, name, at)), false) => {
                    let at = Vec3::from_array(*at);
                    g.jaded[i] = Some((name.clone(), at));
                    if let Some(k) = piece.handle.and_then(|h| renderer.attach_effect(game, h, name, Mat4::from_translation(at))) {
                        piece.jaded_keys.push((i, k));
                    }
                }
                (None, true) => {
                    g.jaded[i] = None;
                    if let Some(h) = piece.handle {
                        for &(_, k) in piece.jaded_keys.iter().filter(|(gi, _)| *gi == i) {
                            renderer.detach_effect(h, k);
                        }
                    }
                    piece.jaded_keys.retain(|(gi, _)| *gi != i);
                }
                _ => {}
            }
        }
    }
}

/// Модели и тело юнита — прочь (место призрака занимает другой).
fn release_unit(physics: &mut physics::Physics, renderer: &mut Renderer, unit: &Unit) {
    for piece in unit.parts.iter().chain(&unit.wheels) {
        if let Some(h) = piece.handle {
            renderer.release_dynamic(h);
        }
    }
    physics.remove_car(&unit.car);
}

impl Drive {
    /// Груз крана принадлежит хосту; попадание гостя передаётся по номеру объекта хоста.
    pub(super) fn net_arm_hurt(&mut self, load: usize, raw: f32, attacker: Option<Who>) -> bool {
        let remote_attacker = self.remote(attacker);
        let Some(role) = self.net.as_mut() else { return false };
        if role.applying { return false; }
        if role.host { return remote_attacker; }
        if attacker == Some(Who::Player) && raw.is_finite() && raw > 0.0 {
            let own = self.arm_loads[load].id;
            let host_id = role.op_ids.iter().find_map(|(&host, &local)| (local == own).then_some(host))
                .or_else(|| (own >= 0 && own < role.op_base).then_some(own));
            if let (Some(id), Some(to)) = (host_id.filter(|id| *id >= 0 && (*id as u32) < net::ARM_LOAD_KEY), role.host_id) {
                role.outbox.push(net::Damage { epoch: 0, from: role.me, to, key: net::ARM_LOAD_KEY | id as u32, by: 0, seq: 0, part: 0, raw, kind: 0, agent: 0, hit: None, decal: None });
            }
        }
        true
    }
    /// Сообщение панели езды (`AddFadingMsg`) без строки из файла.
    pub(super) fn net_message(&mut self, text: String) {
        println!("сообщение: {text}");
        if let Some(script) = self.script.as_ref() {
            script.shared.borrow_mut().messages.push(Message { important: false, by_id: false, text, params: Vec::new() });
        }
    }

    /// Важное сообщение сети на панель (`ImportantFadingMsg`, №285): гибель игроков, потеря связи, уход хоста, отказ.
    pub(super) fn net_message_important(&mut self, text: String) {
        println!("важное сообщение: {text}");
        if let Some(script) = self.script.as_ref() {
            script.shared.borrow_mut().messages.push(Message { important: true, by_id: false, text, params: Vec::new() });
        }
    }

    fn remote(&self, who: Option<Who>) -> bool {
        matches!(who, Some(Who::Other(i)) if self.others.get(i).is_some_and(|u| u.remote))
    }

    fn ghost_at(&mut self, id: net::NetId, key: u32) -> usize {
        match self.ghosts.iter().position(|g| g.id == id && g.key == key && !g.gone) {
            Some(i) => i,
            None => {
                self.ghosts.push(Ghost::new(id, key));
                self.ghosts.len() - 1
            }
        }
    }

    /// Событие сессии: вход и уход игроков, позы, снаряжение, урон, катсцена. `now` — часы сессии, `map` — наша карта.
    pub fn net_event(&mut self, event: net::Event, now: f64, map: &str) {
        if let Some(n) = self.net.as_mut() {
            n.now = now;
        }
        match event {
            net::Event::Joined(p) => self.net_message(trf("net.joined", &[("nick", &p.nick)])),
            net::Event::Ask { seq, text, buttons } => self.net_ask_in(seq, text, buttons),
            net::Event::Answer(from, seq, r) => self.net_answer_in(from, seq, r),
            net::Event::Took(from, vehicle) => self.net_took_in(from, vehicle),
            net::Event::PassCancel(from) => self.net_pass_cancel_by(from),
            net::Event::Connected { .. } => {}
            net::Event::Left(p, why) => {
                // Тайм-аут — сбой связи, важным (№285); ушёл сам — обычным.
                match why {
                    net::Gone::Quit => self.net_message(trf("net.left", &[("nick", &p.nick)])),
                    net::Gone::Kicked => self.net_message(trf("net.player_kicked", &[("nick", &p.nick)])),
                    net::Gone::Timeout => self.net_message_important(trf("net.player_lost", &[("nick", &p.nick)])),
                }
                self.drop_ghost(p.id);
            }
            net::Event::Disconnected(why) => {
                self.net_message_important(tr(match why {
                    net::Gone::Quit => "net.host_quit",
                    net::Gone::Kicked => "net.kicked",
                    net::Gone::Timeout => "net.host_lost",
                }).to_string());
                for g in &mut self.ghosts {
                    g.gone = true;
                }
                if let Some(n) = self.net.as_mut() {
                    n.cine = None;
                    n.boss_bar = None;
                }
            }
            net::Event::Rejected(text) => self.net_message_important(trf("net.rejected", &[("text", &text)])),
            net::Event::PassWait(p) => self.net_pass_event(p),
            net::Event::Place(p) => self.net_place_event(p),
            // Снимок мира разбирает игра (`sim::Net`), сюда не доходит.
            net::Event::SnapshotWanted(_) | net::Event::Snapshot(_) | net::Event::WorldReset(..) | net::Event::World(_) | net::Event::Trade(..) | net::Event::BusyReq(..) | net::Event::BusyList(..) | net::Event::Ops(..) | net::Event::OpsBase | net::Event::Broke(..) | net::Event::SaveRequest(..) | net::Event::SaveData(..) | net::Event::SaveRelease(..) => {}
            net::Event::Outfit(o) => {
                let i = self.ghost_at(o.id, o.key);
                self.ghosts[i].outfit = Some(o);
            }
            net::Event::Wear(w) => {
                let i = self.ghost_at(w.id, w.key);
                self.ghosts[i].wear = Some(w);
                self.ghosts[i].wear_dirty = true;
            }
            net::Event::Damage(d) => {
                if let Some(n) = self.net.as_mut() {
                    n.inbox.push(d);
                }
            }
            net::Event::Turrets(list) => self.net_turrets_in(list),
            net::Event::Cine(c) => {
                if let Some(n) = self.net.as_mut().filter(|n| !n.host) {
                    n.cine_in(&c, now);
                    n.cine = Some((c, now));
                }
            }
            net::Event::Pose(p) => {
                // Другая карта — не показывать (переезд с другими игроками — следующий этап); ушёл туда — убрать.
                if p.map != map {
                    self.drop_ghost(p.id);
                    return;
                }
                if !sane(&p) {
                    return;
                }
                let i = self.ghost_at(p.id, p.key);
                let g = &mut self.ghosts[i];
                let t = p.step as f64 * physics::STEP as f64;
                // Номер шага у владельца начался заново (новая карта, перезапуск) — прежние позы не в счёт.
                if g.poses.back().is_some_and(|(last, _)| t + 1.0 < *last) {
                    g.poses.clear();
                    g.offset = None;
                    g.placed = false;
                }
                if g.poses.back().is_some_and(|(last, _)| t <= *last) {
                    return;
                }
                let o = t - now;
                g.offset = Some(match g.offset {
                    Some(prev) if o > prev => prev + (o - prev).min(0.001),
                    _ => o,
                });
                g.heard = now;
                g.poses.push_back((t, p));
                while g.poses.len() > KEEP {
                    g.poses.pop_front();
                }
            }
        }
    }

    fn drop_ghost(&mut self, id: net::NetId) {
        // Хост: где ушедший стоял — вернётся туда же (`net_places`).
        if self.net.as_ref().is_some_and(|r| r.host) {
            let last = self.ghosts.iter().find(|g| g.id == id && g.key == 0 && !g.gone).and_then(|g| g.last()).cloned();
            if let Some(p) = last {
                self.remember_net_place(&p);
            }
        }
        for g in self.ghosts.iter_mut().filter(|g| g.id == id) {
            g.gone = true;
        }
    }

    /// Хост: место машины игрока по его позе — в `net_places` (`merge_place`).
    fn remember_net_place(&mut self, p: &net::Pose) {
        let Some(map) = self.net_map() else { return };
        merge_place(&mut self.net_places, &map, p);
    }

    fn net_map(&self) -> Option<String> {
        self.script.as_ref().map(|s| s.shared.borrow().world.level_name.clone())
    }

    /// Места машин игроков для сейва: у хоста — запомненные (загрузкой, ушедшие) и нынешние призраки; у гостя и без
    /// сети — пусто (мир гостя — не мир сессии).
    pub fn net_places_now(&self) -> crate::netsave::Places {
        let (Some(map), true) = (self.net_map(), self.net.as_ref().is_none_or(|r| r.host)) else { return Default::default() };
        let mut places = self.net_places.clone();
        for p in self.ghosts.iter().filter(|g| g.key == 0 && !g.gone).filter_map(|g| g.last()) {
            merge_place(&mut places, &map, p);
        }
        if !places.map.eq_ignore_ascii_case(&map) {
            places.cars.clear();
        }
        places
    }

    /// Поза машины `who` для сети.
    fn pose_of(&self, who: Who, id: net::NetId, key: u32, step: u32, map: &str) -> Option<net::Pose> {
        let u = self.unit(who)?;
        let (_, rot, pos) = self.physics.car_transform(&u.car).to_scale_rotation_translation();
        let mut fire = 0u16;
        for (i, g) in u.guns.iter().enumerate().take(16) {
            if g.is_firing {
                fire |= 1 << i;
            }
        }
        Some(net::Pose {
            id,
            key,
            step,
            proto: u.prototype.clone(),
            map: map.to_string(),
            pos: pos.to_array(),
            rot: rot.to_array(),
            vel: self.physics.car_velocity(&u.car).to_array(),
            ang: self.physics.car_angvel(&u.car).to_array(),
            health: u.health,
            armor: armor_of(u),
            alive: !u.dead,
            belong: u.belong,
            steer: u.car.steer(),
            damage: u.last_damage.min(255) as u8,
            fire,
            outfit: net::Outfit::hash(&u.prototype, &outfit_parts(u), &self.outfit_props(who)),
            aim: u.aimed.filter(|_| !u.dead).map(|a| a.to_array()),
            lights: u.headlights(),
            braking: u.car.is_braking(),
            // Гудок — у машины игрока (`horn_sound`: держится, жива, не в городе, не на пути города).
            horn: who == Who::Player && key == 0 && self.horn_held && !u.dead && self.in_town.is_none(),
            // Своя камера — хосту для видимости клеток (№283, issue #116).
            cam: (who == Who::Player && key == 0).then(|| (self.camera_pos.to_array(), self.look_dir.normalize_or_zero().to_array())),
        })
    }

    /// Свой прицеп (машина `others`, которую тянет своя машина), если он есть и не призрак.
    pub(super) fn own_trailer(&self) -> Option<usize> {
        let body = self.player.car.body();
        self.others.iter().position(|u| !u.remote && !u.gone && u.car.towed_by() == Some(body))
    }

    /// Ключ тягача для снаряжения прицепа (`Outfit::towed_by`): своя машина — 0, машина ИИ хоста — её ключ.
    fn net_towed_by(&self, who: Who) -> Option<u32> {
        let Who::Other(i) = who else { return None };
        let body = self.others[i].car.towed_by()?;
        if body == self.player.car.body() {
            return Some(0);
        }
        self.others.iter().position(|u| !u.remote && u.car.body() == body).map(|j| j as u32 + 1)
    }

    fn ghost_tractor(&self, trailer: &Ghost) -> Option<&Ghost> {
        let key = trailer.outfit.as_ref()?.towed_by.filter(|&k| k != trailer.key)?;
        self.ghosts.iter().find(|g| g.id == trailer.id && g.key == key && !g.gone && g.slot.is_some())
    }

    /// Призраки прицепов — в пространство призраков их тягачей (`Physics::ghost_tow`): не бьются о них и не цель, луч в
    /// прицеп — тягач (№345, №347). Тягача нет (уехал, пересобран) — прицеп отпускается.
    fn link_ghost_trailers(&mut self) {
        for gi in 0..self.ghosts.len() {
            let g = &self.ghosts[gi];
            let Some(slot) = g.slot.filter(|_| !g.gone) else { continue };
            let want = self.ghost_tractor(g).and_then(|t| t.slot);
            let tractor = want.map(|s| self.others[s].car.body());
            if self.others[slot].car.towed_by() == tractor {
                continue;
            }
            let (trailer, tractor) = match want {
                Some(s) if s != slot => {
                    let (a, b) = if s < slot {
                        let (lo, hi) = self.others.split_at_mut(slot);
                        (&mut hi[0], &lo[s])
                    } else {
                        let (lo, hi) = self.others.split_at_mut(s);
                        (&mut lo[slot], &hi[0])
                    };
                    (a, Some(b))
                }
                _ => (&mut self.others[slot], None),
            };
            match tractor {
                Some(t) => self.physics.ghost_tow(&t.car, &mut trailer.car),
                None => self.physics.detach_trailer(&mut trailer.car),
            }
        }
    }

    /// Хост: камеры других игроков на этой карте (место, взгляд) — из их поз (№283): что видит любой из них, «видно»
    /// (`cell_visible`).
    pub(super) fn net_player_cams(&self) -> Vec<(Vec3, Vec3)> {
        if !self.net.as_ref().is_some_and(|r| r.host) { return Vec::new() }
        self.ghosts.iter().filter(|g| g.key == 0 && g.shown()).filter_map(|g| g.last()?.cam)
            .map(|(at, dir)| (Vec3::from_array(at), Vec3::from_array(dir)))
            .filter(|(at, dir)| at.is_finite() && dir.is_finite() && dir.length_squared() > 0.5)
            .collect()
    }

    /// Гудки призраков машин игроков (issue #34): номер места и эффект с точкой, пока владелец держит гудок.
    pub fn ghost_horns(&self, game: &crate::game::Game) -> Vec<(usize, String, Vec3)> {
        let mut horns: Vec<_> = self.ghosts
            .iter()
            .filter(|g| g.key == 0 && !g.gone)
            .filter_map(|g| {
                let (slot, last) = (g.slot?, g.last()?);
                let u = self.others.get(slot).filter(|u| !u.dead && !u.hidden && last.horn)?;
                let name = game.prototype_attr(&u.prototype, "HornSound").map(str::trim).filter(|n| !n.is_empty())?;
                Some((slot, name.to_string(), self.physics.car_transform(&u.car).w_axis.truncate()))
            })
            .collect();
        horns.extend(self.others.iter().enumerate().filter(|(_, u)| !u.remote && u.script_horn && !u.dead && !u.hidden).filter_map(|(slot, u)| {
            let name = game.prototype_attr(&u.prototype, "HornSound").map(str::trim).filter(|n| !n.is_empty())?;
            Some((slot, name.to_string(), self.physics.car_transform(&u.car).w_axis.truncate()))
        }));
        horns
    }

    /// Изменённые свойства частей машины игрока (аффиксы) по гнёздам — для `Outfit` (`PART_PROPS`); у машин ИИ — нет.
    fn outfit_props(&self, who: Who) -> Vec<(String, Vec<(u8, f32)>)> {
        if who != Who::Player {
            return Vec::new();
        }
        let (Some(v), Some(script)) = (self.entity_of(who), self.script.as_ref()) else { return Vec::new() };
        let sh = script.shared.borrow();
        let w = &sh.world;
        w.parts_of(v)
            .into_iter()
            .filter_map(|(slot, obj)| {
                let p = w.props.get(&obj)?;
                let values: Vec<(u8, f32)> = super::PART_PROPS.iter().filter_map(|id| p.values.get(id).map(|v| (*id, *v))).collect();
                (!values.is_empty()).then_some((slot, values))
            })
            .take(net::MAX_PARTS)
            .collect()
    }

    /// Скин машины для сети: у машины игрока, пока в мастерской идёт примерка скина, — купленный (№215; примерка
    /// ставит скин машине сразу, как `SkinSwitcher` оригинала, но видна только своему экрану).
    fn net_skin(&self, who: Who) -> i32 {
        let skin = self.unit(who).map_or(0, |u| u.skin);
        if who != Who::Player {
            return skin;
        }
        let held = self.script.as_ref().and_then(|s| s.shared.borrow().skin_preview);
        match (held, self.entity_of(who)) {
            (Some((v, saved)), Some(id)) if v == id => saved,
            _ => skin,
        }
    }

    /// Износ своей машины для сети: прочность частей (целыми — мелочь не шлётся), варианты групп мешей, дым.
    fn wear_of(&self, me: net::NetId, who: Who, key: u32) -> Option<net::Wear> {
        let u = self.unit(who)?;
        let parts = u
            .parts
            .iter()
            .filter(|p| p.attached() && !p.slot.is_empty() && p.role != vehicle::Role::Detail)
            .take(net::MAX_PARTS)
            .map(|p| net::WearPart {
                slot: p.slot.clone(),
                durability: p.durability.round(),
                variants: p.groups.as_ref().map(|g| g.variants.iter().map(|&v| v.min(255) as u8).collect()).unwrap_or_default(),
                jaded: p.groups.as_ref().map(|g| g.jaded.iter().enumerate().filter_map(|(i, j)| j.as_ref().map(|(n, at)| (i as u8, n.clone(), at.to_array()))).collect()).unwrap_or_default(),
                decal_seq: p.decal_log.seq,
                decals: p.decal_log.recent.iter().map(|&(seq, id, s, mesh)| (seq, id, mesh.min(u16::MAX as usize) as u16, [s.center.x, s.center.y, s.center.z, s.normal.x, s.normal.y, s.normal.z])).collect(),
                dents: p.dents.list.iter().take(net::MAX_WEAR_DENTS).map(dent_code).collect(),
            })
            .collect();
        Some(net::Wear { id: me, key, parts })
    }

    /// После шага: что отправить — своя поза, у хоста позы машин ИИ рядом с другими игроками, снаряжение при смене,
    /// катсцена хоста, урон по чужим машинам.
    pub fn net_out(&mut self, step: u32, map: &str) -> NetOut {
        let Some(role) = self.net.as_ref() else { return NetOut::default() };
        let (me, host) = (role.me, role.host);
        let mut out = NetOut::default();
        let mut send: Vec<(Who, u32)> = Vec::new();
        if step % SEND_EVERY == 0 {
            send.push((Who::Player, 0));
            // Свой прицеп гостя (№344): у хоста его нет, позы шлёт сам гость, как своей машины.
            if !host {
                if let Some(t) = self.own_trailer() {
                    send.push((Who::Other(t), net::TRAILER_KEY));
                }
            }
        }
        if host && step % AI_EVERY == 0 {
            // Рядом с гостями — и со спрятанными катсценой хоста; в катсцене — ещё у её камеры: её гости и видят (issue #34:
            // машины NPC в катсцене были только у хоста — гостей прячет катсцена, и список был пуст).
            let mut near: Vec<Vec3> = self.ghosts.iter().filter(|g| g.key == 0 && !g.gone).filter_map(|g| g.slot).map(|s| self.physics.car_transform(&self.others[s].car).w_axis.truncate()).collect();
            if !near.is_empty() && self.in_cinematic() {
                if let Some(s) = self.script.as_ref() {
                    near.push(s.shared.borrow().cine.cam.pos);
                }
            }
            // Разнесённые взрывом (№224): когда увидели — помним, пока место не занял другой юнит.
            let blown = &mut self.net.as_mut().unwrap().blown;
            blown.retain(|&k, _| self.others.get(k as usize - 1).is_some_and(|u| u.gone && !u.vanished));
            for (i, u) in self.others.iter().enumerate() {
                if u.gone && !u.vanished && !u.remote {
                    blown.entry(i as u32 + 1).or_insert(step);
                }
            }
            if !near.is_empty() {
                let blown = &self.net.as_ref().unwrap().blown;
                for (i, u) in self.others.iter().enumerate() {
                    // Без остова — только разнесённая взрывом и не дольше `AI_DEAD_SEND`: гостю нужна её поза с гибелью,
                    // иначе призрак встаёт и через `STALE` прячется без взрыва. Убранная скриптом — молча (`vanished`).
                    let gone_late = u.gone && blown.get(&(i as u32 + 1)).is_none_or(|&at| step.wrapping_sub(at) as f32 * physics::STEP > AI_DEAD_SEND);
                    if u.remote || u.hidden || gone_late || (u.dead && !u.gone && u.since_death > AI_DEAD_SEND) {
                        continue;
                    }
                    let at = self.physics.car_transform(&u.car).w_axis.truncate();
                    let d = near.iter().map(|p| p.distance(at)).fold(f32::MAX, f32::min);
                    if d < AI_RANGE || (d < AI_FAR_RANGE && step % (AI_EVERY * AI_FAR_EVERY) == 0) {
                        send.push((Who::Other(i), i as u32 + 1));
                    }
                }
            }
        }
        for (who, key) in send {
            let Some(p) = self.pose_of(who, me, key, step, map) else { continue };
            let props = self.outfit_props(who);
            let skin = self.net_skin(who);
            let towed_by = self.net_towed_by(who);
            // Скин и сцепка — не в свёртке позы, но сменились — снаряжение уходит сразу (призрак переоденется, прицеп
            // встанет к тягачу).
            let sent = p.outfit ^ (skin as u32).rotate_left(16) ^ towed_by.map_or(0x5bd1_e995, |k| k.rotate_left(8));
            let due = self.net.as_ref().unwrap().sent_outfit.get(&key).is_none_or(|&(h, at)| h != sent || step.wrapping_sub(at) >= OUTFIT_EVERY);
            if due {
                let name = if key == 0 { String::new() } else { self.entity_of(who).and_then(|id| self.script.as_ref().and_then(|s| s.shared.borrow().world.get(id).map(|e| e.name.clone()))).unwrap_or_default() };
                let u = self.unit(who).unwrap();
                let entity = if host && key != 0 { self.entity_of(who).unwrap_or(-1) } else { -1 };
                out.outfits.push(net::Outfit { id: me, key, entity, proto: u.prototype.clone(), parts: outfit_parts(u), props, skin, name, towed_by });
                self.net.as_mut().unwrap().sent_outfit.insert(key, (sent, step));
            }
            out.poses.push(p);
        }
        // Катсцена хоста: пока идёт — каждые два шага, иначе раз в полсекунды (что кончилась).
        if host {
            if let Some(script) = self.script.as_ref() {
                let sh = script.shared.borrow();
                let owns = sh.cine.owns_camera();
                // Облёт остова после гибели (`PlayerDead`) и катсцена личного триггера (№282, выезд из Пешта) — свои:
                // гостю не показываются.
                let active = !self.game_over && !sh.cine.personal && (sh.cine.mode == crate::cinematic::Mode::Cinematic || owns);
                if step % if active { 2 } else { 30 } == 0 {
                    let v = sh.cine.view();
                    let cam = sh.cine.cam;
                    let p = &sh.cine.panel;
                    out.cine = Some(net::Cine {
                        step,
                        active,
                        pos: cam.pos.to_array(),
                        rot: cam.rot.to_array(),
                        zoom: if owns { cam.zoom.max(0.01) } else { 0.0 },
                        panel: v.panel,
                        gui_hidden: v.gui_hidden,
                        fade: v.fade,
                        text: v.text.or_else(|| v.scroll_msg.map(|m| m.text)).unwrap_or_default(),
                        msg: p.showing.filter(|_| !p.scroll).unwrap_or(-1),
                        scroll_msg: p.scroll_msg.filter(|_| p.scroll).unwrap_or(-1),
                        scroll_time: p.scroll_time,
                    });
                }
            }
        }
        // Износ своей машины: сменился — сразу, иначе — повтором.
        if step % WEAR_EVERY == 0 {
            if let Some(w) = self.wear_of(me, Who::Player, 0) {
                let h = fnv(&net::Message::Wear(w.clone()).encode());
                let role = self.net.as_mut().unwrap();
                if role.sent_wear.is_none_or(|(sent, at)| sent != h || step.wrapping_sub(at) >= OUTFIT_EVERY) {
                    role.sent_wear = Some((h, step));
                    out.wears.push(w);
                }
            }
        }
        if host && !self.net.as_ref().unwrap().guests.is_empty() && step % 30 == 0 {
            for (i, u) in self.others.iter().enumerate() {
                if !u.remote && !u.gone && (u.boss.is_some() || u.ufo.is_some()) {
                    if let Some(w) = self.wear_of(me, Who::Other(i), i as u32 + 1) { out.wears.push(w); }
                }
            }
        }
        out.damages = std::mem::take(&mut self.net.as_mut().unwrap().outbox);
        out.place = std::mem::take(&mut self.net.as_mut().unwrap().place_out);
        out.forced = std::mem::take(&mut self.net.as_mut().unwrap().place_forced);
        out.turrets = self.net_turrets_out(step);
        out
    }

    /// Урон по машине в сети (из `hurt_unit`): применять ли его здесь. Урон по чужой машине от своего уходит владельцу,
    /// урон по своей от снарядов чужой не идёт — его пришлёт её владелец; тараны каждый считает своей машине сам.
    pub(super) fn net_hurt(&mut self, victim: Who, part: usize, raw: f32, kind: usize, attacker: Option<Who>, agent: Agent, hit: Option<super::HitAt>) -> bool {
        let Some(role) = self.net.as_ref() else { return true };
        if role.applying {
            return true;
        }
        let host = role.host;
        if self.remote(Some(victim)) {
            if matches!(agent, Agent::Ram | Agent::World) {
                return false;
            }
            let by = match attacker {
                Some(Who::Player) => 0,
                Some(Who::Other(i)) if host && !self.remote(attacker) => i as u32 + 1,
                Some(Who::Turret(_)) | None if host => NOBODY,
                _ => return false,
            };
            let Who::Other(slot) = victim else { return false };
            let Some(g) = self.ghosts.iter().find(|g| g.slot == Some(slot) && !g.gone) else { return false };
            let (to, key, me) = (g.id, g.key, role.me);
            // Попадание — в осях машины-жертвы: у владельца она стоит чуть иначе, чем её призрак здесь.
            let inv = self.physics.car_transform(&self.others[slot].car).inverse();
            let decal = hit.and_then(|h| h.3);
            // Владелец ставит дырку своим `BreakModel` по `decal` урона. Машине другого игрока она вернётся с его износом
            // (`WearPart::decals`), а машине ИИ хоста износа по сети нет — ей сразу у стрелка.
            if let Some(h) = hit.filter(|h| h.3.is_some() && kind != super::WATER && key != 0) {
                self.others[slot].stamp_ghost(part, h);
            }
            let hit = hit.map(|(p, d, n, _)| {
                let (p, d, n) = (inv.transform_point3(p), inv.transform_vector3(d), inv.transform_vector3(n));
                [p.x, p.y, p.z, d.x, d.y, d.z, n.x, n.y, n.z]
            });
            let d = net::Damage { epoch: 0, from: me, to, key, by, seq: 0, part: part.min(u16::MAX as usize) as u16, raw, kind: kind.min(255) as u8, agent: agent_code(agent), hit, decal };
            self.net.as_mut().unwrap().outbox.push(d);
            return false;
        }
        if self.remote(attacker) {
            return agent == Agent::Ram;
        }
        // У гостя противники — хоста: свои машины ИИ и турели урона не наносят.
        !(!host && matches!(attacker, Some(Who::Other(_) | Who::Turret(_))))
    }

    /// Окну сведений о цели (`info_status`): у призрака имя и прототип — от владельца, если своих в реестре нет; машина
    /// другого игрока — с его ником.
    pub(super) fn ghost_title(&self, who: Who, name: String, prototype: String) -> (String, String, Option<String>) {
        let Who::Other(slot) = who else { return (name, prototype, None) };
        let Some(g) = self.ghosts.iter().find(|g| g.slot == Some(slot) && !g.gone) else { return (name, prototype, None) };
        let name = if name.is_empty() { g.outfit.as_ref().map_or(name, |o| o.name.clone()) } else { name };
        let prototype = if prototype.is_empty() { self.others[slot].prototype.clone() } else { prototype };
        let nick = (g.key == 0).then(|| if g.nick.is_empty() { g.id.as_str().to_string() } else { g.nick.clone() });
        (name, prototype, nick)
    }

    /// Катсцена хоста идёт (у гостя).
    pub fn net_cine_on(&self) -> bool {
        !self.game_over && self.net.as_ref().and_then(|n| n.cine.as_ref().map(|c| (c, n.now))).is_some_and(|((c, at), now)| c.active && now - at < CINE_FRESH)
    }

    /// Камера катсцены хоста: место и поворот, если катсцена держит камеру.
    pub(super) fn net_cine_cam(&self) -> Option<(Vec3, Quat, f32)> {
        if !self.net_cine_on() {
            return None;
        }
        let role = self.net.as_ref()?;
        let (c, _) = role.cine.as_ref()?;
        if c.zoom <= 0.0 {
            return None;
        }
        if let Some(cam) = role.cine_cam_at(role.now - CINE_DELAY) {
            return Some(cam);
        }
        let q = Quat::from_array(c.rot);
        (q.is_finite() && q.length_squared() > 1e-6).then(|| (Vec3::from_array(c.pos), q.normalize(), c.zoom))
    }

    /// Панель катсцены хоста для интерфейса гостя: сообщение и прокрутка — из своих строк карты по номерам хоста (портрет
    /// говорящего), нет такой строки — текст хоста. Жал пропуск — подсказка, что пропускает хост.
    pub(super) fn net_cine_view(&self) -> Option<crate::cinematic::View> {
        if !self.net_cine_on() {
            return None;
        }
        let role = self.net.as_ref()?;
        let (c, _) = role.cine.as_ref()?;
        let sh = self.script.as_ref().map(|s| s.shared.borrow());
        let msg = |id: i32| sh.as_ref().and_then(|sh| sh.cine.panel.msgs.get(&id).cloned()).filter(|_| id != -1);
        let message = msg(c.msg).map(|m| (c.msg, m));
        let scroll_msg = msg(c.scroll_msg);
        let mut text = message.as_ref().map(|m| m.1.text.clone()).or_else(|| (scroll_msg.is_none() && !c.text.is_empty()).then(|| c.text.clone()));
        if role.skip_asked.is_some_and(|at| role.now - at < SKIP_HINT) && scroll_msg.is_none() {
            let hint = tr("net.skip_host_only");
            text = Some(match text {
                Some(t) if !t.is_empty() => format!("{t}\n\n({hint})"),
                _ => hint.to_string(),
            });
        }
        Some(crate::cinematic::View { panel: c.panel, scroll: scroll_msg.is_some(), text, message, scroll_msg, scroll_time: c.scroll_time, fade: c.fade, gui_hidden: c.gui_hidden, cursor_hidden: true })
    }

    /// Гость нажал пропуск в катсцене хоста: пропускает только хост — подсказка в панели.
    pub(super) fn net_cine_skip_asked(&mut self) -> bool {
        if !self.net_cine_on() {
            return false;
        }
        let n = self.net.as_mut().unwrap();
        n.skip_asked = Some(n.now);
        true
    }

    /// Сеть, мы — гость.
    pub fn net_guest(&self) -> bool {
        self.net.as_ref().is_some_and(|n| !n.host)
    }

    /// Катсцена своя или хоста (у гостя): клавиши, меню и стрельба — как в катсцене.
    pub fn in_cinematic(&self) -> bool {
        self.cinematic_mode() || self.net_cine_on()
    }

    /// Гость: голос сообщения хоста — своему окну (`Panel::voice_events`), когда сообщение сменилось; кончилось — стихнуть.
    fn net_cine_voice(&mut self) {
        let on = self.net_cine_on();
        let Some(role) = self.net.as_mut().filter(|n| !n.host) else { return };
        let msg = if on { role.cine.as_ref().map_or(-1, |c| c.0.msg) } else { -1 };
        if msg == role.voice_msg {
            return;
        }
        let was = std::mem::replace(&mut role.voice_msg, msg);
        if std::env::var("EXM_DEBUG_NET").is_ok() {
            println!("сеть {:.2} с: реплика хоста {msg}", role.now);
        }
        let Some(script) = self.script.as_ref() else { return };
        let mut sh = script.shared.borrow_mut();
        let p = &mut sh.cine.panel;
        if !p.collect_voice {
            return;
        }
        let sound = p.msgs.get(&msg).map(|m| m.sound.trim().to_string()).filter(|s| !s.is_empty());
        if was != -1 {
            p.voice_events.push(None);
        }
        if let Some(sound) = sound {
            p.voice_events.push(Some(sound));
        }
    }

    /// Катсцена хоста прячет машины не-хостов (у хоста — призраки игроков, у гостя — своя машина и призраки других
    /// гостей; машина хоста остаётся): не видны и не сталкиваются. Кончилась — возвращаются; призраки встают на свежую
    /// позу скачком, своя машина считается прыгнувшей — кто оказался внутри другой, проходим, пока не разъедутся.
    /// Въезд хоста в город и облёт его остова — не сюжет: не прячут.
    fn cine_hide_cars(&mut self) {
        let Some(role) = self.net.as_ref() else { return };
        let (host, host_id, was) = (role.host, role.host_id, role.cine_hide);
        let want = if host { self.cinematic_mode() && self.town_ride.is_none() && self.in_town.is_none() && !self.game_over && !self.personal_cine() } else { self.net_cine_on() };
        for g in self.ghosts.iter_mut().filter(|g| g.key == 0 && !g.gone && (host || Some(g.id) != host_id)) {
            let Some(slot) = g.slot else { continue };
            let u = &mut self.others[slot];
            if want && !g.cine_hid && !u.dead {
                g.cine_hid = true;
                if !u.hidden {
                    u.hidden = true;
                    self.physics.disable_car(&u.car);
                }
            } else if !want && g.cine_hid {
                g.cine_hid = false;
                if u.hidden && !u.dead {
                    u.hidden = false;
                    self.physics.enable_car(&u.car);
                    g.placed = false;
                }
            }
        }
        if want == was {
            return;
        }
        self.net.as_mut().unwrap().cine_hide = want;
        if !host && !self.player.dead {
            self.player.hidden = want;
            if want {
                self.physics.disable_car(&self.player.car);
            } else {
                self.physics.enable_car(&self.player.car);
                self.net.as_mut().unwrap().own = None;
            }
        }
        println!("сеть: катсцена хоста — машины игроков {}", if want { "спрятаны" } else { "снова видны" });
    }

    /// Хост: где машины других игроков (призраки ключа 0, и погибшие — гость смотрит на остов). Для дальностей,
    /// которые оригинал меряет от единственного игрока (дистанционная физика, №219).
    pub(super) fn net_player_cars(&self) -> Vec<Vec3> {
        if !self.net.as_ref().is_some_and(|r| r.host) { return Vec::new() }
        self.ghosts.iter().filter(|g| g.key == 0 && g.shown()).filter_map(|g| g.slot)
            .map(|s| self.physics.car_transform(&self.others[s].car).w_axis.truncate()).collect()
    }

    /// Общий туман карты (`MULTYPLAYER-TODO.md`, «Синхронизация мира»): клетка видимости открывается и под машинами
    /// других игроков — каждый у себя по их позам (`UpdateVisibilityMaps` оригинала знает одного игрока; своя машина —
    /// в `Script::update`). Что открыто до входа — у гостя из снимка мира хоста, у хоста — его же.
    fn net_fog(&mut self) {
        let cars: Vec<Vec3> = self.ghosts.iter().filter(|g| g.key == 0 && g.shown()).filter_map(|g| g.slot).filter(|&s| !self.others[s].dead && !self.others[s].hidden).map(|s| self.physics.car_transform(&self.others[s].car).w_axis.truncate()).collect();
        let Some(script) = &self.script else { return };
        let mut sh = script.shared.borrow_mut();
        let sh = &mut *sh;
        for p in cars {
            sh.levels.update_grid(&sh.world.level_name, Some(p));
        }
    }

    /// Гость: погиб хост — машина стоит закреплённой и неуязвимой, пока он не загрузит игру (новый мир придёт
    /// `WorldReset`); ожил без смены мира — снова едет.
    fn net_host_death(&mut self) {
        let Some(role) = self.net.as_ref().filter(|r| !r.host) else { return };
        let Some(host) = role.host_id else { return };
        let dead = self.ghosts.iter().find(|g| g.id == host && g.key == 0 && !g.gone).and_then(|g| g.last()).is_some_and(|p| !p.alive);
        if dead == role.host_dead {
            return;
        }
        self.net.as_mut().unwrap().host_dead = dead;
        self.physics.pin_car(&self.player.car, dead);
        if dead {
            println!("сеть: хост погиб — ждём загрузки");
            self.net_message(tr("net.host_dead").into());
        }
    }

    /// Другие игроки сети на карте `map` (issue #22): ник, место и курс — по последней позе машины каждого игрока (её
    /// шлёт сам владелец, хост только пересылает), продлённой по скорости на возраст позы в часах владельца
    /// (`now + offset - t`, не больше секунды): у каждого игрока своя задержка, и метка не отстаёт на неё.
    pub fn net_map_players(&self, map: &str) -> Vec<(String, Vec3, Vec3)> {
        let Some(role) = self.net.as_ref() else { return Vec::new() };
        self.ghosts
            .iter()
            .filter(|g| g.key == 0 && !g.gone)
            .filter_map(|g| {
                let (t, p) = g.poses.back()?;
                if p.map != map || !p.alive {
                    return None;
                }
                let age = g.offset.map_or(0.0, |o| (role.now + o - t).clamp(0.0, 1.0)) as f32;
                let pos = Vec3::from(p.pos) + Vec3::from(p.vel) * age;
                let forward = glam::Quat::from_array(p.rot).normalize() * Vec3::Z;
                Some((g.nick.clone(), pos, forward))
            })
            .collect()
    }

    /// Гость: своих катсцен нет (их показывает хост) — кроме въезда в город и выезда, на них стоит торговля, облёта
    /// своего остова после гибели и катсцены личного триггера (№282, выезд из Пешта).
    pub(super) fn net_skip_own_cine(&self) -> bool {
        self.net.as_ref().is_some_and(|n| !n.host) && self.town_ride.is_none() && self.in_town.is_none() && !self.game_over && !self.personal_cine()
    }

    /// Идёт катсцена личного триггера (`Cinematic::personal`, №282).
    fn personal_cine(&self) -> bool {
        self.script.as_ref().is_some_and(|s| s.shared.borrow().cine.personal)
    }

    /// Принятый до контрольной точки урон применяется до записи мира, даже пока шаг мира остановлен.
    pub fn apply_net_damage(&mut self, game: &Game, level: &Level) {
        let Some(role) = self.net.as_mut() else { return };
        let host = role.host;
        for d in std::mem::take(&mut role.inbox) {
            if host && d.key & net::ARM_LOAD_KEY != 0 {
                let id = (d.key & !net::ARM_LOAD_KEY) as i32;
                if d.raw.is_finite() && d.raw > 0.0 {
                    if let Some(l) = self.arm_loads.iter().position(|l| l.id == id && !l.gone) {
                        self.hurt_arm_load(game, l, d.raw);
                    }
                }
                continue;
            }
            // Урон гостя по турели (`netturrets.rs`).
            if host && d.key & net::TURRET_KEY != 0 {
                self.net_turret_damage(level, &d);
                continue;
            }
            let victim = match d.key {
                0 => Who::Player,
                net::TRAILER_KEY if !host => match self.own_trailer() {
                    Some(t) => Who::Other(t),
                    None => continue,
                },
                k if host && (k as usize) <= self.others.len() && !self.others[k as usize - 1].remote => Who::Other(k as usize - 1),
                _ => continue,
            };
            let attacker = self.ghosts.iter().find(|g| g.id == d.from && g.key == d.by && !g.gone).and_then(|g| g.slot).map(Who::Other);
            let part = if self.unit(victim).is_some_and(|u| (d.part as usize) < u.parts.len()) { d.part as usize } else { 0 };
            let at = self.unit(victim).map(|u| self.physics.car_transform(&u.car));
            let hit = d.hit.zip(at).map(|(h, m)| (m.transform_point3(Vec3::new(h[0], h[1], h[2])), m.transform_vector3(Vec3::new(h[3], h[4], h[5])), m.transform_vector3(Vec3::new(h[6], h[7], h[8])), d.decal));
            self.net.as_mut().unwrap().applying = true;
            self.hurt_unit(game, level, victim, part, d.raw, d.kind as usize, attacker, agent_of(d.agent), true, hit);
            self.net.as_mut().unwrap().applying = false;
        }
    }

    /// Перед шагом мира: пришедший урон — своим машинам; призраки — к позе на время `now - DELAY` по часам владельца,
    /// орудия — в точку владельца по его спуску; гибель по позе.
    pub fn move_ghosts(&mut self, now: f64, game: &Game, level: &Level) {
        self.net_host_death();
        let Some(role) = self.net.as_mut() else { return };
        role.now = now;
        self.net_pass_wrecks_and_chests();
        self.apply_net_damage(game, level);
        self.link_ghost_trailers();
        self.join_near_host(level);
        let cine_was = self.net.as_ref().unwrap().cine_hide;
        self.cine_hide_cars();
        self.net_cine_voice();
        self.net_fog();
        // Своя машина прыгнула (телепорт скрипта, `--car`, старт после вступления) — призраки рядом становятся проходимы.
        let own = (!self.player.dead).then(|| self.physics.car_transform(&self.player.car).w_axis.truncate());
        // Безопасная расстановка (`netplace.rs`): у хоста — после скачка своей машины и конца сюжетной катсцены, у
        // гостя — присланное место.
        let cine_end = cine_was && !self.net.as_ref().unwrap().cine_hide;
        let jump = match (own, self.net.as_ref().unwrap().own) {
            (Some(p), Some(q)) => p.distance(q),
            _ => 0.0,
        };
        self.net_place_host(level, jump, cine_end);
        self.net_place_guest(level);
        let own = (!self.player.dead).then(|| self.physics.car_transform(&self.player.car).w_axis.truncate());
        let role = self.net.as_mut().unwrap();
        let own_jump = own.is_some_and(|p| role.own.is_none_or(|q| q.distance(p) > JUMP));
        role.own = own;
        for gi in 0..self.ghosts.len() {
            let g = &self.ghosts[gi];
            let (Some(slot), Some(offset), false) = (g.slot, g.offset, g.gone) else { continue };
            let Some(last) = g.last() else { continue };
            let (alive, damage, health, lights, armor) = (last.alive, last.damage, last.health, last.lights, last.armor);
            // Броня машины ИИ — из позы владельца (№216); у машины игрока прочность частей ставит его износ (`apply_wear`).
            let armor = (g.key != 0).then_some(armor);
            // К концу шага, который сейчас будет.
            let display = now + physics::STEP as f64 - DELAY;
            // Пакеты сцепки приходят независимо, но у тягача и прицепа один шаг владельца.
            // Координаты прицепа берём от сцепки, а его поворот — из позы на время тягача.
            let tractor = self.ghost_tractor(g).and_then(|t| {
                let u = &self.others[t.slot?];
                let time = display + t.offset?;
                if u.hidden || u.dead || !t.last()?.alive || self.others[slot].car.towed_by() != Some(u.car.body()) {
                    return None;
                }
                Some((time, sample(&t.poses, time)?, u.tractor_hitch()))
            });
            let t = tractor.as_ref().map_or(display + offset, |(time, _, _)| *time);
            let Some(mut s) = sample(&g.poses, t) else { continue };
            if let Some((_, tractor, on_tractor)) = tractor {
                s.align_hitch(&tractor, on_tractor, self.others[slot].trailer_hitch());
            }
            let placed = g.placed;
            let unit = &mut self.others[slot];
            if unit.gone {
                continue;
            }
            if unit.hidden {
                // Замолчал: спуск отпущен, узлы орудий уходят в покой (пламя и петля звука гаснут), как у остова.
                for g in &mut unit.guns {
                    g.is_firing = false;
                    g.step();
                    g.update_node_action();
                }
                continue;
            }
            if unit.dead {
                // Остов живёт сам (`dead_step`); позы его не двигают.
                continue;
            }
            unit.health = health.min(unit.max_health);
            if let Some(armor) = armor {
                set_armor(unit, armor);
            }
            unit.car.remote = Some(s.steer);
            // Физика двойника следует позе. Тормоз владельца нужен для действий модели и эффектов.
            unit.car.brake = unit.car.self_braking() + f32::from(u8::from(s.braking));
            // Фары владельца (issue #34).
            if unit.headlights() != lights {
                unit.set_headlights(lights);
                println!("сеть: фары призрака {} — {}", g.id, if lights { "включены" } else { "выключены" });
            }
            let at = self.physics.car_transform(&unit.car).w_axis.truncate();
            let jump = !placed || at.distance(s.pos) > JUMP;
            if (now * 60.0) as u64 % 30 == 0 && std::env::var("EXM_DEBUG_NET").is_ok() {
                let (armor, dents) = (unit.durability(), unit.parts.iter().map(|p| p.dents.list.len()).sum::<usize>());
                println!("сеть {now:.2} с: призрак {}:{} в ({:.1} {:.1} {:.1}), поза ({:.1} {:.1} {:.1}), расхождение {:.2} м, скорость {:.1} м/с, здоровье {:.0}, броня {:.0}/{:.0}, вмятин {dents}{}", g.id, g.key, at.x, at.y, at.z, s.pos.x, s.pos.y, s.pos.z, at.distance(s.pos), s.vel.length(), unit.health, armor.0, armor.1, if jump { ", скачок" } else { "" });
            }
            let special = unit.boss.is_some() || unit.ufo.is_some();
            if special {
                self.physics.place_car(unit.car.body(), s.pos, Some(s.rot));
            } else {
                self.physics.drive_remote(&unit.car, s.pos, s.rot, s.vel, s.ang, jump);
            }
            self.ghosts[gi].placed = true;
            let near = own.map(|p| p.distance(s.pos));
            let pass = self.ghosts[gi].pass;
            let want = if (jump || own_jump) && near.is_some_and(|d| d < PASS) { true } else if near.is_none_or(|d| d > PASS + 2.0) { false } else { pass };
            if !special && want != pass {
                self.ghosts[gi].pass = want;
                self.physics.set_car_solid(&self.others[slot].car, !want);
            }
            // Орудия: всегда заряжены (обойму и перезарядку считает владелец), стреляют по его маске.
            let unit = &mut self.others[slot];
            for g in &mut unit.guns {
                g.shells = g.spec.charge_size.max(1);
                g.charging = None;
            }
            unit.net_fire = Some(s.fire);
            let chassis = self.physics.car_transform(&self.others[slot].car);
            self.work_guns(game, level, Who::Other(slot), chassis, s.aim, s.fire != 0, None);
            if !alive {
                if self.others[slot].boss.is_some() {
                    self.boss_die(slot);
                    continue;
                }
                // Гибель владельца (`kill_unit` без ящика и волны: их считает владелец): эффект по виду урона и разлёт.
                let u = &mut self.others[slot];
                u.last_damage = damage as usize;
                let key = ["DestroyEffectPiercing", "DestroyEffectBlast", "DestroyEffectEnergy", "DestroyEffectWater"][u.last_damage.min(super::WATER)];
                let name = game.prototype_attr(&u.prototype, key).unwrap_or("ET_PS_VEH_EXP").trim().to_string();
                let at = self.physics.car_transform(&u.car).w_axis.truncate();
                println!("сеть: призрак {}:{} погиб — {name} в ({:.1} {:.1} {:.1})", self.ghosts[gi].id, self.ghosts[gi].key, at.x, at.y, at.z);
                // Гибель другого игрока — всем (№285); своей гибели сообщения нет — у погибшего меню гибели.
                if self.ghosts[gi].key == 0 {
                    let nick = self.ghosts[gi].nick.clone();
                    self.net_message_important(trf("net.died", &[("nick", &nick)]));
                }
                self.effect(&name, at);
                let mut seed = self.seed;
                let u = &mut self.others[slot];
                u.die(game, &mut self.physics, &mut seed);
                self.seed = seed;
            }
        }
    }

    /// В `sync`: призракам без юнита и со сменившимся снаряжением — собрать машину, ожившим — пересобрать, замолчавшим
    /// — спрятать, ушедшим — освободить место.
    /// Гость появляется недалеко от хоста (`MULTYPLAYER-TODO.md`, «Появление игроков»): по первой позе машины хоста на
    /// этой карте своя машина один раз переставляется на свободное место в 10–40 м от неё (`netplace.rs`: земля не
    /// дальше 3 м по высоте, без воды, крутого склона, построек и чужих машин). Скачок своей машины сам делает призрак
    /// хоста проходимым, пока не разъедутся. В городе, в катсцене и мёртвым — ждёт.
    fn join_near_host(&mut self, level: &Level) {
        let Some(role) = self.net.as_ref() else { return };
        // Свои стартовые скрипты (конец вступления, `--skip-intro`) в первые секунды карты ставят машину на старт — после
        // них, иначе перенос затирается.
        if role.host || role.near_host || self.player.dead || self.in_town.is_some() || self.cinematic_mode() || self.clock < 2.0 {
            return;
        }
        // Хост уже прислал место (`Place`: гость, ещё стоящий в машине хоста, попал в его расстановку) — встаём по нему
        // одним переносом (`net_place_guest`), а не дважды.
        if role.place_in.is_some() {
            self.net.as_mut().unwrap().near_host = true;
            return;
        }
        let Some(host) = role.host_id else { return };
        let Some(p) = self.ghosts.iter().find(|g| g.id == host && g.key == 0 && !g.gone).and_then(|g| g.last()).filter(|p| p.alive) else { return };
        let (at, rot) = place_of(p);
        // Свободное место у хоста (`netplace.rs`): с учётом других машин, построек, воды и склона; со стороны своего слота.
        let own = [self.player.car.body()];
        let m = super::netplace::Mover { size: self.player.size, radius: self.player.radius, except: &own };
        let (spot, yaw) = self.safe_spots(level, at, rot, &[m], self.net_turn())[0];
        println!("сеть: встаю рядом с хостом — ({:.1} {:.1}), хост в ({:.1} {:.1})", spot.x, spot.z, at.x, at.z);
        self.put_player_at(level, spot, yaw);
        self.net.as_mut().unwrap().near_host = true;
    }

    pub(super) fn sync_ghosts(&mut self, game: &Game, renderer: &mut Renderer) {
        let Some(role) = self.net.as_ref() else { return };
        let (now, host) = (role.now, role.host);
        for gi in 0..self.ghosts.len() {
            let g = &self.ghosts[gi];
            let stale = now - g.heard;
            if let Some(slot) = g.slot {
                let u = &self.others[slot];
                let release = g.gone || (stale > FORGET && (u.hidden || u.dead)) || (stale > STALE && u.dead && u.since_death > WRECK_LIFE);
                if release {
                    self.release_ghost(gi);
                    continue;
                }
                if stale > STALE && !u.dead && !u.hidden {
                    self.others[slot].hidden = true;
                    self.physics.disable_car(&self.others[slot].car);
                    continue;
                }
                if stale <= STALE && u.hidden && !u.dead && !self.ghosts[gi].cine_hid {
                    self.others[slot].hidden = false;
                    self.physics.enable_car(&self.others[slot].car);
                    self.ghosts[gi].placed = false;
                }
            }
            let g = &self.ghosts[gi];
            if g.gone || stale > STALE {
                continue;
            }
            let Some(p) = g.last().cloned() else { continue };
            let p = &p;
            // Снаряжение: то, что совпало со свёрткой позы; нет такого — по прототипу, пока не придёт.
            let outfit = g.outfit.as_ref().filter(|o| o.proto == p.proto && net::Outfit::hash(&o.proto, &o.parts, &o.props) == p.outfit);
            let parts = outfit.map(|o| o.parts.clone());
            let props = outfit.map(|o| o.props.clone()).unwrap_or_default();
            let want = (p.proto.clone(), if parts.is_some() { p.outfit } else { 0 });
            // Составные боссы не машины с колёсами: используем их экземпляр из снимка, а не `vehicle::build_with`.
            let special = !host && g.key != 0 && game.prototype_attr(&want.0, "Class").is_some_and(|c| matches!(c, "Boss03" | "Boss04" | "Boss04Station" | "Boss04Drone"));
            if special {
                let entity = outfit.and_then(|o| self.op_id(o.entity));
                let slot = g.slot.or_else(|| entity.and_then(|id| self.entities.iter().position(|e| *e == Some(id))).and_then(|i| i.checked_sub(1)));
                if let Some(slot) = slot.filter(|&s| s < self.others.len()) {
                    let u = &mut self.others[slot];
                    if !u.remote {
                        u.remote = true;
                        u.hidden = false;
                        u.frozen = false;
                        self.physics.enable_car(&u.car);
                    }
                    self.ghosts[gi].slot = Some(slot);
                    self.ghosts[gi].built = Some(want);
                }
                continue;
            }
            let revived = g.slot.is_some_and(|s| self.others[s].dead) && p.alive;
            // Игрок вернулся в строй (возрождение гостя, загрузка хоста) — всем (№285).
            if revived && g.key == 0 {
                let nick = g.nick.clone();
                self.net_message_important(trf("net.revived", &[("nick", &nick)]));
            }
            let g = &self.ghosts[gi];
            let rebuild = g.built.as_ref() != Some(&want) && (g.built.as_ref().is_none_or(|b| b.0 != want.0) || parts.is_some());
            // Скин владельца — призраку (и записи реестра у хоста: `sync_skins` надевает её номер).
            let skin = g.outfit.as_ref().map(|o| o.skin).filter(|&s| s >= 0);
            if let (Some(slot), Some(s), false) = (g.slot, skin, revived || rebuild) {
                if self.ghosts[gi].skin != Some(s) && !self.others[slot].dead {
                    self.others[slot].skin_pending = Some(s);
                    self.ghosts[gi].skin = Some(s);
                    if let (Some(id), Some(script)) = (self.ghosts[gi].entity, self.script.as_ref()) {
                        if let Some(e) = script.shared.borrow_mut().world.get_mut(id) {
                            e.skin = s;
                        }
                    }
                }
            }
            let g = &self.ghosts[gi];
            if !(g.slot.is_none() || revived || rebuild) {
                continue;
            }
            if !p.alive {
                // Остов, которого мы не видели живым, — не собирать; виденного — не пересобирать: у гибели владельца
                // меняется снаряжение (части отлетели, у разнесённой взрывом — все, №224), а гибель призраку даёт
                // `move_ghosts` — пересборка дала бы вторую.
                continue;
            }
            let (pos, rot) = place_of(p);
            let (mut belong, health, steer) = (p.belong, p.health, p.steer);
            // Машина другого игрока у хоста — своя группировка-двойник игрока (#115): отношения к ней личные — ИИ
            // враждует с тем, кого он сам разозлил, её урон портит отношения только ей.
            if host && g.key == 0 {
                belong = self.relations.borrow_mut().alias_of(g.id.as_str(), self.player.belong);
            }
            let mut spec = match vehicle::build_with(game, &want.0, parts.as_deref().unwrap_or(&[])) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("сеть: машина {} ({}:{}) не собралась по прототипу {}: {e:#}", g.nick, g.id, g.key, want.0);
                    self.ghosts[gi].built = Some(want);
                    continue;
                }
            };
            // Аффиксы частей владельца: урон, темп и дальность орудий призрака — как у него.
            super::apply_part_values(game, &mut spec, |slot, id| props.iter().find(|(s, _)| s == slot).and_then(|(_, v)| v.iter().find(|(i, _)| *i == id)).map(|(_, v)| *v));
            let mut unit = Unit::new(game, renderer, &mut self.physics, &spec, pos, rot, belong);
            unit.prototype = want.0.clone();
            unit.remote = true;
            if let Some(s) = skin {
                unit.skin_pending = Some(s);
            }
            unit.car.remote = Some(steer);
            unit.health = crate::cpp::clamp(health, 0.0, unit.max_health);
            let slot = match self.ghosts[gi].slot.or_else(|| self.net.as_mut().unwrap().free.pop()) {
                Some(s) => {
                    release_unit(&mut self.physics, renderer, &self.others[s]);
                    self.others[s] = unit;
                    s
                }
                None => {
                    self.others.push(unit);
                    self.entities.push(None);
                    self.others.len() - 1
                }
            };
            let g = &mut self.ghosts[gi];
            g.slot = Some(slot);
            g.placed = false;
            g.pass = false;
            // Пересобранный — износ заново.
            g.wear_dirty = g.wear.is_some();
            g.skin = skin;
            println!("сеть: призрак {} ({}:{}) — {} в ({:.1} {:.1} {:.1}){}{}", g.nick, g.id, g.key, want.0, pos.x, pos.y, pos.z, if parts.is_some() { ", снаряжение владельца" } else { "" }, if props.is_empty() { String::new() } else { format!(", аффиксы: {props:?}") });
            g.built = Some(want.clone());
            // У хоста машина другого игрока — объект реестра: её видят ИИ (враги нападают и на неё) и скрипты.
            if host && g.key == 0 {
                if let Some(script) = self.script.as_ref() {
                    let mut sh = script.shared.borrow_mut();
                    let id = match g.entity.filter(|&id| sh.world.get(id).is_some_and(|e| e.alive)) {
                        Some(id) => id,
                        None => {
                            let id = sh.world.create(&want.0);
                            sh.world.remote.push(id);
                            id
                        }
                    };
                    if let Some(e) = sh.world.get_mut(id) {
                        e.prototype = want.0.clone();
                        e.belong = belong;
                        if let Some(s) = skin {
                            e.skin = s;
                        }
                        e.pos = pos;
                        e.kind = crate::world::Kind::Vehicle(Some(slot + 1));
                    }
                    g.entity = Some(id);
                    self.entities[slot + 1] = Some(id);
                }
            }
        }
        self.ghosts.retain(|g| !g.gone || g.slot.is_some());
        for g in self.ghosts.iter_mut().filter(|g| g.wear_dirty) {
            let (Some(slot), Some(w)) = (g.slot, g.wear.as_ref()) else { continue };
            if !self.others[slot].dead {
                let unit = &mut self.others[slot];
                let special = unit.boss.is_some() || unit.ufo.is_some();
                if special && unit.parts.iter().filter(|p| !p.slot.is_empty() && p.role != vehicle::Role::Detail).count() <= net::MAX_PARTS {
                    let removed: Vec<usize> = unit.parts.iter().enumerate().filter(|(_, p)| p.attached() && !p.slot.is_empty() && p.role != vehicle::Role::Detail && !w.parts.iter().any(|x| x.slot.eq_ignore_ascii_case(&p.slot))).map(|(i, _)| i).collect();
                    let chassis = self.physics.car_transform(&unit.car);
                    for part in removed { unit.shed(&mut self.physics, part, None, chassis, &mut self.seed); }
                }
                apply_wear(game, renderer, &mut self.others[slot], w, self.deform > 0.0);
            }
            g.wear_dirty = false;
        }
        // Собранный посреди катсцены хоста — сразу спрятан.
        self.cine_hide_cars();
    }

    /// Хост: машина игрока `id` в реестре (объект его призрака), если она сейчас есть.
    pub fn net_guest_car(&self, id: net::NetId) -> Option<i32> {
        self.ghosts.iter().find(|g| g.id == id && g.key == 0 && !g.gone).and_then(|g| g.entity)
    }

    /// Освободить место призрака: юнит спрятан (модели и тело уйдут, когда место займёт другой), объект реестра убран.
    fn release_ghost(&mut self, gi: usize) {
        let g = &mut self.ghosts[gi];
        g.gone = true;
        let Some(slot) = g.slot.take() else { return };
        let u = &mut self.others[slot];
        if u.boss.is_some() || u.ufo.is_some() {
            u.remote = false;
            u.hidden = true;
            u.frozen = true;
            self.physics.disable_car(&u.car);
            return;
        }
        (u.hidden, u.dead, u.gone) = (true, true, true);
        self.physics.disable_car(&u.car);
        if let (Some(id), Some(script)) = (g.entity.take(), self.script.as_ref()) {
            let mut sh = script.shared.borrow_mut();
            sh.world.remove(id);
            sh.world.remote.retain(|&r| r != id);
        }
        self.entities[slot + 1] = None;
        if let Some(n) = self.net.as_mut() {
            n.free.push(slot);
        }
    }

    /// Уход с карты: машины других игроков — прочь из реестра (покинутая карта их не хранит).
    pub(super) fn forget_remote(&mut self) {
        let Some(script) = self.script.as_ref() else { return };
        let mut sh = script.shared.borrow_mut();
        for id in std::mem::take(&mut sh.world.remote) {
            sh.world.remove(id);
        }
    }
}

/// Поза на время владельца.
struct Sample {
    pos: Vec3,
    rot: Quat,
    vel: Vec3,
    ang: Vec3,
    steer: f32,
    braking: bool,
    fire: u16,
    aim: Option<Vec3>,
}

impl Sample {
    fn align_hitch(&mut self, tractor: &Self, on_tractor: Vec3, on_trailer: Vec3) {
        let rear = tractor.rot * on_tractor;
        let front = self.rot * on_trailer;
        self.pos = tractor.pos + rear - front;
        self.vel = tractor.vel + tractor.ang.cross(rear) - self.ang.cross(front);
    }
}

/// Поза на время владельца `t`: между двумя принятыми — по прямой и сферически, после последней — по её скорости
/// не дальше `EXTRAPOLATE`, до первой — первая. Спуск и прицел — ближайшей позы не позже `t`.
fn sample(poses: &VecDeque<(f64, net::Pose)>, t: f64) -> Option<Sample> {
    let of = |p: &net::Pose, pos: Vec3, rot: Quat| Sample { pos, rot, vel: Vec3::from_array(p.vel), ang: Vec3::from_array(p.ang), steer: p.steer, braking: p.braking, fire: p.fire, aim: p.aim.map(Vec3::from_array) };
    let (first_t, first) = poses.front()?;
    if t <= *first_t {
        let (pos, rot) = place_of(first);
        return Some(of(first, pos, rot));
    }
    for (a, b) in poses.iter().zip(poses.iter().skip(1)) {
        if t <= b.0 {
            let k = ((t - a.0) / (b.0 - a.0).max(1e-6)) as f32;
            let (pa, ra) = place_of(&a.1);
            let (pb, rb) = place_of(&b.1);
            let mut s = of(&a.1, pa.lerp(pb, k), ra.slerp(rb, k));
            s.vel = Vec3::from_array(a.1.vel).lerp(Vec3::from_array(b.1.vel), k);
            s.ang = Vec3::from_array(a.1.ang).lerp(Vec3::from_array(b.1.ang), k);
            s.steer = a.1.steer + (b.1.steer - a.1.steer) * k;
            if let (Some(x), Some(y)) = (a.1.aim, b.1.aim) {
                s.aim = Some(Vec3::from_array(x).lerp(Vec3::from_array(y), k));
            }
            return Some(s);
        }
    }
    let (last_t, last) = poses.back()?;
    let (pos, rot) = place_of(last);
    let ahead = (t - last_t).min(EXTRAPOLATE) as f32;
    let mut s = of(last, pos + Vec3::from_array(last.vel) * ahead, rot);
    // Позы перестали приходить — спуск не держать.
    if t - last_t > EXTRAPOLATE {
        s.fire = 0;
    }
    Some(s)
}

#[cfg(test)]
mod cine_tests {
    use super::*;

    #[test]
    fn ghost_trailer_matches_the_tractor_at_the_pivot() {
        let pose = |pos, rot, vel, ang| Sample { pos, rot, vel, ang, steer: 0.0, braking: false, fire: 0, aim: None };
        let tractor = pose(Vec3::new(40.0, 2.0, 50.0), Quat::from_rotation_y(1.0), Vec3::Z * 12.0, Vec3::Y * 0.5);
        let mut trailer = pose(Vec3::ZERO, Quat::from_rotation_y(0.6), Vec3::ZERO, Vec3::Y * 0.3);
        let rot = trailer.rot;
        let rear = Vec3::new(0.0, 0.4, -3.0);
        let front = Vec3::Z * 3.3;
        trailer.align_hitch(&tractor, rear, front);
        assert_eq!(trailer.rot, rot);
        assert!((trailer.pos + trailer.rot * front).abs_diff_eq(tractor.pos + tractor.rot * rear, 1e-5));
        assert!((trailer.vel + trailer.ang.cross(trailer.rot * front)).abs_diff_eq(tractor.vel + tractor.ang.cross(tractor.rot * rear), 1e-5));
    }

    /// №289: камера катсцены хоста у гостя — между позами плавно, по времени хоста, несмотря на неровный приход
    /// пакетов; склейка кадров — скачком.
    #[test]
    fn guest_cine_camera_is_smooth_and_cuts_stay_cuts() {
        let mut r = NetRole::new(false, net::NetId::parse("GST1").unwrap());
        let step = crate::physics::STEP as f64;
        let cine = |s: u32, x: f32| net::Cine { step: s, active: true, pos: [x, 10.0, 0.0], rot: Quat::from_rotation_y(x * 0.01).to_array(), zoom: 1.0, ..Default::default() };
        // Шаги хоста 0, 2, 4, 6 — камера едет по 1 м за пакет; приходят с дрожью 0–30 мс.
        let arrive = [0.05, 0.11, 0.116, 0.18];
        for (i, &at) in arrive.iter().enumerate() {
            r.cine_in(&cine(i as u32 * 2, i as f32), at);
        }
        // Посередине между позами 1 и 2 по времени хоста — посередине по месту.
        let offset = r.cine_offset.unwrap();
        let (pos, _, zoom) = r.cine_cam_at(3.0 * step + offset).unwrap();
        assert!((pos.x - 1.5).abs() < 1e-3 && zoom == 1.0, "{pos}");
        // Сдвиг — наименьшая задержка (третий пакет: 0,116 − 4 шага ≈ 0,049), а не последняя; больше он растёт медленно.
        assert!(offset > 0.049 && offset < 0.0505, "{offset}");
        // Склейка: камера прыгнула на 500 м — до новой позы держится старая, без пролёта через полкарты.
        r.cine_in(&cine(8, 500.0), 0.2);
        let (pos, _, _) = r.cine_cam_at(7.9 * step + offset).unwrap();
        assert_eq!(pos.x, 3.0);
        let (pos, _, _) = r.cine_cam_at(8.0 * step + offset + 0.001).unwrap();
        assert_eq!(pos.x, 500.0);
    }
}
