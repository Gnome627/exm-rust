//! Катсцены (`m3d::Cinematic` оригинала, `lib/engine/cinematic.cpp`): пути камеры из
//! `camera_paths.xml` карты, очередь роликов, полёт камеры по сплайну, облёт вокруг цели. Ход
//! катсцены — затемнения на входе и выходе, конец, пропуск — как `CMiracle3d::HandleCinematic`,
//! `CinematicFade`, `CinematicInterrupt`, `CinematicInit`, `OnChangeMode`, `OnSkipCinematic`
//! (`view32.cpp`); панель катсцены с полосами кадра и сообщениями — логика `CinemaPanel`,
//! затемнение — прозрачность `CinemaFadePanel` (окна рисует `ui::hud`).
//!
//! Повороты камеры в путях — кватернионы позы камеры оригинала: это поворот вида (мир → камера),
//! поэтому взгляд — `сопряжённый(q) * Z`, верх — `сопряжённый(q) * Y` (в `RenderDebugInfo`
//! направление — третий столбец матрицы). Повороты объектов — обычные (`q * Z` — нос). Числа
//! кватернионов хранятся как в данных, произведение — гамильтоново, как `Quaternion::operator*`.

use crate::formats::xml;
use glam::{Mat3, Quat, Vec3};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Точка пути камеры (`CameraPathState`).
#[derive(Clone, Copy, Debug)]
pub struct PathState {
    pub point: Vec3,
    pub rot: Quat,
    pub zoom: f32,
    pub speed: f32,
    pub fly_time: f32,
}

impl Default for PathState {
    fn default() -> Self {
        PathState { point: Vec3::ZERO, rot: Quat::IDENTITY, zoom: 1.0, speed: 1.0, fly_time: 0.0 }
    }
}

/// Путь камеры (`CameraPath`): точки с повторёнными первой и последней (`_Fix`), длина и время.
#[derive(Clone, Debug)]
pub struct CameraPath {
    pub states: Vec<PathState>,
    pub full_length: f32,
    pub full_time: f32,
}

impl Default for CameraPath {
    fn default() -> Self {
        CameraPath { states: Vec::new(), full_length: 0.0, full_time: 1.0 }
    }
}

impl CameraPath {
    /// `SaveToXmlRuntime`: полное время и длина, точки без повторённых концов.
    pub fn save_xml(&self, node: &mut xml::Element) {
        node.set("FullTime", format!("{:.3}", self.full_time)).set("FullLength", format!("{:.3}", self.full_length));
        for s in self.states.iter().skip(1).take(self.states.len().saturating_sub(2)) {
            node.add(xml::Element::new("Point"))
                .set("coord", format!("{:.3} {:.3} {:.3}", s.point.x, s.point.y, s.point.z))
                .set("rotation", format!("{:.3} {:.3} {:.3} {:.3}", s.rot.x, s.rot.y, s.rot.z, s.rot.w))
                .set("zoom", format!("{:.3}", s.zoom))
                .set("speed", format!("{:.3}", s.speed))
                .set("flyTime", format!("{:.3}", s.fly_time));
        }
    }

    /// `LoadFromXmlRuntime`: точки `coord`, `rotation`, `zoom`, `speed`, `flyTime` (полное время не читается).
    pub fn read(el: &xml::Element) -> Self {
        let mut p = CameraPath::default();
        for pt in el.children_named("Point") {
            let mut s = PathState::default();
            if let Some(v) = pt.attr_floats("coord").filter(|v| v.len() >= 3) {
                s.point = Vec3::new(v[0], v[1], v[2]);
            }
            if let Some(v) = pt.attr_floats("rotation").filter(|v| v.len() >= 4) {
                s.rot = Quat::from_xyzw(v[0], v[1], v[2], v[3]);
            }
            s.zoom = pt.attr_f32("zoom").unwrap_or(s.zoom);
            s.speed = pt.attr_f32("speed").unwrap_or(s.speed);
            s.fly_time = pt.attr_f32("flyTime").unwrap_or(s.fly_time);
            p.states.push(s);
        }
        p.fix();
        p
    }

    /// Путь из точек (`SetCameraStates`): только `_Fix`, времена не пересчитываются.
    pub fn from_states(states: Vec<PathState>) -> Self {
        let mut p = CameraPath { states, ..Default::default() };
        p.fix();
        p
    }

    /// `_Fix`: первая и последняя точки повторяются (последняя — ещё раз, если точек меньше
    /// четырёх), чтобы сплайн проходил через концы; повороты — в одно полушарие с прежним.
    fn fix(&mut self) {
        if let (Some(&first), Some(_)) = (self.states.first(), self.states.last()) {
            self.states.insert(0, first);
            let last = *self.states.last().unwrap();
            self.states.push(last);
            if self.states.len() < 4 {
                self.states.push(last);
            }
        }
        for i in 1..self.states.len() {
            let prev = self.states[i - 1].rot;
            let cur = &mut self.states[i].rot;
            if prev.dot(*cur) < 0.0 {
                *cur = -*cur;
            }
        }
    }

    /// `insert`: точка на место `at` среди своих (повторённые концы снимаются и ставятся заново, `_DeFix`/`_Fix`).
    pub fn insert(&mut self, at: usize, state: PathState) {
        if !self.states.is_empty() {
            self.states.remove(0);
        }
        self.states.pop();
        if at <= self.states.len() {
            self.states.insert(at, state);
        } else {
            println!("Error: invalid point number");
        }
        self.fix();
    }

    /// `CalcFullLength`: длина сплайна от точки `point_num`.
    pub fn calc_full_length(&mut self, point_num: usize) {
        self.full_length = (point_num.max(1)..self.states.len()).map(|i| self.segment_length(i - 1, i)).sum();
    }

    /// `_CalcSplineSegmentLength`: длина отрезка Catmull-Rom прямыми шагами около 1/100.
    fn segment_length(&self, a: usize, b: usize) -> f32 {
        let (p1, p2) = (self.states[a].point, self.states[b].point);
        let chord = (p1 - p2).length();
        if chord < 0.001 {
            return 0.0;
        }
        let (Some(p0), Some(p3)) = (a.checked_sub(1).map(|i| self.states[i].point), self.states.get(b + 1).map(|s| s.point)) else { return chord };
        let step = (1.0 - 1.0 / chord).abs() * 0.009_999_999_8;
        // Хорда ровно в 1 м дала бы шаг 0 и бесконечный цикл; так не бывает, но ограничим.
        let steps = if step > 1e-6 { ((1.0 / step) as i64).min(1_000_000) } else { 1_000_000 };
        let (mut prev, mut length, mut t) = (p1, 0.0f32, 0.0f32);
        for _ in 0..steps {
            let point = catmull_rom(t, p0, p1, p2, p3);
            length += (prev - point).length();
            prev = point;
            t += step;
        }
        length + (prev - p2).length()
    }

    /// `CalcFlyTimes`: первые `point_num` точек — в 0, внутренние — поровну до полного времени,
    /// потом каждый шаг растягивается по средней скорости отрезков к скорости двух его точек.
    pub fn calc_fly_times(&mut self, point_num: usize) {
        let point_num = point_num.max(1);
        self.calc_full_length(point_num);
        let size = self.states.len();
        for s in self.states.iter_mut().take(point_num) {
            s.fly_time = 0.0;
        }
        if size >= 2 {
            let denom = size as i64 - point_num as i64 - 2;
            for (step, i) in (point_num..size - 2).enumerate() {
                // `(unsigned)(size - pointNum - 2)`: у короткого пути знаменатель огромный — время 0.
                let d = if denom > 0 { denom as f64 } else { (denom as u32) as f64 };
                self.states[i].fly_time = (step as f64 * self.full_time as f64 / d) as f32;
            }
        }
        if size >= 1 {
            self.states[size - 1].fly_time = self.full_time;
        }
        if size >= 2 {
            self.states[size - 2].fly_time = self.full_time;
        }
        if size < 4 {
            return;
        }
        let mut sum = 0.0f32;
        for i in 1..size - 2 {
            sum += (self.states[i + 1].speed + self.states[i].speed) * 0.5;
        }
        let average = sum as f64 / (size - 3) as f64;
        let mut previous = self.states[1].fly_time;
        for i in 2..size - 2 {
            let current = self.states[i].fly_time;
            self.states[i].fly_time = ((current - previous) as f64 * average) as f32 / (self.states[i].speed + self.states[i - 1].speed) * 2.0 + self.states[i - 1].fly_time;
            previous = current;
        }
    }

    /// `GetCameraForTime`: место, поворот и увеличение камеры в момент `t`. После конца — последняя
    /// точка; иначе отрезок с точкой по обе стороны, сплайн Catmull-Rom со временем, сглаженным по
    /// скоростям двух его точек, поворот — SQUAD (`CubicInterpolation`).
    pub fn camera_for_time(&self, t: f32, zoom: f32) -> Option<(Vec3, Quat, f32)> {
        let s = &self.states;
        if s.len() < 4 {
            return s.last().map(|l| (l.point, l.rot, l.zoom));
        }
        let mut seg = 1usize;
        while seg < s.len() && t > s[seg].fly_time {
            seg += 1;
        }
        if seg == s.len() {
            let l = s[s.len() - 1];
            return Some((l.point, l.rot, l.zoom));
        }
        if seg > 1 {
            seg -= 1;
        }
        while seg > 0 && seg + 2 >= s.len() {
            seg -= 1;
        }
        if seg == 0 {
            return Some((s[0].point, s[0].rot, zoom));
        }
        let (p0, p1, p2, p3) = (s[seg - 1], s[seg], s[seg + 1], s[seg + 2]);
        let span = p2.fly_time - p1.fly_time;
        let k = if span != 0.0 { (t - p1.fly_time) / span } else { 0.0 };
        let sp = ((p2.speed - p1.speed) * k + p1.speed * 2.0) * k / (p1.speed + p2.speed);
        let (pos, zoom) = if (p1.point - p2.point).length() <= 0.001 {
            (p1.point, p1.zoom)
        } else {
            (catmull_rom(sp, p0.point, p1.point, p2.point, p3.point), catmull_rom_f(sp, p0.zoom, p1.zoom, p2.zoom, p3.zoom))
        };
        Some((pos, cubic(sp, p0.rot, p1.rot, p2.rot, p3.rot), zoom))
    }
}

/// `CatmullRomSubdivide` (как в оригинале — веса без нормировки по t вне [0, 1]).
fn catmull_rom(t: f32, p1: Vec3, p2: Vec3, p3: Vec3, p4: Vec3) -> Vec3 {
    (p3 * (((4.0 - t * 3.0) * t + 1.0) * t) + p2 * (t * t * t * 3.0 - t * t * 5.0 + 2.0) + p1 * ((2.0 - t) * t * t - t) + p4 * (t * t * t - t * t)) * 0.5
}

fn catmull_rom_f(t: f32, p1: f32, p2: f32, p3: f32, p4: f32) -> f32 {
    (p3 * (((4.0 - t * 3.0) * t + 1.0) * t) + p2 * (t * t * t * 3.0 - t * t * 5.0 + 2.0) + p1 * ((2.0 - t) * t * t - t) + p4 * (t * t * t - t * t)) * 0.5
}

/// Гамильтоново произведение без нормировки (`Quaternion::operator*`).
fn mul(a: Quat, b: Quat) -> Quat {
    Quat::from_xyzw(
        a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
        a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
        a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
        a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
    )
}

/// `getInversed`: сопряжённый, нормированный; нулевой — единичный.
fn inverse(q: Quat) -> Quat {
    let c = Quat::from_xyzw(-q.x, -q.y, -q.z, q.w);
    let len = c.length_squared();
    if len <= 0.0 {
        return Quat::IDENTITY;
    }
    let inv = 1.0 / len.sqrt();
    Quat::from_xyzw(c.x * inv, c.y * inv, c.z * inv, c.w * inv)
}

fn scale(q: Quat, k: f32) -> Quat {
    Quat::from_xyzw(q.x * k, q.y * k, q.z * k, q.w * k)
}

/// `Exp` чистого кватерниона.
fn exp(q: Quat) -> Quat {
    let angle = (q.x * q.x + q.y * q.y + q.z * q.z).sqrt();
    let s = angle.sin();
    let k = if s.abs() > 1e-5 { s / angle } else { 1.0 };
    Quat::from_xyzw(q.x * k, q.y * k, q.z * k, angle.cos())
}

/// `Ln` единичного кватерниона.
fn ln(q: Quat) -> Quat {
    let (mut angle, mut s) = (0.0f32, 0.0f32);
    if q.w.abs() < 1.0 {
        angle = q.w.acos();
        s = angle.sin();
    }
    let k = if q.w.abs() < 1.0 && s > 1e-5 { angle / s } else { 1.0 };
    Quat::from_xyzw(q.x * k, q.y * k, q.z * k, 0.0)
}

/// `SLerp`: почти параллельные и противоположные — прямой смесью с нормировкой.
fn slerp(a: Quat, b: Quat, t: f32) -> Quat {
    let cos = a.w * b.w + a.z * b.z + a.y * b.y + a.x * b.x;
    if (cos + 1.0).abs() <= 0.06 || (cos - 1.0).abs() <= 0.06 {
        let ka = if cos <= 0.0 { t - 1.0 } else { 1.0 - t };
        let r = Quat::from_xyzw(b.x * t + a.x * ka, b.y * t + a.y * ka, b.z * t + a.z * ka, b.w * t + a.w * ka);
        let len = r.length_squared();
        if len <= 0.0 {
            return Quat::IDENTITY;
        }
        return scale(r, 1.0 / len.sqrt());
    }
    let theta = cos.acos();
    let inv = 1.0 / (1.0 - cos * cos).sqrt();
    let (ka, kb) = (((1.0 - t) * theta).sin() * inv, (theta * t).sin() * inv);
    Quat::from_xyzw(a.x * ka + b.x * kb, a.y * ka + b.y * kb, a.z * ka + b.z * kb, a.w * ka + b.w * kb)
}

/// `SLerpAcc`: по короткой дуге.
pub fn slerp_acc(a: Quat, b: Quat, t: f32) -> Quat {
    if a.dot(b) < 0.0 { slerp(a, -b, t) } else { slerp(a, b, t) }
}

/// `getTangent`: опорная точка SQUAD.
fn tangent(prev: Quat, cur: Quat, next: Quat) -> Quat {
    let inv = inverse(cur);
    let (ln_next, ln_prev) = (ln(mul(inv, next)), ln(mul(inv, prev)));
    let e = Quat::from_xyzw((ln_prev.x + ln_next.x) * -0.25, (ln_prev.y + ln_next.y) * -0.25, (ln_prev.z + ln_next.z) * -0.25, (ln_prev.w + ln_next.w) * -0.25);
    mul(cur, exp(e))
}

/// `CubicInterpolation`: SQUAD между `q2` и `q3`.
fn cubic(t: f32, q1: Quat, q2: Quat, q3: Quat, q4: Quat) -> Quat {
    let (out_t, in_t) = (tangent(q2, q3, q4), tangent(q1, q2, q3));
    slerp_acc(slerp_acc(q2, q3, t), slerp_acc(in_t, out_t, t), (1.0 - t) * t * 2.0)
}

/// Поворот вида по направлению взгляда и верху (`lookAtLH` → `getYPR` → кватернион).
pub fn view_rotation(forward: Vec3, up: Vec3) -> Quat {
    let f = forward.normalize_or_zero();
    if f == Vec3::ZERO {
        return Quat::IDENTITY;
    }
    let right = up.cross(f).normalize_or_zero();
    let right = if right == Vec3::ZERO { Vec3::Y.cross(f).normalize_or(Vec3::X) } else { right };
    let up = f.cross(right);
    Quat::from_mat3(&Mat3::from_cols(right, up, f)).conjugate()
}

/// Взгляд и верх по повороту вида.
pub fn view_dirs(view: Quat) -> (Vec3, Vec3) {
    let r = view.normalize().conjugate();
    (r * Vec3::Z, r * Vec3::Y)
}

/// Вид камеры на цель с верхом по Y (`CCamera::lookAt`).
fn look_at(from: Vec3, to: Vec3, current: Quat) -> Quat {
    let d = to - from;
    if d.length_squared() < 1e-8 {
        return current;
    }
    view_rotation(d, Vec3::Y)
}

/// Как играет ролик (`CinematicType`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Off,
    PlayPath,
    FlyAround,
}

/// Ход катсцены (`CinematicState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    EnterFadeOut,
    EnterFadeIn,
    Playing,
    ExitFadeOut,
    ExitFadeIn,
    NotInited,
}

/// Режим игры (`m_curGameMode`): игра или катсцена (`GS_GAME`, `GS_CINEMATIC`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Game,
    Cinematic,
}

/// Ролик очереди (`CinematicItem`). Флаги: 1 — затемнение на входе, 2 — на выходе, 4 — без
/// панели катсцены (полос и сообщений).
#[derive(Clone, Debug)]
pub struct Item {
    pub flags: i32,
    pub look_to: bool,
    pub look_at_id: i32,
    pub look_at_point: Vec3,
    pub base_id: i32,
    pub relative_rotations: bool,
    pub relative_points: bool,
    pub kind: Kind,
    pub wait_when_stop: bool,
    pub path: CameraPath,
    pub path_name: String,
    final_phi: f32,
    final_theta: f32,
    final_radius: f32,
    start_phi: f32,
    start_theta: f32,
    start_radius: f32,
    pub lerp_from_previous: bool,
}

impl Default for Item {
    fn default() -> Self {
        Item {
            flags: 0,
            look_to: false,
            look_at_id: -1,
            look_at_point: Vec3::ZERO,
            base_id: -1,
            relative_rotations: false,
            relative_points: false,
            kind: Kind::Off,
            wait_when_stop: false,
            path: CameraPath::default(),
            path_name: String::new(),
            final_phi: 0.0,
            final_theta: 0.0,
            final_radius: 0.0,
            start_phi: 0.0,
            start_theta: 0.0,
            start_radius: 0.0,
            lerp_from_previous: false,
        }
    }
}

/// Событие катсцены для объектов и триггеров (их получает игрок, `PostPlayerEvent`).
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// `GE_CINEMATIC_ENTER_FADE_IN`: затемнение на входе кончилось, ролик проявляется.
    EnterFadeIn,
    /// `GE_IN_CINEMATIC`: ролик идёт (каждый ход катсцены).
    In,
    /// `GE_END_CINEMATIC`, `GE_SKIP_CINEMATIC`.
    End,
    Skip,
    /// `GE_START_CINEMATIC_FLY`: начинается следующий ролик очереди с этим путём.
    StartFly(String),
    /// `GE_START_CINEMATIC_MSG`: панель показала сообщение.
    StartMsg(i32),
}

impl Event {
    pub fn name(&self) -> &'static str {
        match self {
            Event::EnterFadeIn => "GE_CINEMATIC_ENTER_FADE_IN",
            Event::In => "GE_IN_CINEMATIC",
            Event::End => "GE_END_CINEMATIC",
            Event::Skip => "GE_SKIP_CINEMATIC",
            Event::StartFly(_) => "GE_START_CINEMATIC_FLY",
            Event::StartMsg(_) => "GE_START_CINEMATIC_MSG",
        }
    }
}

/// Камера, которую ведёт катсцена (`m_curCamera`): место, поворот вида, увеличение.
#[derive(Clone, Copy, Debug)]
pub struct Cam {
    pub pos: Vec3,
    pub rot: Quat,
    pub zoom: f32,
}

impl Default for Cam {
    fn default() -> Self {
        Cam { pos: Vec3::ZERO, rot: Quat::IDENTITY, zoom: 1.0 }
    }
}

/// Сообщение панели катсцены (`MsgInfo` из строк карты и `ui_pathToStrings`): текст, голос (`sound`), портрет.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct Msg {
    pub text: String,
    /// `msgType="SCROLL"`: прокручиваемый текст с картинками вместо полос и портрета.
    pub scroll: bool,
    pub image: String,
    pub up_overlay: String,
    pub down_overlay: String,
    /// Сколько секунд держится (`time`, -1 — 10).
    pub time: i32,
    pub sound: String,
    pub model: String,
    pub slot: i32,
    /// Скин и конфигурация модели портрета, ставить ли её по габаритам (`modelSkin`, `modelCfg`, `modelAutosized`).
    pub skin: usize,
    pub cfg: usize,
    pub autosized: bool,
    pub font_size: f32,
    pub scroll_speed: f32,
    /// Кнопки окна сообщения (`numButtons` → `m_mbFlags`): 1 — «ОК», 2 — «Да» и «Нет», 3 — с «Отменой».
    pub buttons: u32,
}

/// Панель катсцены (`CinemaPanel`): очередь сообщений с задержками, показываемое сообщение.
/// Часы — свои (`GetCurTime`), идут, пока панель на экране (`OnPaint`).
#[derive(Default)]
pub struct Panel {
    pub msgs: HashMap<i32, Msg>,
    queue: VecDeque<(i32, f32)>,
    /// Показывается ли сообщение и какое; вид панели — прокрутка или обычная.
    pub showing: Option<i32>,
    pub scroll: bool,
    /// Текст прокрутки поставлен (`SetupTextScroll`) и сколько секунд он едет.
    pub scroll_msg: Option<i32>,
    pub scroll_time: f32,
    min_time: u32,
    start_ms: f64,
    end_ms: f64,
    skip: bool,
    /// Часы панели, мс (`GetCurTime` — настоящее время, без округления кадра).
    pub now_ms: f64,
    /// Голос сообщения (`SetupSound`, `StopSound`): просьбы окну — `Some(файл)` играть, `None` — стихнуть; копятся, только
    /// когда их забирают (`collect_voice`). Окно отвечает, звучит ли голос: сообщение держится, пока он звучит.
    pub voice_events: Vec<Option<String>>,
    pub collect_voice: bool,
    pub voice_playing: bool,
}

impl Panel {
    /// Сообщения: строки карты (`DLGSTRINGS`, `strings.xml`) поверх общих (`ui_pathToStrings`).
    pub fn load(files: &[PathBuf]) -> Panel {
        let mut p = Panel { min_time: 10, ..Default::default() };
        for f in files {
            let Ok(doc) = xml::load(f) else { continue };
            for s in doc.children_named("string") {
                let Some(id) = s.attr("id").and_then(|v| v.trim().parse::<i32>().ok()).filter(|&id| id != -1) else { continue };
                let a = |k: &str| s.attr(k).unwrap_or("").to_string();
                p.msgs.insert(
                    id,
                    Msg {
                        text: a("value"),
                        scroll: s.attr("msgType").is_some_and(|t| t.trim().eq_ignore_ascii_case("SCROLL")),
                        image: a("image"),
                        up_overlay: a("upOverlay"),
                        down_overlay: a("downOverlay"),
                        time: s.attr("time").and_then(|v| v.trim().parse().ok()).unwrap_or(-1),
                        sound: a("sound"),
                        model: a("modelName"),
                        slot: s.attr("modelSlot").and_then(|v| v.trim().parse().ok()).unwrap_or(0),
                        skin: s.attr("modelSkin").and_then(|v| v.trim().parse().ok()).unwrap_or(0),
                        cfg: s.attr("modelCfg").and_then(|v| v.trim().parse().ok()).unwrap_or(0),
                        autosized: s.attr("modelAutosized").is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")),
                        font_size: s.attr_f32("fontSize").unwrap_or(-1.0),
                        scroll_speed: s.attr_f32("scrollSpeed").unwrap_or(2.0),
                        buttons: match s.attr("numButtons").and_then(|v| v.trim().parse::<i32>().ok()) {
                            Some(n @ 1..=3) => n as u32,
                            _ => 1,
                        },
                    },
                );
            }
        }
        p
    }

    /// `AddMessage`: задержка не меньше 0 — после конца прежнего сообщения.
    pub fn add(&mut self, id: i32, delay: f32) {
        self.queue.push_back((id, delay.max(0.0)));
    }

    pub fn clear_messages(&mut self) {
        self.queue.clear();
    }

    /// `HasMsg`.
    pub fn has_msg(&self) -> bool {
        !self.queue.is_empty() || self.showing.is_some()
    }

    /// `Clear`: сообщение убирается (у обычной панели — текст и портрет).
    pub fn clear(&mut self) {
        if self.showing.is_some() && self.collect_voice {
            self.voice_events.push(None);
        }
        self.voice_playing = false;
        self.showing = None;
        self.end_ms = self.now_ms;
    }

    /// `OnHide`: очередь пуста, панель — обычная.
    fn on_hide(&mut self) {
        self.queue.clear();
        self.scroll = false;
        self.scroll_msg = None;
        self.clear();
    }

    /// `SkipMessage` (пробел в катсцене, при отпускании).
    pub fn skip_message(&mut self) {
        self.skip = true;
    }

    /// `_SetMsg`: вид панели по сообщению, время, текст.
    fn set_msg(&mut self, id: i32, events: &mut Vec<Event>) {
        let msg = self.msgs.get(&id).cloned();
        self.scroll = msg.as_ref().is_some_and(|m| m.scroll);
        self.clear();
        let Some(msg) = msg else { return };
        // `SetupTime`, `SetupSound`: не меньше своего времени и пока звучит голос.
        self.min_time = if msg.time == -1 { 10 } else { msg.time.max(0) as u32 };
        if !msg.sound.trim().is_empty() && self.collect_voice {
            self.voice_events.push(Some(msg.sound.trim().to_string()));
            self.voice_playing = true;
        }
        self.start_ms = self.now_ms;
        self.showing = Some(id);
        if self.scroll {
            self.scroll_msg = Some(id);
            self.scroll_time = 0.0;
        } else {
            self.scroll_msg = None;
        }
        events.push(Event::StartMsg(id));
    }
}

/// Катсцена (`m3d::Cinematic`) вместе с её ходом в приложении (`CMiracle3d`).
pub struct Cinematic {
    play_time: i32,
    fade_start: i32,
    pub state: State,
    skipped: bool,
    skipped_in_enter_fade_out: bool,
    /// `cinematicFadePeriod`, секунды; пружина камеры (`cinematic_spring_coeff`).
    pub fade_period: f32,
    pub spring: f32,
    items: VecDeque<Item>,
    pub cur: Item,
    folder: PathBuf,
    cur_time: f32,
    debug: bool,
    debug_point: i32,
    paths: HashMap<String, CameraPath>,
    consecutive: u32,
    /// Режим игры, идёт ли катсцена на сервере (`m_InCinematic`: игровое время стоит).
    pub mode: Mode,
    pub in_cinematic: bool,
    /// Сеть: катсцену начал личный триггер (`netpersonal`, №282) — она своя: хост её гостям не шлёт, гость не глушит.
    /// Сбрасывается с режимом игры.
    pub personal: bool,
    /// Камера катсцены и ведёт ли её катсцена сейчас.
    pub cam: Cam,
    /// Интерфейс показан (`InterfaceManager::Show`), просьба закрыть модальные окна, панель
    /// катсцены (окно 18) и затемнение (окно 19) на экране.
    pub gui_shown: bool,
    pub close_modals: bool,
    /// Курсор игры — он же прицел (`SetCursorShow`): гаснет сразу в `CinematicInit`, до затемнения, и
    /// возвращается только в конце `CINEMATIC_EXIT_FADE_IN` последнего ролика.
    pub cursor_shown: bool,
    pub panel_shown: bool,
    pub fade_shown: bool,
    /// Катсцена на этой карте уже начиналась (`CinematicInit`).
    pub started: bool,
    fade_panel_period: f32,
    pub panel: Panel,
    pub events: Vec<Event>,
    /// Рельеф для облёта (камера не уходит ниже 3 м над землёй).
    pub ground: Option<Rc<dyn Fn(f32, f32) -> f32>>,
    /// Места и повороты объектов по номеру (`PhysicObj::GetPosition`, `GetRotation`).
    objects: HashMap<i32, (Vec3, Quat)>,
}

impl Cinematic {
    pub fn new(fade_period: f32, spring: f32, panel: Panel) -> Self {
        let mut c = Cinematic {
            play_time: 0,
            fade_start: 0,
            state: State::NotInited,
            skipped: false,
            skipped_in_enter_fade_out: false,
            fade_period,
            spring,
            items: VecDeque::new(),
            cur: Item::default(),
            folder: PathBuf::new(),
            cur_time: 0.0,
            debug: false,
            debug_point: -1,
            paths: HashMap::new(),
            consecutive: 0,
            mode: Mode::Game,
            in_cinematic: false,
            personal: false,
            cam: Cam::default(),
            gui_shown: true,
            close_modals: false,
            cursor_shown: true,
            panel_shown: false,
            fade_shown: false,
            started: false,
            fade_panel_period: fade_period,
            panel,
            events: Vec::new(),
            ground: None,
            objects: HashMap::new(),
        };
        c.load_defaults();
        c
    }

    /// Папка карты (`SetFolder` при загрузке уровня): пути ищутся сначала в ней.
    pub fn set_folder(&mut self, folder: &Path) {
        self.folder = folder.to_path_buf();
    }

    pub fn folder(&self) -> &Path { &self.folder }

    pub fn set_debug(&mut self, enabled: bool) {
        self.debug = enabled;
        if enabled { self.cur.kind = Kind::PlayPath; self.cur.path.calc_fly_times(1); }
    }

    pub fn set_debug_point(&mut self, point: i32) {
        self.debug_point = (point - 1).max(0).min(self.cur.path.states.len() as i32 - 1);
    }

    /// Редактирование без защитных крайних точек, как CameraPath::_DeFix/_Fix.
    pub fn edit_debug_point(&mut self, operation: u8) {
        let p = &self.cur.path;
        let mut points: Vec<_> = p.states.iter().skip(1).take(p.states.len().saturating_sub(2)).copied().collect();
        let state = PathState { point: self.cam.pos, rot: self.cam.rot, zoom: 1.0, speed: 1.0, fly_time: 0.0 };
        let full_time = p.full_time;
        if operation == 0 { points.push(state); }
        else {
            if operation == 1 { self.debug_point += 1; }
            let index = self.debug_point;
            let valid = index >= 0 && (index as usize) < points.len() + (operation == 1) as usize;
            if valid {
                match operation {
                    1 => points.insert(index as usize, state),
                    2 => points[index as usize] = state,
                    3 => { points.remove(index as usize); }
                    _ => {}
                }
            } else { println!("Error: invalid point number"); }
        }
        self.cur.path = CameraPath::from_states(points);
        self.cur.path.full_time = full_time;
        self.cur.path.calc_fly_times(1);
    }

    pub fn dump_current_path(&self, file: &Path) -> anyhow::Result<()> {
        let mut node = xml::Element::new("Path");
        if !self.cur.path.states.is_empty() {
            node.set("Name", &self.cur.path_name);
            self.cur.path.save_xml(&mut node);
        }
        xml::save(&node, file)
    }

    /// Места объектов на этот ход катсцены.
    pub fn set_objects(&mut self, objects: HashMap<i32, (Vec3, Quat)>) {
        self.objects = objects;
    }

    /// `Load`: пути `<Paths><Path Name>` из файла; путь с тем же именем остаётся прежний.
    pub fn load(&mut self, file: &str, root: &Path) -> bool {
        let rel = file.replace('\\', "/");
        let doc = xml::load(&self.folder.join(&rel)).or_else(|_| xml::load(&root.join(&rel)));
        let Ok(doc) = doc else {
            println!("Error:Cinematic can't read file {file}");
            return false;
        };
        for p in doc.children_named("Path") {
            let Some(name) = p.attr("Name").map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) else { continue };
            self.paths.entry(name).or_insert_with(|| CameraPath::read(p));
        }
        true
    }

    /// Копия пути по имени (`GetPathByName` после `Load("camera_paths.xml")`).
    pub fn path_copy(&mut self, name: &str, root: &Path) -> Option<CameraPath> {
        self.load("camera_paths.xml", root);
        self.paths.get(name).cloned()
    }

    /// `SetPath`: путь текущего ролика; ролик выключается. Нет пути — путь пуст.
    pub fn set_path(&mut self, name: &str) -> bool {
        self.cam.zoom = 1.0;
        if !self.debug { self.cur.kind = Kind::Off; }
        match self.paths.get(name) {
            Some(p) => {
                self.cur.path_name = name.to_string();
                self.cur.path = p.clone();
                true
            }
            None => {
                self.cur.path.states.clear();
                self.cur.path_name.clear();
                false
            }
        }
    }

    /// `SetFromPos`: первая точка пути — отсюда.
    pub fn set_from_pos(&mut self, pos: Vec3, rot: Quat) {
        if let Some(s) = self.cur.path.states.first_mut() {
            s.point = pos;
            s.rot = rot;
        }
    }

    /// `SetCameraStates`: точки пути напрямую (въезд в город).
    pub fn set_camera_states(&mut self, states: Vec<PathState>) {
        self.cur.path = CameraPath::from_states(states);
    }

    /// `PlayFromPoint`: ролик за `time` секунд встаёт в очередь.
    pub fn play_from_point(&mut self, time: f32, point_num: i32) {
        self.cur.path.full_time = time;
        if self.cur.path.states.len() as i32 >= point_num - 1 {
            self.cur.path.calc_fly_times(point_num.max(1) as usize);
            self.cur.kind = Kind::PlayPath;
            self.items.push_back(self.cur.clone());
        } else {
            self.cur.kind = Kind::Off;
        }
    }

    pub fn play(&mut self, time: f32) {
        self.play_from_point(time, 1);
    }

    /// `FlyAround`: облёт вокруг цели от нынешнего места камеры, поворот на `phi` и `theta`;
    /// отрицательный радиус — прежнее расстояние.
    pub fn fly_around(&mut self, phi: f32, theta: f32, radius: f32, time: f32, from: Vec3, name: &str) {
        self.cur.path.full_time = time;
        let d = from - self.look_point();
        let r = d.length();
        self.cur.start_radius = r;
        let start_theta = (d.y / r).asin();
        self.cur.start_theta = start_theta;
        self.cur.start_phi = if start_theta.cos().abs() >= 0.009_999_999_8 { d.z.atan2(d.x) } else { 0.0 };
        self.cur.final_phi = phi + self.cur.start_phi;
        self.cur.final_theta = self.cur.start_theta + theta;
        self.cur.final_radius = if radius < 0.0 { r } else { radius };
        self.cur.path_name = name.to_string();
        self.cur.kind = Kind::FlyAround;
        self.items.push_back(self.cur.clone());
    }

    /// `Stop`.
    pub fn stop(&mut self) {
        self.cam.zoom = 1.0;
        if !self.debug { self.cur.kind = Kind::Off; }
    }

    pub fn in_play(&self) -> bool {
        self.cur.kind != Kind::Off
    }

    /// `SetAim`: точка вместо объекта.
    pub fn set_aim(&mut self, at: Vec3) {
        self.cur.look_at_point = at;
        self.cur.look_at_id = -1;
    }

    /// `LoadDefaults`: один пустой ролик, ход — «не начат».
    pub fn load_defaults(&mut self) {
        self.items.clear();
        self.items.push_back(Item::default());
        self.take_next();
        self.consecutive = 0;
        self.state = State::NotInited;
    }

    /// `_TakeNextCinematicItem`.
    fn take_next(&mut self) -> bool {
        self.consecutive += 1;
        let Some(item) = self.items.pop_front() else { return false };
        self.cur = item;
        self.play_time = 0;
        self.fade_start = 0;
        self.state = State::EnterFadeOut;
        self.skipped = false;
        self.skipped_in_enter_fade_out = false;
        self.cur_time = 0.0;
        true
    }

    /// `StartCinematic` (метод катсцены): взять первый ролик очереди.
    pub fn start(&mut self) {
        self.take_next();
    }

    /// `SkipCinematic`.
    fn skip_item(&mut self) -> bool {
        if self.items.is_empty() {
            return false;
        }
        self.take_next();
        true
    }

    fn next_fly_path_name(&self) -> String {
        self.items.front().map_or_else(|| self.cur.path_name.clone(), |i| i.path_name.clone())
    }

    /// `GetFadePeriodForState`: затемнение входа — по флагу 1, выхода — по флагу 2 (после
    /// пропуска — всегда).
    fn fade_period_for(&self, state: State) -> f32 {
        match state {
            State::EnterFadeOut | State::EnterFadeIn if self.skipped || self.cur.flags & 1 != 0 => self.fade_period,
            State::ExitFadeOut | State::ExitFadeIn if self.skipped || self.cur.flags & 2 != 0 => self.fade_period,
            _ => 0.0,
        }
    }

    fn time_to_end(&self) -> f32 {
        if self.cur.kind != Kind::Off { self.cur.path.full_time - self.cur_time } else { -1.0 }
    }

    /// `bCanUpdate`: камеру ведёт катсцена.
    pub fn can_update(&self) -> bool {
        matches!(self.state, State::EnterFadeIn | State::Playing | State::ExitFadeOut)
    }

    fn look_point(&self) -> Vec3 {
        if self.cur.look_at_id != -1 {
            if let Some((p, _)) = self.objects.get(&self.cur.look_at_id) {
                return *p;
            }
        }
        self.cur.look_at_point
    }

    fn base(&mut self) -> (Vec3, Quat) {
        if self.cur.base_id != -1 {
            if let Some(b) = self.objects.get(&self.cur.base_id) {
                return *b;
            }
            self.cur.base_id = -1;
        }
        (Vec3::ZERO, Quat::IDENTITY)
    }

    /// `Cinematic::Update`: камера на этот миг ролика.
    fn update(&mut self, dt: f32) {
        match self.cur.kind {
            Kind::PlayPath => {
                if let Some((mut pos, rot, zoom)) = self.cur.path.camera_for_time(self.cur_time, self.cam.zoom) {
                    let (cur_pos, cur_rot) = (self.cam.pos, self.cam.rot);
                    let k = (self.spring * dt).min(1.0);
                    let mut lerp = self.cur.lerp_from_previous && self.consecutive >= 2;
                    if self.cur.relative_points {
                        let (bp, br) = self.base();
                        pos = br * pos + bp;
                        if self.cur_time > 0.1 {
                            lerp = true;
                        }
                    }
                    if lerp {
                        pos = cur_pos.lerp(pos, k);
                    }
                    self.cam.pos = pos;
                    let mut new_rot = if !self.cur.look_to {
                        if self.cur.relative_rotations { mul(rot, inverse(self.base().1)) } else { rot }
                    } else {
                        look_at(self.cam.pos, self.look_point(), cur_rot)
                    };
                    if (self.cur.relative_points && self.cur_time > 0.1) || (self.cur.lerp_from_previous && self.consecutive >= 2) {
                        new_rot = slerp_acc(cur_rot, new_rot, k);
                    }
                    self.cam.rot = new_rot;
                    self.cam.zoom = zoom;
                }
            }
            Kind::FlyAround => {
                let t = self.cur_time / self.cur.path.full_time;
                let phi = self.cur.start_phi * (1.0 - t) + self.cur.final_phi * t;
                let theta = self.cur.start_theta * (1.0 - t) + self.cur.final_theta * t;
                let radius = self.cur.start_radius * (1.0 - t) + self.cur.final_radius * t;
                let at = self.look_point();
                let mut origin = Vec3::new(phi.cos() * theta.cos() * radius + at.x, theta.sin() * radius + at.y, theta.cos() * phi.sin() * radius + at.z);
                if let Some(g) = &self.ground {
                    origin.y = origin.y.max(g(origin.x, origin.z) + 3.0);
                }
                self.cam.pos = origin;
                self.cam.rot = look_at(origin, at, self.cam.rot);
            }
            Kind::Off => {}
        }
        if self.cur_time > self.cur.path.full_time && !self.cur.wait_when_stop && !self.debug {
            self.cam.zoom = 1.0;
            self.cur.kind = Kind::Off;
        }
        self.cur_time += dt;
    }

    /// `UpdateCameraRotation`: после хода мира — снова взгляд на цель.
    pub fn update_camera_rotation(&mut self) {
        let look = match self.cur.kind {
            Kind::PlayPath => !self.cur.lerp_from_previous && self.cur.look_to,
            Kind::FlyAround => true,
            Kind::Off => false,
        };
        if look {
            self.cam.rot = look_at(self.cam.pos, self.look_point(), self.cam.rot);
        }
    }

    /// `CinematicInit` (`OnChangeMode` с импульсом 2): катсцена на сервере, режим катсцены, ход —
    /// с затемнения входа, затемнение на экране.
    fn init(&mut self) {
        self.started = true;
        self.in_cinematic = true;
        self.cursor_shown = false;
        self.mode = Mode::Cinematic;
        self.play_time = 0;
        self.fade_start = 0;
        self.state = State::EnterFadeOut;
        self.attach_fade();
    }

    /// `AttachToScreenCinematicRelated`.
    fn attach_fade(&mut self) {
        self.fade_shown = true;
        self.fade_panel_period = self.fade_period;
    }

    /// `OnChangeMode`: `GS_CINEMATIC` — начать катсцену, `GS_GAME` — в игру; идущая катсцена
    /// сначала прерывается.
    pub fn change_mode(&mut self, cinematic: bool) {
        if self.mode == Mode::Cinematic && !cinematic && !matches!(self.state, State::NotInited | State::ExitFadeOut | State::ExitFadeIn) {
            self.interrupt();
            self.handle(0.0);
            return;
        }
        if cinematic {
            self.init();
        } else {
            self.mode = Mode::Game;
            self.personal = false;
        }
    }

    /// `OnSkipCinematic` (`IM_CINEMATIC_SKIP`, Esc в катсцене).
    pub fn skip(&mut self) {
        self.skipped = true;
        self.change_mode(false);
    }

    /// `CinematicInterrupt`: идущий ролик уходит в затемнение выхода.
    fn interrupt(&mut self) {
        match self.state {
            State::EnterFadeOut => self.skipped_in_enter_fade_out = true,
            State::EnterFadeIn => {
                let elapsed = self.play_time - self.fade_start;
                self.state = State::ExitFadeOut;
                self.fade_start = elapsed + self.play_time - (self.fade_period_for(State::EnterFadeIn) * 1000.0) as i32;
            }
            State::Playing => {
                self.fade_start = self.play_time;
                self.state = State::ExitFadeOut;
                self.attach_fade();
            }
            _ => {}
        }
    }

    /// `CMiracle3d::HandleCinematic`: камера, затемнения; идущий ролик кончается, когда до конца
    /// осталось не больше затемнения выхода (если он не ждёт и сообщений нет). `false` — катсцены нет.
    pub fn handle(&mut self, dt: f32) -> bool {
        if self.can_update() {
            self.update(dt);
        }
        self.play_time += (dt * 1000.0) as i32;
        loop {
            match self.state {
                State::EnterFadeOut | State::EnterFadeIn | State::ExitFadeOut | State::ExitFadeIn => {
                    if self.fade() {
                        return true;
                    }
                }
                State::Playing => {
                    self.events.push(Event::In);
                    let fade = self.fade_period_for(State::ExitFadeOut);
                    let left = if self.in_play() { self.time_to_end().max(0.0) } else { 0.0 };
                    if self.cur.wait_when_stop || fade < left || self.panel.has_msg() {
                        return true;
                    }
                    self.interrupt();
                }
                State::NotInited => return false,
            }
        }
    }

    /// `CMiracle3d::CinematicFade`: затемнение отслужило своё — следующий ход. `false` — шаг
    /// сделан, смотреть дальше.
    fn fade(&mut self) -> bool {
        let period = (self.fade_period_for(self.state) * 1000.0) as i32;
        let mut elapsed = self.play_time - self.fade_start;
        if self.skipped_in_enter_fade_out && matches!(self.state, State::EnterFadeIn | State::ExitFadeOut) {
            elapsed = period;
        }
        if elapsed < period {
            return true;
        }
        match self.state {
            State::EnterFadeOut => {
                // Интерфейс прячется, модальные окна закрываются.
                self.gui_shown = false;
                self.close_modals = true;
                self.panel.clear();
                if self.cur.flags & 4 == 0 {
                    self.panel_shown = true;
                }
                self.fade_start = self.play_time;
                self.state = State::EnterFadeIn;
                self.events.push(Event::EnterFadeIn);
                if self.cur.flags & 1 != 0 {
                    self.fade_shown = true;
                }
                false
            }
            State::EnterFadeIn => {
                if self.skipped_in_enter_fade_out {
                    self.fade_start = self.play_time;
                    self.state = State::ExitFadeOut;
                    false
                } else {
                    self.state = State::Playing;
                    self.fade_shown = false;
                    true
                }
            }
            State::ExitFadeOut => {
                self.stop();
                self.in_cinematic = false;
                if self.skipped {
                    self.events.push(Event::Skip);
                    while self.skip_item() {}
                    self.skipped = false;
                } else if !self.items.is_empty() {
                    self.events.push(Event::StartFly(self.next_fly_path_name()));
                } else {
                    self.events.push(Event::End);
                }
                self.fade_start = self.play_time;
                self.state = State::ExitFadeIn;
                if !self.items.is_empty() {
                    self.panel.clear();
                } else {
                    self.panel.on_hide();
                    self.panel_shown = false;
                    self.gui_shown = true;
                    self.mode = Mode::Game;
                    self.personal = false;
                }
                false
            }
            State::ExitFadeIn => {
                self.fade_shown = false;
                if !self.items.is_empty() {
                    self.start();
                } else {
                    self.load_defaults();
                    self.cursor_shown = true;
                }
                true
            }
            _ => true,
        }
    }

    /// Кадр панели катсцены (`CinemaPanel::OnPaint`), пока она на экране: пропуск сообщения,
    /// конец показанного, следующее из очереди после своей задержки, прокрутка текста.
    pub fn panel_frame(&mut self, dt: f32) {
        self.panel.now_ms += dt as f64 * 1000.0;
        if !self.panel_shown {
            return;
        }
        let p = &mut self.panel;
        if p.skip {
            p.clear();
            p.skip = false;
            match p.queue.front_mut() {
                Some(front) => front.1 = 0.0,
                None => {
                    self.change_mode(false);
                    return;
                }
            }
        }
        let p = &mut self.panel;
        if p.showing.is_some() && p.now_ms - p.start_ms >= 1000.0 * p.min_time as f64 && !p.voice_playing {
            p.clear();
        }
        if p.showing.is_none() {
            if let Some(&(id, delay)) = p.queue.front() {
                if p.now_ms - p.end_ms >= delay as f64 * 1000.0 {
                    p.queue.pop_front();
                    p.set_msg(id, &mut self.events);
                }
            }
        }
        if self.panel.scroll && self.panel.scroll_msg.is_some() {
            self.panel.scroll_time += dt;
        }
    }

    /// Прозрачность затемнения 1…255 (`CinemaFadePanel::GetAlpha`): на входах темнеет, на
    /// проявлениях светлеет.
    pub fn fade_alpha(&self) -> f32 {
        let elapsed = (self.play_time - self.fade_start) as f32 / (self.fade_panel_period * 1000.0) * 255.0;
        let a = if matches!(self.state, State::EnterFadeIn | State::ExitFadeIn) { 255.0 - elapsed } else { elapsed };
        if a.is_nan() { 255.0 } else { a.clamp(1.0, 255.0) }
    }

    /// Катсцена кончается сразу (проверочный ключ `--skip-intro`): ролик и очередь сбрасываются,
    /// интерфейс возвращается, конец — `GE_END_CINEMATIC`.
    pub fn finish_now(&mut self) {
        if self.mode != Mode::Cinematic && self.state == State::NotInited {
            return;
        }
        self.items.clear();
        self.stop();
        self.in_cinematic = false;
        self.events.push(Event::End);
        self.panel.on_hide();
        self.panel_shown = false;
        self.fade_shown = false;
        self.gui_shown = true;
        self.mode = Mode::Game;
        self.personal = false;
        self.load_defaults();
        self.cursor_shown = true;
    }

    /// Катсцена ведёт камеру или держит её (режим катсцены).
    pub fn owns_camera(&self) -> bool {
        self.mode == Mode::Cinematic || self.can_update()
    }

    /// Что показать интерфейсу: панель катсцены и её сообщение, затемнение.
    pub fn view(&self) -> View {
        let p = &self.panel;
        View {
            panel: self.panel_shown,
            scroll: p.scroll,
            text: p.showing.filter(|_| !p.scroll).and_then(|id| p.msgs.get(&id)).map(|m| m.text.clone()),
            message: p.showing.filter(|_| !p.scroll).and_then(|id| p.msgs.get(&id).map(|m| (id, m.clone()))),
            scroll_msg: p.scroll_msg.filter(|_| p.scroll).and_then(|id| p.msgs.get(&id)).cloned(),
            scroll_time: p.scroll_time,
            fade: self.fade_shown.then(|| self.fade_alpha() as u8),
            gui_hidden: !self.gui_shown,
            cursor_hidden: !self.cursor_shown,
        }
    }
}

/// Катсцена для интерфейса: панель (обычная — полосы и текст сообщения, прокрутка — картинки и
/// текст, который едет вверх `scroll_time` секунд), затемнение (прозрачность 1…255), спрятан ли
/// интерфейс игры.
#[derive(Clone, Debug, Default)]
pub struct View {
    pub panel: bool,
    pub scroll: bool,
    pub text: Option<String>,
    /// Показываемое обычное сообщение (номер и описание) — для портрета говорящего.
    pub message: Option<(i32, Msg)>,
    pub scroll_msg: Option<Msg>,
    pub scroll_time: f32,
    pub fade: Option<u8>,
    pub gui_hidden: bool,
    /// Курсор-прицел спрятан (`SetCursorShow(false)`).
    pub cursor_hidden: bool,
}

#[cfg(test)]
mod tests {
    #[test]
    fn debug_path_edits_real_points_and_roundtrips() {
        let mut c = Cinematic::new(1.0, 0.7, Panel::default());
        let states = (0..3).map(|x| PathState { point: Vec3::new(x as f32, 1.0, 0.0), ..Default::default() }).collect();
        c.set_camera_states(states);
        c.set_debug(true);
        c.stop();
        assert_eq!(c.cur.kind, Kind::PlayPath);
        c.set_debug_point(2);
        c.cam.pos = Vec3::new(10.0, 20.0, 30.0);
        c.edit_debug_point(2);
        assert_eq!(c.cur.path.states[2].point, c.cam.pos);
        c.edit_debug_point(1);
        assert_eq!(c.cur.path.states.len(), 6);
        assert_eq!(c.cur.path.states[3].point, c.cam.pos);
        c.edit_debug_point(3);
        assert_eq!(c.cur.path.states.len(), 5);
        c.edit_debug_point(0);
        assert_eq!(c.cur.path.states.len(), 6);
        let mut path = xml::Element::new("Path");
        c.cur.path.save_xml(&mut path);
        let restored = CameraPath::read(&path);
        assert_eq!(restored.states.len(), c.cur.path.states.len());
        assert_eq!(restored.states[2].point, c.cam.pos);
        c.set_debug(false);
        c.stop();
        assert_eq!(c.cur.kind, Kind::Off);
    }
    use super::*;

    fn path(points: &[(Vec3, f32)]) -> CameraPath {
        CameraPath::from_states(points.iter().map(|&(p, speed)| PathState { point: p, speed, ..Default::default() }).collect())
    }

    /// Сплайн проходит через свои точки в их времена, концы держатся.
    #[test]
    fn spline_through_points() {
        let mut p = path(&[(Vec3::new(0.0, 0.0, 0.0), 1.0), (Vec3::new(10.0, 0.0, 0.0), 1.0), (Vec3::new(10.0, 0.0, 10.0), 1.0)]);
        p.full_time = 4.0;
        p.calc_fly_times(1);
        let times: Vec<f32> = p.states.iter().map(|s| s.fly_time).collect();
        // Внутренние точки — поровну по времени (`CalcFlyTimes`).
        assert_eq!(times, vec![0.0, 0.0, 2.0, 4.0, 4.0]);
        let at = |t: f32| p.camera_for_time(t, 1.0).unwrap().0;
        assert!(at(0.0).distance(Vec3::ZERO) < 1e-4);
        assert!(at(2.0).distance(Vec3::new(10.0, 0.0, 0.0)) < 1e-4);
        assert!(at(4.0).distance(Vec3::new(10.0, 0.0, 10.0)) < 1e-4);
        assert!(at(9.0).distance(Vec3::new(10.0, 0.0, 10.0)) < 1e-4);
        // Между точками — сплайн, а не прямая: на втором отрезке он выгибается наружу угла.
        let mid = at(3.0);
        assert!(mid.x > 10.0 && mid.z > 0.0 && mid.z < 10.0, "{mid}");
    }

    /// Ход катсцены без затемнений: ролик идёт своё время, потом конец.
    #[test]
    fn plays_and_ends() {
        let mut c = Cinematic::new(1.0, 0.7, Panel::default());
        c.paths.insert("p".into(), path(&[(Vec3::ZERO, 1.0), (Vec3::new(0.0, 0.0, 30.0), 1.0)]));
        c.change_mode(true);
        c.set_path("p");
        c.play(2.0);
        c.start();
        assert!(c.handle(0.0));
        assert_eq!(c.state, State::Playing);
        assert!(!c.gui_shown && c.panel_shown);
        let mut t = 0.0f32;
        while c.state != State::NotInited && t < 5.0 {
            c.handle(0.1);
            t += 0.1;
        }
        assert!(c.events.contains(&Event::End), "{:?}", c.events);
        // Без затемнения выхода ролик кончается ровно на своём времени.
        assert!((t - 2.0).abs() < 0.11, "{t}");
        assert!(c.gui_shown && c.mode == Mode::Game);
    }

    /// С затемнениями: секунда входа, ролик, секунда выхода; пропуск — сразу в выход.
    #[test]
    fn fades_and_skip() {
        let mut c = Cinematic::new(1.0, 0.7, Panel::default());
        c.paths.insert("p".into(), path(&[(Vec3::ZERO, 1.0)]));
        c.change_mode(true);
        c.cur.flags = 3;
        c.set_path("p");
        c.play(10.0);
        c.start();
        c.handle(0.5);
        assert_eq!(c.state, State::EnterFadeOut);
        assert!((c.fade_alpha() - 127.5).abs() < 1.0);
        c.handle(0.6);
        assert_eq!(c.state, State::EnterFadeIn);
        c.handle(1.0);
        assert_eq!(c.state, State::Playing);
        c.skip();
        assert_eq!(c.state, State::ExitFadeOut);
        c.handle(1.0);
        assert!(c.events.contains(&Event::Skip));
        assert_eq!(c.state, State::ExitFadeIn);
    }

    /// Курсор-прицел (`SetCursorShow`): гаснет сразу при входе, пока интерфейс ещё на экране, и возвращается
    /// только в конце затемнения выхода — позже интерфейса (issue #11).
    #[test]
    fn cursor_hidden_from_init_to_exit_fade_in() {
        let mut c = Cinematic::new(1.0, 0.7, Panel::default());
        c.paths.insert("p".into(), path(&[(Vec3::ZERO, 1.0)]));
        assert!(c.cursor_shown);
        c.change_mode(true);
        c.cur.flags = 3;
        c.set_path("p");
        c.play(2.0);
        c.start();
        c.handle(0.5);
        assert_eq!(c.state, State::EnterFadeOut);
        assert!(c.gui_shown && !c.cursor_shown);
        let mut t = 0.0f32;
        while c.state != State::ExitFadeIn && t < 10.0 {
            c.handle(0.1);
            t += 0.1;
            assert!(!c.cursor_shown);
        }
        assert!(c.gui_shown && !c.cursor_shown);
        while c.state != State::NotInited && t < 20.0 {
            c.handle(0.1);
            t += 0.1;
        }
        assert!(c.cursor_shown);
    }
}
