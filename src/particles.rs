//! Частицы (`m3d::ParticleSystem`, `ParticlesList`, `Emitter`, притягиватели `ps_attractors.cpp`, `ParticlesServer`,
//! `SgParticlesNode`). Системы — файлы `.psys` (XML редактора частиц), их имена — `<ParticlesServer><Item id file>` в
//! `commonservers.xml` и `servers.xml` карты. Узел эффекта (`ET_*` из `effects.xml`) держит по списку частиц на каждую
//! свою систему; список живёт, обновляется и рисуется по законам оригинала. Рендер получает готовые вершины
//! (`Frame`): четырёхугольники к камере, полосы, плоские спрайты, пятна на земле; модели частиц и осколки с физикой —
//! списками для рендера и боя.

use crate::formats::xml;
use crate::game::Game;
use crate::weather::Airflow;
use glam::{Mat3, Mat4, Quat, Vec2, Vec3};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Ключевых кадров цвета и размера на жизнь частицы (`TIME_DISCRETION`).
const TD: usize = 20;
const INV_TD: f32 = 1.0 / 20.0;

/// Цвет частицы D3DCOLOR (`0xAARRGGBB`) с альфой × `mul` (`List::alpha_mul`); при 1 — как есть.
fn fade_alpha(clr: u32, mul: f32) -> u32 {
    if mul == 1.0 {
        return clr;
    }
    let a = ((clr >> 24) as f32 * mul).round().clamp(0.0, 255.0) as u32;
    (clr & 0x00FF_FFFF) | (a << 24)
}
const UNDEFINED: u32 = 0xFFFF_FFFF;
/// Точек следа на частицу (`MAX_TRAIL_LEN`).
const MAX_TRAIL: i32 = 15;
/// Частиц в списке не больше (`ParticlesList::m_maxParticles`: всегда 200, `MaxParticles` файла не используется).
const LIST_MAX: u32 = 200;

/// Генератор частиц (`g_rndSeed`, `rndGet`): свой, отдельный от игры.
pub struct Rng(u32);

impl Rng {
    fn get(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(214013).wrapping_add(2531011);
        self.0
    }
    /// `(rndGet() >> 16) * 0.000015259022`: от 0 до 1.
    fn unit(&mut self) -> f32 {
        (self.get() >> 16) as f32 * 0.000015259022
    }
    /// `rnd(a, b)`.
    fn range(&mut self, a: f32, b: f32) -> f32 {
        let r = (self.get() >> 16) as f64;
        ((b - a) as f64 * r * 0.000015259022 + a as f64) as f32
    }
}

#[derive(Clone, Copy, Default, Debug)]
struct Force {
    min: f32,
    max: f32,
    freq: f32,
    sine: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Cst {
    Cart,
    Polar,
}

/// `CalcForcesCarthesian`.
fn forces_cart(f: &[Force; 3], time: f32, rng: &mut Rng) -> Vec3 {
    let mut d = [0.0f32; 3];
    for i in 0..3 {
        d[i] = if f[i].sine { (time * f[i].freq).sin() * f[i].min } else { (f[i].max - f[i].min) * rng.unit() + f[i].min };
    }
    Vec3::from(d)
}

/// `CalcForcesPolar`: радиус, азимут и наклон в градусах.
fn forces_polar(f: &[Force; 3], time: f32, rng: &mut Rng) -> Vec3 {
    let mut v = [0.0f32; 3];
    for i in 0..3 {
        v[i] = if f[i].sine { (f[i].max - f[i].min) * (time * f[i].freq).sin().abs() + f[i].min } else { (f[i].max - f[i].min) * rng.unit() + f[i].min };
    }
    if v[1] == 0.0 && v[2] == 0.0 {
        return Vec3::ZERO;
    }
    let (theta, phi) = (v[1].to_radians(), v[2].to_radians());
    Vec3::new(theta.sin() * phi.cos() * v[0], phi.sin() * v[0], theta.cos() * phi.cos() * v[0])
}

fn forces(cst: Cst, f: &[Force; 3], time: f32, rng: &mut Rng) -> Vec3 {
    match cst {
        Cst::Cart => forces_cart(f, time, rng),
        Cst::Polar => forces_polar(f, time, rng),
    }
}

#[derive(Clone, Copy, Default, Debug)]
struct WorkTime {
    start: f32,
    length: f32,
    repeat: f32,
}

/// `Emitter`: жизнь частиц, темп выпуска и окно выпуска в периоде повтора.
#[derive(Clone, Debug, Default)]
struct Emitter {
    emit_at_period: f32,
    wtime: WorkTime,
    ttl_min: f32,
    ttl_max: f32,
    resettime: f32,
    local_stop: bool,
    stop_time: f32,
    start: f32,
}

impl Emitter {
    /// `Emitter::LocalStop`.
    fn local_stop(&self, p: &mut Particle, time: f32) {
        if self.stop_time != 0.0 && ((!self.local_stop && time >= self.stop_time) || (self.local_stop && time - p.time0 >= self.stop_time)) {
            p.vel = Vec3::ZERO;
            p.rotvel = Vec3::ZERO;
        }
    }

    /// `Emitter::Emit` (RVA 0x9537F0), как в оригинале — с долей периода, сравниваемой с длиной в секундах.
    fn emit(&self, time: f64, frame_secs: f32) -> u32 {
        let length = self.wtime.length as f64;
        if time == 0.0 && self.wtime.length == 0.1 {
            return self.emit_at_period as i32 as u32;
        }
        let mut count: i32 = 0;
        if time >= 0.0 && self.wtime.length != 0.1 {
            let phase = (time - ((1.0 / length * time) as i64 as i32) as f64 * length) * (1.0 / length);
            if length > phase {
                let mut frame = frame_secs as f64 / length;
                if frame > 1.0 {
                    frame = 1.0;
                }
                if phase + frame > length {
                    frame = length - phase;
                }
                let interval = self.wtime.length as f64 / self.emit_at_period as f64;
                if frame <= interval {
                    if (1.0 / interval * phase) as i64 as u32 != ((phase + frame) * (1.0 / interval)) as i64 as u32 {
                        count = 1;
                    }
                } else {
                    count = (frame / interval) as i64 as i32;
                }
            }
        }
        if time == 0.0 && count == 0 {
            count = 1;
        }
        let t = time as f32;
        if t < 0.0 || self.wtime.length <= t - ((t / self.wtime.repeat) as i32) as f32 * self.wtime.repeat {
            return 0;
        }
        count.max(0) as u32
    }
}

/// Режим силы притягивателя (`ForceMode`); неизвестный — никогда не работает (у оригинала — мусор со стека).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Vel,
    Accel,
    Pos,
    Invalid,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Off,
    Acceleration,
    Speed,
    Position,
}

#[derive(Clone, Debug)]
enum AttrKind {
    /// `Attractor` (Point): к точке `org`, сила `Force` одна на все оси.
    Point(Force),
    /// `SAttractor` (Space).
    Space,
    /// `RotAttractor` (Rotate).
    Rotate,
}

/// Притягиватель (`Attr`).
#[derive(Clone, Debug)]
struct Attr {
    kind: AttrKind,
    wtime: WorkTime,
    mode: Mode,
    state: State,
    emitter_on: bool,
    force: [Force; 3],
    org: Vec3,
    cst: Cst,
}

impl Attr {
    /// `Attr::SetState`: только в рабочей части своего периода (от своей фазы).
    fn set_state(&mut self, time: f32) {
        let t = time - self.wtime.start;
        let work = t >= 0.0 && self.wtime.length > t - ((t / self.wtime.repeat) as i32) as f32 * self.wtime.repeat;
        self.state = if !work {
            State::Off
        } else {
            match self.mode {
                Mode::Accel => State::Acceleration,
                Mode::Vel => State::Speed,
                Mode::Pos => State::Position,
                Mode::Invalid => State::Off,
            }
        };
    }

    fn point_magnitude(f: &Force, time: f32, rng: &mut Rng) -> f32 {
        if f.sine {
            (time * f.freq).sin().abs() * (f.max - f.min) + f.min
        } else {
            rng.range(f.min, f.max)
        }
    }

    fn init_particle(&self, p: &mut Particle, time: f32, local: &Mat3, orient: bool, coeff: f32, rng: &mut Rng) {
        match &self.kind {
            AttrKind::Point(f) => {
                if !((self.state == State::Speed && f.max != 0.0 && f.min != 0.0) || self.state == State::Position) {
                    return;
                }
                let to = p.locorigin - self.org;
                if to.length() < 0.1 {
                    p.fade = 0.0;
                    return;
                }
                let m = Self::point_magnitude(f, time, rng);
                if self.state == State::Speed {
                    p.vel += to.normalize() * m * coeff;
                } else {
                    p.locorigin += to.normalize() * m * coeff;
                }
            }
            AttrKind::Space => {
                if self.emitter_on {
                    return;
                }
                if self.state == State::Speed || self.state == State::Position {
                    let mut f = forces(self.cst, &self.force, time, rng);
                    if orient {
                        f = *local * f;
                    }
                    if self.state == State::Speed {
                        p.vel += f * coeff;
                    } else {
                        p.locorigin += f * coeff;
                    }
                }
            }
            AttrKind::Rotate => {
                if self.state == State::Speed && !self.emitter_on {
                    p.rotvel += forces_cart(&self.force, time, rng);
                }
            }
        }
    }

    fn init_list(&self, list: &mut List, local: &Mat3, orient: bool, coeff: f32, rng: &mut Rng) {
        if self.state != State::Speed || !self.emitter_on {
            return;
        }
        match self.kind {
            AttrKind::Space => {
                let mut f = forces(self.cst, &self.force, list.time, rng);
                if orient {
                    f = *local * f;
                }
                list.vel += f * coeff;
            }
            AttrKind::Rotate => list.rotvel += forces_cart(&self.force, list.time, rng),
            AttrKind::Point(_) => {}
        }
    }

    fn affect_particle(&self, p: &mut Particle, time: f32, local: &Mat3, orient: bool, coeff: f32, rng: &mut Rng) {
        if self.state != State::Acceleration {
            return;
        }
        match &self.kind {
            AttrKind::Point(f) => {
                if f.max == 0.0 || f.min == 0.0 {
                    return;
                }
                let to = p.locorigin - self.org;
                let d = to.length();
                if d < 0.1 {
                    p.fade = 0.0;
                    return;
                }
                let m = Self::point_magnitude(f, time, rng) / (d * d);
                p.accel += to.normalize() * m * coeff;
            }
            AttrKind::Space => {
                if !self.emitter_on {
                    let mut f = forces(self.cst, &self.force, time, rng);
                    if orient {
                        f = *local * f;
                    }
                    p.accel += f * coeff;
                }
            }
            AttrKind::Rotate => {
                if !self.emitter_on {
                    p.rotaccel += forces_cart(&self.force, time, rng);
                }
            }
        }
    }

    fn affect_list(&self, list: &mut List, local: &Mat3, orient: bool, coeff: f32, rng: &mut Rng) {
        if self.state != State::Acceleration || !self.emitter_on {
            return;
        }
        match self.kind {
            AttrKind::Space => {
                let mut f = forces(self.cst, &self.force, list.time, rng);
                if orient {
                    f = *local * f;
                }
                list.accel += f * coeff;
            }
            AttrKind::Rotate => list.rotaccel += forces_cart(&self.force, list.time, rng),
            AttrKind::Point(_) => {}
        }
    }
}

/// Вид системы (`ParticleSystem::New`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Quad,
    GlowQuad,
    Sprite,
    Poly,
    StripAll,
    StripOne,
    LandSprite,
    Rain,
    Model,
    PhysicModel,
    /// Неизвестный класс — базовая система: живёт, но ничего не рисует.
    Base,
}

/// Смешивание (`PBlendMode`, `ApplyBlending`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Blend {
    /// `BM_1_1`.
    Add,
    /// `BM_ALPHA` с альфа-тестом.
    Alpha,
    /// `BM_1_ISCOLOR`.
    AddSmooth,
    /// `BM_SCOLOR_1`.
    AddSigned,
}

/// Система частиц (`ParticleSystem`) из `.psys`.
#[derive(Clone, Debug)]
pub struct System {
    /// Порядок пути текстуры: сравнение PathBuf в Windows разбирает компоненты пути.
    /// Считается при загрузке системы, а не при каждой перестановке эффектов кадра.
    texture_rank: usize,
    /// Декоративная лента фары, которую в «Ультра» заменяет свет в воздухе.
    headlight_volume: bool,
    pub class: Class,
    colors: [u32; TD],
    sizes: [f32; TD],
    pub blend: Blend,
    orient: bool,
    scaleparts: f32,
    update_xform: bool,
    sprite_angle: f32,
    tex_tiling: i32,
    pub texture: Option<PathBuf>,
    animation: Option<TextureAnimation>,
    /// `PsShaderType`: 0 — пыль (освещается), 1 — свет, 2 — пыль без тумана, 3 — свет без тумана.
    pub shader: u8,
    trail_len: i32,
    have_trail: bool,
    create_one: bool,
    auto_mesh: bool,
    mesh_radius: f32,
    points: i32,
    point1: Vec3,
    point2: Vec3,
    point2_max: Vec3,
    forv: bool,
    back: bool,
    specific: bool,
    parent_dep: f32,
    emitter: Emitter,
    x0: [Force; 3],
    x0_cst: Cst,
    pos: [Force; 3],
    attrs: Vec<Attr>,
    /// Модель частиц (`Model`, `PhysicModel`).
    pub model: String,
    /// Блик линзы фонаря или фары (`PS_LENS_*`): на экране не меньше `LENS_MIN_PX` точек.
    pub lens: bool,
}

/// Анимированная текстура (`AnimatedTexture::LoadFile`, `FramePaths`, `Frame`).
#[derive(Clone, Debug)]
struct TextureAnimation {
    frames: Vec<PathBuf>,
    fps: u32,
    looped: i32,
}

impl TextureAnimation {
    fn load(game: &Game, path: &Path) -> Option<Self> {
        if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("shader")) {
            // `AnimatedTexture::IsDescriptor` смотрит на содержимое: в Booster Mod описания листьев имеют суффикс .dds.
            use std::io::Read;
            const SIGNATURE: &[u8] = b"<!-- M3D_SHADER -->";
            let mut signature = [0; SIGNATURE.len()];
            std::fs::File::open(path).ok()?.read_exact(&mut signature).ok()?;
            if signature.as_slice() != SIGNATURE {
                return None;
            }
        }
        let doc = xml::load(path).ok()?;
        let maps = doc.children_named("Section").find(|s| s.attr("name") == Some("MAPS"))?;
        let key = |name| maps.children_named("Key").find(|k| k.attr("name") == Some(name)).map(|k| k.text.trim());
        let pattern = key("FRAME").filter(|p| !p.is_empty())?;
        let frames = if let Some(at) = pattern.find('%') {
            let digits = pattern[at..].bytes().take(3).take_while(|&c| c == b'%').count();
            (0..10_usize.pow(digits as u32))
                .map(|i| game.resolve(&format!("{}{i:0digits$}{}", &pattern[..at], &pattern[at + digits..])))
                .take_while(|frame| frame.is_file())
                .collect::<Vec<_>>()
        } else {
            vec![game.resolve(pattern)]
        };
        if frames.is_empty() {
            return None;
        }
        let fps = key("FPS").and_then(|v| v.parse().ok()).unwrap_or(0);
        let looped = key("LOOPED").and_then(|v| v.parse().ok()).unwrap_or(0);
        Some(Self { frames, fps, looped })
    }

    fn frame(&self, seconds: f32) -> &PathBuf {
        let elapsed = (f64::from(seconds) * f64::from(self.fps)) as usize;
        let count = self.frames.len();
        let index = match self.looped {
            0 => elapsed.min(count - 1),
            2 => {
                let place = elapsed % (2 * count);
                place.min(2 * count - 1 - place)
            }
            _ => elapsed % count,
        };
        &self.frames[index]
    }
}

/// Наименьший размер блика линзы (`System::lens`) на экране, точек (issue #16): у оригинала блик — в метрах мира, и фары
/// дальних машин ночью тают до точки; вблизи блик своего размера.
const LENS_MIN_PX: f32 = 7.0;
/// Вид вершин пятна на земле (`LandSprite`, `particles.wgsl`): свет пыли и туман, как вид 0, и вне квадрата UV 0…1 —
/// прозрачно. Клетки под пятном накрыты целиком, и у оригинала их держит прозрачный край текстуры при зажиме к краю, а
/// мелкий мип вдали — это усреднённый цвет пятна, и клетки темнели квадратами (issue #35).
pub const LAND_SHADER: f32 = 6.0;

/// Вид вершин блика линзы со светом и туманом (`particles.wgsl`): туман — `fog^0,3`, а не `fog`.
pub const LENS_SHADER: f32 = 5.0;

/// Вид вершин декали на машине (`decals.vs`/`decals.ps`, `particles.wgsl`): текстура как есть, без света, туман — к цвету
/// тумана.
pub const DECAL_SHADER: f32 = 7.0;

/// Вид вершин занимает остаток от деления на `NEAR_FADE_STEP`, а частное — радиус гашения у камеры в дециметрах
/// (`particles.wgsl`, №249): лента `Poly`, выпущенная кольцом (`Mesh Radius`, луч фары `hlight_sm_vol.psys`), тает к
/// камере внутри кольца — от половины радиуса до нуля, как клубы завесы. Иначе камера в луче фары (свободная камера,
/// катсцена у машин ночью) видит ленты, срезанные ближней плоскостью, — клин света на полкадра, а при малейшем сдвиге
/// камеры полосы то входят в кадр, то нет. Снаружи кольца ленты как у оригинала.
pub const NEAR_FADE_STEP: f32 = 8.0;

/// `shader` вершины с радиусом гашения у камеры `near` (м), см. [`NEAR_FADE_STEP`].
fn with_near_fade(shader: f32, near: f32) -> f32 {
    shader + NEAR_FADE_STEP * (near * 10.0).round().max(0.0)
}

fn scan_f(e: &xml::Element, k: &str) -> Option<f32> {
    let v = e.attr(k)?.trim();
    // `sscanf("%f")`: число в начале строки.
    let end = v.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))).unwrap_or(v.len());
    v[..end].parse().ok().or_else(|| v.parse().ok())
}

fn scan_v(e: &xml::Element, k: &str) -> Option<Vec3> {
    let v: Vec<f32> = e.attr(k)?.split_whitespace().filter_map(|t| t.parse().ok()).collect();
    (v.len() >= 3).then(|| Vec3::new(v[0], v[1], v[2]))
}

fn flag(e: &xml::Element, k: &str, default: bool) -> bool {
    match e.attr(k).map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => v.parse::<f32>().map_or(default, |x| x != 0.0),
        None => default,
    }
}

fn read_worktime(e: &xml::Element) -> WorkTime {
    let (s, l, r) = (scan_f(e, "Phase").unwrap_or(0.0), scan_f(e, "EmitLength").unwrap_or(0.0), scan_f(e, "RepeatPeriod").unwrap_or(0.0));
    let length = l.max(0.0);
    WorkTime { start: s.max(0.0), length, repeat: if length > r { length } else { r } }
}

fn parse_mode(e: &xml::Element) -> Mode {
    match e.attr("WorkMode").map(str::trim) {
        Some("vel") => Mode::Vel,
        Some("accel") => Mode::Accel,
        Some("pos") => Mode::Pos,
        _ => Mode::Invalid,
    }
}

impl System {
    /// `ParticleSystem::Factory(fileName)` → `New(Class)` → `Read`.
    pub fn load(game: &Game, path: &str) -> Option<System> {
        let doc = xml::load(&game.resolve(path)).ok()?;
        let ps = if doc.name == "PS" { &doc } else { doc.child("PS")? };
        let class = match ps.attr("Class").map(str::trim) {
            Some("Quad") => Class::Quad,
            Some("GlowQuad") => Class::GlowQuad,
            Some("Sprite") => Class::Sprite,
            Some("Poly") | Some("Poly1") => Class::Poly,
            Some("StripAll") => Class::StripAll,
            Some("StripOne") => Class::StripOne,
            Some("LandSprite") => Class::LandSprite,
            Some("Rain") => Class::Rain,
            Some("Model") => Class::Model,
            Some("PhysicModel") => Class::PhysicModel,
            _ => Class::Base,
        };
        let mut s = System {
            texture_rank: 0,
            headlight_volume: false,
            class,
            colors: [UNDEFINED; TD],
            sizes: [0.3; TD],
            blend: Blend::AddSmooth,
            orient: true,
            scaleparts: 1.0,
            update_xform: false,
            sprite_angle: 0.0,
            tex_tiling: 1,
            texture: None,
            animation: None,
            shader: 0,
            trail_len: 15,
            have_trail: class == Class::StripAll,
            create_one: class == Class::StripOne,
            auto_mesh: true,
            mesh_radius: 5.0,
            points: 20,
            point1: Vec3::ZERO,
            point2: Vec3::ZERO,
            point2_max: Vec3::ZERO,
            forv: true,
            back: true,
            specific: false,
            parent_dep: 0.0,
            emitter: Emitter { emit_at_period: 10.0, wtime: WorkTime { start: 0.0, length: 1.0, repeat: 1.0 }, ..Default::default() },
            x0: [Force::default(); 3],
            x0_cst: Cst::Cart,
            pos: [Force::default(); 3],
            attrs: Vec::new(),
            model: ps.child("Model").and_then(|m| m.attr("Name")).unwrap_or("").trim().to_string(),
            lens: false,
        };
        // `ReadVolumeParams`: недостающие PosMin/PosMax берут границы скорости.
        if let Some(f) = ps.child("Force") {
            let (vmin, vmax) = (scan_v(f, "Min").unwrap_or(Vec3::ZERO), scan_v(f, "Max").unwrap_or(Vec3::ZERO));
            let (pmin, pmax) = (scan_v(f, "PosMin").unwrap_or(vmin), scan_v(f, "PosMax").unwrap_or(vmax));
            for i in 0..3 {
                s.x0[i] = Force { min: vmin[i], max: vmax[i], freq: std::f32::consts::FRAC_PI_2, sine: false };
                s.pos[i] = Force { min: pmin[i], max: pmax[i], ..Default::default() };
            }
            s.x0_cst = if f.attr("Type").map(str::trim) == Some("box") { Cst::Cart } else { Cst::Polar };
        }
        // `Emitter::ReadFromXmlNode`.
        if let Some(e) = ps.child("Emitter") {
            let n = |k: &str| scan_f(e, k).unwrap_or(0.0);
            let phase = n("Phase");
            s.emitter.ttl_min = n("ParticleAgeMin");
            s.emitter.ttl_max = n("ParticleAgeMax");
            s.emitter.emit_at_period = n("EmitAtPeriod");
            s.emitter.start = scan_f(e, "PhaseMax").unwrap_or(phase);
            s.emitter.wtime = read_worktime(e);
            if let Some(r) = scan_f(e, "ResetTime") {
                s.emitter.resettime = r;
            }
            s.emitter.local_stop = flag(e, "LocalStop", false);
            s.emitter.stop_time = scan_f(e, "StopTime").unwrap_or(0.0);
        }
        // `ReadRenderParams`.
        if let Some(r) = ps.child("Render") {
            s.texture = r.attr("Texture").map(str::trim).filter(|t| !t.is_empty()).map(|t| game.resolve(t));
            s.animation = s.texture.as_deref().and_then(|path| TextureAnimation::load(game, path));
            s.shader = scan_f(r, "ShaderType").map_or(0, |v| (v as i32).clamp(0, 3) as u8);
            if let Some(v) = scan_f(r, "ScaleParts") {
                s.scaleparts = v;
            }
            s.sprite_angle = scan_f(r, "SpriteAngle").unwrap_or(0.0);
            s.tex_tiling = scan_f(r, "TexTiling").map_or(1, |v| v as i32);
            s.blend = match scan_f(r, "BlendMode").map(|v| v as i32) {
                Some(0) => Blend::Add,
                Some(1) => Blend::Alpha,
                Some(3) => Blend::AddSigned,
                Some(_) => Blend::AddSmooth,
                None => Blend::AddSmooth,
            };
            s.update_xform = scan_f(r, "UpdateXForm").is_some_and(|v| v != 0.0);
            s.orient = scan_f(r, "Orient").is_none_or(|v| v != 0.0);
            s.trail_len = scan_f(r, "TrailLen").map_or(10, |v| (v as i32).min(MAX_TRAIL - 1));
            s.specific = flag(r, "Specific", false);
            if let Some(v) = scan_f(r, "ParentDependency") {
                s.parent_dep = v;
            }
        }
        // `ReadMeshParams`.
        if let Some(m) = ps.child("Mesh") {
            s.auto_mesh = flag(m, "Enable", false);
            s.forv = flag(m, "Forv", true);
            s.back = flag(m, "Back", false);
            s.points = scan_f(m, "Points").unwrap_or(0.0) as i32;
            s.mesh_radius = scan_f(m, "Radius").unwrap_or(0.0);
            s.point1 = scan_v(m, "Point1").unwrap_or(Vec3::ZERO);
            s.point2 = scan_v(m, "Point2").unwrap_or(Vec3::ZERO);
            s.point2_max = scan_v(m, "Point2Max").unwrap_or(s.point2);
        }
        // Ключи «k:<номер>» цвета и размера; потом пропуски цвета заполняются (`InterpolateColors`).
        if let Some(k) = ps.child("Keys") {
            for i in 0..TD {
                let key = format!("k:{i}");
                if let Some(c) = k.child("Color").and_then(|c| c.attr(&key)).and_then(|v| v.trim().parse::<i64>().ok()) {
                    s.colors[i] = c as i32 as u32;
                }
                if let Some(z) = k.child("Size").and_then(|c| scan_f(c, &key)) {
                    s.sizes[i] = z;
                }
            }
        }
        s.interpolate_colors();
        for a in ps.children_named("Attr") {
            let (force, em) = (a.child("Force"), a.child("Emitter"));
            let wtime = em.map(read_worktime).unwrap_or_default();
            let mode = em.map_or(Mode::Invalid, parse_mode);
            let emitter_on = em.and_then(|e| e.attr("EmitterOn")).is_some_and(|v| v.trim() == "1");
            let attr = match a.attr("Class").map(str::trim) {
                Some("Point") => {
                    let f = force.map_or(Force::default(), |f| Force { min: scan_f(f, "Min").unwrap_or(0.0), max: scan_f(f, "Max").unwrap_or(0.0), freq: std::f32::consts::FRAC_PI_2, sine: false });
                    Attr { kind: AttrKind::Point(f), wtime, mode, state: State::Off, emitter_on: false, force: [Force::default(); 3], org: force.and_then(|f| scan_v(f, "Pos")).unwrap_or(Vec3::ZERO), cst: Cst::Cart }
                }
                Some("Rotate") => {
                    let (mn, mx) = (force.and_then(|f| scan_v(f, "Min")).unwrap_or(Vec3::ZERO), force.and_then(|f| scan_v(f, "Max")).unwrap_or(Vec3::ZERO));
                    let fr = std::array::from_fn(|i| Force { min: mn[i], max: mx[i], freq: std::f32::consts::FRAC_PI_2, sine: false });
                    Attr { kind: AttrKind::Rotate, wtime, mode, state: State::Off, emitter_on, force: fr, org: Vec3::ZERO, cst: Cst::Cart }
                }
                Some("Space") => {
                    let (mn, mx) = (force.and_then(|f| scan_v(f, "Min")).unwrap_or(Vec3::ZERO), force.and_then(|f| scan_v(f, "Max")).unwrap_or(Vec3::ZERO));
                    // Периоды читаются, только когда задан FuncMode; ось без своего — период прежней (сначала 2).
                    let func = em.and_then(|e| e.attr("FuncMode")).map(str::trim).filter(|v| !v.is_empty());
                    let sine = func.is_some_and(|f| f != "rnd");
                    let mut period = 2.0f32;
                    let fr = std::array::from_fn(|i| {
                        if func.is_some() {
                            if let Some(p) = em.and_then(|e| scan_f(e, ["PeriodX", "PeriodY", "PeriodZ"][i])) {
                                period = p;
                            }
                        }
                        Force { min: mn[i], max: mx[i], freq: std::f32::consts::PI / period, sine }
                    });
                    let cst = if em.and_then(|e| e.attr("SystemMode")).map(str::trim) == Some("cart") { Cst::Cart } else { Cst::Polar };
                    Attr { kind: AttrKind::Space, wtime, mode, state: State::Off, emitter_on, force: fr, org: Vec3::ZERO, cst }
                }
                _ => continue,
            };
            s.attrs.push(attr);
        }
        Some(s)
    }

    /// Слот цвета с краями, как читает оригинал: -1 — биты `m_point2Max.z`, 20 и дальше — биты размеров.
    fn color_slot(&self, slot: i32) -> u32 {
        if slot < 0 {
            self.point2_max.z.to_bits()
        } else if slot >= TD as i32 {
            self.sizes.get(slot as usize - TD).map_or(0, |v| v.to_bits())
        } else {
            self.colors[slot as usize]
        }
    }

    fn color_keys(&self, slot: i32) -> (i32, i32) {
        let mut prev = slot;
        while prev >= 0 && self.color_slot(prev) == UNDEFINED {
            prev -= 1;
        }
        let mut next = slot;
        while next <= TD as i32 && self.color_slot(next) == UNDEFINED {
            next += 1;
        }
        (prev, next)
    }

    /// `BlendColorSlots`: по байтам, остаётся младший байт усечённого значения.
    fn blend_slots(&self, prev: i32, next: i32, tt: f64, fader: f64) -> u32 {
        let (a, b) = (self.color_slot(prev).to_le_bytes(), self.color_slot(next).to_le_bytes());
        let mut out = [0u8; 4];
        for i in 0..4 {
            let ch = ((b[i] as f64 - a[i] as f64) * tt + a[i] as f64) * fader;
            out[i] = ch as i64 as u8;
        }
        u32::from_le_bytes(out)
    }

    fn interpolate_colors(&mut self) {
        for slot in 0..TD {
            if self.colors[slot] != UNDEFINED {
                continue;
            }
            let (p, n) = self.color_keys(slot as i32);
            let tt = (slot as i32 - p) as f64 / (n - p) as f64;
            self.colors[slot] = self.blend_slots(p, n, tt, 1.0);
        }
    }

    /// `SetParticleColor`.
    fn particle_color(&self, p: &Particle, fader: f32) -> u32 {
        let life = (p.ttl - p.fade) / p.ttl;
        let i = ((life * TD as f32) as i32).clamp(0, TD as i32 - 1);
        let c = self.colors[i as usize];
        if c != UNDEFINED {
            return c;
        }
        let (prev, next) = self.color_keys(i);
        let tt = (life - prev as f32 * INV_TD) / ((next as f32 * INV_TD) - prev as f32 * INV_TD);
        self.blend_slots(prev, next, tt as f64, fader as f64)
    }

    /// ReTRUXX ParticleSystem::EmitScale. У локальных систем масштаб уже в матрице отрисовки.
    fn emission(&self, l: &List) -> (Mat3, f32) {
        let basis = Mat3::from_mat4(l.xform);
        let scale = l.world_scale();
        let orient = if scale == 1.0 { basis } else { basis * scale.recip() };
        (orient, if self.update_xform { self.scaleparts } else { self.scaleparts * scale })
    }

    /// `setParticleSize`.
    fn particle_size(&self, p: &Particle, emit_scale: f32) -> f32 {
        let life = (p.ttl - p.fade) / p.ttl;
        let mut slot = (life * TD as f32) as i32;
        let tt = (life - slot as f32 * INV_TD) * TD as f32;
        let size = if slot > TD as i32 - 2 {
            self.sizes[TD - 1]
        } else {
            slot = slot.max(0);
            (self.sizes[slot as usize + 1] - self.sizes[slot as usize]) * tt + self.sizes[slot as usize]
        };
        emit_scale * size
    }

    /// `ParticleSystem::Reset`.
    fn reset(&self, l: &mut List, rng: &mut Rng) {
        l.vel = Vec3::ZERO;
        l.rotvel = Vec3::ZERO;
        l.mrotvel = Vec3::ZERO;
        l.accel = Vec3::ZERO;
        l.rotaccel = Vec3::ZERO;
        l.origin = Vec3::ZERO;
        l.particles.clear();
        let r = Vec3::new(rng.unit(), rng.unit(), rng.unit());
        l.point2_max = (self.point2_max - self.point2) * r + self.point2;
        if self.auto_mesh {
            l.set_auto_mesh(self.points, self.mesh_radius, self.point1, l.point2_max);
        }
        l.time = 0.0;
        let dest = forces_cart(&self.pos, 0.0, rng);
        if !l.mesh.is_empty() {
            let last = l.mesh.len() as i32 - 1;
            (l.numvert, l.backflag) = if !self.forv && !self.back { (last, true) } else if self.forv { (0, false) } else { (last, true) };
        }
        l.start1 = (self.emitter.wtime.start - self.emitter.start) * rng.unit() + self.emitter.start;
        let (local, emit_scale) = self.emission(l);
        for a in &self.attrs {
            a.init_list(l, &local, self.orient, emit_scale, rng);
        }
        l.origin += dest;
    }

    /// `ParticleSystem::AddParticle` (RVA 0x8E9B00): частица в точке `pos` мира — в голову списка, жизнь от излучателя,
    /// притягиватели начальные; у локальной системы место — в осях узла.
    fn add_particle(&self, l: &mut List, pos: Vec3, rng: &mut Rng) {
        let mut p = Particle::default();
        p.fade = (self.emitter.ttl_max - self.emitter.ttl_min) * rng.unit() + self.emitter.ttl_min;
        p.time0 = l.time;
        let at = if self.update_xform { l.xform.inverse().transform_point3(pos) } else { pos - l.xform.w_axis.truncate() };
        p.dir = at.normalize_or_zero();
        p.locorigin = at;
        p.forigin = at;
        let (local, emit_scale) = self.emission(l);
        for a in &self.attrs {
            a.init_particle(&mut p, l.time, &local, self.orient, emit_scale, rng);
        }
        if !self.update_xform {
            p.vel += l.world_vel * self.parent_dep;
        }
        p.accel = Vec3::ZERO;
        p.rotaccel = Vec3::ZERO;
        p.ttl = p.fade;
        p.origin = l.xform.w_axis.truncate();
        p.size = self.particle_size(&p, emit_scale) * l.size_mul;
        p.clr = fade_alpha(self.particle_color(&p, 1.0), l.alpha_mul);
        l.particles.insert(0, p);
    }

    /// `ParticleSystem::MoveParticles` (RVA 0x8E6410): первые частицы списка — в точки `poses` мира по порядку.
    fn move_particles(&self, l: &mut List, poses: &[Vec3]) {
        let inverse = l.xform.inverse();
        for (p, &pos) in l.particles.iter_mut().zip(poses) {
            p.locorigin = if self.update_xform { inverse.transform_point3(pos) } else { pos - p.origin };
        }
    }

    /// `ParticleSystem::Update` и `PhysicModelPS::Update`.
    fn update(&mut self, l: &mut List, dt: f32, airflow: Option<Airflow>, rng: &mut Rng, splinters: &mut Vec<Splinter>) {
        if l.start1 > l.phase_time {
            l.update_called = true;
            l.phase_time += dt;
            return;
        }
        l.update_called = true;
        if self.emitter.resettime != 0.0 {
            if l.time <= self.emitter.resettime {
                if l.time == 0.0 {
                    self.reset(l, rng);
                    l.rand_shader = rng.range(0.0, 1.0);
                }
            } else {
                self.reset(l, rng);
                l.phase_time = 0.0;
                l.rand_shader = rng.range(0.0, 1.0);
            }
        }
        let (local, emit_scale) = self.emission(l);
        for a in &mut self.attrs {
            a.set_state(l.time);
        }
        if self.class == Class::PhysicModel {
            self.update_physic(l, dt, &local, emit_scale, rng, splinters);
            return;
        }
        let time = l.time;
        let origin = l.xform.w_axis.truncate();
        let inverse_local = (airflow.is_some() && self.update_xform).then(|| Mat3::from_mat4(l.xform).inverse());
        l.particles.retain_mut(|p| {
            for a in &self.attrs {
                a.affect_particle(p, time, &local, self.orient, emit_scale, rng);
            }
            self.emitter.local_stop(p, time);
            p.fade -= dt;
            if !(p.fade > 0.0) {
                return false;
            }
            if self.have_trail {
                // `TrailLen` системы — из данных: 0 и меньше давали `clamp(0, -1)` (№328).
                let idx = crate::cpp::clamp(((1.0 - p.fade / p.ttl) * (self.trail_len - 1) as f32) as i32, 0, self.trail_len - 1);
                if idx >= p.trail.len() as i32 && p.trail.len() < MAX_TRAIL as usize {
                    p.trail.push(Trail { origin: p.origin, locorigin: p.locorigin, size: p.size, clr: p.clr });
                }
            }
            p.step(dt);
            if self.update_xform {
                p.origin = origin;
            }
            if let Some(air) = airflow {
                let at = if self.update_xform { l.xform.transform_point3(p.locorigin) } else { p.origin + p.locorigin };
                // По мере рассеивания клуб всё быстрее подхватывает ветер, а порывы растягивают шлейф.
                let age = 1.0 - p.fade / p.ttl;
                let gust = air.gust_at(Vec2::new(at.x, at.z));
                let shift = air.velocity * (0.4 + 0.45 * age) * (0.65 + 0.95 * gust) * dt;
                let shift = Vec3::new(shift.x, 0.0, shift.y);
                if let Some(inverse) = inverse_local {
                    p.locorigin += inverse * shift;
                } else {
                    p.origin += shift;
                }
            }
            true
        });
        for a in &self.attrs {
            a.affect_list(l, &local, self.orient, emit_scale, rng);
        }
        l.step(dt);
        let emit = l.thin(self.emitter.emit(l.time as f64, dt));
        let survivors = l.particles.len();
        let target = survivors as u32 + emit;
        if (l.particles.len() as u32) < l.max_particles {
            loop {
                if l.particles.len() as u32 >= target {
                    break;
                }
                if !l.mesh.is_empty() {
                    let max = l.mesh.len() as i32 - 1;
                    let (f, b) = (self.forv, self.back);
                    if l.numvert > max && f && !b {
                        (l.numvert, l.backflag) = (0, false);
                    } else if l.numvert < 0 && !f && !b {
                        (l.numvert, l.backflag) = (max, true);
                    } else if l.numvert < 0 && !f && b {
                        (l.numvert, l.backflag) = (1, false);
                    } else if l.numvert > max && f && b {
                        (l.numvert, l.backflag) = (max - 1, true);
                    } else if l.numvert < 0 && f && b {
                        (l.numvert, l.backflag) = (1, false);
                    } else if l.numvert > max && !f && b {
                        (l.numvert, l.backflag) = (max - 1, false);
                    }
                }
                let mut p = Particle::default();
                p.fade = (self.emitter.ttl_max - self.emitter.ttl_min) * rng.unit() + self.emitter.ttl_min;
                if airflow.is_some() {
                    p.fade *= 1.8;
                }
                p.time0 = l.time;
                let dest = if self.x0_cst != Cst::Cart { forces_polar(&self.x0, l.time, rng) } else { forces_cart(&self.x0, l.time, rng) };
                let org = l.origin + dest;
                p.dir = org.normalize_or_zero();
                let mut at = org;
                if let Some(v) = l.mesh.get(l.numvert.clamp(0, (l.mesh.len() as i32 - 1).max(0)) as usize) {
                    at = l.origin + *v;
                }
                p.locorigin = at * emit_scale;
                p.forigin = p.locorigin;
                for a in &self.attrs {
                    a.init_particle(&mut p, l.time, &local, self.orient, emit_scale, rng);
                }
                if !self.update_xform {
                    p.vel += l.world_vel * self.parent_dep;
                }
                // Как в оригинале: ускорения обнуляются после притягивателей.
                p.accel = Vec3::ZERO;
                p.rotaccel = Vec3::ZERO;
                p.ttl = p.fade;
                p.origin = origin;
                l.particles.push(p);
                if l.backflag {
                    l.numvert -= 1;
                } else {
                    l.numvert += 1;
                }
                if !((!self.create_one || self.emitter.wtime.length == 0.1) && (l.particles.len() as u32) < l.max_particles) {
                    break;
                }
            }
        }
        // Новые частицы идут перед прежними, последняя рождённая — первой, как при вставке в начало.
        let born = l.particles.len() - survivors;
        if born != 0 {
            l.particles[survivors..].reverse();
            l.particles.rotate_right(born);
        }
        for (add, poses) in std::mem::take(&mut l.pending) {
            if add {
                for pos in poses {
                    self.add_particle(l, pos, rng);
                }
            } else {
                self.move_particles(l, &poses);
            }
        }
        for p in &mut l.particles {
            let c = self.particle_color(p, 1.0);
            let s = self.particle_size(p, emit_scale);
            let spread = if airflow.is_some() { 1.0 + 0.55 * (1.0 - p.fade / p.ttl) } else { 1.0 };
            p.clr = fade_alpha(c, l.alpha_mul / spread.powi(2));
            p.size = s * l.size_mul * spread;
        }
        l.time += dt;
        l.sprite_angle += self.sprite_angle * dt;
    }

    /// `PhysicModelPS::Update`: частицы только стареют; каждая — осколок `particleSplinter` с моделью и своей физикой.
    fn update_physic(&mut self, l: &mut List, dt: f32, local: &Mat3, emit_scale: f32, rng: &mut Rng, splinters: &mut Vec<Splinter>) {
        l.particles.retain_mut(|p| {
            p.fade -= dt;
            p.fade > 0.0
        });
        let target = l.particles.len() as u32 + self.emitter.emit(l.time as f64, dt);
        while (l.particles.len() as u32) < l.max_particles && (l.particles.len() as u32) < target {
            let mut p = Particle::default();
            p.fade = (self.emitter.ttl_max - self.emitter.ttl_min) * rng.unit() + self.emitter.ttl_min;
            p.time0 = l.time;
            let scale = ((self.sizes[1] - self.sizes[0]) * rng.unit() + self.sizes[0]) * self.scaleparts * l.world_scale();
            let min = self.sizes[0].min(self.sizes[1]);
            let ratio = scale / (self.scaleparts * min);
            let mass = self.sizes[2] * ratio * ratio * ratio;
            let dest = if self.x0_cst == Cst::Cart { forces_cart(&self.x0, l.time, rng) } else { forces_polar(&self.x0, l.time, rng) };
            let at = l.xform.transform_point3((l.origin + dest) * self.scaleparts);
            for a in &self.attrs {
                a.init_particle(&mut p, l.time, local, self.orient, emit_scale, rng);
            }
            // `rot.FromMatrix(xf.getInverse())`.
            let rot = Quat::from_mat3(local).inverse();
            splinters.push(Splinter { model: self.model.clone(), scale, mass, at, rot, vel: p.vel, spin: p.rotvel, life: (p.fade as i32) as f32 });
            p.ttl = p.fade;
            l.particles.insert(0, p);
        }
        l.time += dt;
    }
}

/// Осколок `particleSplinter` для боя: модель, масштаб, масса, место, поворот, скорость, вращение, жизнь (с).
#[derive(Clone, Debug)]
pub struct Splinter {
    pub model: String,
    pub scale: f32,
    pub mass: f32,
    pub at: Vec3,
    pub rot: Quat,
    pub vel: Vec3,
    pub spin: Vec3,
    pub life: f32,
}

#[derive(Clone, Copy, Debug, Default)]
struct Trail {
    origin: Vec3,
    locorigin: Vec3,
    size: f32,
    clr: u32,
}

#[derive(Clone, Debug, Default)]
struct Particle {
    locorigin: Vec3,
    origin: Vec3,
    rotvel: Vec3,
    rotaccel: Vec3,
    vel: Vec3,
    accel: Vec3,
    dir: Vec3,
    size: f32,
    clr: u32,
    forigin: Vec3,
    trail: Vec<Trail>,
    time0: f32,
    fade: f32,
    ttl: f32,
}

impl Particle {
    /// `Particle::Step`: вращающаяся частица поворачивает своё место углами шага (`rotY * rotX * rotZ`).
    fn step(&mut self, dt: f32) {
        self.vel += self.accel * dt;
        self.locorigin += self.vel * dt;
        self.rotvel += self.rotaccel * dt;
        if self.rotvel.length_squared() > 0.0000001 {
            let m = Mat3::from_rotation_z(dt * self.rotvel.z) * Mat3::from_rotation_x(dt * self.rotvel.x) * Mat3::from_rotation_y(dt * self.rotvel.y);
            self.locorigin = m * self.locorigin;
        }
        self.accel = Vec3::ZERO;
        self.rotaccel = Vec3::ZERO;
    }
}

/// Список частиц узла (`ParticlesList`).
#[derive(Clone, Debug)]
struct List {
    prefab_scale: Vec3,
    particles: Vec<Particle>,
    max_particles: u32,
    xform: Mat4,
    time: f32,
    sprite_angle: f32,
    update_called: bool,
    mesh: Vec<Vec3>,
    vel: Vec3,
    accel: Vec3,
    origin: Vec3,
    rotvel: Vec3,
    mrotvel: Vec3,
    rotaccel: Vec3,
    world_vel: Vec3,
    /// Сколько прошло с последнего сдвига узла: физика идёт ровным шагом, а кадры — чаще, и узел на машине стоит
    /// по нескольку кадров и прыгает на шаг; скорость узла — сдвиг за время между сдвигами, а не за кадр.
    since_move: f32,
    rand_shader: f32,
    phase_time: f32,
    start1: f32,
    point2_max: Vec3,
    numvert: i32,
    backflag: bool,
    /// Сколько раз подряд список оказался пуст (`SgParticlesNode::m_Parts0Times`).
    empty_times: u32,
    /// Узел `SgParticlesOpaqueNode`: рисуется раньше прозрачных.
    opaque: bool,
    /// Смещение от узла до передней поверхности стекла вдоль оси фары, в осях узла.
    glow_forward: f32,
    /// Шар частиц в мире после хода (середина, радиус с размером частиц): по нему кадр не строит невидимое.
    bounds: (Vec3, f32),
    /// Просьбы боя к частицам до следующего хода (`PROP_PS_ADD_PARTICLES`, `PROP_PS_MOVE_PARTICLES`): у оригинала узел
    /// успевает сделать `Reset` первым `Think`, а пуля добавляет частицы потом. Здесь узел и просьба приходят в одном
    /// `sync` — ход применяет их после своего `Reset`, иначе он бы их выбросил.
    pending: Vec<(bool, Vec<Vec3>)>,
    /// Доля рождения частиц (`Particles::set_density`, сила дождя при смене погоды, №279) и дробный остаток рождений.
    density: f32,
    born_carry: f32,
    /// Множители размера и альфы колёсной пыли (№257) и признак, что на неё действует улучшенный ветер (№480).
    size_mul: f32,
    alpha_mul: f32,
    wheel_dust: bool,
}

impl List {
    fn world_scale(&self) -> f32 {
        let scale = self.xform.x_axis.truncate().length();
        if scale <= 0.0 || (scale - 1.0).abs() < 1e-4 { 1.0 } else { scale }
    }

    fn scaled(xform: Mat4, scale: Vec3) -> Mat4 {
        if scale == Vec3::ONE { xform } else { xform * Mat4::from_scale(scale) }
    }

    fn new(xform: Mat4, prefab_scale: Vec3) -> List {
        let xform = Self::scaled(xform, prefab_scale);
        List {
            prefab_scale,
            particles: Vec::new(),
            max_particles: LIST_MAX,
            xform,
            time: 0.0,
            sprite_angle: 0.0,
            update_called: false,
            mesh: Vec::new(),
            vel: Vec3::ZERO,
            accel: Vec3::ZERO,
            origin: Vec3::ZERO,
            rotvel: Vec3::ZERO,
            mrotvel: Vec3::ZERO,
            rotaccel: Vec3::ZERO,
            world_vel: Vec3::ZERO,
            since_move: 0.0,
            rand_shader: 0.0,
            phase_time: 0.0,
            start1: 0.0,
            point2_max: Vec3::ZERO,
            numvert: 0,
            backflag: false,
            empty_times: 0,
            opaque: false,
            glow_forward: 0.0,
            bounds: (xform.w_axis.truncate(), f32::INFINITY),
            pending: Vec::new(),
            density: 1.0,
            born_carry: 0.0,
            size_mul: 1.0,
            alpha_mul: 1.0,
            wheel_dust: false,
        }
    }

    /// Рождений за ход с долей `density` (при 1 — как у оригинала).
    fn thin(&mut self, emit: u32) -> u32 {
        if self.density >= 1.0 {
            return emit;
        }
        let born = emit as f32 * self.density.max(0.0) + self.born_carry;
        self.born_carry = born.fract();
        born as u32
    }

    /// Шар частиц в мире (как их ставит `Particles::render`): середина коробки и радиус до дальнего угла плюс самая
    /// крупная частица с запасом (полосы и хвосты тянутся от неё).
    fn update_bounds(&mut self, sys: &System) {
        if self.particles.is_empty() {
            self.bounds = (self.xform.w_axis.truncate(), 0.0);
            return;
        }
        let m = self.xform;
        let scale = if sys.update_xform { self.world_scale().max(1.0) } else { 1.0 };
        let (mut lo, mut hi, mut size) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN), 0.0f32);
        for p in &self.particles {
            let w = if sys.update_xform { m.transform_point3(p.locorigin) } else { p.origin + p.locorigin };
            lo = lo.min(w);
            hi = hi.max(w);
            size = size.max(p.size);
        }
        let center = (lo + hi) * 0.5;
        self.bounds = (center, (hi - center).length() + size * scale * 2.0 + 2.0);
    }

    /// `SetAutoMeshEmitterPoints`: точки поровну от `p1` до `p2`, а с радиусом — кольцо в плоскости x/z.
    fn set_auto_mesh(&mut self, n: i32, radius: f32, p1: Vec3, p2: Vec3) {
        self.mesh.clear();
        let n = n.max(0) as usize;
        if n == 0 {
            return;
        }
        if radius == 0.0 {
            self.mesh.push(p1);
            if n > 2 {
                let delta = (p2 - p1) * (1.0 / (n - 1) as f32);
                for i in 1..n - 1 {
                    self.mesh.push(p1 + delta * i as f32);
                }
            }
            if n > 1 {
                self.mesh.push(p2);
            }
        } else {
            for i in 0..n {
                let a = i as f64 * std::f32::consts::TAU as f64 / n as f64;
                self.mesh.push(Vec3::new((a.cos() * radius as f64) as f32, 0.0, (a.sin() * radius as f64) as f32));
            }
        }
    }

    /// `ParticlesList::Step`.
    fn step(&mut self, dt: f32) {
        self.vel += self.accel * dt;
        self.origin += self.vel * dt;
        self.mrotvel += self.rotaccel * dt;
        self.rotvel += self.mrotvel * dt;
        self.accel = Vec3::ZERO;
        self.rotaccel = Vec3::ZERO;
    }
}

/// Вершина частиц для рендера: место в мире, цвет D3DCOLOR (байты B, G, R, A), текстурные координаты, шейдер.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub color: u32,
    pub uv: [f32; 2],
    pub shader: f32,
    pub glow_depth: f32,
}

/// Кусок вершин одной текстуры и смешивания.
#[derive(Clone, Debug)]
pub struct Draw {
    pub texture: Option<PathBuf>,
    pub blend: Blend,
    pub soft_glow: bool,
    pub first: u32,
    pub count: u32,
}

/// Кадр частиц: треугольники, куски и модели частиц (модель, матрица).
#[derive(Default)]
pub struct Frame {
    pub vertices: Vec<Vertex>,
    pub draws: Vec<Draw>,
    pub models: Vec<(String, Mat4)>,
}

/// Узел эффекта: списки частиц его систем, матрица, убирается ли сам, когда опустеет, сколько ему жить.
struct Node {
    lists: Vec<(usize, List)>,
    xform: Mat4,
    remove_if_free: bool,
    ttl: Option<f32>,
    parent: Option<(usize, Mat4)>,
}

/// Высоты мира для пятен на земле и спрайтов на воде.
pub struct Ground {
    pub terrain: crate::level::Terrain,
    pub water: crate::level::Water,
    /// Треугольники полотна дорог по клеткам 32 м (`RoadManager::RenderRoads` с `RRT_FOR_SPRITE`).
    roads: HashMap<(i32, i32), Vec<[Vec3; 3]>>,
}

/// Клетка дорог для пятен на земле, м.
const ROAD_CELL: f32 = 32.0;

impl Ground {
    pub fn on_road(&self, p: glam::Vec2) -> bool {
        let cell = (p / ROAD_CELL).floor().as_ivec2();
        self.roads.get(&(cell.x, cell.y)).is_some_and(|tris| tris.iter().any(|t| {
            let [a, b, c] = t.map(|v| glam::Vec2::new(v.x, v.z));
            let ab = b - a;
            let ac = c - a;
            let det = ab.perp_dot(ac);
            if det.abs() < 1e-5 {
                return false;
            }
            let u = (p - a).perp_dot(ac) / det;
            let v = ab.perp_dot(p - a) / det;
            u >= 0.0 && v >= 0.0 && u + v <= 1.0
        }))
    }

    pub fn new(level: &crate::level::Level) -> Ground {
        let mut roads: HashMap<(i32, i32), Vec<[Vec3; 3]>> = HashMap::new();
        for b in level.roads.iter().filter(|b| b.ground) {
            for t in b.indices.chunks_exact(3) {
                let tri = [0, 1, 2].map(|i| Vec3::from(b.vertices[t[i] as usize].pos));
                let lo = tri[0].min(tri[1]).min(tri[2]);
                let hi = tri[0].max(tri[1]).max(tri[2]);
                for cx in (lo.x / ROAD_CELL).floor() as i32..=(hi.x / ROAD_CELL).floor() as i32 {
                    for cz in (lo.z / ROAD_CELL).floor() as i32..=(hi.z / ROAD_CELL).floor() as i32 {
                        roads.entry((cx, cz)).or_default().push(tri);
                    }
                }
            }
        }
        Ground { terrain: level.terrain.clone(), water: level.water.clone(), roads }
    }
}

/// Сервер частиц и узлы эффектов (`ParticlesServer` + `SgParticlesNode`).
pub struct Particles {
    /// Уникальные пути в порядке PathBuf::cmp; одинаковые пути систем имеют общий ранг.
    textures: Vec<Option<PathBuf>>,
    files: HashMap<String, String>,
    systems: Vec<System>,
    by_id: HashMap<String, Option<usize>>,
    nodes: HashMap<u64, Node>,
    /// Эффекты конкретной модели: перемещение части не должно обходить все эффекты карты.
    children: HashMap<usize, std::collections::HashSet<u64>>,
    rng: Rng,
    next_key: u64,
    pub splinters: Vec<Splinter>,
    ground: Option<Ground>,
    /// Сколько миллисекунд ещё не отдано частицам (шаг — целые мс, как `Think`).
    pending_ms: u32,
    /// Размер точки экрана на расстоянии 1 от камеры (`2·tg(fov/2) / высота`): линии дождя толщиной в точку.
    pub pixel: f32,
}

/// Номера узлов: свои у разовых эффектов и узлов карты — с этого числа (номера точек моделей идут с 1).
const OWN_KEYS: u64 = 1 << 56;
pub const WORLD_KEYS: u64 = 1 << 57;

impl Particles {
    pub fn ground(&self) -> Option<&Ground> {
        self.ground.as_ref()
    }

    /// Имена систем: `<ParticlesServer><Item id file>` из `commonservers.xml` и `servers.xml` карты (первое имя
    /// остаётся, как `AddItem` с уже известным именем).
    pub fn new(game: &Game, map_dir: Option<&std::path::Path>, ground: Option<Ground>) -> Particles {
        let mut files = HashMap::new();
        let mut paths = vec![game.root.join("data/models/commonservers.xml")];
        if let Some(d) = map_dir {
            paths.push(crate::level::map_file(d, "servers.xml"));
        }
        for p in paths {
            let Ok(doc) = xml::load(&p) else { continue };
            for s in std::iter::once(&doc).chain(doc.children.iter()).filter(|e| e.name == "ParticlesServer") {
                for it in s.children_named("Item") {
                    if let (Some(id), Some(f)) = (it.attr("id"), it.attr("file")) {
                        files.entry(id.trim().to_ascii_uppercase()).or_insert_with(|| f.trim().to_string());
                    }
                }
            }
        }
        Particles { textures: Vec::new(), files, systems: Vec::new(), by_id: HashMap::new(), nodes: HashMap::new(), children: HashMap::new(), rng: Rng(0), next_key: OWN_KEYS, splinters: Vec::new(), ground, pending_ms: 0, pixel: 0.002 }
    }

    /// Все системы карты заранее (на заставке): разбор `.psys` посреди боя давал фриз на первом эффекте каждого вида.
    /// Возвращает их текстуры и модели частиц — рендеру, чтобы и их загрузить заранее.
    pub fn preload(&mut self, game: &Game) -> (Vec<std::path::PathBuf>, Vec<String>) {
        let mut ids: Vec<String> = self.files.keys().cloned().collect();
        ids.sort();
        let (mut textures, mut models) = (Vec::new(), Vec::new());
        for id in ids {
            let Some(s) = self.system(game, &id) else { continue };
            let sys = &self.systems[s];
            let frames = sys.animation.as_ref().map_or(sys.texture.as_slice(), |a| a.frames.as_slice());
            for t in frames {
                if !textures.contains(t) {
                    textures.push(t.clone());
                }
            }
            if !sys.model.is_empty() && !models.contains(&sys.model) {
                models.push(sys.model.clone());
            }
        }
        (textures, models)
    }

    fn system(&mut self, game: &Game, id: &str) -> Option<usize> {
        let key = id.trim().to_ascii_uppercase();
        if let Some(&s) = self.by_id.get(&key) {
            return s;
        }
        let loaded = self.files.get(&key).and_then(|f| crate::perf::disk(crate::perf::Disk::Particles, || System::load(game, f))).map(|mut s| {
            s.lens = key.starts_with("PS_LENS");
            s.headlight_volume = matches!(key.as_str(), "PS_HLIGHT_VOL" | "PS_HLIGHT_SM_VOL");
            s.texture_rank = match self.textures.binary_search(&s.texture) {
                Ok(rank) => rank,
                Err(rank) => {
                    self.textures.insert(rank, s.texture.clone());
                    for previous in &mut self.systems {
                        if previous.texture_rank >= rank { previous.texture_rank += 1; }
                    }
                    rank
                }
            };
            self.systems.push(s);
            self.systems.len() - 1
        });
        if loaded.is_none() {
            eprintln!("частицы: нет системы {id}");
        }
        self.by_id.insert(key, loaded);
        loaded
    }

    /// Узел эффекта с системами `ids` (дети `SgParticlesNode` заготовки; `true` — `SgParticlesOpaqueNode`) на матрице
    /// `xform`; `key` — номер узла (`None` — свой). Пустой — не заводится.
    pub fn spawn(&mut self, game: &Game, key: Option<u64>, ids: &[crate::effects::ParticleNode], xform: Mat4, remove_if_free: bool) -> Option<u64> {
        let lists: Vec<(usize, List)> = ids
            .iter()
            .filter_map(|node| {
                let mut l = List::new(xform, node.scale);
                l.opaque = node.opaque;
                self.system(game, &node.id).map(|s| (s, l))
            })
            .collect();
        if lists.is_empty() {
            return None;
        }
        let key = key.unwrap_or_else(|| {
            self.next_key += 1;
            self.next_key
        });
        self.remove_node(key);
        self.nodes.insert(key, Node { lists, xform, remove_if_free, ttl: None, parent: None });
        Some(key)
    }

    /// Родитель узла остаётся и после `DeleteEffectNode(..., false)` оригинала.
    pub fn attach(&mut self, key: u64, handle: usize, local: Mat4) {
        if let Some((previous, _)) = self.nodes.get(&key).and_then(|n| n.parent) {
            self.unlink_child(previous, key);
        }
        if let Some(n) = self.nodes.get_mut(&key) {
            n.parent = Some((handle, local));
            self.children.entry(handle).or_default().insert(key);
        }
    }

    /// Сместить свечение фары к стеклу. Объёмный луч остаётся на исходной точке.
    pub fn place_glow_on_lens(&mut self, key: u64, distance: f32) {
        if let Some(n) = self.nodes.get_mut(&key) {
            for (s, l) in &mut n.lists {
                if self.systems[*s].class == Class::GlowQuad {
                    l.glow_forward = distance;
                }
            }
        }
    }

    fn unlink_child(&mut self, handle: usize, key: u64) {
        if let Some(keys) = self.children.get_mut(&handle) {
            keys.remove(&key);
            if keys.is_empty() { self.children.remove(&handle); }
        }
    }

    fn remove_node(&mut self, key: u64) {
        if let Some((handle, _)) = self.nodes.remove(&key).and_then(|n| n.parent) {
            self.unlink_child(handle, key);
        }
    }

    pub fn move_parent(&mut self, handle: usize, world: Option<Mat4>) {
        let Some(keys) = self.children.get(&handle) else { return };
        for key in keys {
            if let Some(n) = self.nodes.get_mut(key) {
                let Some((_, local)) = n.parent else { continue };
                if let Some(world) = world {
                    n.xform = world * local;
                } else {
                    n.parent = None;
                }
            }
        }
        if world.is_none() { self.children.remove(&handle); }
    }

    /// Эффект с временем жизни (`CreateNode` с TTL).
    pub fn set_ttl(&mut self, key: u64, secs: f32) {
        if let Some(n) = self.nodes.get_mut(&key) {
            n.ttl = Some(secs);
        }
    }

    pub fn move_to(&mut self, key: u64, xform: Mat4) {
        if let Some(n) = self.nodes.get_mut(&key) {
            n.xform = xform;
        }
    }

    /// `PROP_PS_ADD_PARTICLES` всем системам узла (`ParticlesServer::AddParticles`): по частице в каждую точку мира.
    pub fn add_particles(&mut self, key: u64, poses: &[Vec3]) {
        if let Some(n) = self.nodes.get_mut(&key) {
            for (_, l) in &mut n.lists {
                l.pending.push((true, poses.to_vec()));
            }
        }
    }

    /// `PROP_PS_MOVE_PARTICLES` всем системам узла (`ParticlesServer::MoveParticles`): первые частицы — в точки мира.
    pub fn move_particles(&mut self, key: u64, poses: &[Vec3]) {
        if let Some(n) = self.nodes.get_mut(&key) {
            for (_, l) in &mut n.lists {
                l.pending.push((false, poses.to_vec()));
            }
        }
    }

    /// `SgParticlesNode::Restart`: живые частицы выбрасываются, эффект начинается заново.
    pub fn restart(&mut self, key: u64) {
        if let Some(n) = self.nodes.get_mut(&key) {
            for (s, l) in &mut n.lists {
                self.systems[*s].reset(l, &mut self.rng);
            }
        }
    }

    /// `DeleteEffectNode`: сразу — узел пропадает; иначе `CanBeFree` (новых частиц нет) и узел уходит, когда опустеет.
    pub fn stop(&mut self, key: u64, immediate: bool) {
        if immediate {
            self.remove_node(key);
        } else if let Some(n) = self.nodes.get_mut(&key) {
            for (_, l) in &mut n.lists {
                l.max_particles = 0;
            }
            n.remove_if_free = true;
        }
    }

    /// Доля рождения частиц узла (0…1): сила дождя при смене погоды (№279).
    pub fn set_density(&mut self, key: u64, density: f32) {
        if let Some(n) = self.nodes.get_mut(&key) {
            for (_, l) in &mut n.lists {
                l.density = density;
            }
        }
    }

    /// Пометить дымовые системы колёсной пыли, в том числе для переноса ветром после отпускания узла.
    pub fn set_wheel_dust(&mut self, key: u64, size: f32, alpha: f32) {
        if let Some(n) = self.nodes.get_mut(&key) {
            for (_, l) in &mut n.lists {
                (l.size_mul, l.alpha_mul, l.wheel_dust) = (size, alpha, true);
            }
        }
    }

    pub fn node_is_free(&self, key: u64) -> bool {
        self.nodes.get(&key).is_none_or(|n| n.lists.iter().all(|(_, l)| l.empty_times > 2))
    }

    /// Число живых частиц узла (отладка пыли, `EXM_DEBUG_DUST`).
    pub fn node_particles(&self, key: u64) -> usize {
        self.nodes.get(&key).map_or(0, |n| n.lists.iter().map(|(_, l)| l.particles.len()).sum())
    }

    pub fn count(&self) -> (usize, usize) {
        (self.nodes.len(), self.nodes.values().flat_map(|n| n.lists.iter()).map(|(_, l)| l.particles.len()).sum())
    }

    /// Ход частиц на `ms` миллисекунд (`SgParticlesNode::Think` → `UpdateItem`): скорость узла — по сдвигу его матрицы.
    pub fn update(&mut self, ms: u32, airflow: Option<Airflow>) {
        self.pending_ms += ms;
        let ms = std::mem::take(&mut self.pending_ms);
        if ms == 0 {
            return;
        }
        let dt = ms as f32 * 0.001;
        let mut keys: Vec<u64> = self.nodes.keys().copied().collect();
        keys.sort_unstable();
        let mut gone = Vec::new();
        for key in keys {
            let Some(n) = self.nodes.get_mut(&key) else { continue };
            let mut free = true;
            for (s, l) in &mut n.lists {
                // `m_worldVel` = сдвиг / время (`ServerParticles::UpdateItem`). У оригинала мир шагал каждый кадр; здесь
                // физика — шагом 1/60 с, и сдвиг за кадр то нулевой, то целый шаг: скорость бралась то 0, то двойной, и
                // частицы с `ParentDependency` (выхлоп) разлетались вперёд и назад. Сдвиг делится на время с прошлого сдвига,
                // а между сдвигами скорость держится (стоящий дольше 0,1 с узел — стоит).
                let moved = n.xform.w_axis.truncate() - l.xform.w_axis.truncate();
                l.since_move += dt;
                if !l.update_called {
                    l.world_vel = Vec3::ZERO;
                    l.since_move = 0.0;
                } else if moved != Vec3::ZERO {
                    l.world_vel = moved / l.since_move;
                    l.since_move = 0.0;
                } else if l.since_move > 0.1 {
                    l.world_vel = Vec3::ZERO;
                }
                l.xform = List::scaled(n.xform, l.prefab_scale);
                let dust_airflow = if l.wheel_dust { airflow } else { None };
                self.systems[*s].update(l, dt, dust_airflow, &mut self.rng, &mut self.splinters);
                l.update_bounds(&self.systems[*s]);
                // `IsFree`: пуст больше двух раз. Пока фаза запуска не прошла, список пуст по праву — не в счёт.
                if l.particles.is_empty() && l.start1 <= l.phase_time {
                    l.empty_times += 1;
                } else if l.wheel_dust {
                    // Паузы рождения у стоящего колеса не считаются после появления новой пыли.
                    l.empty_times = 0;
                }
                free &= l.empty_times > 2;
            }
            if let Some(t) = n.ttl.as_mut() {
                *t -= dt;
                if *t <= 0.0 {
                    gone.push(key);
                    continue;
                }
            }
            if n.remove_if_free && free {
                gone.push(key);
            }
        }
        for k in gone {
            self.remove_node(k);
        }
    }

    /// Модели частиц (`ModelPS`) — модель и матрица на частицу.
    pub fn models(&self) -> Vec<(String, Mat4)> {
        let mut out = Frame::default();
        let mut keys: Vec<&u64> = self.nodes.keys().collect();
        keys.sort_unstable();
        for k in keys {
            for (s, l) in &self.nodes[k].lists {
                if self.systems[*s].class == Class::Model {
                    self.render(&self.systems[*s], l, Vec3::ZERO, Vec3::X, Vec3::Y, &mut out);
                }
            }
        }
        out.models
    }

    /// Вершины кадра (`RenderNodeSet`: системы по шейдеру и текстуре, каждая — своим `Render`).
    /// `view` — плоскости пирамиды камеры (нормаль внутрь), взгляд и глубина конца тумана: списки вне их не строятся.
    pub fn frame(&self, camera: Vec3, right: Vec3, up: Vec3, view: Option<(&[glam::Vec4; 4], Vec3, f32)>, ultra_lights: bool) -> Frame {
        let mut out = Frame::default();
        // Непрозрачные узлы — в проходе статики, раньше всех прозрачных (`SceneGraph::Render`).
        let mut order: Vec<(bool, u8, usize, u64, usize)> = Vec::new();
        for (&k, n) in &self.nodes {
            for (i, (s, l)) in n.lists.iter().enumerate() {
                // render всё равно пропускает эти списки: не сортировать погасшие и ещё не начавшиеся эффекты.
                if l.start1 > l.phase_time || l.particles.is_empty() { continue; }
                if let Some((planes, forward, far)) = view {
                    let (c, r) = l.bounds;
                    let c = c + l.xform.y_axis.truncate() * l.glow_forward;
                    let inside = planes.iter().all(|p| p.truncate().dot(c) + p.w >= -r) && (c - camera).dot(forward) - r <= far;
                    if !inside {
                        continue;
                    }
                }
                let sys = &self.systems[*s];
                if ultra_lights && sys.headlight_volume {
                    continue;
                }
                order.push((!l.opaque, sys.shader, sys.texture_rank, k, i));
            }
        }
        order.sort();
        let total: usize = order.iter().map(|&(_, _, _, k, i)| self.nodes[&k].lists[i].1.particles.len()).sum();
        out.vertices.reserve(total * 6);
        for (_, _, _, k, i) in order {
            let n = &self.nodes[&k];
            let (s, l) = &n.lists[i];
            self.render(&self.systems[*s], l, camera, right, up, &mut out);
        }
        out
    }

    /// Номер системы `id` (загружается при первой просьбе) — для своих билбордов (`billboards`).
    pub fn system_index(&mut self, game: &Game, id: &str) -> Option<usize> {
        self.system(game, id)
    }

    /// Билборды к камере текстурой, смешиванием и светом системы `sys` — клубы дымовой завесы (`smoke.rs`): середина,
    /// половина стороны, цвет D3DCOLOR. Рисуются в данном порядке (дальние — раньше).
    pub fn billboards(&self, sys: usize, items: &[(Vec3, f32, u32)], right: Vec3, up: Vec3, out: &mut Frame) {
        let Some(s) = self.systems.get(sys) else { return };
        let q = [-up - right, -up + right, right + up, up - right];
        let mut v = Vec::with_capacity(items.len() * 6);
        for &(o, size, clr) in items {
            Self::quad(&mut v, q.map(|c| o + c * size), [clr; 4], [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]], s.shader as f32);
        }
        Self::push(out, s, 0.0, &v);
    }

    fn push(out: &mut Frame, sys: &System, seconds: f32, verts: &[Vertex]) {
        if verts.is_empty() {
            return;
        }
        let first = out.vertices.len() as u32;
        out.vertices.extend_from_slice(verts);
        let texture = sys.animation.as_ref().map(|a| a.frame(seconds)).or(sys.texture.as_ref());
        let soft_glow = verts[0].glow_depth > 0.0;
        if let Some(d) = out.draws.last_mut().filter(|d| d.texture.as_ref() == texture && d.blend == sys.blend && d.soft_glow == soft_glow && d.first + d.count == first) {
            d.count += verts.len() as u32;
            return;
        }
        out.draws.push(Draw { texture: texture.cloned(), blend: sys.blend, soft_glow, first, count: verts.len() as u32 });
    }

    /// Четырёхугольник двумя треугольниками (`FillQuadTriangles`: v, v+1, v+2 и v+2, v+3, v).
    #[inline]
    fn quad(v: &mut Vec<Vertex>, p: [Vec3; 4], clr: [u32; 4], uv: [[f32; 2]; 4], shader: f32) {
        // Одним куском: шесть вершин по отдельности стоили проверки ёмкости на каждую (дождь — тысячи частиц в кадре).
        let at = |i: usize| Vertex { pos: p[i].to_array(), color: clr[i], uv: uv[i], shader, glow_depth: 0.0 };
        v.extend_from_slice(&[at(0), at(1), at(2), at(2), at(3), at(0)]);
    }

    /// `addStripePart`: полоса от `org0` до `org1`, раздвинутая поперёк взгляда на свой размер; со второго отрезка
    /// ближний край — дальний край прежнего.
    #[allow(clippy::too_many_arguments)]
    fn stripe(v: &mut Vec<Vertex>, prev_up: &mut Vec3, gorg0: Vec3, gorg1: Vec3, org0: Vec3, org1: Vec3, sz0: f32, sz1: f32, c0: u32, c1: u32, cam: Vec3, uv: [f32; 4], idx: usize, shader: f32) {
        let dir = org1 - org0;
        let side = |g: Vec3, s: f32| dir.cross(g - cam).normalize_or_zero() * s;
        let up1 = side(gorg1, sz1);
        let up0 = if idx > 0 { *prev_up } else { side(gorg0, sz0) };
        *prev_up = up1;
        let [u0, v0, u1, v1] = uv;
        Self::quad(v, [org0 - up0, org0 + up0, org1 + up1, org1 - up1], [c0, c0, c1, c1], [[u0, v0], [u1, v0], [u1, v1], [u0, v1]], shader);
    }

    fn render(&self, sys: &System, l: &List, cam: Vec3, right: Vec3, up: Vec3, out: &mut Frame) {
        if l.start1 > l.phase_time || l.particles.is_empty() {
            return;
        }
        let sh = sys.shader as f32;
        let m = l.xform;
        let local = sys.update_xform;
        // Место частицы в мире: под матрицей узла или `origin + locorigin`.
        let world = |p: &Particle| if local { m.transform_point3(p.locorigin) } else { p.origin + p.locorigin };
        let scale = if local { l.world_scale() } else { 1.0 };
        let mut v = Vec::with_capacity(l.particles.len() * 6);
        match sys.class {
            Class::Quad | Class::GlowQuad => {
                let mut dir_scale = 1.0;
                if sys.class == Class::GlowQuad && sys.forv {
                    // `DirScale`: верх направления на камеру (в осях узла, если он локальный); снизу — не видно.
                    let c = if local { m.inverse().transform_point3(cam) } else { cam };
                    dir_scale = c.normalize_or_zero().y;
                    if dir_scale <= 0.0 {
                        return;
                    }
                }
                let q = [-up - right, -up + right, right + up, up - right];
                // Блик линзы — не меньше `LENS_MIN_PX` точек экрана (`pixel` — точка на расстоянии 1); свет с туманом
                // у него — свой вид вершин 5 (`particles.wgsl`: туман мягче, дальние фары не тают раньше машин).
                let lens = sys.lens;
                let lens_min = if lens { self.pixel * LENS_MIN_PX * 0.5 } else { 0.0 };
                let sh = if lens && sys.shader == 1 { LENS_SHADER } else { sh };
                let soften = sys.class == Class::GlowQuad;
                for p in &l.particles {
                    let o = world(p) + m.y_axis.truncate() * l.glow_forward;
                    let s = (p.size * dir_scale * scale).max(o.distance(cam) * lens_min * dir_scale.min(1.0));
                    Self::quad(&mut v, q.map(|c| o + c * s), [p.clr; 4], [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]], sh);
                    if soften {
                        // Толщина ближней части ореола зависит от его размера до углового гашения.
                        // Ограничиваем её, чтобы препятствие перед огнём закрывало его по силуэту.
                        let depth = (p.size * scale * 0.5).clamp(0.01, 0.25);
                        let start = v.len() - 6;
                        for vertex in &mut v[start..] {
                            vertex.glow_depth = depth;
                        }
                    }
                }
                Self::push(out, sys, l.time, &v);
            }
            Class::Sprite => {
                let rot = Mat3::from_rotation_y(l.sprite_angle);
                let q = [Vec3::new(1.0, 0.0, -1.0), Vec3::new(1.0, 0.0, 1.0), Vec3::new(-1.0, 0.0, 1.0), Vec3::new(-1.0, 0.0, -1.0)].map(|c| rot * c);
                for p in &l.particles {
                    let mut o = if local { p.locorigin } else { p.origin + p.locorigin };
                    if sys.specific {
                        // На поверхности воды (`getWaterHeight`).
                        let w = if local { m.transform_point3(o) } else { o };
                        let h = self.ground.as_ref().map_or(w.y, |g| g.water.level_at(w.x, w.z));
                        o = if local { m.inverse().transform_point3(Vec3::new(w.x, h, w.z)) } else { Vec3::new(o.x, h, o.z) };
                    }
                    let corners = q.map(|c| {
                        let lp = o + c * p.size;
                        if local { m.transform_point3(lp) } else { lp }
                    });
                    Self::quad(&mut v, corners, [p.clr; 4], [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]], sh);
                }
                Self::push(out, sys, l.time, &v);
            }
            Class::StripOne => {
                let n = l.particles.len();
                let tadd = 1.0 / n as f32;
                let mut tu = 0.0;
                let mut prev = Vec3::ZERO;
                for i in 0..n.saturating_sub(1) {
                    let (a, b) = (&l.particles[i], &l.particles[i + 1]);
                    let (o0, o1) = (world(a), world(b));
                    let uv = if sys.tex_tiling == 0 { [0.0, tu, 1.0, tu + tadd] } else { [0.0, 0.0, 1.0, 1.0] };
                    Self::stripe(&mut v, &mut prev, a.origin, b.origin, o0, o1, a.size * scale, b.size * scale, a.clr, b.clr, cam, uv, i, sh);
                    tu += tadd;
                }
                Self::push(out, sys, l.time, &v);
            }
            Class::StripAll => {
                let mut prev = Vec3::ZERO;
                if sys.trail_len == 10 {
                    for p in &l.particles {
                        let (a, b, g) = if local { (m.transform_point3(p.locorigin), m.transform_point3(p.forigin), p.origin) } else { let pos = p.origin + p.locorigin; (pos, p.origin + p.forigin, pos) };
                        Self::stripe(&mut v, &mut prev, g, g, a, b, p.size, p.size, p.clr, p.clr, cam, [0.0, 0.0, 1.0, 1.0], 0, sh);
                    }
                } else {
                    for p in &l.particles {
                        if p.trail.is_empty() {
                            continue;
                        }
                        let tadd = 1.0 / (p.trail.len() + 1) as f32;
                        let mut tu = 1.0;
                        let mut from = Trail { origin: p.origin, locorigin: p.locorigin, size: p.size, clr: p.clr };
                        for seg in 0..p.trail.len() {
                            let to = p.trail[p.trail.len() - 1 - seg];
                            let a = if local { m.transform_point3(from.locorigin) } else { from.origin + from.locorigin };
                            let b = if local { m.transform_point3(to.locorigin) } else { to.origin + to.locorigin };
                            Self::stripe(&mut v, &mut prev, a, b, a, b, from.size, to.size, from.clr, to.clr, cam, [0.0, tu + tadd, 1.0, tu], seg, sh);
                            from = to;
                            tu -= tadd;
                        }
                    }
                }
                Self::push(out, sys, l.time, &v);
            }
            Class::Poly => {
                // Лента полосой: край по нынешнему месту частиц, другой — по месту выпуска; текстурные координаты
                // пишутся по четыре вершины на частицу (как у оригинала — вдвое реже, чем вершины).
                let n = l.particles.len();
                let mut pos = Vec::with_capacity(2 * n);
                let mut clr = Vec::with_capacity(2 * n);
                for p in &l.particles {
                    let (a, b) = if local { (m.transform_point3(p.locorigin), m.transform_point3(p.forigin)) } else { (p.origin + p.locorigin, p.forigin) };
                    pos.push(a);
                    pos.push(b);
                    clr.push(p.clr);
                    clr.push(p.clr);
                }
                let mut uv = vec![[0.0f32; 2]; 2 * n + 4];
                for i in 0..n {
                    let (u0, u1) = if sys.tex_tiling != 0 { (0.0, 1.0) } else { let st = 1.0 / n as f32; (i as f32 * st, (i + 1) as f32 * st) };
                    if 4 * i < 2 * n {
                        uv[4 * i] = [u0, 1.0];
                        uv[4 * i + 1] = [u0, 0.0];
                        uv[4 * i + 2] = [u1, 1.0];
                        uv[4 * i + 3] = [u1, 0.0];
                    }
                }
                // Ленты кольца гаснут у камеры внутри кольца (`NEAR_FADE_STEP`, №249); радиус — в мире.
                let ring = if sys.auto_mesh && sys.mesh_radius > 0.0 {
                    sys.mesh_radius * sys.scaleparts * l.world_scale()
                } else {
                    0.0
                };
                let sh = with_near_fade(sh, ring);
                for i in 0..(2 * n).saturating_sub(2) {
                    let tri = if i % 2 == 0 { [i, i + 1, i + 2] } else { [i + 1, i, i + 2] };
                    for t in tri {
                        v.push(Vertex { pos: pos[t].to_array(), color: clr[t], uv: uv[t], shader: sh, glow_depth: 0.0 });
                    }
                }
                Self::push(out, sys, l.time, &v);
            }
            Class::Rain => {
                // `RainPS::Render`: капля — линия (`M3DPT_LINELIST`) вверх на свой размер, внизу цвета частицы, вверху
                // прозрачная чёрная, текстура белая. Линия — полосой к камере шириной в точку экрана.
                for p in &l.particles {
                    let a = world(p);
                    let b = a + Vec3::Y * p.size;
                    let side = (b - a).cross(cam - a).normalize_or_zero() * (0.5 * self.pixel * (a - cam).length());
                    Self::quad(&mut v, [a - side, a + side, b + side, b - side], [p.clr, p.clr, 0, 0], [[0.0, 0.0], [0.0, 0.0], [0.0, 1.0], [0.0, 1.0]], sh);
                }
                if !v.is_empty() {
                    let first = out.vertices.len() as u32;
                    out.vertices.extend_from_slice(&v);
                    out.draws.push(Draw { texture: None, blend: sys.blend, soft_glow: false, first, count: v.len() as u32 });
                }
            }
            Class::LandSprite => {
                // Пятно на земле (`LandSpritePS::Render`): шейдер `roadSprite.fx` (свет пыли и туман, подъём 0,05) —
                // на полотне дорог в квадрате и на клетках рельефа под ним (`drawSpriteOverlayed2` → `DrawCells`), а
                // текстура проецируется сверху квадратом стороной 0,8 размера, повёрнутым на угол спрайтов.
                let Some(g) = self.ground.as_ref() else { return };
                let (s, c) = l.sprite_angle.sin_cos();
                // Свой вид вершин: свет пыли и туман, а вне квадрата текстуры — прозрачно (`particles.wgsl`).
                let lit = LAND_SHADER;
                let n = g.terrain.n as i32;
                for p in &l.particles {
                    let o = m.w_axis.truncate() + p.locorigin;
                    let size = p.size * 0.8;
                    let half = size * 0.5;
                    // `CalcLinearTransformRot`: сдвиг, масштаб 1/размер, поворот вокруг y, +0,5.
                    let uv = |q: Vec3| {
                        let (dx, dz) = ((q.x - o.x) / size, (q.z - o.z) / size);
                        [dx * c + dz * s + 0.5, -dx * s + dz * c + 0.5]
                    };
                    let mut tri = |t: [Vec3; 3]| {
                        for q in t {
                            let q = q + Vec3::Y * 0.05;
                            v.push(Vertex { pos: q.to_array(), color: p.clr, uv: uv(q), shader: lit, glow_depth: 0.0 });
                        }
                    };
                    // `RoadInRadius2dTest`: куски дорог, задевающие квадрат.
                    let mut seen = std::collections::HashSet::new();
                    for cx in ((o.x - half) / ROAD_CELL).floor() as i32..=((o.x + half) / ROAD_CELL).floor() as i32 {
                        for cz in ((o.z - half) / ROAD_CELL).floor() as i32..=((o.z + half) / ROAD_CELL).floor() as i32 {
                            for t in g.roads.get(&(cx, cz)).into_iter().flatten() {
                                let lo = t[0].min(t[1]).min(t[2]);
                                let hi = t[0].max(t[1]).max(t[2]);
                                if lo.x > o.x + half || hi.x < o.x - half || lo.z > o.z + half || hi.z < o.z - half {
                                    continue;
                                }
                                if seen.insert(t.map(|q| q.to_array().map(f32::to_bits))) {
                                    tri(*t);
                                }
                            }
                        }
                    }
                    // Клетки рельефа под квадратом целиком, с той же диагональю, что у самого рельефа.
                    let cell = crate::level::CELL;
                    let at = |col: i32, row: i32| Vec3::new(col as f32 * cell, g.terrain.at(col as usize, row as usize), row as f32 * cell);
                    let c0 = (((o.x - half) / cell).floor() as i32).clamp(0, n - 2);
                    let c1 = (((o.x + half) / cell).floor() as i32).clamp(0, n - 2);
                    let r0 = (((o.z - half) / cell).floor() as i32).clamp(0, n - 2);
                    let r1 = (((o.z + half) / cell).floor() as i32).clamp(0, n - 2);
                    for row in r0..=r1 {
                        for col in c0..=c1 {
                            let (a, b, cc, d) = (at(col, row), at(col + 1, row), at(col, row + 1), at(col + 1, row + 1));
                            tri([a, cc, b]);
                            tri([b, cc, d]);
                        }
                    }
                }
                Self::push(out, sys, l.time, &v);
            }
            Class::Model => {
                if sys.model.is_empty() {
                    return;
                }
                // Модель смотрит по своей скорости (`lookAtLH(0, vel, (0,0,1))` как матрица мира) и стоит в частице.
                for p in &l.particles {
                    let o = if local { p.locorigin } else { p.origin + p.locorigin };
                    let z = p.vel.normalize_or_zero();
                    let rot = if z == Vec3::ZERO {
                        Mat3::IDENTITY
                    } else {
                        let x = Vec3::Z.cross(z).normalize_or(Vec3::X);
                        let y = z.cross(x);
                        Mat3::from_cols(x, y, z).transpose()
                    };
                    let mut w = Mat4::from_mat3(rot * Mat3::from_diagonal(Vec3::splat(p.size)));
                    w.w_axis = o.extend(1.0);
                    out.models.push((sys.model.clone(), if local { m * w } else { w }));
                }
            }
            Class::PhysicModel | Class::Base => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_scale_uses_axis_length_and_keeps_translation() {
        let at = Mat4::from_scale_rotation_translation(Vec3::splat(2.0), Quat::from_rotation_y(1.0), Vec3::X);
        let list = List::new(at, Vec3::splat(0.25));
        assert!((list.world_scale() - 0.5).abs() < 1e-6);
        assert_eq!(list.xform.w_axis, at.w_axis);
        assert_eq!(List::new(at, Vec3::splat(0.5)).world_scale(), 1.0);
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn quad_inherits_scale_once_in_both_spaces() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        for local in [false, true] {
            for scale in [0.5, 1.0, 3.0] {
                let mut ps = Particles::new(&game, None, None);
                let mut node = node_spec("PS_LENS_D1");
                node.scale = Vec3::splat(scale);
                let key = ps.spawn(&game, None, &[node], Mat4::IDENTITY, false).unwrap();
                let sys = &mut ps.systems[0];
                sys.update_xform = local;
                sys.scaleparts = 0.25;
                sys.sizes.fill(2.0);
                sys.lens = false;
                ps.move_to(key, Mat4::from_scale(Vec3::splat(2.0)));
                for _ in 0..30 { ps.update(17, None); }
                let list = &ps.nodes[&key].lists[0].1;
                let (orientation, coeff) = ps.systems[0].emission(list);
                assert_eq!(orientation, Mat3::IDENTITY);
                assert_eq!(coeff, if local { 0.25 } else { 0.5 * scale });
                let frame = ps.frame(-Vec3::Z, Vec3::X, Vec3::Y, None, false);
                let width = frame.vertices[1].pos[0] - frame.vertices[0].pos[0];
                assert!((width - 2.0 * scale).abs() < 1e-5, "local={local} scale={scale} width={width}");
            }
        }
    }

    fn node_spec(id: &str) -> crate::effects::ParticleNode {
        crate::effects::ParticleNode { id: id.into(), opaque: false, scale: Vec3::ONE }
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn animated_texture_reads_descriptor_with_dds_extension() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let path = std::env::temp_dir().join(format!("exm_leaf_descriptor_{}.dds", std::process::id()));
        std::fs::write(&path, r#"<!-- M3D_SHADER -->
            <Ini><Section name="MAPS">
                <Key name="FRAME">data/fx/Leaf1/Leaf00.dds</Key>
                <Key name="FPS">18</Key><Key name="LOOPED">1</Key>
            </Section></Ini>"#).unwrap();
        let animation = TextureAnimation::load(&game, &path);
        std::fs::remove_file(&path).unwrap();
        let animation = animation.expect("описание распознаётся по сигнатуре");
        assert_eq!(animation.frames, [game.resolve("data/fx/Leaf1/Leaf00.dds")]);
        assert_eq!((animation.fps, animation.looped), (18, 1));
    }

    #[test]
    fn animated_texture_advances_and_loops_by_elapsed_time() {
        let frames = ["00.dds", "01.dds", "02.dds"].map(PathBuf::from);
        let mut animation = TextureAnimation { frames: frames.to_vec(), fps: 4, looped: 0 };
        for (looped, expected) in [(0, [0, 1, 2, 2, 2, 2, 2, 2]), (1, [0, 1, 2, 0, 1, 2, 0, 1]), (2, [0, 1, 2, 2, 1, 0, 0, 1])] {
            animation.looped = looped;
            for (step, index) in expected.into_iter().enumerate() {
                assert_eq!(animation.frame(step as f32 / 4.0), &frames[index], "LOOPED={looped}, шаг {step}");
            }
        }
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn released_wheel_dust_follows_wind_and_outlives_stock_smoke() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let air = Some(Airflow { velocity: Vec2::X * 8.0, travel: Vec2::ZERO });
        let run = |wheel_dust, airflow| {
            let mut ps = Particles::new(&game, None, None);
            let effect = [node_spec("PS_SMALLGROUNDSPLASH_SMOKE")];
            let key = ps.spawn(&game, None, &effect, Mat4::IDENTITY, false).unwrap();
            let system = ps.nodes[&key].lists[0].0;
            ps.systems[system].emitter.ttl_min = 1.5;
            ps.systems[system].emitter.ttl_max = 1.5;
            if wheel_dust {
                ps.set_wheel_dust(key, 1.0, 1.0);
                ps.set_density(key, 0.0);
                for _ in 0..8 { ps.update(17, airflow); }
                ps.set_density(key, 1.0);
            }
            ps.update(50, airflow);
            let ttl = ps.nodes[&key].lists[0].1.particles[0].ttl;
            ps.stop(key, false);
            for _ in 0..30 { ps.update(17, airflow); }
            let p = &ps.nodes[&key].lists[0].1.particles[0];
            let pos = p.origin + p.locorigin;
            for _ in 0..90 { ps.update(17, airflow); }
            let remaining = ps.node_particles(key);
            for _ in 0..120 { ps.update(17, airflow); }
            assert!(!ps.nodes.contains_key(&key));
            (ttl, pos, remaining)
        };
        let (ttl, pos, remaining) = run(true, air);
        let (stock_ttl, stock_pos, stock_remaining) = run(true, None);
        assert_eq!(run(false, air), run(false, None));
        assert!((ttl - stock_ttl * 1.8).abs() < 0.001);
        assert!(pos.x > stock_pos.x + 1.0, "{pos:?} → {stock_pos:?}");
        assert!(remaining > 0);
        assert_eq!(stock_remaining, 0);
    }

    /// Смена действия отпускает вспышку, но её узел остаётся на дуле до конца жизни.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn released_effect_follows_parent() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let mut ps = Particles::new(&game, None, None);
        let local = Mat4::from_translation(Vec3::new(0.0, 2.0, 4.0));
        let key = ps.spawn(&game, None, &[node_spec("PS_HORNET01_FIRE_MAIN1")], local, false).unwrap();
        ps.attach(key, 7, local);
        ps.add_particles(key, &[Vec3::Y]);
        ps.update(17, None);
        let count = ps.count().1;
        assert!(count > 0);
        ps.stop(key, false);
        let world = Mat4::from_rotation_translation(Quat::from_rotation_y(0.7), Vec3::new(12.0, 3.0, 5.0));
        ps.move_parent(7, Some(world));
        ps.update(17, None);
        assert_eq!(ps.nodes[&key].xform, world * local);
        assert_eq!(ps.count().1, count, "отпущенные частицы доигрывают");
        // Повторное использование номера модели не забирает старый эффект.
        ps.move_parent(7, None);
        ps.move_parent(7, Some(Mat4::IDENTITY));
        assert_eq!(ps.nodes[&key].xform, world * local);
        for _ in 0..100 {
            ps.update(17, None);
        }
        assert!(!ps.nodes.contains_key(&key), "доигравший узел удаляется");
        assert!(!ps.children.contains_key(&7));
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn effect_parent_index_tracks_reparent_replace_and_remove() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let mut ps = Particles::new(&game, None, None);
        let effect = [node_spec("PS_HORNET01_FIRE_MAIN1")];
        let key = ps.spawn(&game, None, &effect, Mat4::IDENTITY, false).unwrap();
        ps.attach(key, 7, Mat4::IDENTITY);
        ps.attach(key, 8, Mat4::IDENTITY);
        assert!(!ps.children.contains_key(&7));
        assert_eq!(ps.children[&8].len(), 1);
        ps.move_parent(7, Some(Mat4::from_translation(Vec3::X)));
        assert_eq!(ps.nodes[&key].xform, Mat4::IDENTITY);
        ps.move_parent(8, Some(Mat4::from_translation(Vec3::Y)));
        assert_eq!(ps.nodes[&key].xform, Mat4::from_translation(Vec3::Y));
        ps.spawn(&game, Some(key), &effect, Mat4::IDENTITY, false).unwrap();
        assert!(!ps.children.contains_key(&8));
        ps.attach(key, 9, Mat4::IDENTITY);
        ps.stop(key, true);
        assert!(!ps.children.contains_key(&9));
        let key = ps.spawn(&game, None, &effect, Mat4::IDENTITY, false).unwrap();
        ps.attach(key, 10, Mat4::IDENTITY);
        ps.stop(key, false);
        for _ in 0..600 { ps.update(17, None); }
        assert!(!ps.nodes.contains_key(&key));
        assert!(!ps.children.contains_key(&10));
    }

    /// Блик линзы (`PS_LENS_*`, issue #16): вблизи — свой размер, вдали — не меньше `LENS_MIN_PX` точек экрана.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn lens_keeps_screen_size_far() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut ps = Particles::new(&game, None, None);
        ps.pixel = 2.0 * (0.5f32).tan() / 1080.0;
        let at = Vec3::new(0.0, 0.0, 0.0);
        ps.spawn(&game, None, &[node_spec("PS_LENS_D1")], Mat4::from_translation(at), false).expect("узел");
        for _ in 0..30 {
            ps.update(17, None);
        }
        let width = |ps: &Particles, d: f32| {
            let f = ps.frame(at + Vec3::new(0.0, 0.0, -d), Vec3::X, Vec3::Y, None, false);
            let xs: Vec<f32> = f.vertices.iter().map(|v| v.pos[0]).collect();
            xs.iter().cloned().fold(f32::MIN, f32::max) - xs.iter().cloned().fold(f32::MAX, f32::min)
        };
        let (near, far) = (width(&ps, 5.0), width(&ps, 2000.0));
        assert!(near > 0.0, "блика нет");
        let px_far = far / (2000.0 * ps.pixel);
        assert!(px_far >= LENS_MIN_PX - 0.01, "вдали {px_far} точек");
        assert!(far > near, "вдали не крупнее: {near} → {far}");
        // Свет с туманом — своим видом вершин (мягкий туман).
        let f = ps.frame(at + Vec3::new(0.0, 0.0, -50.0), Vec3::X, Vec3::Y, None, false);
        assert!(f.vertices.iter().all(|v| v.shader == LENS_SHADER));
    }

    /// Модель каждой системы `ModelPS` находится (№315, #121): гильзы записаны путём к `.gam`, а не id `animmodels.xml`,
    /// и рендер молча их не рисовал.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn model_particles_find_their_models() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut ps = Particles::new(&game, None, None);
        let ids: Vec<String> = ps.files.keys().cloned().collect();
        let mut shells = 0;
        for id in &ids {
            let Some(s) = ps.system(&game, id) else { continue };
            let sys = &ps.systems[s];
            if sys.class != Class::Model || sys.model.is_empty() {
                continue;
            }
            assert!(game.model_file(&sys.model).is_some(), "{id}: модель {} не найдена", sys.model);
            shells += id.starts_with("PS_SHELL") as usize;
        }
        assert!(shells > 10, "систем гильз {shells}");
    }

    /// Все системы игры читаются; взрыв выпускает частицы, они стареют и пропадают, вершины строятся.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn systems_load_and_live() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut ps = Particles::new(&game, None, None);
        let ids: Vec<String> = ps.files.keys().cloned().collect();
        let mut loaded = 0;
        for id in &ids {
            if ps.system(&game, id).is_some() {
                loaded += 1;
            }
            // Новая текстура может вставиться перед уже загруженными: их ранги тоже должны сдвинуться.
            for sys in &ps.systems {
                assert_eq!(ps.textures[sys.texture_rank], sys.texture);
            }
        }
        assert!(loaded * 10 >= ids.len() * 9, "читается {loaded} из {}", ids.len());
        // Сохраняем точный порядок прежнего ключа: непрозрачность, шейдер, PathBuf, узел, список.
        // Разные системы с одной текстурой обязаны оставаться в порядке узлов, а не номера системы.
        let mut legacy = Vec::new();
        let mut ranked = Vec::new();
        for (i, sys) in ps.systems.iter().enumerate() {
            for opaque in [false, true] {
                let key = (ps.systems.len() - i) as u64;
                legacy.push((opaque, sys.shader, sys.texture.as_ref(), key, i));
                ranked.push((opaque, sys.shader, sys.texture_rank, key, i));
            }
        }
        legacy.sort();
        ranked.sort();
        assert_eq!(legacy.iter().map(|v| (v.0, v.3, v.4)).collect::<Vec<_>>(),
            ranked.iter().map(|v| (v.0, v.3, v.4)).collect::<Vec<_>>());
        let key = ps.spawn(&game, None, &[node_spec("PS_CYCLOPS01_EX_MAIN1")], Mat4::from_translation(Vec3::new(100.0, 50.0, 100.0)), true).expect("узел");
        let mut most = 0;
        for _ in 0..60 {
            ps.update(17, None);
            most = most.max(ps.count().1);
        }
        assert!(most > 0, "частиц нет");
        let f = ps.frame(Vec3::new(100.0, 50.0, 90.0), Vec3::X, Vec3::Y, None, false);
        let _ = f;
        for _ in 0..2000 {
            ps.update(50, None);
        }
        assert!(!ps.nodes.contains_key(&key) || ps.count().1 < most, "эффект не кончается");
    }

    /// Трассер пули (`ET_PS_TRACER1`): две добавленные частицы — полоса от дула до точки попадания, без своих частиц
    /// излучателя; отпущенный узел пропадает, когда они отживут (0,1–0,25 с).
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn tracer_strip() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut ps = Particles::new(&game, None, None);
        let node = Mat4::from_translation(Vec3::new(20.0, 1.0, 0.0));
        let key = ps.spawn(&game, None, &[node_spec("PS_HORNET01_FIRE_MAIN1")], node, false).expect("узел");
        let (from, end, at) = (Vec3::new(0.0, 1.0, 0.0), Vec3::new(300.0, 1.0, 0.0), Vec3::new(80.0, 1.0, 0.0));
        ps.add_particles(key, &[from, end]);
        ps.move_particles(key, &[from, at]);
        ps.stop(key, false);
        ps.update(17, None);
        assert_eq!(ps.count().1, 2);
        let f = ps.frame(Vec3::new(40.0, 1.0, -30.0), Vec3::X, Vec3::Y, None, false);
        let xs: Vec<f32> = f.vertices.iter().map(|v| v.pos[0]).collect();
        let (lo, hi) = xs.iter().fold((f32::MAX, f32::MIN), |(a, b), &x| (a.min(x), b.max(x)));
        assert!((lo - from.x).abs() < 0.5 && (hi - at.x).abs() < 0.5, "полоса {lo}..{hi}");
        // Толщина — `ScaleParts` 0,02: тонкая нить, а не жирный отрезок.
        let ys: Vec<f32> = f.vertices.iter().map(|v| v.pos[1]).collect();
        let h = ys.iter().cloned().fold(f32::MIN, f32::max) - ys.iter().cloned().fold(f32::MAX, f32::min);
        assert!(h < 0.1, "толщина {h}");
        // Машина уехала и повернула: узел стоит, начало ставится к новому дулу, конец — в ту же точку попадания.
        let muzzle = Vec3::new(6.0, 1.0, 0.0);
        ps.move_particles(key, &[muzzle, at]);
        ps.update(17, None);
        let f = ps.frame(Vec3::new(40.0, 1.0, -30.0), Vec3::X, Vec3::Y, None, false);
        let xs: Vec<f32> = f.vertices.iter().map(|v| v.pos[0]).collect();
        let (lo, hi) = xs.iter().fold((f32::MAX, f32::MIN), |(a, b), &x| (a.min(x), b.max(x)));
        assert!((lo - muzzle.x).abs() < 0.5 && (hi - at.x).abs() < 0.5, "полоса за дулом {lo}..{hi}");
        for _ in 0..30 {
            ps.update(17, None);
        }
        assert!(!ps.nodes.contains_key(&key), "узел трассера не ушёл");
    }

    /// Ключи цвета: пропуски заполняются между заданными по байтам.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn color_keys_interpolate() {
        let mut s = System::load(&Game::open(crate::test_snapshot()).unwrap(), "data\\Effects\\guns\\cyclops01_ex_main.psys").expect("система");
        assert_eq!(s.colors[0], 16629250);
        s.interpolate_colors();
        assert!(s.colors.iter().all(|&c| c != UNDEFINED));
    }
}
