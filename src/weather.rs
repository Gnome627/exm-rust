//! Погода и время суток (`WeatherManager`, `Weather` оригинала, `lib/engine/weather/`). Сутки делят
//! четыре границы из `weather.xml` (`WeatherCommonSets`: восход, день, закат, ночь, в часах); у
//! каждой погоды на каждое время суток — свои цвета неба, тумана, рассеянного и прямого света,
//! солнца, растений и бликов, свои лайтмап и облака (`weatherdetail.xml` карты), видимость и
//! прозрачность теней, скорость облаков, постэффект. Цвета и текстуры меняются ступенью — когда
//! вызывают `UpdateDayTime`: при загрузке карты, из скриптов (`UpdateWeather`, `SetWeather`) и при
//! выезде из города, а не сами по ходу времени. Солнце — по высотам карты на восход, день и закат
//! (`SUN_*_ASCENTION`), ночью на горизонте.
//!
//! При включённой динамической смене время суток меняется, как только
//! наступит его час по общему игровому времени, и плавно (`fade_day_time`): цвета, солнце, тени и звёзды за
//! `FADE_SECONDS` переходят от прежних к новым, лайтмап и облака рендер смешивает с прежними с той же долей.
//! Без неё — при выезде из города. Фонари в плавной смене зажигаются в её начале, гаснут в конце (`lamps`).
//!
//! «Постоянная смена времени суток» (issue #72, решение пользователя 03.11.2026; флажок под динамической сменой,
//! `Settings::day_smooth`) растягивает переход на весь цикл (`set_smooth`): опоры — середины периодов суток, между
//! соседними опорами цвета, солнце, тени, звёзды, фонари, лайтмап и облака смешиваются по игровым часам — сутки
//! меняются всегда. Внутри периода его собственный вид преобладает (доля ≥ 0,5), и метка `day_time` (сообщения,
//! фары, постэффект) с картинкой не спорит.
//!
//! Погода карты — случайная из тех, что есть и в `weather.xml`, и в её `weatherdetail.xml`;
//! гроза (`WeatherThunderstorm`) время от времени вспыхивает молнией: цвета на миг белеют и за
//! `m_thunderWorktime` мс возвращаются. Ветер раз в `windChangeVelTime` секунд меняет силу, раз в
//! `windChangeDirTime` — направление. Дождь, частицы молний и звук — забота частиц и звука (этап 6).

use crate::combat::Rand;
use crate::formats::xml;
use crate::game::Game;
use glam::{Vec2, Vec3};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const SUNRISE: usize = 0;
pub const DAY: usize = 1;
pub const SUNSET: usize = 2;
pub const NIGHT: usize = 3;
pub(crate) const TYPES: [&str; 4] = ["sunrise", "day", "sunset", "night"];

/// Цвета погоды (`ColorItems`).
pub const SKY: usize = 0;
pub const FOG: usize = 1;
pub const AMBIENT: usize = 2;
pub const DIFFUSE: usize = 3;
pub const SUN: usize = 4;
pub const PLANT: usize = 5;
pub const SPECULAR: usize = 6;
const ITEMS: [&str; 7] = ["Sky", "Fog", "Ambient", "Diffuse", "Sun", "Plant", "Specular"];

pub(crate) fn lightmap_path(dir: &Path, name: &str, weather: &str, time: &str) -> Option<PathBuf> {
    if name.is_empty() || name.eq_ignore_ascii_case("LoadMe.txt") {
        return crate::meridian::lightmap::key(dir, weather, time);
    }
    Some(dir.join(name)).filter(|p| p.is_file())
}

/// Ветер (`WindInfo`).
#[derive(Clone)]
pub struct Wind {
    max: f32,
    min: f32,
    change_vel: f32,
    change_dir: f32,
    prev: Vec3,
    pub current: Vec3,
    pub delta: Vec3,
    direction: Vec3,
    vel_timer: f32,
    dir_timer: f32,
}

impl Wind {
    fn read(el: Option<&xml::Element>) -> Self {
        let num = |name: &str, d: f32| el.and_then(|e| e.attr_f32(name)).filter(|v| v.is_finite()).unwrap_or(d);
        // Первый случайный замер может быть лишь через 100 секунд. До него дует средний
        // ветер этой погоды. Храним направление и в штиль, чтобы следующий порыв его подхватил.
        let max = num("windMaxVel", 0.0).max(0.0);
        let min = num("windMinVel", 0.0).clamp(0.0, max);
        let direction = Vec3::new(0.01, 0.0, 0.01).normalize();
        let start = direction * (0.5 * min + 0.5 * max);
        Wind {
            max,
            min,
            change_vel: num("windChangeVelTime", 100_000.0),
            change_dir: num("windChangeDirTime", 100_000.0),
            prev: start,
            current: start,
            delta: Vec3::ZERO,
            direction,
            vel_timer: 0.0,
            dir_timer: 0.0,
        }
    }

    /// `CalculateCurWind`: новая сила в пределах [min, max] шагами 1/10000, направление не
    /// меняется; поворот вокруг вертикали на случайный угол в [-π/2, π/2).
    fn update(&mut self, dt: f32, rand: &mut Rand) {
        let prev = self.prev;
        self.prev = self.current;
        self.vel_timer += dt;
        self.dir_timer += dt;
        let mut speed = self.current.length();
        if self.vel_timer > self.change_vel {
            self.vel_timer -= self.change_vel;
            let r = (10_000 * rand.next() as i32) / 0x8000;
            speed = (self.max - self.min) * r as f32 * 0.000_099_999_997 + self.min;
        }
        if self.dir_timer > self.change_dir {
            self.dir_timer -= self.change_dir;
            let r = (10_000 * rand.next() as i32) / 0x8000;
            let angle = r as f64 * 0.000_314_159_26_f32 as f64 - 1.570_796_4_f32 as f64;
            let (s, c) = (angle.sin() as f32, angle.cos() as f32);
            let v = self.direction;
            self.direction = Vec3::new(v.x * c + s * v.z, 0.0, v.x * -s + c * v.z).normalize();
        }
        self.current = self.direction * speed;
        self.delta = self.current - prev;
    }
}

#[derive(Clone, Copy, Default)]
pub struct Airflow {
    /// Текущее движение воздуха в метрах в секунду и накопленный перенос в плоскости XZ.
    pub velocity: Vec2,
    pub travel: Vec2,
}

impl Airflow {
    /// Те же волны порывов в мировых координатах, что двигают траву в `model.wgsl`.
    pub fn gust_at(self, xz: Vec2) -> f32 {
        let p = xz - self.travel;
        0.5 + 0.30 * p.dot(Vec2::new(0.086, 0.061)).sin()
            + 0.20 * (p.dot(Vec2::new(0.048, -0.095)) + 1.7).sin()
    }
}

/// Гроза (`WeatherThunderstorm`): числа в миллисекундах.
#[derive(Clone)]
struct Thunder {
    min_duty: i32,
    max_duty: i32,
    min_period: i32,
    max_period: i32,
    worktime: i32,
    timeout: i32,
    last: i64,
    started: i64,
    active: bool,
    lerp: f32,
    /// Эффекты молнии: `ET_PS_LIGHT_WEATHER1` (`DefaultInitialize`) и `lightEffectName1…N` из погоды — список не
    /// сбрасывается перед чтением, как у оригинала.
    effects: Vec<String>,
}

/// Ненастье (`WeatherInclement`): эффект частиц (`inclementWeatherPS`) в `density` узлах (1…10) и звук (`soundName`),
/// все — в `distance` (0…100) от камеры вдоль луча через середину верха экрана.
#[derive(Clone)]
pub struct Inclement {
    pub effect: String,
    pub sound: String,
    pub density: usize,
    pub distance: f32,
}

impl Inclement {
    fn is_snow(&self) -> bool {
        self.effect.eq_ignore_ascii_case("ET_PS_SNOW_WEATHER")
    }

    pub fn play_sound(&self) -> bool {
        !(self.is_snow() && self.sound.eq_ignore_ascii_case("ET_S_RAIN"))
    }
}

impl Thunder {
    /// `rand() % max`, поднятое до `min` и потом опущенное до `max` (если `min > max`, как бывает
    /// в данных, верх берёт `max`).
    fn draw(min: i32, max: i32, rand: &mut Rand) -> i32 {
        ((rand.next() as i32) % max.max(1)).max(min).min(max)
    }

    fn redraw(&mut self, rand: &mut Rand) {
        self.worktime = Self::draw(self.min_duty, self.max_duty, rand);
        self.timeout = Self::draw(self.min_period, self.max_period, rand);
    }
}

/// Одна погода (`Weather` и её классы).
#[derive(Clone)]
pub struct Kind {
    pub water_waves: crate::render::water::Waves,
    pub name: String,
    pub class: String,
    /// Цвета 0…255: [предмет][время суток].
    pub(crate) colors: [[Vec3; 4]; 7],
    pub shadow_visible: [bool; 4],
    pub shadow_transparency: [f32; 4],
    clouds_speed: [f32; 4],
    /// Во сколько раз погода сокращает туман (`reduceDistFactor`: ненастье и туман).
    pub reduce: f32,
    pub sky_dome_factor: f32,
    pub post_effects: [String; 4],
    lightmaps: [String; 4],
    clouds: [String; 4],
    pub wind: Wind,
    pub inclement: Option<Inclement>,
    thunder: Option<Thunder>,
}

/// `SafeVectorAttrib`: «r g b».
fn vector(el: &xml::Element, name: &str) -> Option<Vec3> {
    el.attr_floats(name).filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2]))
}

impl Kind {
    fn surface_wind(&self) -> Vec2 {
        if self.wind.max > 0.0 {
            let v = self.wind.current;
            return Vec2::new(v.x, v.z).clamp_length_max(22.0);
        }
        // В штатных погодах движение воды часто задано при нулевом WindInfo.
        // Берём направление волн (как у океана) и восстанавливаем умеренный ветер у поверхности.
        let (sin, cos) = self.water_waves.course.sin_cos();
        Vec2::new(-sin, -cos) * (30.0 * self.water_waves.speed).min(9.0)
    }

    /// `DefaultInitialize` + `ReadFromXmlNode` своего класса. `rand()` тратится, как в оригинале:
    /// у грозы по два раза при заведении и при чтении.
    fn read(item: &xml::Element, rand: &mut Rand) -> Kind {
        let class = item.attr("class").unwrap_or("WeatherClear").to_string();
        let (full, half, quarter) = (Vec3::splat(255.0), Vec3::splat(128.0), Vec3::splat(64.0));
        let init = [half, full, half, quarter];
        let mut colors = [init; 7];
        for (i, tag) in ITEMS.iter().enumerate() {
            if let Some(node) = item.child(tag) {
                for (j, t) in TYPES.iter().enumerate() {
                    colors[i][j] = vector(node, &format!("{t}Color")).unwrap_or(init[j]);
                }
            }
        }
        let per_time = |tag: &str, default: f32| -> [f32; 4] {
            let mut out = [default; 4];
            if let Some(node) = item.child(tag) {
                for (j, t) in TYPES.iter().enumerate() {
                    out[j] = node.attr_f32(t).unwrap_or(default);
                }
            }
            out
        };
        let shadow_visible = per_time("ShadowVisibility", 1.0).map(|v| v != 0.0);
        let mut post_effects: [String; 4] = std::array::from_fn(|_| "NoEffect".to_string());
        if let Some(node) = item.child("PostEffect") {
            for (j, t) in TYPES.iter().enumerate() {
                if let Some(v) = node.attr(t) {
                    post_effects[j] = v.to_string();
                }
            }
        }
        let mut thunder = None;
        let reduce = match class.as_str() {
            "WeatherFoggy" => item.attr_f32("reduceDistFactor").unwrap_or(0.5),
            "WeatherInclement" | "WeatherThunderstorm" => item.attr_f32("reduceDistFactor").unwrap_or(1.0),
            _ => 1.0,
        };
        let inclement = matches!(class.as_str(), "WeatherInclement" | "WeatherThunderstorm").then(|| Inclement {
            effect: item.attr("inclementWeatherPS").unwrap_or("ET_PS_RAIN_WEATHER").trim().to_string(),
            sound: item.attr("soundName").unwrap_or("ET_S_RAIN").trim().to_string(),
            density: item.attr("density").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(5).clamp(1, 10) as usize,
            distance: item.attr_f32("distance").unwrap_or(20.0),
        });
        if class == "WeatherThunderstorm" {
            let mut t = Thunder {
                min_duty: 300,
                max_duty: 600,
                min_period: 30_000,
                max_period: 60_000,
                worktime: 0,
                timeout: 0,
                last: 0,
                started: 0,
                active: false,
                lerp: 0.0,
                effects: vec!["ET_PS_LIGHT_WEATHER1".to_string()],
            };
            t.redraw(rand);
            let int = |name: &str, d: i32| item.attr(name).and_then(|v| v.trim().parse().ok()).unwrap_or(d);
            (t.min_duty, t.max_duty, t.min_period, t.max_period) = (int("minThunderDuty", t.min_duty), int("maxThunderDuty", t.max_duty), int("minThunderPeriod", t.min_period), int("maxThunderPeriod", t.max_period));
            t.redraw(rand);
            let count = item.attr("lightEffectCount").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1);
            t.effects.extend((1..=count).filter_map(|i| item.attr(&format!("lightEffectName{i}")).map(str::trim).filter(|n| !n.is_empty()).map(str::to_string)));
            thunder = Some(t);
        }
        Kind {
            water_waves: crate::render::water::Waves::read(item),
            name: item.attr("name").unwrap_or("").to_string(),
            class,
            colors,
            shadow_visible,
            shadow_transparency: per_time("ShadowTransparency", 0.5),
            clouds_speed: per_time("cloudsSpeed", 0.1),
            reduce,
            sky_dome_factor: item.attr_f32("skyDomeFactor").unwrap_or(1.0),
            post_effects,
            lightmaps: std::array::from_fn(|_| "LoadMe.txt".to_string()),
            clouds: std::array::from_fn(|_| "LoadMe.txt".to_string()),
            wind: Wind::read(item.child("WindInfo")),
            inclement,
            thunder,
        }
    }
}

/// Солнце карты (`SUN_AZIMUTH`, `SUN_*_ASCENTION`), градусы.
#[derive(Clone, Copy)]
pub struct Sun {
    pub azimuth: f32,
    pub ascention: [f32; 3],
}

impl Sun {
    /// Ключи `.ssl` карты; без ключа — как `CLevel::Load` (азимут 45, день 99, восход 53, закат 127).
    pub fn from_keys(keys: &HashMap<String, String>) -> Self {
        let num = |k: &str, d: f32| keys.get(k).and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(d);
        Sun { azimuth: num("SUN_AZIMUTH", 45.0), ascention: [num("SUN_RISE_ASCENTION", 53.0), num("SUN_DAY_ASCENTION", 99.0), num("SUN_SET_ASCENTION", 127.0)] }
    }

    /// Направление на солнце (`CWorld::UpdateSun`): x — cos азимута, z — sin; ночью на горизонте.
    pub fn direction(&self, day_time: usize) -> Vec3 {
        let asc = self.ascention.get(day_time).copied().unwrap_or(0.0).to_radians();
        let az = (self.azimuth as f64).to_radians();
        Vec3::new((az.cos() as f32) * asc.cos(), asc.sin(), (az.sin() as f32) * asc.cos()).normalize()
    }
}

/// Переопределённое солнце (№232, решение пользователя 11.11.2026; опция `Graphics::sun_override`): одно для всех
/// карт, как в умеренном климате, — утром и вечером низко над восходом и закатом, днём на юге не выше 38°, чтобы его
/// было видно, не задирая камеру (у оригинала по ключам `.ssl` солнце ходит одной плоскостью через зенит: 53°, 81°,
/// 53° над горизонтом по умолчанию). Опоры — середины периодов суток (`weather.xml`: восход 8:30, день 15:30, закат
/// 21:30, ночь 2:30): азимут от севера по часовой и высота над горизонтом, градусы. Ночью солнце под горизонтом —
/// свет лежит по горизонту, как ночная опора оригинала, а в смене на весь цикл оно заходит и встаёт плавно.
const TEMPERATE: [(f32, f32); 4] = [(105.0, 14.0), (180.0, 38.0), (255.0, 10.0), (360.0, -20.0)];

/// Направление на солнце по азимуту (от севера, +Z, по часовой: восток — +X) и высоте; под горизонтом — по горизонту.
fn compass_sun(bearing: f32, elevation: f32) -> Vec3 {
    let (b, e) = (bearing.to_radians(), elevation.max(0.0).to_radians());
    Vec3::new(b.sin() * e.cos(), e.sin(), b.cos() * e.cos()).normalize()
}

/// Переопределённое солнце времени суток `day_time` ([`TEMPERATE`]).
pub fn temperate_sun(day_time: usize) -> Vec3 {
    let (b, e) = TEMPERATE[day_time.min(NIGHT)];
    compass_sun(b, e)
}

/// Переопределённое солнце в смене на весь цикл: азимут только вперёд (через север ночью), высота — от опоры к опоре.
fn temperate_smooth(s: Smooth) -> Vec3 {
    let ((ba, ea), (bb, eb)) = (TEMPERATE[s.a.min(NIGHT)], TEMPERATE[s.b.min(NIGHT)]);
    let bb = if bb < ba { bb + 360.0 } else { bb };
    compass_sun(ba + (bb - ba) * s.t, ea + (eb - ea) * s.t)
}

/// Сколько секунд идёт плавная смена времени суток.
pub const FADE_SECONDS: f32 = 30.0;

/// Смена погоды (№279): шанс другой погоды на смене времени суток — один из `CHANGE_ODDS`.
const CHANGE_ODDS: u32 = 3;

/// Смена времени суток на весь цикл (issue #72): соседние опоры (время суток `a` → `b`, погода `kind`) и доля `b`.
/// Пока идёт смена погоды (№279) — ещё прежняя погода `from` и доля новой `blend` (0…1 за [`FADE_SECONDS`], как в
/// плавной смене: за весь период дождь часами падал редкими каплями — пользователь 17.11.2026); иначе `from == kind`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Smooth {
    pub from: usize,
    pub kind: usize,
    pub blend: Option<f32>,
    pub a: usize,
    pub b: usize,
    pub t: f32,
}

impl Smooth {
    /// Что смешивает рендер (лайтмап, облака, постэффект): (погода, время суток) прежнего и нового и доля нового. Пока
    /// идёт смена погоды — опора `a` прежней и новой погоды (смена начинается на новой паре, где вид — опора `a`: двух
    /// слотов рендера хватает), иначе опоры `a` и `b`.
    pub fn slots(&self) -> ((usize, usize), (usize, usize), f32) {
        match self.blend {
            Some(w) => ((self.from, self.a), (self.kind, self.a), ease(w)),
            None => ((self.kind, self.a), (self.kind, self.b), self.t),
        }
    }
}

/// Доля смены погоды на виде (№330, пользователь 21.11.2026: «переход резковат»): S-кривой от доли времени — по прямой
/// небо, свет и туман трогались и вставали рывком. Сила дождя — своей кривой ([`rain_ramp`]).
fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Дождь в смене погоды (№279): 0 до четверти перехода, 1 после трёх четвертей — по прямой первые секунды падали редкие
/// капли. Гроза — только пока дождь её погоды во всю силу ([`Weather::storm`]).
fn rain_ramp(t: f32) -> f32 {
    ((t - 0.25) * 2.0).clamp(0.0, 1.0)
}

/// Плавная смена времени суток: то, что было видно в её начале, и доля нового (0…1).
struct Fade {
    colors: [Vec3; 7],
    sun: Vec3,
    /// Солнце карты в начале смены (`map_sun_dir`): лайтмап идёт к новому по `t`, и солнце, под которое он запечён, —
    /// тоже (№235: ступенью оно гасило прямой свет склонов `terrain_relight` в начале смены).
    map_sun: Vec3,
    shadow: f32,
    sky_shadow: f32,
    /// Доля теней на солнечном свете моделей (`shadow_presence`) и накал фонарей (`lamp_glow`) в начале смены (№55).
    presence: f32,
    glow: f32,
    stars: f32,
    /// Погода в начале смены: если на ней сменилась погода (№279), дождь прежней стихает, новой — разгорается.
    kind: usize,
    day_time: usize,
    t: f32,
}

impl Fade {
    /// Доля нового на виде: сменилась на переходе погода (№279) — S-кривой ([`ease`]), иначе (только время суток) — по
    /// прямой, как прежде.
    fn share(&self, current: usize) -> f32 {
        if self.kind != current { ease(self.t) } else { self.t }
    }
}

pub struct Weather {
    pub water_seconds: f32,
    airflow: Airflow,
    airflow_prev: Airflow,
    /// Границы суток в секундах (`m_globalTimeParams`).
    times: [f32; 4],
    pub stars: String,
    pub kinds: Vec<Kind>,
    pub current: usize,
    pub day_time: usize,
    /// Цвета сейчас (0…255), с вспышкой молнии.
    colors: [Vec3; 7],
    /// Сдвиг облаков по текстуре.
    pub clouds_offset: f32,
    /// Сдвиг облаков до последнего кадра погоды — для отрисовки между шагами ([`Weather::clouds_drawn`]).
    clouds_prev: f32,
    sun: Sun,
    /// Солнце не по ключам карты, а [`temperate_sun`] (опция `Graphics::sun_override`, ставит бой каждый кадр).
    pub sun_override: bool,
    /// Лайтмап и облака надо перечитать (`m_isWeatherActual`).
    pub stale: bool,
    /// Молнии, начатые на шаге: эффект и столбец экрана (`rand() % r_width`) — их ставит бой по камере.
    pub lightning: Vec<(String, u32)>,
    /// Ширина экрана в точках для столбца молнии (`r_width`).
    pub screen_width: u32,
    /// Идёт плавная смена времени суток.
    fade: Option<Fade>,
    /// Смена на весь цикл (issue #72): пока она есть, вид — смесь соседних опор, а `fade` не заводится.
    smooth: Option<Smooth>,
    /// Время суток взято из сейва (`load_state`): при плавной смене первый шаг ставит время суток по часам сразу, без
    /// перехода и сообщения (№54).
    pub from_save: bool,
    /// Мокрость земли (№319, [`Weather::step_wet`]); `None` — ещё не задана.
    wet: Option<f32>,
}

/// Лужи и мокрая земля (№319, решение пользователя 19.11.2026; у оригинала нет): за сколько секунд шагов мира земля
/// намокает под дождём во всю силу и высыхает без него.
pub const WET_SECONDS: f32 = 120.0;
pub const DRY_SECONDS: f32 = 300.0;

impl Weather {
    /// `ReadFromXmlFile`: погоды из `weather.xml`, у которых есть запись в `weatherdetail.xml`
    /// карты, по порядку файла; активная — `rand() % число`.
    pub fn load(game: &Game, detail: &Path, sun: Sun, rand: &mut Rand) -> Option<Weather> {
        let root = xml::load(&game.root.join("data/weather.xml")).ok()?;
        let common = root.child("WeatherCommonSets");
        let names = ["sunriseTime", "dayTime", "sunsetTime", "nightTime"];
        let times = names.map(|n| common.and_then(|c| c.attr_f32(n)).unwrap_or(0.0) * 3600.0);
        let stars = common.and_then(|c| c.attr("starsTexture")).unwrap_or("").to_string();
        let detail = xml::load(detail).ok()?;
        let details: Vec<&xml::Element> = detail.children_named("WeatherItem").collect();
        let mut kinds = Vec::new();
        for item in root.children_named("WeatherItem") {
            let mut kind = Kind::read(item, rand);
            let Some(d) = details.iter().find(|d| d.attr("name") == Some(kind.name.as_str())) else { continue };
            for c in d.children_named("ColorType") {
                if let Some(j) = TYPES.iter().position(|t| Some(*t) == c.attr("name")) {
                    kind.lightmaps[j] = c.attr("LightmapTexture").unwrap_or("").to_string();
                    kind.clouds[j] = c.attr("CloudsTexture").unwrap_or("").to_string();
                }
            }
            kinds.push(kind);
        }
        if kinds.is_empty() {
            println!("погода: ни одной погоды карты нет в weather.xml");
            return None;
        }
        let current = rand.next() as usize % kinds.len();
        let mut w = Weather { water_seconds: 0.0, airflow: Airflow::default(), airflow_prev: Airflow::default(), times, stars, kinds, current, day_time: NIGHT, colors: [Vec3::splat(255.0); 7], clouds_offset: 0.0, clouds_prev: 0.0, sun, sun_override: false, stale: true, lightning: Vec::new(), screen_width: 1024, fade: None, smooth: None, from_save: false, wet: None };
        w.set_active(current);
        Some(w)
    }

    /// Погода из сейва (`LoadWeatherStateFromXMLNode`): по имени и время суток.
    pub fn load_state(&mut self, name: &str, day_time: usize) {
        if let Some(i) = self.kinds.iter().position(|k| k.name.eq_ignore_ascii_case(name)) {
            self.set_active(i);
        }
        self.day_time = day_time.min(3);
        self.stale = true;
        self.fade = None;
        self.from_save = true;
        // В сейве оригинала мокрости нет: земля — по погоде сейва (№319).
        self.wet = None;
    }

    /// Мокрость земли (№319): 0 — сухо, 1 — лужи во всю силу. Набирается под дождём за [`WET_SECONDS`] (при неполной
    /// силе дождя — медленнее), сохнет без него за [`DRY_SECONDS`]; при неполной силе — разница этих двух скоростей.
    /// Не задана (новая карта, загрузка сейва) — сразу по силе дождя.
    pub fn step_wet(&mut self, dt: f32) {
        let rain = self.rain().map_or(0.0, |(_, s)| s);
        let wet = self.wet.get_or_insert(rain);
        *wet = (*wet + dt * (rain / WET_SECONDS - (1.0 - rain) / DRY_SECONDS)).clamp(0.0, 1.0);
    }

    /// Мокрость из сейва (№319, `ExmWetness`): нет — по погоде сейва (сейв оригинала или до луж).
    pub fn set_wet(&mut self, wet: Option<f32>) {
        self.wet = wet.map(|v| v.clamp(0.0, 1.0));
    }

    /// Мокрость земли для рендера (№319): до первого шага погоды — по силе дождя.
    pub fn wet(&self) -> f32 {
        if self.kinds[self.current].inclement.as_ref().is_some_and(Inclement::is_snow) {
            return 0.0;
        }
        self.wet.unwrap_or_else(|| self.rain().map_or(0.0, |(_, s)| s))
    }

    /// Видимая погода (её ненастье, гроза, ветер, вода): в смене на весь цикл после смены погоды — прежняя до середины
    /// пары, где сменяется метка времени суток (№279), потом новая `current`.
    pub fn kind(&self) -> &Kind {
        &self.kinds[self.shown()]
    }

    pub fn shown(&self) -> usize {
        self.smooth.and_then(|s| s.blend.filter(|&w| w < 0.5).map(|_| s.from)).unwrap_or(self.current)
    }

    /// Постэффекты погоды на время суток (`m_PostEffectName[m_curDayTime]`): `UpdateDayTime` перезагружает постэффекты и
    /// запускает эту последовательность — при каждом вызове, сменилось время суток или нет.
    pub fn post_asks(&self) -> [crate::posteffects::Ask; 2] {
        crate::posteffects::weather(&self.kind().post_effects[self.day_time])
    }

    /// Первая погода карты без ненастья и грозы (у r1m1 — `r1m1_clear01`), если она есть. Своё правило движка для
    /// новой игры: у оригинала погода карты при загрузке случайная, и вступление r1m1 иногда шло под гром.
    pub fn set_calm(&mut self) {
        if let Some(i) = self.kinds.iter().position(|k| k.inclement.is_none() && k.thunder.is_none()) {
            self.set_active(i);
        }
    }

    /// `SetActiveWeather`: у грозы новая молния сразу (`SetUp`).
    pub fn set_active(&mut self, index: usize) {
        if index >= self.kinds.len() {
            println!("погода: нет погоды {index}");
            return;
        }
        if index != self.current {
            self.stale = true;
            self.fade = None;
            if let Some(s) = self.smooth.as_mut() {
                (s.from, s.kind, s.blend) = (index, index, None);
            }
        }
        self.current = index;
        if let Some(t) = self.kinds[index].thunder.as_mut() {
            t.timeout = 0;
        }
    }

    /// Смена погоды (№279, решение пользователя 17.11.2026; у оригинала погоду меняют только скрипты `SetWeather`): на
    /// смене времени суток с шансом [`CHANGE_ODDS`] — другая погода карты. Ступенью не идёт: начатая плавная смена
    /// (`Fade`) ведёт от того, что было видно, к новой погоде, а в смене на весь цикл новая — у опоры `b`. Звать сразу
    /// после смены: при выезде — после `update_day_time`, в плавной — после `fade_day_time`, на весь цикл — на новой паре.
    pub fn roll(&mut self, rand: &mut Rand) -> bool {
        let n = self.kinds.len();
        // `EXM_DEBUG_WEATHER_ROLL=1` — смена погоды на каждой смене (прогон перехода без подбора случайностей).
        let sure = std::env::var_os("EXM_DEBUG_WEATHER_ROLL").is_some();
        if n < 2 || (rand.next() % CHANGE_ODDS != 0 && !sure) {
            return false;
        }
        self.switch((self.current + 1 + rand.next() as usize % (n - 1)) % n);
        true
    }

    /// Другая погода без сброса перехода (смена погоды).
    pub fn switch(&mut self, index: usize) {
        if index >= self.kinds.len() || index == self.current {
            return;
        }
        self.current = index;
        self.stale = true;
        if let Some(s) = self.smooth.as_mut() {
            (s.kind, s.blend) = (index, Some(0.0));
        }
        if let Some(t) = self.kinds[index].thunder.as_mut() {
            t.timeout = 0;
        }
        self.update_colors();
    }

    /// `UpdateDayTime`: время суток по игровому времени (час, минута, день — третье число списка
    /// оригинал складывает как секунды) и цвета на него. Возвращает, сменилось ли время суток.
    pub fn update_day_time(&mut self, time: [i32; 5]) -> bool {
        let old = self.day_time;
        self.day_time = self.day_time_at(time);
        if old != self.day_time {
            self.stale = true;
            self.fade = None;
        }
        self.update_colors();
        old != self.day_time
    }

    /// Время суток на игровое время (`UpdateDayTime`).
    fn day_time_at(&self, time: [i32; 5]) -> usize {
        let secs = (time[2] + 60 * time[1] + 3600 * time[0]) as f32;
        let t = &self.times;
        if secs >= t[0] && secs < t[1] {
            SUNRISE
        } else if secs >= t[1] && secs < t[2] {
            DAY
        } else if secs >= t[2] && secs < t[3] {
            SUNSET
        } else {
            NIGHT
        }
    }

    /// время суток сменилось по игровому времени — сразу и плавно (решение пользователя 27.10.2026, issue #20;
    /// у оригинала — ступенью при выезде из города). Переход начинается с того, что видно сейчас, даже если прежний
    /// не кончился. Возвращает, сменилось ли время суток.
    pub fn fade_day_time(&mut self, time: [i32; 5]) -> bool {
        let next = self.day_time_at(time);
        if next == self.day_time {
            return false;
        }
        if self.smooth.is_some() {
            // Вид идёт по часам сам (`set_smooth`), меняется только метка.
            self.day_time = next;
            return true;
        }
        let colors = std::array::from_fn(|i| self.base_color(i));
        let shadow = match self.shadow() {
            (true, s) => s,
            _ => 0.0,
        };
        self.fade = Some(Fade { colors, sun: self.sun_dir(), map_sun: self.map_sun_dir(), shadow, sky_shadow: self.sky_shadow_transparency(), presence: self.shadow_presence(), glow: self.lamp_glow(), stars: self.stars_alpha(), kind: self.current, day_time: self.day_time, t: 0.0 });
        self.day_time = next;
        self.stale = true;
        self.update_colors();
        true
    }

    /// Доля нового времени суток в плавной смене (1 — смены нет): ею рендер смешивает лайтмап и облака с прежними
    /// (в смене на весь цикл — опоры `b` с опорой `a`).
    pub fn fade(&self) -> f32 {
        if let Some(s) = self.smooth {
            return s.slots().2;
        }
        self.fade.as_ref().map_or(1.0, |f| f.share(self.current))
    }

    /// Исходная пара погоды и времени.
    pub fn fade_from(&self) -> Option<(usize, usize)> {
        self.fade.as_ref().map(|f| (f.kind, f.day_time))
    }

    /// Смена на весь цикл, если она идёт: соседние опоры и доля (рендер ставит по ним лайтмапы и облака).
    pub fn smooth(&self) -> Option<Smooth> {
        self.smooth
    }

    /// Вид сразу на метку времени суток, без перехода: лайтмап, облака и звёзды метки — заново (смена настроек, №122).
    pub fn settle(&mut self) {
        self.fade = None;
        self.stale = true;
        self.update_colors();
    }

    /// Смена на весь цикл (issue #72): `Some(секунды суток)` — вид на это время (`GameTime::day_seconds`, с долями
    /// секунды: по минутам солнце шло рывками, №121), `None` — выключить. Выключить её может только смена настроек, и
    /// вид сразу встаёт на метку (решение пользователя 03.11.2026, №122: раньше шёл переход `fade` полминуты).
    pub fn set_smooth(&mut self, secs: Option<f32>) {
        match secs {
            Some(secs) => {
                let (a, b, t) = self.smooth_keys(secs);
                // Смена погоды идёт, пока пара та же; на другой паре она кончена.
                let (from, blend) = match self.smooth {
                    Some(p) if (p.a, p.b) == (a, b) => (p.from, p.blend),
                    _ => (self.current, None),
                };
                self.smooth = Some(Smooth { from, kind: self.current, blend, a, b, t });
                self.fade = None;
            }
            None => {
                if self.smooth.is_none() {
                    return;
                }
                self.smooth = None;
                self.settle();
            }
        }
        self.update_colors();
    }

    /// Опоры смены на весь цикл — середины периодов (восход, день, закат, ночь — ночь через полночь): между какими
    /// временами суток часы и доля второго. Периоды разной длины, поэтому доля кусочная: от опоры до границы периодов
    /// 0…0,5, от границы до следующей опоры 0,5…1 — на границе (смена метки `day_time`) виды поровну.
    fn smooth_keys(&self, secs: f32) -> (usize, usize, f32) {
        const DAY_SECONDS: f32 = 86400.0;
        let t = &self.times;
        let span = |from: f32, to: f32| (to - from).rem_euclid(DAY_SECONDS);
        let half: [f32; 4] = std::array::from_fn(|i| span(t[i], t[(i + 1) % 4]) / 2.0);
        for a in 0..4 {
            let b = (a + 1) % 4;
            let mid = t[a] + half[a];
            let gone = span(mid, secs);
            if gone < half[a] + half[b] {
                let share = if gone < half[a] { gone / half[a].max(1.0) * 0.5 } else { 0.5 + (gone - half[a]) / half[b].max(1.0) * 0.5 };
                return (a, b, share);
            }
        }
        (self.day_time, self.day_time, 1.0)
    }

    /// Смешать по смене на весь цикл: значение опоры `a` с опорой `b` (`of(погода, время суток)`).
    fn mix(&self, of: impl Fn(usize, usize) -> f32) -> Option<f32> {
        self.smooth.map(|s| {
            let w = s.blend.map_or(1.0, ease);
            let at = |d: usize| of(s.from, d) + (of(s.kind, d) - of(s.from, d)) * w;
            at(s.a) + (at(s.b) - at(s.a)) * s.t
        })
    }

    /// Цвет погоды без вспышки молнии, с плавной сменой времени суток.
    fn base_color(&self, item: usize) -> Vec3 {
        if let Some(s) = self.smooth {
            let w = s.blend.map_or(1.0, ease);
            let at = |d: usize| self.kinds[s.from].colors[item][d].lerp(self.kinds[s.kind].colors[item][d], w);
            return at(s.a).lerp(at(s.b), s.t);
        }
        let c = self.kinds[self.current].colors[item][self.day_time];
        self.fade.as_ref().map_or(c, |f| f.colors[item].lerp(c, f.share(self.current)))
    }

    /// `UpdateColors`: цвета времени суток; у грозы во вспышке — от белого к своим.
    fn update_colors(&mut self) {
        for i in 0..7 {
            let mut c = self.base_color(i);
            if let Some(t) = self.storm().and_then(|k| self.kinds[k].thunder.as_ref()).filter(|t| t.active) {
                c = (c - Vec3::splat(255.0)) * t.lerp + Vec3::splat(255.0);
            }
            self.colors[i] = c;
        }
    }

    /// Сдвиг облаков для кадра, рисующего мир на доле `alpha` между двумя последними шагами (`Physics::render_alpha`, как
    /// тела): погода идёт шагами мира (60 в секунду), а облака плывут ~90 м/с — без этого при кадрах чаще шагов они
    /// двигались рывками (пользователь 11.11.2026). Без доли (прогон, пауза) — после последнего шага.
    pub fn clouds_drawn(&self, alpha: Option<f32>) -> f32 {
        match alpha {
            Some(a) => self.clouds_prev + (self.clouds_offset - self.clouds_prev) * a.clamp(0.0, 1.0),
            None => self.clouds_offset,
        }
    }

    pub fn airflow(&self, alpha: Option<f32>) -> Airflow {
        let a = alpha.unwrap_or(1.0).clamp(0.0, 1.0);
        Airflow {
            velocity: self.airflow_prev.velocity.lerp(self.airflow.velocity, a),
            travel: self.airflow_prev.travel.lerp(self.airflow.travel, a),
        }
    }

    /// Кадр (`UpdateWheatherParticles` и `Render` погоды): ветер, молния по часам `now_ms`, цвета,
    /// сдвиг облаков. `dt` — секунды кадра.
    pub fn frame(&mut self, dt: f32, now_ms: i64, rand: &mut Rand) {
        self.water_seconds = now_ms as f32 * 0.001;
        self.step_wet(dt);
        let day_time = self.day_time;
        let shown = self.shown();
        let storm = self.storm();
        let (from, share) = self.eased_change();
        let speed = |k: &Kind| k.clouds_speed[day_time];
        let clouds_speed = speed(&self.kinds[from]) + (speed(&self.kinds[self.current]) - speed(&self.kinds[from])) * share;
        self.kinds[shown].wind.update(dt, rand);
        let target = self.kinds[from].surface_wind().lerp(self.kinds[self.current].surface_wind(), share);
        self.airflow_prev = self.airflow;
        self.airflow.velocity = self.airflow.velocity.lerp(target, 1.0 - (-dt * 1.4).exp());
        self.airflow.travel += self.airflow.velocity * dt;
        if let Some(t) = storm.and_then(|k| self.kinds[k].thunder.as_mut()) {
            if now_ms - t.last > t.timeout as i64 {
                t.redraw(rand);
                (t.active, t.started, t.last, t.lerp) = (true, now_ms, now_ms, 1.0);
                // Молнии: сколько (`% 4`), какая (если их больше одной) и в каком столбце экрана.
                if !t.effects.is_empty() {
                    for _ in 0..rand.next() % 4 {
                        let index = if t.effects.len() > 1 { rand.next() as usize % t.effects.len() } else { 0 };
                        let column = rand.next() % self.screen_width.max(1);
                        self.lightning.push((t.effects[index].clone(), column));
                    }
                }
            }
            let elapsed = now_ms - t.started;
            if elapsed > t.worktime as i64 {
                t.active = false;
            }
            if t.active {
                t.lerp = elapsed as f32 / t.worktime.max(1) as f32;
            }
        }
        self.clouds_prev = self.clouds_offset;
        self.clouds_offset += dt * clouds_speed;
        if let Some(f) = self.fade.as_mut() {
            f.t += dt / FADE_SECONDS;
            if f.t >= 1.0 {
                self.fade = None;
            }
        }
        if let Some(s) = self.smooth.as_mut() {
            if let Some(w) = s.blend.as_mut() {
                *w += dt / FADE_SECONDS;
                if *w >= 1.0 {
                    (s.from, s.blend) = (s.kind, None);
                    self.stale = true;
                }
            }
        }
        self.update_colors();
    }

    /// Цвет 0…1.
    pub fn color(&self, item: usize) -> Vec3 {
        self.colors[item] / 255.0
    }

    /// Цвет без вспышки молнии (№248): для того, что считается не за кадр (карта объёмных облаков — по строкам), а
    /// вспышку получает потом общим множителем.
    pub fn calm_color(&self, item: usize) -> Vec3 {
        self.base_color(item) / 255.0
    }

    pub fn sun_dir(&self) -> Vec3 {
        if let Some(s) = self.smooth {
            return if self.sun_override { temperate_smooth(s) } else { self.smooth_sun(s) };
        }
        let dir = if self.sun_override { temperate_sun(self.day_time) } else { self.sun.direction(self.day_time) };
        self.fade.as_ref().map_or(dir, |f| f.sun.lerp(dir, f.share(self.current)).normalize_or(dir))
    }

    /// Солнце карты (ключи `.ssl`) без переопределения (№233): под него запечён лайтмап нынешнего времени суток.
    pub fn map_sun_dir(&self) -> Vec3 {
        if let Some(s) = self.smooth {
            return self.smooth_sun(s);
        }
        let dir = self.sun.direction(self.day_time);
        self.fade.as_ref().map_or(dir, |f| f.map_sun.lerp(dir, f.share(self.current)).normalize_or(dir))
    }

    /// Солнце смены на весь цикл (№121): высота идёт по дуге от опоры к опоре только вперёд — на закате солнце
    /// заходит за противоположный горизонт и к ночной опоре приходит снизу (ночью у оригинала оно на горизонте
    /// по азимуту). Смесь векторов опор вела его от заката назад через зенит, и в полночь оно стояло высоко в небе.
    /// Под горизонтом свет идёт по горизонту (модели не освещаются снизу), а неба солнце не касается.
    fn smooth_sun(&self, s: Smooth) -> Vec3 {
        let asc = |d: usize| self.sun.ascention.get(d).copied().unwrap_or(0.0);
        let (from, to) = (asc(s.a), if s.b == NIGHT { 360.0 } else { asc(s.b) });
        let to = if s.a == NIGHT { to } else { to.max(from) };
        let deg = from + (to - from) * s.t;
        if deg <= 180.0 {
            let rad = deg.to_radians();
            let az = self.sun.azimuth.to_radians();
            return Vec3::new(az.cos() * rad.cos(), rad.sin(), az.sin() * rad.cos()).normalize();
        }
        let az = (self.sun.azimuth + deg).to_radians();
        Vec3::new(az.cos(), 0.0, az.sin())
    }

    /// Доля теней у горизонта в смене на весь цикл: тени гаснут, пока солнце садится, и проявляются, пока встаёт
    /// (№121) — иначе от лежащего на горизонте света они тянулись бы через весь кадр. Вне смены — 1.
    fn horizon(&self) -> f32 {
        if self.smooth.is_none() {
            return 1.0;
        }
        let y = (self.sun_dir().y / 0.12).clamp(0.0, 1.0);
        y * y * (3.0 - 2.0 * y)
    }

    /// Видны ли тени и их прозрачность. Ночью теней нет при любой погоде — явное правило движка (тени у нас свои):
    /// у `r1m2_rain` в `weather.xml` ночью `ShadowVisibility="1"`, а ночное солнце лежит на горизонте, и тени
    /// тянулись через весь кадр. В плавной смене невидимые тени — это сила 0: они проявляются и гаснут.
    pub fn shadow(&self) -> (bool, f32) {
        if let Some(s) = self.mix(|k, d| self.shadow_at(k, d)) {
            let s = s * self.horizon();
            return (s > 0.0, s);
        }
        let k = self.kind();
        let visible = k.shadow_visible[self.day_time] && self.day_time != NIGHT;
        let transparency = k.shadow_transparency[self.day_time];
        match self.fade.as_ref() {
            None => (visible, transparency),
            Some(f) => {
                let s = f.shadow + (if visible { transparency } else { 0.0 } - f.shadow) * f.share(self.current);
                (s > 0.0, s)
            }
        }
    }

    /// Прозрачность тени от неба в единицах ShadowTransparency, в том числе при погашенных солнечных тенях.
    pub fn sky_shadow_transparency(&self) -> f32 {
        if let Some(value) = self.mix(|kind, time| self.kinds[kind].shadow_transparency[time]) {
            return value;
        }
        let value = self.kind().shadow_transparency[self.day_time];
        self.fade.as_ref().map_or(value, |f| f.sky_shadow + (value - f.sky_shadow) * f.share(self.current))
    }

    /// Горят ли фонари (`ai::UpdateLights`: когда погода гасит тени). У оригинала время суток сменяется ступенью, и
    /// фонари — вместе с ним; в плавной смене они зажигаются в её начале (смеркается сразу) и гаснут в конце (пока
    /// светает) — сила теней доходит до нуля только к концу перехода, и фонари полминуты не горели в темноте (№52).
    pub fn lamps(&self) -> bool {
        if self.smooth.is_some() {
            return self.lamp_glow() > 0.0;
        }
        self.shadows_hidden() || self.fade.as_ref().is_some_and(|f| f.shadow <= 0.0)
    }

    /// Погода на время суток не показывает теней (ночь, ненастье с `ShadowVisibility="0"`).
    fn shadows_hidden(&self) -> bool {
        self.hidden_at(self.current, self.day_time)
    }

    fn hidden_at(&self, kind: usize, day_time: usize) -> bool {
        let k = &self.kinds[kind];
        !(k.shadow_visible[day_time] && day_time != NIGHT)
    }

    /// Сила теней погоды `kind` на время суток без перехода (невидимые — 0).
    fn shadow_at(&self, kind: usize, day_time: usize) -> f32 {
        if self.hidden_at(kind, day_time) { 0.0 } else { self.kinds[kind].shadow_transparency[day_time] }
    }

    /// Насколько тени гасят солнечный свет моделей (0…1). Вне смены — 1: у оригинала тень на модели — это просто нет
    /// солнца. В плавной смене тени проявляются и гаснут вместе с силой теней земли (`shadow`); без этой доли модели в
    /// первый же кадр перехода к утру теряли солнце в тени целиком, и тени появлялись разом (№55).
    pub fn shadow_presence(&self) -> f32 {
        if let Some(v) = self.mix(|k, d| if self.hidden_at(k, d) { 0.0 } else { 1.0 }) {
            return v * self.horizon();
        }
        let s = if self.shadows_hidden() { 0.0 } else { 1.0 };
        self.fade.as_ref().map_or(s, |f| f.presence + (s - f.presence) * f.share(self.current))
    }

    /// Накал фонарей (0…1): у оригинала они зажигаются и гаснут ступенью; в плавной смене их свет разгорается за
    /// переход к темноте и меркнет за переход к свету, а сами фонари горят, пока накал не дошёл до нуля (`lamps`, №55).
    pub fn lamp_glow(&self) -> f32 {
        if let Some(v) = self.mix(|k, d| if self.hidden_at(k, d) { 1.0 } else { 0.0 }) {
            return v;
        }
        let s = if self.shadows_hidden() { 1.0 } else { 0.0 };
        self.fade.as_ref().map_or(s, |f| f.glow + (s - f.glow) * f.share(self.current))
    }

    /// Ненастье и его сила (0…1). Ступенью (выезд, скрипт) — сразу целиком, как у оригинала; сменилась погода в плавной
    /// смене или на весь цикл (№279) — дождь новой разгорается по доле перехода, прежней — стихает (решение
    /// пользователя 17.11.2026). Ненастье на ненастье — сразу новое целиком. Сила — S-кривой по середине перехода
    /// (0 до четверти, 1 после трёх четвертей): по прямой дождь секундами падал редкими каплями, как артефакт.
    pub fn precipitation(&self) -> Option<(&Inclement, f32)> {
        let (from, t) = self.change();
        let t = ease(rain_ramp(t));
        match (self.kinds[from].inclement.as_ref(), self.kinds[self.current].inclement.as_ref()) {
            (old, Some(new)) => Some((new, if old.is_some() { 1.0 } else { t })),
            (Some(old), None) => Some((old, 1.0 - t)),
            _ => None,
        }
    }

    /// №509, решение пользователя 20.12.2026. Снег оставляет частицы и приглушает солнце,
    /// но не даёт ударов капель и не мочит землю.
    pub fn rain(&self) -> Option<(&Inclement, f32)> {
        self.precipitation().filter(|(inc, _)| !inc.is_snow())
    }

    /// Погода, от которой идёт переход, и доля новой (`current`): без смены погоды — `current` и 1.
    fn change(&self) -> (usize, f32) {
        match (self.smooth, self.fade.as_ref()) {
            (Some(s), _) => (s.from, s.blend.unwrap_or(1.0)),
            (None, Some(f)) => (f.kind, f.t),
            _ => (self.current, 1.0),
        }
    }

    /// Во сколько раз погода сокращает туман (`reduceDistFactor`) — долей перехода, если на нём сменилась погода
    /// (№279): иначе дальность прорисовки менялась скачком (на весь цикл — на середине пары).
    pub fn fog_reduce(&self) -> f32 {
        let (from, t) = self.eased_change();
        let (a, b) = (self.kinds[from].reduce, self.kinds[self.current].reduce);
        a + (b - a) * t
    }

    /// [`Weather::change`] с долей на виде ([`ease`]).
    fn eased_change(&self) -> (usize, f32) {
        let (from, t) = self.change();
        (from, ease(t))
    }

    /// Погода, чья гроза идёт (№330): в смене погоды — только пока её дождь во всю силу ([`rain_ramp`]: прежней — до
    /// четверти перехода, новой — с трёх четвертей); до №330 гроза сменялась на середине, при половинном дожде.
    fn storm(&self) -> Option<usize> {
        let (from, t) = self.change();
        let kind = match rain_ramp(t) {
            x if x <= 0.0 => from,
            x if x >= 1.0 => self.current,
            _ => return None,
        };
        self.kinds[kind].thunder.is_some().then_some(kind)
    }

    /// Волны воды погоды (№330): в смене погоды — и прежние с долей новых, вода смешивает их рисунки
    /// (`WaterPass::weather`); до №330 сменялись ступенью на середине.
    pub fn water_waves(&self) -> (crate::render::water::Waves, Option<(crate::render::water::Waves, f32)>) {
        let (from, t) = self.eased_change();
        let waves = self.kinds[self.current].water_waves;
        (waves, (from != self.current && t < 1.0).then(|| (self.kinds[from].water_waves, t)))
    }

    /// Высота купола неба (`base / skyDomeFactor`), в смене погоды — долей новой (№330: у ясной 0,96, у дождя 0,5 —
    /// купол и тени облаков прыгали в конце перехода).
    pub fn sky_dome(&self, base: f32) -> f32 {
        let (from, t) = self.eased_change();
        let (a, b) = (base / self.kinds[from].sky_dome_factor, base / self.kinds[self.current].sky_dome_factor);
        a + (b - a) * t
    }

    /// Звёзды ночью (0…1): в плавной смене они проявляются и гаснут.
    pub fn stars_alpha(&self) -> f32 {
        if let Some(v) = self.mix(|_, d| if d == NIGHT { 1.0 } else { 0.0 }) {
            return v;
        }
        let s = if self.day_time == NIGHT { 1.0 } else { 0.0 };
        self.fade.as_ref().map_or(s, |f| f.stars + (s - f.stars) * f.share(self.current))
    }

    pub fn lightmap(&self, level_dir: &Path) -> Option<PathBuf> {
        self.lightmap_at(level_dir, self.current, self.day_time)
    }

    /// Лайтмап погоды `kind` на время суток.
    pub fn lightmap_at(&self, level_dir: &Path, kind: usize, day_time: usize) -> Option<PathBuf> {
        let kind = &self.kinds[kind];
        lightmap_path(level_dir, &kind.lightmaps[day_time], &kind.name, TYPES[day_time])
    }

    pub fn clouds(&self, game: &Game) -> Option<PathBuf> {
        self.clouds_at(game, self.current, self.day_time)
    }

    pub fn clouds_at(&self, game: &Game, kind: usize, day_time: usize) -> Option<PathBuf> {
        let name = &self.kinds[kind].clouds[day_time];
        Some(game.root.join("data/weathertexs").join(name)).filter(|p| !name.is_empty() && p.is_file())
    }

    pub fn stars(&self, game: &Game) -> Option<PathBuf> {
        Some(game.root.join("data/weathertexs").join(&self.stars)).filter(|p| !self.stars.is_empty() && p.is_file())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_wind_prefers_wind_info_and_uses_waves_in_old_presets() {
        let preset = |text| Kind::read(&xml::parse(text).unwrap(), &mut Rand::new(1));
        let nominal = preset(r#"<WeatherItem waterSpeed="0.13" waterCourseAngle="0"/>"#);
        assert!(nominal.surface_wind().abs_diff_eq(Vec2::new(0.0, -3.9), 1e-5));
        let calm = preset("<WeatherItem/>");
        assert_eq!(calm.surface_wind(), Vec2::ZERO);
        let configured = preset(r#"<WeatherItem waterSpeed="0.13"><WindInfo windMinVel="6" windMaxVel="8"/></WeatherItem>"#);
        assert!((configured.surface_wind().length() - 7.0).abs() < 1e-5);
    }

    /// Переопределённое солнце (№232): утром на востоке и вечером на западе низко, днём на юге ниже ключей карты по
    /// умолчанию; ночью — на горизонте. В смене на весь цикл азимут идёт только вперёд, под горизонтом высота 0.
    #[test]
    fn temperate_sun_is_low_and_moves_east_to_west() {
        let elev = |v: Vec3| v.y.asin().to_degrees();
        let default = Sun::from_keys(&HashMap::new());
        for d in [SUNRISE, DAY, SUNSET] {
            assert!(elev(temperate_sun(d)) < elev(default.direction(d)) - 15.0, "время суток {d}");
        }
        assert!(elev(temperate_sun(SUNRISE)) < 20.0 && elev(temperate_sun(SUNSET)) < 20.0);
        assert!(temperate_sun(SUNRISE).x > 0.9 && temperate_sun(SUNSET).x < -0.9, "восход — восток (+X), закат — запад");
        assert!(temperate_sun(DAY).z < -0.7, "днём — юг (−Z)");
        assert!(temperate_sun(NIGHT).y.abs() < 1e-6);
        let bearing = |v: Vec3| v.x.atan2(v.z).to_degrees().rem_euclid(360.0);
        let mut prev: Option<f32> = None;
        for (a, b) in [(SUNRISE, DAY), (DAY, SUNSET), (SUNSET, NIGHT), (NIGHT, SUNRISE)] {
            for i in 0..=10 {
                let v = temperate_smooth(Smooth { from: 0, kind: 0, blend: None, a, b, t: i as f32 / 10.0 });
                assert!((v.length() - 1.0).abs() < 1e-4 && v.y >= 0.0);
                let now = bearing(v);
                if let Some(p) = prev {
                    assert!((now - p).rem_euclid(360.0) < 60.0, "азимут назад: {p} → {now}");
                }
                prev = Some(now);
            }
        }
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn day_time_steps_and_sun() {
        let root = crate::test_snapshot();
        let game = Game::open(root).expect("игра");
        let detail = game.root.join("data/maps/r1m1/weatherdetail.xml");
        let sun = Sun { azimuth: 45.0, ascention: [45.0, 55.0, 127.0] };
        let mut w = Weather::load(&game, &detail, sun, &mut Rand::new(1)).expect("погода r1m1");
        assert_eq!(w.kinds.len(), 2);
        // Новая игра: время 0, день месяца 1 — ночь. 10:00 — ещё восход (день с 11:30).
        assert!(!w.update_day_time([0, 0, 1, 1, 0]));
        assert_eq!(w.day_time, NIGHT);
        assert!(w.update_day_time([10, 0, 10, 9, 2234]));
        assert_eq!(w.day_time, SUNRISE);
        w.update_day_time([12, 0, 10, 9, 2234]);
        assert_eq!(w.day_time, DAY);
        assert!(w.sun_dir().y > 0.8);
        w.update_day_time([23, 40, 10, 9, 2234]);
        assert_eq!(w.day_time, NIGHT);
        assert!(w.sun_dir().y.abs() < 1e-5);
        assert!(!w.shadow().0);
        assert!(w.lightmap(&game.root.join("data/maps/r1m1")).is_some());
    }

    /// ночь → восход плавно — цвета, солнце и звёзды на полпути на половине `FADE_SECONDS`, потом ровно новые.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn day_time_fades() {
        let root = crate::test_snapshot();
        let game = Game::open(root).expect("игра");
        let detail = game.root.join("data/maps/r1m1/weatherdetail.xml");
        let sun = Sun { azimuth: 45.0, ascention: [45.0, 55.0, 127.0] };
        let mut w = Weather::load(&game, &detail, sun, &mut Rand::new(1)).expect("погода r1m1");
        w.set_calm();
        w.update_day_time([2, 0, 10, 9, 2234]);
        let night = (w.color(SKY), w.sun_dir());
        w.kinds[w.current].shadow_transparency[NIGHT] = 16.0;
        w.kinds[w.current].shadow_transparency[SUNRISE] = 64.0;
        assert!(!w.shadow().0);
        assert_eq!(w.sky_shadow_transparency(), 16.0);
        assert!(!w.fade_day_time([2, 30, 10, 9, 2234]), "та же ночь — смены нет");
        assert!(w.fade_day_time([10, 0, 10, 9, 2234]));
        assert_eq!(w.day_time, SUNRISE);
        assert_eq!(w.fade(), 0.0);
        assert!((w.color(SKY) - night.0).length() < 1e-5, "в начале — как было");
        let mut rand = Rand::new(2);
        let steps = (FADE_SECONDS / 2.0 / 0.02).round() as usize;
        for _ in 0..steps {
            w.frame(0.02, 0, &mut rand);
        }
        let k = w.kind();
        let half = (night.0 * 255.0).lerp(k.colors[SKY][SUNRISE], 0.5) / 255.0;
        assert!((w.sky_shadow_transparency() - 40.0).abs() < 1e-3);
        assert!((w.color(SKY) - half).length() < 1e-3, "на полпути {:?} ≠ {:?}", w.color(SKY), half);
        assert!((w.stars_alpha() - 0.5).abs() < 1e-3);
        assert!(w.sun_dir().y > night.1.y && w.sun_dir().y < w.sun.direction(SUNRISE).y);
        assert!(w.lamps(), "светает — фонари ещё горят");
        // Тень на моделях и накал фонарей — тоже на полпути, а не ступенью (№55).
        assert!((w.shadow_presence() - 0.5).abs() < 1e-3, "тени моделей {}", w.shadow_presence());
        assert!((w.lamp_glow() - 0.5).abs() < 1e-3, "накал фонарей {}", w.lamp_glow());
        for _ in 0..steps + 1 {
            w.frame(0.02, 0, &mut rand);
        }
        assert_eq!(w.fade(), 1.0);
        assert_eq!(w.color(SKY), w.kind().colors[SKY][SUNRISE] / 255.0);
        assert_eq!(w.stars_alpha(), 0.0);
        assert!(w.shadow().0 && !w.lamps(), "рассвет кончился — тени есть, фонари погасли");
        assert_eq!((w.shadow_presence(), w.lamp_glow()), (1.0, 0.0));
        // К ночи фонари зажигаются в начале перехода, а не когда тени догаснут (№52), — с нулевого накала.
        assert!(w.fade_day_time([23, 30, 10, 9, 2234]));
        assert!(w.shadow().0 && w.lamps());
        assert_eq!((w.shadow_presence(), w.lamp_glow()), (1.0, 0.0));
    }

    /// Смена на весь цикл (issue #72): опоры — середины периодов, вид идёт по часам без скачков (и через границы
    /// периодов, и через полночь), в периоде преобладает его время суток; выключение — переходом от видимого.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn day_time_spans_whole_cycle() {
        let root = crate::test_snapshot();
        let game = Game::open(root).expect("игра");
        let detail = game.root.join("data/maps/r1m1/weatherdetail.xml");
        let sun = Sun { azimuth: 45.0, ascention: [45.0, 55.0, 127.0] };
        let mut w = Weather::load(&game, &detail, sun, &mut Rand::new(1)).expect("погода r1m1");
        w.set_calm();
        let at = |h: i32, m: i32| [h, m, 0, 9, 2234];
        let secs = |h: i32, m: i32| (h * 3600 + m * 60) as f32;
        // Середины: восход 8:30, день 15:30, закат 21:30, ночь 2:30 (5:30, 11:30, 19:30, 23:30 — границы).
        w.set_smooth(Some(secs(8, 30)));
        assert_eq!(w.smooth().map(|s| (s.a, s.b, s.t)), Some((SUNRISE, DAY, 0.0)));
        assert_eq!(w.color(SKY), w.kind().colors[SKY][SUNRISE] / 255.0);
        w.set_smooth(Some(secs(12, 0)));
        let s = w.smooth().unwrap();
        assert_eq!((s.a, s.b), (SUNRISE, DAY));
        // 11:30 — граница: поровну; 12:00 — полчаса из четырёх второй половины.
        assert!((s.t - (0.5 + 0.5 / 8.0)).abs() < 1e-4, "{}", s.t);
        w.set_smooth(Some(secs(4, 0)));
        let s = w.smooth().unwrap();
        assert_eq!((s.a, s.b), (NIGHT, SUNRISE));
        assert!((s.t - 0.25).abs() < 1e-4);
        w.set_smooth(Some(secs(23, 59)));
        assert_eq!(w.smooth().map(|s| (s.a, s.b)), Some((SUNSET, NIGHT)));
        // Минута за минутой сутки целиком: цвета и солнце без скачков, своё время суток преобладает.
        let mut prev: Option<(Vec3, Vec3)> = None;
        for minute in 0..24 * 60 + 1 {
            let time = at(minute / 60 % 24, minute % 60);
            w.set_smooth(Some(secs(time[0], time[1])));
            w.fade_day_time(time);
            let s = w.smooth().unwrap();
            let own = if s.t < 0.5 { s.a } else { s.b };
            assert!(own == w.day_time || (s.t - 0.5).abs() < 0.01, "{time:?}: метка {} при {:?}", w.day_time, s);
            let now = (w.color(SKY), w.sun_dir());
            if let Some((c, d)) = prev {
                assert!((now.0 - c).length() < 0.01 && (now.1 - d).length() < 0.02, "скачок в {time:?}");
            }
            prev = Some(now);
        }
        // Ночью — звёзды и фонари, солнце на горизонте; к утру солнце поднимается.
        w.set_smooth(Some(secs(2, 30)));
        assert_eq!((w.stars_alpha(), w.lamp_glow()), (1.0, 1.0));
        assert!(w.lamps() && !w.shadow().0 && w.sun_dir().y.abs() < 1e-5);
        w.set_smooth(Some(secs(5, 30)));
        assert!((w.stars_alpha() - 0.5).abs() < 1e-4 && w.sun_dir().y > 0.1);
        // После заката солнце садится и до ночи не встаёт (№121: смесь векторов вела его назад через зенит), тени
        // гаснут с ним.
        w.set_smooth(Some(secs(21, 30)));
        let mut prev = w.sun_dir().y;
        for minute in 1..5 * 60 {
            w.set_smooth(Some(secs(21, 30) + minute as f32 * 60.0));
            let y = w.sun_dir().y;
            assert!(y <= prev + 1e-6, "солнце встаёт ночью: {minute} мин после 21:30");
            prev = y;
        }
        w.set_smooth(Some(secs(0, 0)));
        assert!(w.sun_dir().y <= 0.0 && !w.shadow().0 && w.shadow_presence() == 0.0);
        // Внутри минуты солнце тоже идёт (по минутам оно шло рывками).
        w.set_smooth(Some(secs(22, 12)));
        let a = w.sun_dir();
        w.set_smooth(Some(secs(22, 12) + 30.0));
        assert!(w.sun_dir() != a);
        // Выключение (смена настроек, №122): сразу вид метки, без перехода.
        w.set_smooth(Some(secs(2, 30)));
        w.fade_day_time(at(2, 30));
        w.set_smooth(None);
        assert!(w.smooth().is_none() && w.fade() == 1.0 && w.stale);
        assert_eq!(w.color(SKY), w.kind().colors[SKY][NIGHT] / 255.0);
        assert_eq!(w.sun_dir(), w.sun.direction(NIGHT));
    }

    /// Смена погоды (№279): вид не скачет ни в плавной смене, ни на весь цикл, дождь разгорается и стихает долей
    /// перехода, `roll` выбирает только другую погоду.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn weather_change_is_smooth() {
        let root = crate::test_snapshot();
        let game = Game::open(root).expect("игра");
        let detail = game.root.join("data/maps/r1m1/weatherdetail.xml");
        let sun = Sun { azimuth: 45.0, ascention: [45.0, 55.0, 127.0] };
        let mut w = Weather::load(&game, &detail, sun, &mut Rand::new(1)).expect("погода r1m1");
        let rain = w.kinds.iter().position(|k| k.inclement.is_some()).expect("дождь на r1m1");
        w.set_calm();
        let calm = w.current;
        let mut rand = Rand::new(2);
        // Плавная смена: переход начат от ночи ясной погоды, погода сменилась — цвет тот же, дождя ещё нет.
        w.update_day_time([2, 0, 10, 9, 2234]);
        let night = w.color(SKY);
        assert!(w.fade_day_time([10, 0, 10, 9, 2234]));
        w.switch(rain);
        assert!((w.color(SKY) - night).length() < 1e-5 && w.fade() == 0.0);
        assert_eq!(w.fog_reduce(), w.kinds[calm].reduce, "туман в начале — прежней погоды");
        assert_eq!(w.rain().map(|(_, s)| s), Some(0.0));
        let steps = (FADE_SECONDS / 2.0 / 0.02).round() as usize;
        for _ in 0..steps {
            w.frame(0.02, 0, &mut rand);
        }
        assert!((w.rain().unwrap().1 - 0.5).abs() < 1e-3, "дождь на полпути");
        for _ in 0..steps + 1 {
            w.frame(0.02, 0, &mut rand);
        }
        assert_eq!(w.rain().map(|(_, s)| s), Some(1.0));
        assert_eq!(w.color(SKY), w.kinds[rain].colors[SKY][SUNRISE] / 255.0);
        // Дождь → ясно: стихает.
        assert!(w.fade_day_time([16, 0, 10, 9, 2234]));
        w.switch(calm);
        assert_eq!(w.rain().map(|(_, s)| s), Some(1.0));
        for _ in 0..steps {
            w.frame(0.02, 0, &mut rand);
        }
        assert!((w.rain().unwrap().1 - 0.5).abs() < 1e-3, "стихает на полпути");
        // На весь цикл: погода сменилась на новой паре — вид без скачка, переход за `FADE_SECONDS`, как в плавной
        // смене (за весь период дождь часами падал редкими каплями), ненастье — с его середины.
        w.set_smooth(Some(15.5 * 3600.0));
        w.set_smooth(Some(15.5 * 3600.0 + 1.0));
        let before = w.color(SKY);
        w.switch(rain);
        assert!((w.color(SKY) - before).length() < 1e-5, "скачок при смене погоды");
        let s = w.smooth().unwrap();
        assert_eq!((s.from, s.kind, s.a, s.blend), (calm, rain, DAY, Some(0.0)));
        assert_eq!(s.slots(), ((calm, DAY), (rain, DAY), 0.0), "рендеру — опора `a` прежней и новой погоды");
        assert!(w.rain().unwrap().1 == 0.0 && w.shown() == calm && w.fog_reduce() == w.kinds[calm].reduce);
        let (mut prev, mut fog) = (w.color(SKY), w.fog_reduce());
        let step = (w.kinds[rain].reduce - w.kinds[calm].reduce).abs() / 100.0 + 1e-6;
        // №330: купол, волны воды — тоже долей; трогаются мягко (S-кривая), гроза — только при полном дожде.
        let (dome, dome_to) = (w.sky_dome(100.0), 100.0 / w.kinds[rain].sky_dome_factor);
        let dome_step = (dome_to - dome).abs() / 100.0 + 1e-6;
        let (mut dome_prev, mut share_prev) = (dome, 0.0);
        for i in 0..steps {
            w.frame(0.02, 0, &mut rand);
            assert!((w.color(SKY) - prev).length() < 0.01 && (w.fog_reduce() - fog).abs() <= step, "скачок в смене погоды");
            assert!((w.sky_dome(100.0) - dome_prev).abs() <= dome_step, "скачок купола");
            let share = w.water_waves().1.map_or(1.0, |(_, t)| t);
            assert!(share >= share_prev && share - share_prev < 0.002, "скачок волн воды");
            if i == 0 {
                assert!(w.fade() < 0.02 * 0.02 / FADE_SECONDS, "смена погоды трогается мягко: {}", w.fade());
            }
            if rain_ramp(w.smooth().unwrap().blend.unwrap()) > 0.0 {
                assert!(w.storm().is_none(), "гроза до полного дождя");
            }
            (prev, fog, dome_prev, share_prev) = (w.color(SKY), w.fog_reduce(), w.sky_dome(100.0), share);
        }
        assert!((w.rain().unwrap().1 - 0.5).abs() < 1e-3 && (w.fade() - 0.5).abs() < 1e-3, "на полпути за {} с", FADE_SECONDS / 2.0);
        for _ in 0..steps + 1 {
            w.frame(0.02, 0, &mut rand);
            assert!((w.color(SKY) - prev).length() < 0.01, "скачок в смене погоды");
            assert!((w.sky_dome(100.0) - dome_prev).abs() <= dome_step, "скачок купола");
            prev = w.color(SKY);
            dome_prev = w.sky_dome(100.0);
        }
        assert_eq!(w.sky_dome(100.0), dome_to);
        assert!(w.water_waves().1.is_none() && w.storm() == w.kinds[rain].thunder.as_ref().map(|_| rain));
        let s = w.smooth().unwrap();
        assert_eq!((s.from, s.kind, s.blend), (rain, rain, None), "смена погоды кончилась");
        assert_eq!(s.slots().0, (rain, DAY));
        assert!(w.shown() == rain && w.rain().unwrap().1 == 1.0 && w.fog_reduce() == w.kinds[rain].reduce);
        // `roll` — только другая погода и не всегда.
        let (mut changed, n) = (0, w.kinds.len());
        for _ in 0..300 {
            let was = w.current;
            if w.roll(&mut rand) {
                assert_ne!(w.current, was);
                changed += 1;
            }
            assert!(w.current < n);
        }
        assert!((60..140).contains(&changed), "сменилась {changed} раз из 300");
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn snow_keeps_particles_without_rain_or_puddles() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let detail = game.root.join("data/maps/r1m1/weatherdetail.xml");
        let sun = Sun { azimuth: 45.0, ascention: [45.0, 55.0, 127.0] };
        let mut w = Weather::load(&game, &detail, sun, &mut Rand::new(1)).unwrap();
        let snow = w.kinds.iter().position(|k| k.inclement.is_some()).unwrap();
        let inc = w.kinds[snow].inclement.as_mut().unwrap();
        inc.sound = "ET_S_RAIN".into();
        assert!(inc.play_sound());
        inc.effect = "ET_PS_SNOW_WEATHER".into();
        assert!(!inc.play_sound());
        inc.sound = "ET_S_WIND".into();
        assert!(inc.play_sound());
        w.set_active(snow);
        w.set_wet(None);
        assert_eq!(w.precipitation().unwrap().1, 1.0);
        assert!(w.rain().is_none());
        w.step_wet(WET_SECONDS);
        assert_eq!(w.wet, Some(0.0));
        w.set_wet(Some(1.0));
        assert_eq!(w.wet(), 0.0);
    }

    /// Лужи (№319): мокрость с начала карты — по погоде, под дождём набирается за `WET_SECONDS`, без него сохнет за
    /// `DRY_SECONDS`, загрузка сейва ставит её по погоде сейва.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn wetness_grows_in_rain_and_dries_after() {
        let root = crate::test_snapshot();
        let game = Game::open(root).expect("игра");
        let detail = game.root.join("data/maps/r1m1/weatherdetail.xml");
        let sun = Sun { azimuth: 45.0, ascention: [45.0, 55.0, 127.0] };
        let mut w = Weather::load(&game, &detail, sun, &mut Rand::new(1)).expect("погода r1m1");
        let rain = w.kinds.iter().position(|k| k.inclement.is_some()).expect("дождь на r1m1");
        let mut rand = Rand::new(2);
        let run = |w: &mut Weather, rand: &mut Rand, seconds: f32| {
            for _ in 0..(seconds / 0.02).round() as usize {
                w.frame(0.02, 0, rand);
            }
        };
        w.set_calm();
        assert_eq!(w.wet(), 0.0, "ясная карта — сухо");
        run(&mut w, &mut rand, 1.0);
        assert_eq!(w.wet(), 0.0);
        // Дождь ступенью (скрипт): лужи не сразу, а за `WET_SECONDS`.
        w.set_active(rain);
        run(&mut w, &mut rand, WET_SECONDS / 2.0);
        assert!((w.wet() - 0.5).abs() < 0.01, "на полпути намокания: {}", w.wet());
        run(&mut w, &mut rand, WET_SECONDS);
        assert_eq!(w.wet(), 1.0);
        // Дождь кончился: сохнет медленнее, чем намокала.
        w.set_calm();
        run(&mut w, &mut rand, WET_SECONDS);
        assert!(w.wet() > 0.5, "сохла бы быстрее, чем намокала: {}", w.wet());
        run(&mut w, &mut rand, DRY_SECONDS);
        assert_eq!(w.wet(), 0.0);
        // Сейв с дождём — сразу мокро; на новой карте с дождём — тоже.
        let name = w.kinds[rain].name.clone();
        w.load_state(&name, DAY);
        assert_eq!(w.wet(), 1.0);
        run(&mut w, &mut rand, 1.0);
        assert_eq!(w.wet(), 1.0);
        // Сейв движка с мокростью (`ExmWetness`) — с неё, а не по погоде: дождь идёт, лужи ещё набираются.
        w.load_state(&name, DAY);
        w.set_wet(Some(0.3));
        assert_eq!(w.wet(), 0.3);
        run(&mut w, &mut rand, WET_SECONDS / 10.0);
        assert!((w.wet() - 0.4).abs() < 0.01, "набирается с сохранённой: {}", w.wet());
    }
}
