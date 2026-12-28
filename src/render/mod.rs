//! Рендер уровня на wgpu: небо, ландшафт, модели, дороги, трава, вода.
//!
//! Оси и порядок обхода — как в Direct3D оригинала: левая система, лицевые грани по часовой.

mod ripples;
mod wgsl;
mod ocean;
mod instances;
mod shadow;
mod bundle;
mod shadowmesh;
mod shadowbatch;
pub(crate) mod grasspress;
mod contour;
mod godrays;
mod froxel;
mod town_fog;
mod terrainshadow;
pub mod film;
pub mod gputime;
pub mod overdraw;
mod grassorder;
mod wind_dust;
mod grade;
pub(crate) mod preview_light;
pub mod lights;
pub mod loader;
pub mod water;
mod planar;
mod envcube;
mod raytrace;
mod refraction;
mod motion_blur;
mod ssr;
mod ao;
mod vehicle_sky;
mod cloudshadow;
mod weathertex;
mod vclouds;
pub(crate) use vclouds::CloudProfile;
mod particles;
mod post;
#[cfg(windows)]
mod dx9;
#[cfg(windows)]
mod game_material;
mod lens;
pub mod ui;
use crate::camera::Camera;
use crate::formats::{dds, gam};
use crate::game::Game;
use crate::level::{sky_dome_width, Level, CELL, TILE, WATER_STEP};
use crate::grass;
use anyhow::Result;
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use crate::graphics::CloudPlacement;
use wgpu::util::DeviceExt;

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Цвет мира и постэффектов до вывода в окно. В 8 бит переводим после коррекции яркости.
const SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Сторона слоя в массиве тайлов: большинство тайлов игры 512x512.
const TILE_TEXTURE_SIZE: u32 = 512;
/// Туман оригинала при lsViewDistanceDivider = 1: 12 патчей по 128 юнитов.
pub const FOG_START: f32 = 256.0;
pub const FOG_END: f32 = 1433.6;
/// Доля листьев в разрежённом варианте куста.
const GRASS_DENSITY: u32 = 50;
/// Во сколько раз медленнее плывут облака с «Объёмными облаками» (решение пользователя 11.11.2026, №231): на скорости
/// погоды (~90 м/с) объёмные облака заметно подрагивают — их карта пересчитывается по строкам за несколько кадров.
const VOL_CLOUDS_DRIFT: f32 = 0.5;
/// Радиус атмосферы из настроек движка: насколько купол неба загибается к краям.
const ATMO_RADIUS: f32 = 20000.0;
const SKY_GRID: usize = 20;
/// Части `Renderer::render` для замера (`EXM_BENCH`), мс с начала работы.
pub const RENDER_PARTS: usize = 19;
pub const RENDER_NAMES: [&str; RENDER_PARTS] = [
    "загрузка экземпляров и построение частиц",
    "следы, декали и буферы частиц",
    "подготовка воды",
    "подготовка солнечных теней",
    "настройки проходов и погода",
    "сбор и упаковка источников света",
    "запуск потока солнечных теней и рябь",
    "тени источников света",
    "тени рельефа, туман и облака",
    "куб окружения и сцена для лучей",
    "отражение и волны воды",
    "модели, трава, земля и небо",
    "дороги, вода, частицы и AO",
    "сумеречные лучи",
    "постэффекты и интерфейс",
    "ожидание потока солнечных теней",
    "отправка команд",
    "ожидание контактных теней и загрузка",
    "контактные тени на рабочем потоке",
];
/// Наибольшее число каскадов (опция «Дальность детальных теней», №124); при наименьшей дальности их три, как до опции.
const CASCADES: usize = 5;
const CASCADE_PARAMS: usize = 20;
// Солнечные каскады используют одинаковое разрешение, поскольку лежат в массиве текстур.
const SHADOW_SIZE: u32 = 2048;
// Совпадает с полосой смешивания в cascade_visibility (globals.wgsl).
const CASCADE_BLEND_START: f32 = 0.9;
/// Каскады до опции (№124): ближний до 40 м, средний до 150, дальний — до конца теней 520 м.
const SHADOW_SPLITS: [f32; 3] = [40.0, 150.0, 520.0];
/// Во сколько раз каскад детальных теней может быть дальше предыдущего: тексель каскада растёт с его дальней
/// границей, пиксель на экране — с ближней, и на стыке тень не крупнее ~3,5 пикселя (у прежнего среднего каскада на
/// 40 м — ~6).
const DETAIL_RATIO: f32 = 2.2;

/// Дальние границы каскадов по глубине для дальности детальных теней `detail`, м: ближний каскад — 40 м, до `detail` —
/// каскады с ростом не больше [`DETAIL_RATIO`] поровну (в логарифме), дальше — до конца теней 520 м каскадом 150 м (если
/// он не короче полутора `detail`) и последним. Если до конца теней не больше 4% сверх `detail` (500 м), детальные идут до него.
/// 40 м — ровно каскады до опции.
pub fn cascade_splits(detail: f32) -> Vec<f32> {
    let (near, end) = (SHADOW_SPLITS[0], SHADOW_SPLITS[2]);
    let mut detail = detail.clamp(near, end);
    if end <= detail * 1.04 {
        detail = end;
    }
    let tail = (SHADOW_SPLITS[1] >= detail * 1.5) as i32 + (detail < end) as i32;
    // Каскадов не больше `CASCADES`: у самой большой дальности перед хвостом шаг детальных — до ~2,31.
    let n = (((detail / near).ln() / DETAIL_RATIO.ln()).ceil().max(0.0) as i32).min(CASCADES as i32 - 1 - tail);
    let mut v = vec![near];
    for k in 1..=n {
        v.push(near * (detail / near).powf(k as f32 / n as f32));
    }
    if let Some(last) = v.last_mut() {
        *last = detail;
    }
    if SHADOW_SPLITS[1] >= detail * 1.5 {
        v.push(SHADOW_SPLITS[1]);
    }
    if detail < end {
        v.push(end);
    }
    v
}
/// Насколько карта теней отодвинута к солнцу: всё, что ближе, тень отбросит.
const SHADOW_PULLBACK: f32 = 400.0;
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    forward: [f32; 4],
    sun: [f32; 4],
    ambient: [f32; 4],
    diffuse: [f32; 4],
    /// Цвет тумана погоды и дальность отрисовки с текущей камеры.
    fog: [f32; 4],
    sky: [f32; 4],
    params: [f32; 4],
    /// Дальние границы каскадов по глубине: `[0]` — каскады 0–3, `[1]` — x каскад 4, y — сколько каскадов, z — конец
    /// теней (граница последнего), w — сторона карты теней.
    splits: [[f32; 4]; 2],
    shadow_vp: [[[f32; 4]; 4]; CASCADES],
    weather: [f32; 4],
    /// Опции графики (`graphics.rs`): x — улучшенное освещение, y — сила солнца на небе.
    options: [f32; 4],
    /// Цвет растений погоды (`CI_PLANT`, `LIGHT_PLANT` шейдеров деревьев CR).
    plant: [f32; 4],
    /// Цвет блика моделей (`LIGHT_SPECULAR`, `AnimatedModelsServer::UpdateGlobalRenderingParams`: цвет погоды
    /// `CI_SPECULAR`).
    specular: [f32; 4],
    /// Камера кадра, записанного в историю SSR (`ssr.rs`): матрица, место (w — история есть) и взгляд.
    prev_view_proj: [[f32; 4]; 4],
    prev_camera: [f32; 4],
    prev_forward: [f32; 4],
    /// Источники света (`lights.rs`): x — сколько их в буфере, y — опция (1 оригинальные, 2 улучшенные), z — конец
    /// затухания от камеры, w — сетка источников «Ультра».
    lights: [f32; 4],
    /// Сторона текселя каскадов солнечных теней, м, по порядку каскадов (`[0]` — 0–3, `[1].x` — 4).
    sun_texel: [[f32; 4]; 2],
    /// Плавная смена времени суток (`weather.rs`): x — доля нового лайтмапа и облаков (1 — прежние не нужны),
    /// y — доля ночи, z — сила теней моделей, w — число объёмов подсветки от поселений.
    blend: [f32; 4],
    /// Туман: x — качество, y — средняя высота земли, z — сила рассеяния к солнцу, w — сила сумеречного слоя.
    fog_opts: [f32; 4],
    /// Тени от облаков (№170): x — максимальная доля снятого прямого света, y — повторов карты на метр,
    /// z — высота купола над камерой, м, w — относительная сила на краю облака (0 — опция выключена).
    clouds: [f32; 4],
    /// Качание растений (№171, `wind_term`): x, y — изгиб деревьев `m_treeBendTerm`, z — фаза качания травы (2·t),
    /// w — дальность травы `g_grassDrawDist`.
    wind: [f32; 4],
    grass_quality: [f32; 4],
    /// Сглаженная скорость XZ, накопленный снос XZ. Нули при выключенном улучшенном ветре.
    airflow: [f32; 4],
    /// Динамические отражения (№208, `envcube.rs`): середина куба окружения и радиус поправки параллакса (0 — нет куба).
    probe: [f32; 4],
    /// Отражения и материалы: x — дальность луча, y — свет фонарей в точке попадания, z — отладка зеркал,
    /// w — высокое качество материалов.
    trace: [f32; 4],
    /// Объёмные облака (№226, `vclouds.rs`): x — 0 выкл, 1 карта облаков прохода, 2 плоские облака (другая камера);
    /// y — мировая высота середины слоя, м; z — период карты по миру, м; w — радиус видимости облаков, м.
    vclouds: [f32; 4],
    /// Цвет чистого неба текстуры погоды (`vclouds::Sky::clear`, с прежним в плавной смене); w — снос облаков, м.
    vsky: [f32; 4],
    /// Солнце карты (№233), под которое запечён лайтмап: направление на него.
    map_sun: [f32; 4],
    /// Второй куб динамических отражений (№250, привязка 22): xyz — его середина, w — его доля в отражении.
    probe_b: [f32; 4],
    /// Затенение окружения моделей (№307, `ao.rs`, привязка 23): камера, с которой снята карта, — матрица, место, взгляд.
    ao_view_proj: [[f32; 4]; 4],
    ao_camera: [f32; 4],
    ao_frame: [f32; 4],
    /// x — сила затенения (0 — карты нет или проход с другой камерой).
    ao: [f32; 4],
    /// Объёмные облака (№309, `VClouds::advance`): x — доля новой карты на куполе, y, z — слои прежней и новой.
    vblend: [f32; 4],
    /// Лужи (№319, `puddles.wgsl`): x — мокрость земли (0 — сухо), y — сила дождя (рябь капель),
    /// z — часы погоды, с (в паузе стоят).
    puddles: [f32; 4],
    /// Виды тайлов, где стоит вода луж: бит на номер тайла палитры ([`puddle_tiles`]).
    puddle_tiles: [[u32; 4]; 2],
    /// Сетка тумана: слоёв на октаву, обратная глубина первого слоя, число источников кроме фар, карта ореолов неба.
    fog_grid: [f32; 4],
    /// Координаты камеры после чистой проекции, без матрицы вида.
    clip_origin: [f32; 4],
    /// Масштабы высот двух слоёв и обратные к ним величины.
    fog_layer_shape: [f32; 4],
    /// Плотности слоёв на высоте камеры и плотности на метр с учётом текущей погоды.
    fog_layer_eye: [f32; 4],
    town_fog: [town_fog::Volume; town_fog::MAX_TOWNS],
    /// Цвет контрового источника в окне модели.
    preview_rim: [f32; 4],
}

impl Globals {
    fn update_fog_layers(&mut self) {
        let dusk = self.fog_opts[3];
        let broad = 44.0 + 23.0 * dusk;
        let ground = 14.0 + 17.0 * dusk;
        let inv_broad = broad.recip();
        let inv_ground = ground.recip();
        let eye = self.camera[1] - self.fog_opts[1];
        // На «Ультра» дымка набирается ближе к камере. Плотность по-прежнему масштабируется дальностью погоды.
        let strength = if self.fog_opts[0] >= 1.5 { 1.6 } else { 1.0 };
        let density = self.params[3].max(1.0).recip() * strength;
        self.fog_layer_shape = [broad, ground, inv_broad, inv_ground];
        self.fog_layer_eye = [
            (-eye.max(-38.0) * inv_broad).exp(),
            (-eye.max(0.0) * inv_ground).exp(),
            (1.05 + 0.17 * dusk) * density,
            (0.32 + 0.25 * dusk) * density,
        ];
    }
}

/// Что задаёт погода (`weather.rs`): цвета 0…1, солнце, тени, туман, облака, звёзды.
pub struct Look {
    pub water_waves: water::Waves,
    /// Смена погоды (№330): прежние волны воды и доля новых.
    pub water_from: Option<(water::Waves, f32)>,
    /// Высота купола неба погоды (`skyDomeFactor`), в смене погоды — долей (№330).
    pub sky_dome: f32,
    pub water_seconds: f32,
    pub airflow: crate::weather::Airflow,
    pub sky: Vec3,
    pub fog: Vec3,
    pub ambient: Vec3,
    pub diffuse: Vec3,
    /// Цвета неба и солнца без вспышки молнии (№248): по ним считается карта объёмных облаков.
    pub calm: (Vec3, Vec3),
    /// Цвет растений (`CI_PLANT`): им умножаются деревья и кусты без освещения (`tree_nolights.fx`: `tex × LIGHT_PLANT`).
    pub plant: Vec3,
    /// Цвет блика моделей (`CI_SPECULAR`): у погод днём белый, утром и вечером вполовину, ночью в четверть.
    pub specular: Vec3,
    pub sun: Vec3,
    /// Солнце карты без переопределения (№233): под него запечён лайтмап.
    pub map_sun: Vec3,
    pub shadows: bool,
    /// `ShadowTransparency` погоды (0…128 и больше).
    pub shadow_transparency: f32,
    pub sky_shadow_transparency: f32,
    /// Во сколько раз погода сокращает туман (`reduceDistFactor`).
    pub fog_reduce: f32,
    pub clouds_offset: f32,
    /// Сила звёзд (0…1): ночью 1, в плавной смене времени суток проявляются и гаснут.
    pub stars: f32,
    /// Доля нового лайтмапа и облаков в плавной смене времени суток (`fade_lightmap`, `fade_clouds`); 1 — смены нет.
    pub fade: f32,
    /// Насколько тени гасят солнечный свет моделей (`Weather::shadow_presence`): в плавной смене проявляются с силой теней.
    pub shadow_presence: f32,
    /// Накал фонарей (`Weather::lamp_glow`): в плавной смене их свет разгорается и меркнет.
    pub lamp_glow: f32,
    /// Ненастье (дождь, гроза — `WeatherInclement`, `WeatherThunderstorm`): солнце тускнеет; доля — сила
    /// ненастья при смене погоды (`Weather::precipitation`, №279), без смены — 0 или 1.
    pub inclement: f32,
    /// Только дождь, без снега (№509).
    pub rain: f32,
    /// Мокрость земли (№319, `Weather::wet`): 0 — сухо, 1 — лужи во всю силу.
    pub wet: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct MaterialUniform {
    diffuse: [f32; 4],
    /// x — альфа-тест, y — без освещения, z — кубическая карта общая (своей нет: в мире отражение чёрное), w — цвет от земли.
    flags: [f32; 4],
    /// x — дальность прорисовки, 0 — без ограничения; y — краска с деталями; z — лайтмап по второму UV.
    /// w — шероховатость модели (0 — прежний материал) или вид детали дороги.
    extra: [f32; 4],
    /// Свет шейдеров CR (`template.fx`, `diffuse()`): x — откуда блик (0 нет, 1 альфа диффуза, 2 альфа карты нормалей,
    /// 3 R² карты параметров), y — откуда отражение (0 нет, 1 альфа карты нормалей, 2 G² карты параметров), z — откуда
    /// затенение `Ambient` (0 нет, 1 R цвета вершины^1,25, 2 R лайтмапа^1,25, 3 B карты параметров), w — нормаль из карты.
    shade: [f32; 4],
    /// Свет материалов исходной игры (№305): x — формула блика (0 — `template.fx` CR, 1 — Фонг `bump.fx` ps_2_0, 2 —
    /// Блинн `bump_vc.fx`, 3 — блик по взгляду `specular.fx`), y — 1: вес отражения — альфа диффуза (`envalphagloss`);
    /// z — деталь × 2 на диффуз (№320): 1 — по второму набору UV, 2 — по третьему; w — 1: свет × лайтмап × 2 по второму.
    light: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SkyVertex {
    pos: [f32; 3],
    uv: [f32; 2],
    alpha: f32,
}

/// Как красить модель: солнцем (обычная статика) или цветом земли под ней (трава).
/// Узел обводки: подвижная модель или объект уровня по номеру расстановки (турель).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ContourNode {
    Dynamic(usize),
    Placement(usize),
}

#[derive(Clone, Copy)]
enum Shading {
    Lit,
    Ground,
}

/// Общее у всех ключей кэша подвижных одной модели (`Renderer::dynamic_parts`).
struct DynamicParts {
    model: std::sync::Arc<gam::Model>,
    /// Скин (уже без `SKIN_WRECK`) → материалы и номер материала логотипа.
    skins: HashMap<usize, (Vec<MaterialGpu>, usize)>,
    /// Буферы вершин и индексов по номеру меша модели.
    buffers: Vec<Option<(wgpu::Buffer, wgpu::Buffer)>>,
}

#[derive(Clone)]
struct MeshGpu {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    material: usize,
    /// Номер меша в модели `.gam` (анимация пересчитывает его вершины).
    source: usize,
    node: i32,
    #[cfg(windows)]
    tangents: Option<wgpu::Buffer>,
}

impl MeshGpu {
    fn write_vertices(&self, queue: &wgpu::Queue, vertices: &[gam::Vertex], source: &gam::Mesh) {
        queue.write_buffer(&self.vertices, 0, bytemuck::cast_slice(vertices));
        #[cfg(windows)]
        if let Some(tangents) = &self.tangents {
            queue.write_buffer(tangents, 0, bytemuck::cast_slice(&game_material::tangents(vertices, &source.indices)));
        }
    }
}

/// Анимация модели (`AnimInfo` узла): модель, её анимации по действиям, состояние и меши, которые она двигает
/// (номер в `ModelGpu::meshes`). У статики мира поза общая на все экземпляры модели: узлы мира начинают `STAND1`
/// при загрузке и идут одним временем, как у оригинала.
struct Animated {
    model: std::sync::Arc<gam::Model>,
    clips: crate::anim::Clips,
    info: crate::anim::AnimInfo,
    meshes: Vec<usize>,
    /// Номера костей, от которых зависят вершины каждого меша из `meshes`.
    mesh_bones: Vec<Vec<usize>>,
    /// Кадр ставит хозяин, время его не двигает (`PROP_DM_MANUAL_ANIMCONTROL`: подвеска колеса).
    manual: bool,
    /// Поза костей последней выгрузки вершин: та же — пересчитывать нечего.
    uploaded: Vec<Mat4>,
    /// Меши под вмятинами (`Renderer::set_dynamic_dents`), смятые в покое (№242, `anim::dent_mesh`), по номеру меша в
    /// модели (`MeshGpu::source`, переживает смену `cfg`). Поза берёт их вместо мешей модели: вмятина считается раз на
    /// смену вмятин, а не на каждый кадр (было до 3 мс на кузов Sml3 с десятком вмятин, клип `STAND1` шевелит весь кузов).
    dented: HashMap<usize, crate::anim::Dented>,
    /// Вершины меша (номер в `meshes` модели GPU) в позе последней выгрузки (№241): кости модели сменились, а вершины
    /// этого меша — нет (кузов, пока шевелятся колёса), — в буфере уже ровно нужное. Смена вмятин сбрасывает
    /// (`apply_dents`).
    posed: HashMap<usize, Vec<gam::Vertex>>,
}

/// Анимированные меши `meshes` (номера в модели) под вмятинами `dents`, смятые в покое: вершины покоя — через
/// `Dents::deform`, как у неподвижных мешей, сдвиг — в оси костей (`anim::dent_mesh`). Меш, которого вмятины не
/// задели, остаётся мешем модели.
fn dent_animated(model: &gam::Model, meshes: impl Iterator<Item = usize>, dents: &crate::deform::Dents) -> HashMap<usize, crate::anim::Dented> {
    let rest = crate::anim::rest_pose(model);
    meshes
        .filter_map(|s| {
            let m = model.meshes.get(s)?;
            let mut v = m.vertices.clone();
            dents.deform(&mut v);
            if bytemuck::cast_slice::<_, u8>(&v) == bytemuck::cast_slice::<_, u8>(&m.vertices) {
                return None;
            }
            Some((s, crate::anim::dent_mesh(model, s, &rest, &v)?))
        })
        .collect()
}

impl Animated {
    /// Состояние анимации модели с действием по умолчанию (`SetNodeAnimAction(0, true)` при создании узла);
    /// модели без анимаций или без `STAND1` двигать нечего.
    fn new(model: std::sync::Arc<gam::Model>, gpu: &[MeshGpu]) -> Option<Animated> {
        let mut info = crate::anim::AnimInfo::new(&model)?;
        let clips = crate::anim::Clips::new(&model);
        info.set_action(&model, &clips, crate::anim::STAND1);
        let moving = crate::anim::animated_meshes(&model);
        let meshes: Vec<usize> = gpu.iter().enumerate().filter(|(_, m)| moving.contains(&m.source)).map(|(i, _)| i).collect();
        let mesh_bones = meshes.iter().map(|&i| {
            let mesh = &model.meshes[gpu[i].source];
            if mesh.mesh_type == gam::MESH_TRI {
                return usize::try_from(mesh.node).into_iter().collect();
            }
            let mut used = vec![false; model.bones.len()];
            for bone in mesh.influences.iter().flat_map(|inf| &inf.list[..inf.count as usize]) {
                if let Some(used) = usize::try_from(bone.bone).ok().and_then(|i| used.get_mut(i)) {
                    *used = true;
                }
            }
            used.into_iter().enumerate().filter_map(|(i, used)| used.then_some(i)).collect()
        }).collect();
        Some(Animated { model, clips, info, meshes, mesh_bones, manual: false, uploaded: Vec::new(), dented: HashMap::new(), posed: HashMap::new() })
    }

    /// Шаг анимации и вершины в новой позе (`UpdateItem`: `MoveFrame`, `Update`).
    fn step(&mut self, queue: &wgpu::Queue, gpu: &[MeshGpu], dt: u32) {
        self.info.move_frame(&self.model, &self.clips, dt);
        self.upload(queue, gpu);
    }

    fn upload(&mut self, queue: &wgpu::Queue, gpu: &[MeshGpu]) {
        for (i, v) in self.deform(gpu) {
            gpu[i].write_vertices(queue, &v, &self.model.meshes[gpu[i].source]);
        }
    }

    /// Вершины мешей в нынешней позе (номер меша и вершины); поза та же, что у прошлой выгрузки, — пусто. Считается
    /// без очереди: позы многих моделей — параллельно, а запись в буферы — потом одним потоком.
    fn deform(&mut self, gpu: &[MeshGpu]) -> Vec<(usize, Vec<gam::Vertex>)> {
        let bones = self.info.pose(&self.model);
        if bones == self.uploaded {
            return Vec::new();
        }
        let (dented, posed) = (&self.dented, &mut self.posed);
        let out = self
            .meshes
            .iter()
            .zip(&self.mesh_bones)
            .filter_map(|(&i, used)| {
                if posed.contains_key(&i) && used.iter().all(|&bone| bones.get(bone) == self.uploaded.get(bone)) {
                    return None;
                }
                let v = crate::anim::deform(&self.model, gpu[i].source, bones, dented.get(&gpu[i].source))?;
                if posed.get(&i).is_some_and(|p| bytemuck::cast_slice::<_, u8>(p) == bytemuck::cast_slice::<_, u8>(&v)) {
                    return None;
                }
                posed.insert(i, v.clone());
                Some((i, v))
            })
            .collect();
        self.uploaded.clear();
        self.uploaded.extend_from_slice(bones);
        out
    }
}

/// Качание растений (№171) по часам кадра `seconds` (у оригинала — `GetFrameStartTimeSec`, у нас те же часы, что у
/// воды: `Look::water_seconds`, в паузе стоят). Деревья — `m_treeBendTerm` (`serveranimatedmodel.cpp`): изгиб
/// `(sin 2t, cos 2t)·0,01` на метр высоты модели; трава — фаза `2t` (`RenderGrass`: к ней прибавляется x травинки).
/// Фаза — по модулю 2π в f64: к часам игры в часах f32 под синусом теряет точность.
fn wind_term(seconds: f32, grass_draw_dist: f32) -> [f32; 4] {
    let phase = (seconds as f64 * 2.0).rem_euclid(std::f64::consts::TAU);
    [(phase.sin() * 0.01) as f32, (phase.cos() * 0.01) as f32, phase as f32, grass_draw_dist]
}

#[derive(Clone)]
struct MaterialGpu {
    bind_group: MaterialBind,
    two_sided: bool,
    /// Альфа-тест (`flags.x` материала): в проходе теней — конвейером с выборкой текстуры, прочие — только глубиной.
    cutout: bool,
    /// Качающаяся листва с одной диффузной текстурой.
    foliage: bool,
    /// Дерево качается (`flags.z` = 1, №171): в проходе теней — конвейером с материалом, иначе тень не пойдёт за ним.
    sway: bool,
    /// Шейдер Skinned (`extra.y`): цвет — краска диффуза под картой деталей (`views[1]`); его берут и лучи (№229).
    skinned: bool,
    #[cfg(windows)]
    game: Option<game_material::Material>,
}

/// Группа привязок материала и то, из чего она собрана: при смене фильтрации текстур (`graphics::FILTERING`) её
/// собирают заново с новым сэмплером, текстуры заново не грузятся.
#[derive(Clone)]
struct MaterialBind {
    group: wgpu::BindGroup,
    /// Диффуз, детали, параметры, нормали, кубическая карта.
    views: [wgpu::TextureView; 5],
    buffer: wgpu::Buffer,
    clamp: bool,
    grass: (wgpu::TextureView, wgpu::Buffer),
}

impl MaterialBind {
    fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, repeat: &wgpu::Sampler, clamp_sampler: &wgpu::Sampler, views: [wgpu::TextureView; 5], buffer: wgpu::Buffer, clamp: bool, grass: (wgpu::TextureView, wgpu::Buffer)) -> MaterialBind {
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&views[0]) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(if clamp { clamp_sampler } else { repeat }) },
                wgpu::BindGroupEntry { binding: 2, resource: buffer.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&views[1]) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&views[2]) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&views[3]) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&views[4]) },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(&grass.0) },
                wgpu::BindGroupEntry { binding: 8, resource: grass.1.as_entire_binding() },
            ],
        });
        MaterialBind { group, views, buffer, clamp, grass }
    }

    /// Та же группа с другими сэмплерами.
    fn rebuild(&mut self, device: &wgpu::Device, layout: &wgpu::BindGroupLayout, repeat: &wgpu::Sampler, clamp_sampler: &wgpu::Sampler) {
        *self = MaterialBind::new(device, layout, repeat, clamp_sampler, self.views.clone(), self.buffer.clone(), self.clamp, self.grass.clone());
    }
}

/// Модель подвижной: id из `animmodels.xml` (строчными), скин, конфигурация мешей.
type ModelKey = (String, usize, usize);

/// Скин остова (`m3d::SKIN_WRECK`): у каждой модели свой (`Game::wreck_skin`).
pub const SKIN_WRECK: usize = usize::MAX;

/// Модель в окне интерфейса: модель, скин, конфигурация, матрица; у анимированной — матрицы костей позы
/// (анимацию ведёт окно, как `ModelWnd` оригинала, рендер двигает вершины); у мятой части машины — её вмятины.
#[derive(Clone, Debug)]
pub struct ViewItem {
    pub model: String,
    pub skin: usize,
    pub cfg: usize,
    pub belong: Option<i32>,
    pub matrix: Mat4,
    pub bones: Option<std::sync::Arc<Vec<Mat4>>>,
    pub dents: Option<std::sync::Arc<crate::deform::Dents>>,
    /// Декали части машины в осях модели (`SgDecalsNode` — ребёнок узла части, окно берёт его с детьми).
    pub decals: Option<std::sync::Arc<crate::decals::Local>>,
}

/// Модель в окне интерфейса (`ModelWnd`): что рисовать в текстуру окна. Спрайт окна ссылается на неё
/// по `key`.
pub struct ModelView {
    pub environment: Option<PreviewBackground>,
    pub key: PathBuf,
    /// Клиент окна в единицах интерфейса: по нему размер текстуры в пикселях (`GetFitTargetTextureSize`).
    pub size: (f32, f32),
    /// Модели (`ComplexModelWnd` — несколько частей).
    pub items: Vec<ViewItem>,
}

#[derive(Clone, Debug)]
pub enum PreviewBackground {
    TruckPanel(PathBuf),
    Room(PathBuf),
}

/// Текстура окна с моделью: размер, цели (MSAA-цвет — с MSAA, глубина), общие данные кадра окна, экземпляры.
struct Preview {
    size: (u32, u32),
    color: Option<wgpu::TextureView>,
    depth: wgpu::TextureView,
    resolve: wgpu::TextureView,
    globals: wgpu::Buffer,
    #[cfg(windows)]
    game_globals: Globals,
    bind: Option<wgpu::BindGroup>,
    /// Модели окна: ключ, буфер экземпляра, свои меши анимированной модели.
    items: Vec<PreviewItem>,
    /// Свои буферы вершин анимированных и мятых моделей окна (по номеру элемента и ключу; с какими вмятинами) —
    /// живут, пока окно рисуется.
    own: HashMap<(usize, ModelKey), (Vec<MeshGpu>, Option<std::sync::Arc<crate::deform::Dents>>)>,
    /// Декали окна: буфер вершин (с ёмкостью) и куски — текстура прохода частиц, первая вершина, число.
    decal_vertices: Option<(wgpu::Buffer, u64)>,
    decal_draws: Vec<(usize, u32, u32)>,
}

struct PreviewItem {
    key: ModelKey,
    instances: wgpu::Buffer,
    #[cfg(windows)]
    world: Mat4,
    own: Option<Vec<MeshGpu>>,
    logo: Option<usize>,
}

struct ModelGpu {
    meshes: Vec<MeshGpu>,
    /// Объединённая геометрия только для солнечных теней неанимированной статики.
    shadow_meshes: Option<Vec<shadowmesh::Mesh>>,
    materials: Vec<MaterialGpu>,
    instances: wgpu::Buffer,
    /// Начало матриц модели: у подвижной — свой слот в общем буфере, у статики — ноль.
    instance_offset: u64,
    instance_count: u32,
    casts_shadow: bool,
    /// Тонкая (провода): в карту теней солнца — проходом `shadow_thin_pipeline`, расширенной до текселя.
    thin_shadow: bool,
    /// Экземпляры по клеткам земли — для отсечения невидимого; пусто — рисовать все всегда.
    chunks: Vec<Chunk>,
    /// Анимация модели (у подвижной — своя, со своими буферами вершин двигающихся мешей).
    anim: Option<Box<Animated>>,
    /// Статика: копия матриц экземпляров в порядке буфера — карты теней источников света отбирают их поштучно
    /// (`lights.rs`); у подвижных и травы пусто.
    cpu: Vec<[f32; 16]>,
    /// Радиус модели (от начала) и её габариты в своих осях.
    radius: f32,
    bounds: [Vec3; 2],
}

/// Клетка экземпляров модели (диапазон в буфере экземпляров) или рельефа (диапазон индексов) и описывающий шар.
struct Chunk {
    range: std::ops::Range<u32>,
    center: Vec3,
    radius: f32,
}

/// Сторона клетки отсечения, м.
const CHUNK: f32 = 256.0;

/// Субмарина катсцены r1m4 (`submarina`, `sub_script.gam`): клип `STAND2` записан с кадром 40 мс — 1668 кадров, 67 с,
/// а катсцена `lodka3`, которая его запускает, идёт 18 с. В оригинале весь клип (нос, выдвижение `joint4`, переворот
/// `joint5`) виден в ней, и к въезду игрока нос открыт целиком; ход кадров оригинала (`SgAnimatedModelNode::Think` →
/// `MoveFrame`) тот же, что у нас, и откуда ускорение — в retruxx не найдено. Решение пользователя 25.10.2026: явное
/// правило — кадр 10 мс (весь клип за 16,7 с, `AnimatedModel::SetFps`).
fn submarine_clip_speed(game: &Game, model_id: &str, model: &mut gam::Model) {
    let fps = if model_id.eq_ignore_ascii_case("submarina") { 10 } else {
        let Some(proto) = game.prototype_names().find(|p| game.prototype_attr(p, "Class") == Some("Submarine") && game.prototype_model(p).is_some_and(|m| m.eq_ignore_ascii_case(model_id))) else { return };
        game.prototype_f32(proto, "PlatformOpenFps").unwrap_or(2.0) as i32
    };
    for a in model.animations.iter_mut().filter(|a| a.name.eq_ignore_ascii_case("STAND2")) {
        a.fps = fps;
    }
}

/// Радиус модели по её габаритам из `.gam` (от начала модели).
fn model_radius(model: &gam::Model) -> f32 {
    Vec3::from(model.bbox_min).length().max(Vec3::from(model.bbox_max).length())
}

/// Разложить экземпляры по клеткам земли: отсортировать по клетке и посчитать шар каждой клетки
/// (`radius` — радиус модели). Возвращает новый порядок (номера прежних экземпляров) и клетки.
fn chunk_instances(instances: &[[f32; 16]], radius: f32) -> (Vec<usize>, Vec<Chunk>) {
    let cell = |m: &[f32; 16]| ((m[14] / CHUNK).floor() as i32, (m[12] / CHUNK).floor() as i32);
    let mut order: Vec<usize> = (0..instances.len()).collect();
    order.sort_by_key(|&i| cell(&instances[i]));
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < order.len() {
        let key = cell(&instances[order[start]]);
        let mut end = start;
        let (mut lo, mut hi, mut scale) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN), 0.0f32);
        while end < order.len() && cell(&instances[order[end]]) == key {
            let m = Mat4::from_cols_array(&instances[order[end]]);
            let at = m.w_axis.truncate();
            lo = lo.min(at);
            hi = hi.max(at);
            scale = scale.max(m.x_axis.truncate().length()).max(m.y_axis.truncate().length()).max(m.z_axis.truncate().length());
            end += 1;
        }
        chunks.push(Chunk { range: start as u32..end as u32, center: (lo + hi) * 0.5, radius: (hi - lo).length() * 0.5 + radius * scale });
        start = end;
    }
    (order, chunks)
}

/// Пороги, после которых каскад теней перерисовывается сразу, а не в свою очередь (камера сдвинулась, м; повернулась —
/// косинус угла взгляда): на них же стоят запасы отбора отбрасывающих тень (`Renderer::cascade_hulls`, №295).
const CASCADE_MOVE: f32 = 2.0;
const CASCADE_TURN_COS: f32 = 0.995;

/// Выпуклая оболочка точек (монотонная цепь Эндрю): обход против часовой, первая точка повторена в конце; меньше трёх
/// разных точек — пусто (отбор тогда не режет).
fn convex_hull(points: &mut [glam::Vec2]) -> Vec<glam::Vec2> {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    let cross = |o: glam::Vec2, a: glam::Vec2, b: glam::Vec2| (a - o).perp_dot(b - o);
    let mut hull: Vec<glam::Vec2> = Vec::with_capacity(points.len() + 1);
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &glam::Vec2>> = if pass == 0 { Box::new(points.iter()) } else { Box::new(points.iter().rev()) };
        for &p in iter {
            while hull.len() >= start + 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0 {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    if hull.len() < 3 {
        return Vec::new();
    }
    hull.push(hull[0]);
    hull
}

/// Плоскости отсечения из матрицы «мир -> экран»: левая, правая, нижняя, верхняя (нормаль внутрь).
fn side_planes(m: Mat4) -> [glam::Vec4; 4] {
    let (r0, r1, r3) = (m.row(0), m.row(1), m.row(3));
    [r3 + r0, r3 - r0, r3 + r1, r3 - r1].map(|p| p / p.truncate().length().max(1e-6))
}

/// Диапазоны экземпляров модели, чьи клетки видны (соседние склеены); у модели без клеток — все.
/// `eye` — камера, направление взгляда и глубина, дальше которой всё тонет в тумане (туман
/// считается по глубине вдоль взгляда, а не по расстоянию).
/// Группа моделей прохода сцены: сначала односторонние материалы, потом двусторонние (`pipelines` — в том же порядке);
/// `visible` — видимые экземпляры каждой модели группы.
fn group_commands<'a>(
    pipelines: [&'a wgpu::RenderPipeline; 2],
    opaque: Option<&'a wgpu::RenderPipeline>,
    foliage: Option<&'a wgpu::RenderPipeline>,
    cutout: Option<bool>,
    group: &'a [ModelGpu],
    visible: &'a [Vec<std::ops::Range<u32>>],
    game_target: Option<(&'a wgpu::Device, wgpu::TextureFormat, u32)>,
) -> impl Iterator<Item = bundle::Cmd<'a>> + Clone + 'a {
    [false, true].into_iter().zip(pipelines).flat_map(move |(two_sided, pipeline)| {
        group.iter().zip(visible).filter(|(_, ranges)| !ranges.is_empty()).flat_map(move |(model, ranges)| {
            model.meshes.iter().filter_map(move |mesh| {
                let material = &model.materials[mesh.material];
                #[cfg(windows)]
                if game_target.is_some_and(|target| material.game.as_ref().is_some_and(|game| game.available(mesh, target))) {
                    return None;
                }
                if material.two_sided != two_sided || cutout.is_some_and(|alpha| material.cutout != alpha) {
                    return None;
                }
                let pipeline = if material.foliage && !two_sided {
                    foliage.unwrap_or(pipeline)
                } else {
                    opaque.filter(|_| !two_sided && !material.cutout).unwrap_or(pipeline)
                };
                Some(bundle::Cmd {
                    pipeline,
                    material: &material.bind_group.group,
                    vertices: &mesh.vertices,
                    indices: &mesh.indices,
                    format: wgpu::IndexFormat::Uint16,
                    instances: Some((&model.instances, model.instance_offset)),
                    draws: bundle::Draws::Instances(mesh.index_count, ranges),
                })
            })
        })
    })
}

fn visible_ranges(model: &ModelGpu, planes: &[glam::Vec4], eye: Option<(Vec3, Vec3, f32)>) -> Vec<std::ops::Range<u32>> {
    if model.instance_count == 0 {
        return Vec::new();
    }
    if model.chunks.is_empty() {
        return vec![0..model.instance_count];
    }
    chunk_ranges(&model.chunks, planes, eye)
}

/// Диапазоны видимых клеток (соседние склеены) — общее у экземпляров и рельефа.
fn chunk_ranges(chunks: &[Chunk], planes: &[glam::Vec4], eye: Option<(Vec3, Vec3, f32)>) -> Vec<std::ops::Range<u32>> {
    let mut ranges: Vec<std::ops::Range<u32>> = Vec::new();
    for c in chunks {
        let inside = planes.iter().all(|p| p.truncate().dot(c.center) + p.w >= -c.radius)
            && eye.is_none_or(|(at, forward, far)| (c.center - at).dot(forward) - c.radius <= far);
        if !inside {
            continue;
        }
        match ranges.last_mut() {
            Some(last) if last.end == c.range.start => last.end = c.range.end,
            _ => ranges.push(c.range.clone()),
        }
    }
    ranges
}

/// Геометрия в мировых координатах с одним материалом: куски дорог и обрывов.
struct BatchGpu {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    bind_group: MaterialBind,
}

pub struct Stats {
    pub models: usize,
    pub instances: usize,
    pub road_triangles: usize,
    pub grass: usize,
    pub textures: usize,
    pub missing_textures: Vec<String>,
    pub failed_models: Vec<String>,
}

pub struct Renderer {
    grass_press: grasspress::Press,
    /// Части подготовки кадра на процессоре, мс с начала работы: см. `RENDER_NAMES`.
    pub prof: [f64; RENDER_PARTS],
    /// Вызовов отрисовки моделей в каскадах теней с начала работы (замер).
    pub shadow_draws: u64,
    pub shadow_bundle_builds: u64,
    pub shadow_bundle_hits: u64,
    pub shadow_packing_prof: f64,
    shadow_bundles: Vec<shadow::Cache>,
    /// Команды прохода сцены (№197): статика, подвижные, трава, земля.
    scene_bundles: [bundle::Cache; 4],
    /// Отдельные команды материалов с альфа-тестом для замеров статики.
    static_profile: Option<bundle::Cache>,
    /// Время каждого каскада теней на процессоре с начала работы, мс (замер).
    pub cascade_prof: [f64; CASCADES],
    /// Номер кадра и где была камера (место, взгляд, солнце), когда каскад последний раз рисовался; тени рисовались
    /// на прошлом кадре.
    frame_no: u64,
    cascade_cam: [Option<(Vec3, Vec3, Vec3)>; CASCADES],
    /// Угол обзора и пропорции кадра, для которых построены срезы каскадов.
    cascade_projection: Option<(f32, f32)>,
    /// Центр каждого каскада в прошлом кадре — начало его сетки текселей (`Renderer::cascades`, №313).
    cascade_anchor: [Option<Vec3>; CASCADES],
    /// Сколько кадров каскад не перерисовывался (№146).
    cascade_age: [u8; CASCADES],
    /// В этом кадре был шаг мира (ставит вызывающий перед `render`, кадр его сбрасывает): положенные по очереди
    /// средний и дальние каскады откладываются на кадр без шага — кадр с шагом и так дороже на шаг (№146).
    pub stepped: bool,
    /// Снос облаков погоды (`Look::clouds_offset`); в шейдеры (`weather.x`) — с [`VOL_CLOUDS_DRIFT`] при объёмных.
    clouds_offset: f32,
    shadows_drawn: bool,
    shadow_size: u32,
    /// Дальние границы каскадов кадра (`cascade_splits` по опции); сменились — все каскады рисуются заново.
    cascade_far: Vec<f32>,
    /// Замер видеокарты по частям кадра (`EXM_GPU_TIMES`).
    pub gpu_timer: Option<gputime::GpuTimer>,
    /// Замер перерисовки прохода сцены (`EXM_DEBUG_OVERDRAW`, №228).
    pub overdraw: Option<overdraw::Overdraw>,
    /// Трава от ближних к дальним (№228).
    grass_order: grassorder::GrassOrder,
    /// Анимации кадра с начала работы, мс: ход частиц, позы и вершины моделей (замер).
    pub anim_prof: [f64; 2],
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    depth: wgpu::TextureView,
    /// Многовыборочный буфер цвета; в цель кадра он сводится в конце прохода. Без MSAA его нет: сцена рисуется прямо в
    /// цель.
    color: Option<wgpu::TextureView>,
    /// Выборок на точку у целей и конвейеров сцены сейчас (опция «Сглаживание», `Graphics::samples`).
    samples: u32,
    format: wgpu::TextureFormat,
    size: (u32, u32),
    background: wgpu::Color,
    globals: Globals,
    vehicle_sky_casters: Vec<((u32, u32), Mat4, Vec<usize>)>,
    vehicle_sky_grids: vehicle_sky::Grids,
    vehicle_sky_rasters: [vehicle_sky::Raster; vehicle_sky::COUNT],
    globals_buffer: wgpu::Buffer,
    vehicle_sky_buffer: wgpu::Buffer,
    globals_bind: wgpu::BindGroup,
    sun_dir: Vec3,
    shadow_pipeline: wgpu::RenderPipeline,
    /// Тени тонких моделей (провода) в каскады солнца: каждая грань раздвинута на полтекселя (`vs_thin`).
    shadow_thin_pipeline: wgpu::RenderPipeline,
    /// Тени непрозрачных мешей в каскады солнца — только глубина (№146).
    shadow_depth_pipeline: wgpu::RenderPipeline,
    /// Слои карты теней и привязки с матрицей каскада.
    shadow_layers: Vec<wgpu::TextureView>,
    cascade_buffer: wgpu::Buffer,
    cascade_params: Vec<f32>,
    cascade_stride: usize,
    cascade_binds: Vec<wgpu::BindGroup>,
    sky_pipeline: wgpu::RenderPipeline,
    stars_pipeline: wgpu::RenderPipeline,
    /// Купол неба: облака, звёзды (если есть текстура), сетка и её сторона.
    sky: Option<(wgpu::BindGroup, wgpu::Buffer, wgpu::Buffer, u32)>,
    stars: Option<wgpu::BindGroup>,
    /// Облака сейчас — прежние для плавной смены времени суток.
    clouds_view: Option<wgpu::TextureView>,
    /// Карты плотности облаков для теней от облаков (`cloudshadow.rs`): нынешняя и прежняя (плавная смена времени
    /// суток смешивает их по той же доле, что купол); привязки 11–12 группы 0. По пути текстуры неба — посчитанные.
    cloud_maps: (wgpu::TextureView, wgpu::TextureView),
    cloud_cache: CloudCache,
    /// Текстуры погод карты, прочитанные заранее (№330).
    weather_tex: weathertex::WeatherTextures,
    /// Путь нынешних звёзд: смена погоды их не перечитывает.
    stars_path: Option<std::path::PathBuf>,
    /// Прежние облака купола в плавной смене (без неё — нынешние) и звёзды: из них заново собираются привязки купола,
    /// когда меняется кадр объёмных облаков.
    clouds_prev_view: Option<wgpu::TextureView>,
    stars_view: Option<wgpu::TextureView>,
    /// Объёмные облака (№226, `vclouds.rs`): проход, включены ли сейчас (карты облаков — их), пути текстур неба
    /// (нынешняя и прежняя в плавной смене — для пересчёта карт при смене режима) и их цвет неба и толщина слоя.
    vclouds: vclouds::VClouds,
    cloud_placement: Option<CloudPlacement>,
    /// Цвета неба и солнца без вспышки молнии (`Look::calm`) — для карты объёмных облаков.
    calm_light: (Vec3, Vec3),
    cloud_paths: (Option<std::path::PathBuf>, Option<std::path::PathBuf>),
    cloud_skies: (vclouds::Sky, vclouds::Sky),
    cloud_profiles: (vclouds::CloudProfile, vclouds::CloudProfile),
    random_cloud_cache: HashMap<vclouds::CloudProfile, CloudMap>,
    show_stars: bool,
    inclement: f32,
    rain: f32,
    /// Мокрость земли (№319, `Look::wet`).
    wet: f32,
    /// Низины луж (№319, привязка 24 группы 0, [`puddle_basin_texture`]).
    puddle_basins: wgpu::TextureView,
    sky_width: f32,
    sky_layout: wgpu::BindGroupLayout,
    /// Чем перестраивать привязку общих данных при смене лайтмапа.
    globals_layout: wgpu::BindGroupLayout,
    shadow_array: wgpu::TextureView,
    shadow_sampler: wgpu::Sampler,
    /// Туман без погоды (начало, конец) и есть ли тени.
    fog_base: (f32, f32),
    shadows_on: bool,
    terrain_pipeline: wgpu::RenderPipeline,
    terrain_bind: wgpu::BindGroup,
    /// Из чего собрана `terrain_bind` (индекс клеток, массив тайлов, высоты) — для смены фильтрации.
    terrain_views: [wgpu::TextureView; 3],
    /// Фильтрация, которой собраны сэмплеры мира (`graphics::FILTERING`).
    filtering: u32,
    terrain_vertices: wgpu::Buffer,
    terrain_indices: wgpu::Buffer,
    /// Блоки индексов рельефа для отсечения (`terrain_mesh`).
    terrain_chunks: Vec<Chunk>,
    model_pipeline: wgpu::RenderPipeline,
    model_pipeline_two_sided: wgpu::RenderPipeline,
    opaque_model: Option<wgpu::RenderPipeline>,
    foliage_model: Option<wgpu::RenderPipeline>,
    grass_pipeline: wgpu::RenderPipeline,
    models: Vec<ModelGpu>,
    /// Модель, скин и конфигурация каждой статики.
    static_keys: Vec<ModelKey>,
    /// Где лежит матрица каждой расстановки уровня: номер модели и номер её экземпляра.
    placement_slots: Vec<Option<(usize, u32)>>,
    /// Модели, которые двигаются: у каждой один экземпляр, матрица меняется каждый кадр. Шар
    /// единственной клетки идёт за матрицей — подвижные отсекаются, как статика; скрытая (масштаб 0)
    /// не рисуется вовсе.
    dynamic: Vec<ModelGpu>,
    dynamic_instances: instances::DynamicInstances,
    /// Модель и скин каждой подвижной и её радиус.
    dynamic_keys: Vec<(ModelKey, f32)>,
    /// Правки `SetNextForAnimation` по моделям (действие, следующее) — для подвижных, заведённых после правки.
    anim_next: HashMap<String, Vec<(usize, Option<usize>)>>,
    /// Матрица каждой подвижной в мире и эффекты на её точках (`ModelEffectList`); события эффектов — звуку.
    dynamic_world: Vec<Mat4>,
    dynamic_effects: Vec<crate::effects::ModelEffects>,
    effects_lib: std::sync::Arc<crate::effects::Library>,
    next_effect: u64,
    pub effect_events: Vec<crate::effects::Event>,
    /// Копить события эффектов (в окне их забирает звук; в прогоне со снимком некому).
    pub collect_effects: bool,
    /// Загруженные модели для подвижных: геометрия и материалы общие у всех экземпляров.
    dynamic_cache: HashMap<ModelKey, (Vec<MeshGpu>, Vec<MaterialGpu>, f32, std::sync::Arc<gam::Model>)>,
    /// Под ключами `dynamic_cache` одной модели (№240): разобранный `.gam`, материалы по скину, буферы мешей. Новый
    /// вариант повреждений (`cfg`) или скин остова берёт их отсюда — иначе каждый отбитый кусок в бою перечитывал модель
    /// с диска и строил её заново (шаг 3–11 мс).
    dynamic_parts: HashMap<String, DynamicParts>,
    /// Логотипы: модель, группировка → номер логотипа, логотип подвижной по её номеру.
    logos: Option<std::sync::Arc<gam::Model>>,
    belong_logos: HashMap<i32, usize>,
    logo_materials: HashMap<usize, MaterialGpu>,
    dynamic_logo: HashMap<usize, usize>,
    /// Вмятины подвижных (`deform.rs`, опция «Деформация машин»): у мятой — свои буферы вершин всех мешей.
    dynamic_dents: HashMap<usize, crate::deform::Dents>,
    /// Освобождённые подвижные по модели и скину — их отдают снова, а не заводят новые.
    dynamic_free: HashMap<ModelKey, Vec<usize>>,
    material_layout: wgpu::BindGroupLayout,
    /// Набор привязок земли: на нём собираются конвейеры земли и подложки дорог (`set_samples`).
    terrain_layout: wgpu::BindGroupLayout,
    repeat_sampler: wgpu::Sampler,
    clamp_sampler: wgpu::Sampler,
    textures: TextureCache,
    grass: Vec<ModelGpu>,
    road_pipeline: wgpu::RenderPipeline,
    road_underlay_pipeline: wgpu::RenderPipeline,
    roads: Vec<BatchGpu>,
    cliffs: Vec<BatchGpu>,
    /// Единичная матрица для геометрии, которая уже стоит в мировых координатах.
    identity: wgpu::Buffer,
    water: water::WaterPass,
    water_reflection: planar::Planar,
    /// Куб окружения динамических отражений (№208).
    env_cube: envcube::EnvCube,
    /// Сцена для трассировки отражений (№209) — у устройства, которое умеет лучи.
    ray: Option<raytrace::RayTrace>,
    /// Откуда снимать куб окружения и чья машина в него не идёт (`set_env_probe`).
    env_probe: Option<(Vec3, u32)>,
    /// Машина игрока для сумеречных лучей — середина и `IntersectionRadius` (`set_rays_player`, #102).
    rays_player: Option<(Vec3, f32)>,
    /// Включены варианты конвейеров с трассировкой отражений.
    rt_reflections: bool,
    /// Кадр и глубина под улучшенной водой (`refraction.rs`).
    refraction: refraction::Refraction,
    tracer_pipeline: wgpu::RenderPipeline,
    tracer_buffer: wgpu::Buffer,
    /// Отрезки трассеров на этот кадр.
    tracers: Vec<(Vec3, Vec3)>,
    /// Следы колёс кадра (`set_wheel_traces`).
    wheel_traces: crate::particles::Frame,
    /// Декали на машинах кадра (`clear_decals`, `push_decals`).
    decals: crate::particles::Frame,
    /// Клубы дымовой завесы кадра (`set_smoke`) и система, чьими текстурой и светом они рисуются.
    smoke: Vec<(Vec3, f32, u32)>,
    smoke_system: Option<usize>,
    wind_dust: wind_dust::Dust,
    airflow: crate::weather::Airflow,
    pub stats: Stats,
    /// Интерфейс поверх кадра.
    pub ui: ui::UiPass,
    /// Частицы эффектов (`ParticlesServer`), их проход и подвижные модели частиц (`ModelPS`) по модели.
    pub particles: crate::particles::Particles,
    particle_pass: particles::ParticlePass,
    particle_models: HashMap<String, Vec<usize>>,
    /// Эффекты, прикреплённые к подвижной модели в своей точке (`AddChild` узла заготовки): номер узла и место.
    attached: HashMap<usize, Vec<(u64, Mat4)>>,
    /// Постэффекты (`posteffects.rs`): переменные и модели — `post`, их снимок кадра — `post_frame` (`post_tick`),
    /// рисуют `post_pass` (размытие движения, блум, лист, сепия) и плёнка `film`.
    pub post: crate::posteffects::PostEffects,
    pub shake: crate::camerashake::Shake,
    post_frame: crate::posteffects::Frame,
    post_pass: post::PostPass,
    motion_blur: Option<motion_blur::MotionBlur>,
    pub driving_velocity: Vec3,
    film: film::FilmPass,
    /// Опции графики (`graphics.rs`): окно ставит их каждый кадр из настроек. Яркость — проход `grade`.
    pub graphics: crate::graphics::Graphics,
    grade: grade::GradePass,
    /// История SSR (опция «Отражения»): кадр и глубина для лучей следующего кадра, и камера, которой она снята.
    ssr: ssr::SsrPass,
    /// Затенение окружения моделей (№307).
    ao: ao::AoPass,
    ssr_camera: Option<(Mat4, Vec3, Vec3)>,
    /// Сумеречные лучи (опция «Сумеречные лучи»): марш по каскадам теней в половину кадра и сложение с кадром.
    god_rays: godrays::GodRays,
    /// Сетка воздуха тумана «Объёмный+» (№210) и часы её шума (часы погоды, `Look::water_seconds`).
    froxel: froxel::Froxel,
    /// Тени рельефа под текущее солнце (№233): текстура горизонта, привязка 21 группы 0.
    terrain_shadow: terrainshadow::TerrainShadow,
    fog_seconds: f32,
    town_fog: town_fog::TownFog,
    /// Обводка цели: проход и узлы кадра по ячейкам (`contour::SLOTS`).
    contour: contour::ContourPass,
    contours: Vec<(usize, Vec<ContourNode>)>,
    /// Что было видно в последнем кадре (`SgNode::m_frameVisible`): боковые грани пирамиды камеры, камера, взгляд и
    /// глубина тумана. До первого кадра — ничего.
    last_view: Option<([glam::Vec4; 4], Vec3, Vec3, f32)>,
    /// Камера прошлого кадра: обратная матрица вида и проекции и место — для лучей через экран (`Unproject`).
    last_camera: Option<(Mat4, Vec3)>,
    /// Модели (статика, потом подвижные), попавшие в прошлый кадр: вершины анимаций пересчитываются только им
    /// (`SgAnimatedModelNode::Think` вне кадра не идёт — узел догоняет время, когда снова виден). Пусто — все.
    seen: Vec<bool>,
    /// Лайтмап карты — привязки общих данных окон с моделями строятся с ним.
    lightmap_view: wgpu::TextureView,
    /// Прежний лайтмап — для плавной смены времени суток (`fade_lightmap`); без неё тот же, что `lightmap_view`.
    lightmap_prev: wgpu::TextureView,
    /// Окна с моделями на ближайший кадр (`ModelWnd::OnPaint`).
    previews: HashMap<PathBuf, Preview>,
    /// Расстановки, получившие своё действие анимации (турели): их экземпляр спрятан в статике и рисуется
    /// подвижной моделью со своей анимацией.
    placement_dynamic: HashMap<usize, usize>,
    /// Последняя матрица, записанная расстановке (`set_placement`): та же не пишется заново.
    placement_last: HashMap<usize, Mat4>,
    /// Источники света (`lights.rs`): фонари, фары, их карты теней.
    pub lights: lights::LightPass,
    /// Машина каждой подвижной (`set_dynamic_group`): части своей машины в тень её фар не идут.
    dynamic_group: HashMap<usize, u32>,
}

/// Устройство с поддержкой сжатых текстур; `surface` — если рисуем в окно.
pub async fn create_device(instance: &wgpu::Instance, surface: Option<&wgpu::Surface<'_>>) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue)> {
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: surface,
            force_fallback_adapter: false,
        })
        .await
        .ok_or_else(|| anyhow::anyhow!("не найден подходящий видеоадаптер"))?;
    let (device, queue) = adapter
        .request_device(
            &wgpu::DeviceDescriptor {
                label: Some("exm"),
                // Метки времени — только для замера видеокарты (`gputime.rs`), если адаптер их умеет. MSAA 2× и 8× —
                // умения конкретной видеокарты: без `TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES` wgpu даёт только 1 и 4.
                required_features: wgpu::Features::TEXTURE_COMPRESSION_BC
                    | gputime::GpuTimer::features(&adapter)
                    | overdraw::Overdraw::features(&adapter)
                    | (adapter.features() & wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
                    // Трассировка отражений (№209) — если адаптер умеет лучи (wgpu 24: Vulkan).
                    | (if adapter.features().contains(raytrace::FEATURES) { raytrace::FEATURES } else { wgpu::Features::empty() }),
                required_limits: wgpu::Limits::default(),
                memory_hints: Default::default(),
            },
            None,
        )
        .await?;
    crate::graphics::set_supported_samples(sample_counts(&adapter, &device));
    crate::graphics::set_ray_tracing_supported(raytrace::supported(&device));
    let info = adapter.get_info();
    println!("видеокарта: {} ({:?}), лучи: {}", info.name, info.backend, if raytrace::supported(&device) { "есть" } else { "нет" });
    Ok((adapter, device, queue))
}

/// Числа выборок MSAA, которые устройство умеет для цвета и глубины сцены и маски размытия.
fn sample_counts(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Vec<u32> {
    if !device.features().contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES) {
        return vec![1, 4];
    }
    let formats = [SCENE_FORMAT, DEPTH_FORMAT, wgpu::TextureFormat::Rgba8Unorm];
    crate::graphics::SAMPLE_COUNTS
        .into_iter()
        .filter(|&n| formats.iter().all(|&f| {
            let features = adapter.get_texture_format_features(f);
            features.flags.sample_count_supported(n) && (n == 1 || f == DEPTH_FORMAT || features.flags.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE))
        }))
        .collect()
}

fn upload_texture(device: &wgpu::Device, queue: &wgpu::Queue, tex: &dds::Texture) -> wgpu::TextureView {
    let format = match tex.format {
        dds::Format::Bc1 => wgpu::TextureFormat::Bc1RgbaUnorm,
        dds::Format::Bc2 => wgpu::TextureFormat::Bc2RgbaUnorm,
        dds::Format::Bc3 => wgpu::TextureFormat::Bc3RgbaUnorm,
        dds::Format::Rgba8 => wgpu::TextureFormat::Rgba8Unorm,
    };
    let data: Vec<u8> = tex.mips.concat();
    let faces = tex.faces.max(1);
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: tex.width, height: tex.height, depth_or_array_layers: faces },
            mip_level_count: tex.mips.len() as u32 / faces,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        // Кубическая карта лежит грань за гранью (в каждой все уровни) — `LayerMajor`.
        if faces == 6 { wgpu::util::TextureDataOrder::LayerMajor } else { wgpu::util::TextureDataOrder::MipMajor },
        &data,
    );
    let dimension = (faces == 6).then_some(wgpu::TextureViewDimension::Cube);
    texture.create_view(&wgpu::TextureViewDescriptor { dimension, ..Default::default() })
}

/// Цель прохода сцены: `samples` выборок на точку (опция «Сглаживание»).
fn attachment(device: &wgpu::Device, format: wgpu::TextureFormat, width: u32, height: u32, samples: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("attachment"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            // Глубину кадра после сцены читает проход истории SSR (`ssr.rs`).
            usage: if format == DEPTH_FORMAT {
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
            } else {
                wgpu::TextureUsages::RENDER_ATTACHMENT
            },
            view_formats: &[],
        })
        .create_view(&Default::default())
}

/// Группа 0 кадра (`globals.wgsl`): данные кадра, лайтмап, карта теней, история SSR; куб окружения динамических
/// отражений (`envcube.rs`) и, у устройства с лучами, сцена для них (`raytrace.rs`).
#[allow(clippy::too_many_arguments)]
fn globals_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffer: &wgpu::Buffer,
    lightmap: (&wgpu::TextureView, &wgpu::TextureView),
    clouds: (&wgpu::TextureView, &wgpu::TextureView),
    shadow_array: &wgpu::TextureView,
    shadow_sampler: &wgpu::Sampler,
    history: &wgpu::TextureView,
    lights: &lights::LightPass,
    env: [&wgpu::TextureView; 2],
    fog: &wgpu::TextureView,
    horizon: &wgpu::TextureView,
    ao: &wgpu::TextureView,
    basins: &wgpu::TextureView,
    vehicle_sky: &wgpu::Buffer,
    ray: Option<&raytrace::RayTrace>,
) -> wgpu::BindGroup {
    let [l6, l7, l8, l9] = lights.entries();
    let repeat = sampler(device, wgpu::AddressMode::Repeat, 1);
    let clamp = sampler(device, wgpu::AddressMode::ClampToEdge, 1);
    let mut entries = vec![
            wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(lightmap.0) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&clamp) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(shadow_array) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(shadow_sampler) },
            wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(history) },
            l6,
            l7,
            l8,
            l9,
            wgpu::BindGroupEntry { binding: 10, resource: wgpu::BindingResource::TextureView(lightmap.1) },
            wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(clouds.0) },
            wgpu::BindGroupEntry { binding: 12, resource: wgpu::BindingResource::TextureView(clouds.1) },
            wgpu::BindGroupEntry { binding: 13, resource: wgpu::BindingResource::Sampler(&repeat) },
            wgpu::BindGroupEntry { binding: 14, resource: wgpu::BindingResource::TextureView(env[0]) },
            wgpu::BindGroupEntry { binding: 22, resource: wgpu::BindingResource::TextureView(env[1]) },
            wgpu::BindGroupEntry { binding: 20, resource: wgpu::BindingResource::TextureView(fog) },
            wgpu::BindGroupEntry { binding: 21, resource: wgpu::BindingResource::TextureView(horizon) },
            wgpu::BindGroupEntry { binding: 23, resource: wgpu::BindingResource::TextureView(ao) },
            wgpu::BindGroupEntry { binding: 24, resource: wgpu::BindingResource::TextureView(basins) },
            wgpu::BindGroupEntry { binding: 27, resource: vehicle_sky.as_entire_binding() },
    ];
    entries.extend(ray.into_iter().flat_map(|r| r.entries()));
    device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("globals"), layout, entries: &entries })
}

/// Привязка купола неба: текстура (облака или звёзды), прежняя для плавной смены времени суток и кадр объёмных облаков
/// (`vclouds.rs`; без них — 1×1, его не читают).
fn sky_bind_group(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, view: &wgpu::TextureView, prev: &wgpu::TextureView, vol: &wgpu::TextureView, air: &wgpu::TextureView) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sky"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler(device, wgpu::AddressMode::Repeat, 1)) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(prev) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(vol) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(air) },
        ],
    })
}

/// Карты облаков по пути текстуры неба: плотность теней от облаков (`cloudshadow.rs`) или, с объёмными облаками
/// их карта (`vclouds.rs`) с цветом неба. Посчитанные берутся из кэша; `tex` — уже прочитанная текстура.
fn cloud_map(device: &wgpu::Device, queue: &wgpu::Queue, cache: &mut CloudCache, path: &Path, tex: Option<&dds::Texture>, pre: Option<&weathertex::Prepared>, volumetric: bool) -> Option<CloudMap> {
    let key = (path.to_path_buf(), volumetric);
    if let Some(found) = cache.get(&key) {
        return Some(found.clone());
    }
    // Разобрано заранее (№330, `weathertex.rs`).
    let ready = match pre {
        Some(p) if volumetric => p.clouds.as_ref().map(|(map, sky)| (upload_texture(device, queue, map), *sky)),
        Some(p) => p.density.as_ref().map(|map| (upload_texture(device, queue, map), vclouds::Sky::NONE)),
        None => None,
    };
    if let Some(entry) = ready {
        cache.insert(key, entry.clone());
        return Some(entry);
    }
    let loaded;
    let tex = match tex {
        Some(t) => t,
        None => {
            loaded = dds::load(path).map_err(|e| eprintln!("небо {}: {e:#}", path.display())).ok()?;
            &loaded
        }
    };
    let entry = if volumetric {
        let (map, sky) = vclouds::analyze(tex);
        (upload_texture(device, queue, &map), sky)
    } else {
        (upload_texture(device, queue, &cloudshadow::density(tex)), vclouds::Sky::NONE)
    };
    cache.insert(key, entry.clone());
    Some(entry)
}

/// Кэш карт облаков: путь текстуры неба и режим объёмных облаков.
type CloudMap = (wgpu::TextureView, vclouds::Sky);
type CloudCache = HashMap<(PathBuf, bool), CloudMap>;

fn sampler(device: &wgpu::Device, mode: wgpu::AddressMode, anisotropy: u16) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: mode,
        address_mode_v: mode,
        address_mode_w: mode,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Linear,
        anisotropy_clamp: anisotropy,
        ..Default::default()
    })
}

/// Сэмплер текстур мира по опции «Фильтрация текстур» (`graphics::FILTERING`): билинейная — ближайший мип,
/// трилинейная — между мипами, анизотропная — ещё и до N выборок вдоль наклона (wgpu её требует с трилинейной).
fn world_sampler(device: &wgpu::Device, mode: wgpu::AddressMode, filtering: u32) -> wgpu::Sampler {
    let (trilinear, anisotropy) = crate::graphics::FILTERING[(filtering as usize).min(crate::graphics::FILTERING.len() - 1)];
    device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: mode,
        address_mode_v: mode,
        address_mode_w: mode,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: if trilinear { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest },
        anisotropy_clamp: anisotropy,
        ..Default::default()
    })
}

fn texture_entry(binding: u32, dimension: wgpu::TextureViewDimension, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture { sample_type, view_dimension: dimension, multisampled: false },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}

fn vertex_buffer<T: bytemuck::Pod>(device: &wgpu::Device, data: &[T]) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(data),
        // Вершины анимированных мешей переписываются каждый кадр. С лучами — ещё и вход BLAS (`raytrace.rs`).
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST | raytrace::mesh_usage(device),
    })
}

fn index_buffer<T: bytemuck::Pod>(device: &wgpu::Device, data: &[T]) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(data),
        usage: wgpu::BufferUsages::INDEX | raytrace::mesh_usage(device),
    })
}

/// Сколько трассеров рисуется за кадр.
const MAX_TRACERS: usize = 256;

struct PipelineSpec<'a> {
    label: &'a str,
    source: &'a str,
    layouts: &'a [&'a wgpu::BindGroupLayout],
    buffers: &'a [wgpu::VertexBufferLayout<'a>],
    cull: bool,
    blend: bool,
    /// Сдвиг глубины к камере — для полотна дороги, лежащего на ландшафте.
    bias: bool,
    /// Подложка дороги: входы `vs_road`/`fs_road`, цвет пишется, глубина — нет.
    underlay: bool,
    /// Шейдер моделей (`override A2C` в `model.wgsl`): `Some(true)` — альфа-тест покрытием выборок, если кадр с MSAA.
    coverage: Option<bool>,
    model_shader: ModelShader,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModelShader {
    General,
    Opaque,
    Grass,
    Foliage,
}

fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat, samples: u32, spec: PipelineSpec) -> wgpu::RenderPipeline {
    let a2c = spec.coverage == Some(true) && samples > 1;
    let mut constants: HashMap<String, f64> = spec.coverage.map(|_| ("A2C".to_string(), a2c as u8 as f64)).into_iter().collect();
    match spec.model_shader {
        ModelShader::Opaque => { constants.insert("OPAQUE_MODEL".into(), 1.0); }
        ModelShader::Grass => { constants.insert("GRASS_ONLY".into(), 1.0); }
        ModelShader::Foliage => { constants.insert("FOLIAGE_ONLY".into(), 1.0); }
        ModelShader::General => {}
    }
    let color = [Some(wgpu::ColorTargetState {
        format,
        blend: spec.blend.then_some(wgpu::BlendState::ALPHA_BLENDING),
        write_mask: wgpu::ColorWrites::ALL,
    })];
    let options = wgpu::PipelineCompilationOptions { constants: &constants, ..Default::default() };
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(spec.label),
        source: wgpu::ShaderSource::Wgsl(format!("{}\n{}", crate::render::wgsl::GLOBALS, spec.source).into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(spec.label),
        bind_group_layouts: spec.layouts,
        push_constant_ranges: &[],
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(spec.label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some(if spec.underlay { "vs_road" } else { "vs" }),
            buffers: spec.buffers,
            compilation_options: options.clone(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(if spec.underlay { "fs_road" } else { "fs" }),
            targets: &color,
            compilation_options: options,
        }),
        primitive: wgpu::PrimitiveState {
            // Как в Direct3D: лицевая грань обходится по часовой стрелке.
            front_face: wgpu::FrontFace::Cw,
            cull_mode: spec.cull.then_some(wgpu::Face::Back),
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: !spec.blend && !spec.underlay,
            depth_compare: wgpu::CompareFunction::LessEqual,
            stencil: Default::default(),
            bias: if spec.bias { wgpu::DepthBiasState { constant: -8, slope_scale: -1.5, clamp: 0.0 } } else { Default::default() },
        }),
        multisample: wgpu::MultisampleState { count: samples, alpha_to_coverage_enabled: a2c && spec.model_shader != ModelShader::Opaque, ..Default::default() },
        multiview: None,
        cache: None,
    })
}

/// Вершины моделей (`gam::Vertex`) и матрица экземпляра — у моделей, дорог, теней и обводки.
const MODEL_BUFFERS: [wgpu::VertexBufferLayout; 2] = [
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<gam::Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Unorm8x4, 8 => Float32x2, 9 => Float32x2],
    },
    wgpu::VertexBufferLayout {
        array_stride: 64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &wgpu::vertex_attr_array![4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4],
    },
];

const SKY_LAYOUT: wgpu::VertexBufferLayout = wgpu::VertexBufferLayout {
    array_stride: std::mem::size_of::<SkyVertex>() as u64,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32],
};

/// Конвейеры прохода сцены: их число выборок — опция «Сглаживание», при её смене они собираются заново
/// (`Renderer::set_samples`).
struct ScenePipelines {
    sky: wgpu::RenderPipeline,
    stars: wgpu::RenderPipeline,
    terrain: wgpu::RenderPipeline,
    model: wgpu::RenderPipeline,
    model_two_sided: wgpu::RenderPipeline,
    opaque_model: Option<wgpu::RenderPipeline>,
    foliage_model: Option<wgpu::RenderPipeline>,
    grass: wgpu::RenderPipeline,
    road: wgpu::RenderPipeline,
    road_underlay: wgpu::RenderPipeline,
    tracer: wgpu::RenderPipeline,
}

/// Наборы привязок, на которых стоят конвейеры сцены.
struct SceneLayouts<'a> {
    globals: &'a wgpu::BindGroupLayout,
    sky: &'a wgpu::BindGroupLayout,
    terrain: &'a wgpu::BindGroupLayout,
    material: &'a wgpu::BindGroupLayout,
}

fn scene_pipelines(device: &wgpu::Device, format: wgpu::TextureFormat, samples: u32, l: &SceneLayouts, reflections: bool) -> ScenePipelines {
    fn spec<'a>(label: &'a str, source: &'a str, layouts: &'a [&'a wgpu::BindGroupLayout], buffers: &'a [wgpu::VertexBufferLayout<'a>], cull: bool, blend: bool) -> PipelineSpec<'a> {
        PipelineSpec { label, source, layouts, buffers, cull, blend, bias: false, underlay: false, coverage: None, model_shader: ModelShader::General }
    }
    let stars_source = crate::render::wgsl::SKY.replace("fn vs(", "fn vs_clouds(").replace("fn fs(", "fn fs_clouds(").replace("fn vs_stars(", "fn vs(").replace("fn fs_stars(", "fn fs(");
    let model_layouts = [l.globals, l.material];
    // Модели, дороги, трава: один шейдер, разные режимы. Покрытием выборок — только непрозрачные: у полотна дорог
    // альфа — смешивание.
    let model_source = format!("{}\n{}", crate::render::wgsl::GRASSPRESS, crate::render::wgsl::MODEL);
    let model_source = raytrace::model_source(model_source, reflections);
    let terrain_source = crate::render::wgsl::TERRAIN;
    let model_spec = |cull, blend| PipelineSpec { bias: blend, coverage: Some(!blend), ..spec("model", &model_source, &model_layouts, &MODEL_BUFFERS, cull, blend) };
    ScenePipelines {
        sky: pipeline(device, format, samples, spec("sky", crate::render::wgsl::SKY, &[l.globals, l.sky], &[SKY_LAYOUT], false, true)),
        stars: pipeline(device, format, samples, spec("stars", &stars_source, &[l.globals, l.sky], &[SKY_LAYOUT], false, true)),
        terrain: pipeline(device, format, samples, spec("terrain", terrain_source, &[l.globals, l.terrain], &[POSITION_LAYOUT], true, false)),
        model: pipeline(device, format, samples, model_spec(true, false)),
        model_two_sided: pipeline(device, format, samples, model_spec(false, false)),
        opaque_model: std::env::var_os("EXM_LEGACY_OPAQUE").is_none().then(|| {
            pipeline(device, format, samples, PipelineSpec {
                label: "opaque model",
                model_shader: ModelShader::Opaque,
                ..model_spec(true, false)
            })
        }),
        foliage_model: (std::env::var_os("EXM_STATIC_FOLIAGE").is_none_or(|v| v != "0")
            && std::env::var_os("EXM_DEBUG_MIRROR").is_none()).then(|| {
            pipeline(device, format, samples, PipelineSpec {
                label: "static foliage",
                model_shader: ModelShader::Foliage,
                ..model_spec(true, false)
            })
        }),
        grass: pipeline(device, format, samples, PipelineSpec {
            label: "grass",
            model_shader: ModelShader::Grass,
            ..model_spec(false, false)
        }),
        road: pipeline(device, format, samples, model_spec(true, true)),
        road_underlay: pipeline(device, format, samples, PipelineSpec {
            bias: true,
            underlay: true,
            // Группа 2 — материал полотна (№298: где полотно непрозрачно, подложка не считается).
            ..spec("road underlay", terrain_source, &[l.globals, l.terrain, l.material], &MODEL_BUFFERS, true, false)
        }),
        tracer: pipeline(device, format, samples, spec("tracer", crate::render::wgsl::TRACER, &[l.globals], &[POSITION_LAYOUT], false, true)),
    }
}

const POSITION_LAYOUT: wgpu::VertexBufferLayout = wgpu::VertexBufferLayout {
    array_stride: 12,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &wgpu::vertex_attr_array![0 => Float32x3],
};

/// Всё, что нужно, чтобы превратить материал модели в привязку для шейдера.
struct MaterialFactory<'a> {
    grass: &'a grasspress::Press,
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    game: &'a Game,
    layout: &'a wgpu::BindGroupLayout,
    repeat: &'a wgpu::Sampler,
    clamp: &'a wgpu::Sampler,
    textures: &'a mut TextureCache,
    /// Модель логотипов (`data/models/Logos/Logos.gam`): один скин, материал — логотип.
    logos: Option<&'a gam::Model>,
}

impl MaterialFactory<'_> {
    fn bind(&self, view: &wgpu::TextureView, clamp: bool, uniform: MaterialUniform) -> MaterialBind {
        self.bind_layers(view, &self.textures.white, &self.textures.white, &self.textures.flat, &self.textures.cube, clamp, uniform)
    }

    /// Привязка с картой деталей и картой параметров поверхности.
    #[allow(clippy::too_many_arguments)]
    fn bind_layers(&self, view: &wgpu::TextureView, detail: &wgpu::TextureView, surface: &wgpu::TextureView, normal: &wgpu::TextureView, cube: &wgpu::TextureView, clamp: bool, uniform: MaterialUniform) -> MaterialBind {
        let buffer = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let views = [view.clone(), detail.clone(), surface.clone(), normal.clone(), cube.clone()];
        MaterialBind::new(self.device, self.layout, self.repeat, self.clamp, views, buffer, clamp, (self.grass.view.clone(), self.grass.rect.clone()))
    }

    fn texture(&mut self, path: Option<&Path>, stats: &mut Stats) -> (wgpu::TextureView, bool) {
        match path {
            Some(p) => self.textures.get(self.device, self.queue, p, stats),
            None => (self.textures.white.clone(), false),
        }
    }

    /// Меши и материалы модели в видеопамяти (нулевой скин, вариант мешей по умолчанию).
    fn model(&mut self, model: &gam::Model, skin: usize, shading: Shading, stats: &mut Stats) -> Option<(Vec<MeshGpu>, Vec<MaterialGpu>)> {
        self.model_cfg(model, skin, 0, shading, stats)
    }

    /// То же с конфигурацией мешей (`Configuration`).
    fn model_cfg(&mut self, model: &gam::Model, skin: usize, cfg: usize, shading: Shading, stats: &mut Stats) -> Option<(Vec<MeshGpu>, Vec<MaterialGpu>)> {
        let (materials, logo) = self.skin_materials(model, skin, shading, stats)?;
        let meshes = self.cfg_meshes(model, cfg, &materials, logo, &mut Vec::new());
        Some((meshes, materials))
    }

    /// Материалы скина модели (последним — логотип, если у модели есть его меши) и номер материала логотипа.
    fn skin_materials(&mut self, model: &gam::Model, skin: usize, shading: Shading, stats: &mut Stats) -> Option<(Vec<MaterialGpu>, usize)> {
        // Скин больше последнего — последний (`SgAnimatedModelNode::SetProperty(PROP_DM_SKIN)`).
        let skin = model.skins.get(skin.min(model.skins.len().saturating_sub(1)))?;
        let mut materials = Vec::with_capacity(skin.len() + 1);
        for mat in skin {
            materials.push(self.material(model, mat, shading, stats));
        }
        // Меши логотипа — последним материалом: логотип 0 (группировка без записи в `BelongsToLogos.xml`); свой у машины
        // ставит `Renderer::set_dynamic_logo`.
        let logo = materials.len();
        if let Some(logos) = self.logos.filter(|_| model.meshes.iter().any(|m| m.logo)) {
            if let Some(mat) = logos.skins.first().and_then(|s| s.first()) {
                materials.push(self.material(logos, mat, shading, stats));
            }
        }
        Some((materials, logo))
    }

    /// Меши варианта `cfg` (`Configuration`). Буферы исходных мешей берутся из `buffers` (по номеру меша модели) и
    /// заводятся там, где их нет: варианты повреждений одной модели делят их, как экземпляры одного ключа кэша (№240).
    fn cfg_meshes(&mut self, model: &gam::Model, cfg: usize, materials: &[MaterialGpu], logo: usize, buffers: &mut Vec<Option<(wgpu::Buffer, wgpu::Buffer)>>) -> Vec<MeshGpu> {
        buffers.resize(model.meshes.len(), None);
        let visible = model.visible_cfg(cfg);
        model
            .meshes
            .iter()
            .zip(&visible)
            .enumerate()
            .map(|(source, (mesh, &v))| (source, mesh, v, if mesh.logo { logo } else { mesh.material }))
            .filter(|&(_, mesh, v, material)| v && !mesh.indices.is_empty() && material < materials.len())
            .map(|(source, mesh, _, material)| {
                let (vertices, indices) = buffers[source].get_or_insert_with(|| (vertex_buffer(self.device, &mesh.vertices), index_buffer(self.device, &mesh.indices))).clone();
                #[cfg(windows)]
                let tangents = materials[material].game.as_ref().filter(|game| game.wants_tangents())
                    .map(|_| vertex_buffer(self.device, &game_material::tangents(&mesh.vertices, &mesh.indices)));
                MeshGpu { vertices, indices, index_count: mesh.indices.len() as u32, material, source, node: mesh.node,
                    #[cfg(windows)]
                    tangents,
                }
            })
            .collect()
    }

    /// Материал модели в видеопамяти: диффуз, у `Skinned` — детали и карта параметров, флаги шейдера.
    fn material(&mut self, model: &gam::Model, mat: &gam::Material, shading: Shading, stats: &mut Stats) -> MaterialGpu {
        {
            let shader = mat.shader.to_ascii_lowercase();
            let path = mat.diffuse_texture().map(|f| self.game.texture_path(&model.dir, f));
            let (view, has_alpha) = self.texture(path.as_deref(), stats);
            // Шейдер Skinned (машины): краска, поверх неё детали, затенение из карты параметров.
            let skinned = shader == "skinned" && matches!(shading, Shading::Lit);
            let layer = |factory: &mut Self, kind: u32, stats: &mut Stats| {
                let path = mat.texture(kind).map(|f| factory.game.texture_path(&model.dir, f));
                factory.texture(path.as_deref(), stats).0
            };
            // Свет шейдеров CR (`data/shaders/*.fx` → `template.fx`: `diffuse(…, Specular, Ambient, Reflection)`): откуда
            // блик, отражение и затенение, есть ли карта нормалей.
            let lit = matches!(shading, Shading::Lit);
            let shade: [f32; 4] = match shader.as_str() {
                _ if !lit => [0.0; 4],
                "skinned" => [3.0, 2.0, 3.0, 1.0],
                // Блик — альфа карты нормалей, отражение — альфа диффуза (`light.y`), как у исходного шейдера: CR
                // поменял их местами.
                "bumpdiffuse_envalphagloss_spec" => [2.0, 1.0, 0.0, 1.0],
                "bumpdiffuse_envalphagloss_nospec" => [0.0, 1.0, 0.0, 1.0],
                "bump" | "bump_vc" => [2.0, 0.0, 0.0, 1.0],
                "specular" => [1.0, 0.0, 0.0, 0.0],
                "specular_vc" => [1.0, 0.0, 1.0, 0.0],
                "specularao" => [1.0, 0.0, 2.0, 0.0],
                "diffuse_vc" | "diffuse_detail_vc" => [0.0, 0.0, 1.0, 0.0],
                "diffuseao" => [0.0, 0.0, 2.0, 0.0],
                _ => [0.0; 4],
            };
            // Формула блика (№305, решение пользователя 18.11.2026). Материалы исходной игры — блик её шейдеров, как у
            // retruxx: `template.fx` CR возводит маску вместе с косинусами в 4-ю степень (`pow(cosR·cosN·маска, 4)·4`),
            // и при масках машин 0,1–0,3 блика нет вовсе. Свои материалы CR (`Skinned`, `SpecularAO`) — по CR.
            let mut light: [f32; 4] = match shader.as_str() {
                _ if !lit => [0.0; 4],
                "bumpdiffuse_envalphagloss_spec" => [1.0, 1.0, 0.0, 0.0],
                "bump" => [1.0, 0.0, 0.0, 0.0],
                "bump_vc" => [2.0, 0.0, 0.0, 0.0],
                "specular" | "specular_vc" => [3.0, 0.0, 0.0, 0.0],
                _ => [0.0; 4],
            };
            // Деталь и лайтмап (№320): `diffuse_detail(_vc).fx` CR — диффуз × деталь × 2 по `TEXCOORD1`;
            // `lightmap_detail.fx` исходной игры (Мидгард, Улус, Гадад, НЛО) — `(свет)·4 · диффуз · деталь · лайтмап`, то
            // есть деталь × 2 по `TEXCOORD2` и свет солнца × лайтмап × 2 по `TEXCOORD1` (как у retruxx). Наборы UV —
            // по входам шейдеров, номер набора текстуры в материале они не читают (у одного материала Мидгарда лайтмап
            // записан с набором 0). Нет текстуры слоя — слой не накладывается: белая заглушка × 2 осветлила бы вдвое.
            if lit && !skinned {
                let has = |kind| mat.texture(kind).is_some();
                match shader.as_str() {
                    "diffuse_detail" | "diffuse_detail_vc" if has(gam::TEX_DETAIL) => light[2] = 1.0,
                    "lightmap_detail" => {
                        light[2] = if has(gam::TEX_DETAIL) { 2.0 } else { 0.0 };
                        light[3] = has(gam::TEX_PARAMS) as u8 as f32;
                    }
                    _ => {}
                }
            }
            let detail = if skinned || light[2] > 0.0 { layer(self, gam::TEX_DETAIL, stats) } else { self.textures.white.clone() };
            // Карта параметров (Skinned) и лайтмап (`DiffuseAO`, `SpecularAO`, `lightmap_detail`) — вид 2; у лайтмапа
            // свой набор UV.
            let surface = if skinned || shade[2] == 2.0 || light[3] > 0.0 { layer(self, gam::TEX_PARAMS, stats) } else { self.textures.white.clone() };
            // Шейдеры AO берут лайтмап всегда по `TEXCOORD1` (`tex2D(LightmapSampler, input.UVMap1)`), номер набора UV
            // текстуры в материале не читают: у труб region1 (`tube1..3.gam`) он 0 — AO ложился по первой раскладке.
            let lightmap_uv1 = shade[2] == 2.0;
            let normal = match (shade[3] > 0.5, mat.texture(gam::TEX_BUMP)) {
                (true, Some(f)) => {
                    let p = self.game.texture_path(&model.dir, f);
                    self.texture(Some(&p), stats).0
                }
                _ => self.textures.flat.clone(),
            };
            // Кубическая карта — всегда карты уровня (#70): у оригинала любой слой `CUBEMAP` модели получает
            // `AnimatedModel::SetCubeMapTexName` (ключ `CUBEMAP` в `.ssl`, `lobbycube_r1m1.dds`…), имя из `.gam` не
            // читается. Материал без своего слоя (колёса Белаза) берёт то, что осталось в `CUBE_MAP_0` эффекта от
            // прежней модели того же шейдера, — ту же карту уровня. Прежде у таких было чёрное отражение.
            let cube = if shade[1] > 0.0 {
                let p = self.textures.level_cube.clone();
                self.textures.get_cube(self.device, self.queue, &p, stats)
            } else {
                self.textures.cube.clone()
            };
            // Без отсечения задних граней — только трава (`PushCull(M3DCULL_NONE)` у травы оригинала). Модели оригинал
            // рисует с `M3DCULL_CCW` и при альфа-тесте (`serveranimatedmodel.cpp`): краны и вышки сделаны парой
            // совпадающих плоскостей с противоположными нормалями, и без отсечения они дрались за глубину (№130).
            let two_sided = matches!(shading, Shading::Ground);
            // Деревья качаются (№171): все эффекты растений CR (`tree.fx`, `tree_nolights.fx`, `treelight.fx`…) гнут
            // вершины `TREE_BEND_TERM`. Флаг `flags.z` материала: 1 — дерево, 2 — трава.
            let sway = matches!(shading, Shading::Lit) && !skinned && shader.starts_with("tree");
            let (cutout, flags, mut extra) = match shading {
                Shading::Lit if skinned => (false, [0.0; 4], [0.0, 1.0, 0.0, 0.0]),
                Shading::Lit => {
                    // Альфа диффузной текстуры — прозрачность только там, где шейдер не занял
                    // её под блеск (семейства bump/specular кладут туда gloss).
                    let cutout = has_alpha && !shader.contains("bump") && !shader.contains("spec");
                    let unlit = shader.contains("nolights");
                    (cutout, [cutout as u8 as f32, unlit as u8 as f32, sway as u8 as f32, 0.0], [0.0, 0.0, lightmap_uv1 as u8 as f32, 0.0])
                }
                Shading::Ground => (true, [1.0, 0.0, 2.0, 1.0], [0.0; 4]),
            };
            if lit && !cutout && !sway && view != self.textures.white {
                // Шероховатость по семейству. В штатных .gam степень блика часто равна нулю.
                let roughness = if skinned && surface != self.textures.white && detail != self.textures.white {
                    0.36
                } else if !skinned && shade[3] > 0.0 && normal != self.textures.flat && normal != self.textures.white {
                    0.38
                } else if shade[0] == 1.0 && (!lightmap_uv1 || surface != self.textures.white) {
                    0.60
                } else {
                    0.0
                };
                // При заданной степени Блинна переносим ширину лепестка в перцептивную шероховатость GGX.
                extra[3] = if roughness > 0.0 && mat.specular_power.is_finite() && mat.specular_power > 0.0 {
                    (2.0 / (mat.specular_power + 2.0)).powf(0.25).clamp(0.32, 0.85)
                } else {
                    roughness
                };
            }
            MaterialGpu {
                bind_group: self.bind_layers(&view, &detail, &surface, &normal, &cube, false, MaterialUniform { diffuse: mat.diffuse, flags, extra, shade, light }),
                two_sided,
                cutout,
                foliage: cutout && sway && shade == [0.0; 4] && light == [0.0; 4],
                sway,
                skinned,
                #[cfg(windows)]
                game: if lit { game_material::Material::load(self, model, mat, stats) } else { None },
            }
        }
    }
}

impl Renderer {
    /// Снимок настоящих экземпляров графа рендера; модель и матрицы, включая не представленные объектом сцены.
    pub fn dump_scene_graph(&self, file: &std::path::Path) -> std::io::Result<()> {
        use std::fmt::Write;
        let mut text = String::from("RendererRoot\n");
        for (i, model) in self.models.iter().enumerate() {
            let _ = writeln!(text, "  SgStaticModelNode #{i}: meshes={} instances={}", model.meshes.len(), model.instance_count);
            for matrix in &model.cpu { let _ = writeln!(text, "    {:?}", matrix); }
        }
        for (i, model) in self.dynamic.iter().enumerate().filter(|(_, m)| m.instance_count != 0) {
            let _ = writeln!(text, "  SgAnimatedModelNode #{i}: model={:?} transform={:?}", self.dynamic_keys.get(i).map(|k| &k.0), self.dynamic_world.get(i));
        }
        std::fs::write(file, text)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, format: wgpu::TextureFormat, (width, height): (u32, u32), game: &Game, level: &Level, fog: (f32, f32), graphics: crate::graphics::Graphics) -> Result<Self> {
        let shadow_size = std::env::var("EXM_SUN_SHADOW_SIZE").ok().and_then(|s| s.parse::<u32>().ok())
            .filter(|&n| matches!(n, 512 | 1024 | 1536 | 2048)).unwrap_or(SHADOW_SIZE);
        let grass_density = std::env::var("EXM_GRASS_DENSITY").ok().and_then(|s| s.parse::<u32>().ok())
            .filter(|n| (25..=100).contains(n));
        let mut grass_order = grassorder::GrassOrder::new(grass_density.is_none());
        if std::env::var_os("EXM_BENCH").is_some() {
            println!("солнечные тени {shadow_size}×{shadow_size}, качество травы {:?}, базовая плотность {}%",
                graphics.grass_quality, grass_density.unwrap_or(GRASS_DENSITY));
        }
        let light = level.light;
        let globals = Globals {
            view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            clip_origin: [0.0, 0.0, 0.0, 1.0],
            preview_rim: [0.0; 4],
            camera: [0.0; 4],
            forward: [0.0; 4],
            sun: light.sun_dir.extend(0.0).into(),
            ambient: light.ambient.extend(1.0).into(),
            diffuse: light.diffuse.extend(1.0).into(),
            fog: light.fog.extend(fog.1).into(),
            sky: light.sky.extend(23.0 / 128.0).into(),
            params: [level.terrain.world_size(), level.tiles.side as f32, fog.0, fog.1],
            splits: [[SHADOW_SPLITS[0], SHADOW_SPLITS[1], SHADOW_SPLITS[2], 0.0], [0.0, 3.0, SHADOW_SPLITS[2], shadow_size as f32]],
            shadow_vp: [Mat4::IDENTITY.to_cols_array_2d(); CASCADES],
            // Без погоды — тени как днём у `Weather_Clear` (23 / 128).
            weather: [0.0, 23.0 / 128.0, 1.0, 0.0],
            options: [0.0; 4],
            plant: [1.0; 4],
            specular: [1.0; 4],
            prev_view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            prev_camera: [0.0; 4],
            prev_forward: [0.0, 0.0, 1.0, 0.0],
            lights: [0.0, 1.0, lights::FADE_END, 0.0],
            sun_texel: [[0.05; 4]; 2],
            blend: [1.0, 0.0, 1.0, 0.0],
            fog_opts: [0.0, level.terrain.heights.iter().sum::<f32>() / level.terrain.heights.len().max(1) as f32, 0.0, 0.0],
            // Купол: текстура повторяется через 0,2 его стороны (`sky_dome_mesh`: uv 0,25 на шаг сетки 0,05 стороны).
            // Тени берутся на самом куполе (`cloud_light`): его высота над камерой — до смены погоды (`set_clouds`).
            clouds: [0.0, 1.0 / (0.2 * sky_dome_width(level.terrain.n as f32 / 16.0)), level.sky_dome_height, 0.0],
            wind: wind_term(0.0, game.config_f32("g_grassDrawDist", 150.0)),
            grass_quality: [graphics.grass_quality.distance(), 0.0, 0.0, 0.0],
            airflow: [0.0; 4],
            probe: [0.0; 4],
            trace: [0.0; 4],
            vclouds: [0.0; 4],
            vsky: [0.5, 0.5, 0.5, 0.0],
            map_sun: light.sun_dir.extend(0.0).into(),
            probe_b: [0.0; 4],
            ao_view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            ao_camera: [0.0; 4],
            ao_frame: [0.0, 0.0, 1.0, 0.0],
            ao: [0.0; 4],
            vblend: [1.0, 0.0, 0.0, 0.0],
            puddles: [0.0; 4],
            puddle_tiles: puddle_tiles(game, level),
            fog_grid: [0.0; 4],
            fog_layer_shape: [0.0; 4],
            fog_layer_eye: [0.0; 4],
            town_fog: bytemuck::Zeroable::zeroed(),
        };
        let globals_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("globals"),
            contents: bytemuck::bytes_of(&globals),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let vehicle_sky_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vehicle sky projection"),
            size: (std::mem::size_of::<vehicle_sky::Projection>() * vehicle_sky::COUNT) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let float = wgpu::TextureSampleType::Float { filterable: true };
        let mut globals_entries = [
                uniform_entry(0),
                texture_entry(1, wgpu::TextureViewDimension::D2, float),
                sampler_entry(2),
                texture_entry(3, wgpu::TextureViewDimension::D2Array, wgpu::TextureSampleType::Depth),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                texture_entry(5, wgpu::TextureViewDimension::D2, float),
                lights::layout_entries()[0],
                lights::layout_entries()[1],
                lights::layout_entries()[2],
                lights::layout_entries()[3],
                texture_entry(10, wgpu::TextureViewDimension::D2, float),
                texture_entry(11, wgpu::TextureViewDimension::D2, float),
                texture_entry(12, wgpu::TextureViewDimension::D2, float),
                sampler_entry(13),
                texture_entry(14, wgpu::TextureViewDimension::Cube, float),
                texture_entry(22, wgpu::TextureViewDimension::Cube, float),
                froxel::layout_entry(),
                terrainshadow::layout_entry(),
                ao::layout_entry(),
                texture_entry(24, wgpu::TextureViewDimension::D2Array, float),
                uniform_entry(27),
        ]
        .to_vec();
        // Сцена для лучей (№209) — у устройства, которое их умеет, всегда: шейдер без лучей её просто не читает.
        if raytrace::supported(&device) {
            globals_entries.extend(raytrace::layout_entries());
        }
        // Лайтмап, тени и облака читает и вершинный шейдер: свет травы по вершине (№197), источники — свет фонарей в
        // воздухе до травы (`air_glow`, №230), лужи — мокрая трава в луже (№319).
        for e in &mut globals_entries {
            if matches!(e.binding, 1..=4 | 6..=13 | 21 | 24) {
                e.visibility |= wgpu::ShaderStages::VERTEX;
            }
            // Сетка воздуха (№210, `froxel.rs`) набирается вычислительным шейдером с данными кадра, тенями и светом.
            e.visibility |= wgpu::ShaderStages::COMPUTE;
        }
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &globals_entries,
        });

        // Карта теней: массив глубин, по слою на каскад.
        let shadow_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow"),
            size: wgpu::Extent3d { width: shadow_size, height: shadow_size, depth_or_array_layers: CASCADES as u32 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_array = shadow_texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let shadow_layers: Vec<_> = (0..CASCADES as u32)
            .map(|layer| {
                shadow_texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let cascade_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cascade"),
            entries: &[uniform_entry(0)],
        });
        let param_size = CASCADE_PARAMS * std::mem::size_of::<f32>();
        let cascade_stride = param_size.next_multiple_of(device.limits().min_uniform_buffer_offset_alignment as usize);
        let mut cascade_params = vec![0.0; CASCADES * cascade_stride / std::mem::size_of::<f32>()];
        for slot in cascade_params.chunks_exact_mut(cascade_stride / std::mem::size_of::<f32>()) {
            slot[..16].copy_from_slice(&Mat4::IDENTITY.to_cols_array());
        }
        let cascade_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("cascades"),
            contents: bytemuck::cast_slice(&cascade_params),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let cascade_binds: Vec<_> = (0..CASCADES)
            .map(|i| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("cascade"),
                    layout: &cascade_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &cascade_buffer, offset: (i * cascade_stride) as u64, size: wgpu::BufferSize::new(param_size as u64),
                        }),
                    }],
                })
            })
            .collect();

        let mut stats = Stats {
            models: 0,
            instances: 0,
            road_triangles: 0,
            grass: 0,
            textures: 0,
            missing_textures: Vec::new(),
            failed_models: Vec::new(),
        };
        let white = upload_texture(&device, &queue, &dds::Texture::from_rgba(1, 1, vec![255; 4]));
        let lightmap = match level.lightmap.as_deref().map(dds::load) {
            Some(Ok(tex)) => upload_texture(&device, &queue, &tex),
            Some(Err(e)) => {
                eprintln!("лайтмап: {e:#}");
                white.clone()
            }
            None => {
                eprintln!("лайтмап карты не найден — ландшафт будет без цвета");
                white.clone()
            }
        };
        let samples = graphics.samples();
        let ssr = ssr::SsrPass::new(&device, samples);
        let ao = ao::AoPass::new(&device, samples);
        let mut light_pass = lights::LightPass::new(&device, &queue, game, Some(&game.root.join("data/maps").join(&level.name)), &cascade_layout);
        // Облака неба: текстура купола и карта плотности для теней от облаков (`cloudshadow.rs`); без облаков — белая
        // (тени от облаков тогда выключены силой 0).
        let clouds_tex = level.clouds.as_deref().map(|path| (path, dds::load(path)));
        let mut cloud_cache = CloudCache::new();
        // Объёмные облака (№226) включаются в первом кадре по опциям (`set_vol_clouds`): карта сперва — плотность теней.
        let cloud_map = match &clouds_tex {
            Some((path, Ok(tex))) => cloud_map(&device, &queue, &mut cloud_cache, path, Some(tex), None, false).map_or_else(|| white.clone(), |m| m.0),
            _ => white.clone(),
        };
        let cloud_maps = (cloud_map.clone(), cloud_map);
        let cloud_paths = (level.clouds.clone(), level.clouds.clone());
        let vclouds = vclouds::VClouds::new(&device, &queue, &globals_layout);
        let froxel = froxel::Froxel::new(&device, &globals_layout);

        // --- Небо ---
        let sky_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sky"),
            entries: &[texture_entry(0, wgpu::TextureViewDimension::D2, float), sampler_entry(1), texture_entry(2, wgpu::TextureViewDimension::D2, float), texture_entry(3, wgpu::TextureViewDimension::D2Array, float), texture_entry(4, wgpu::TextureViewDimension::D2, float)],
        });
        let mut clouds_view = None;
        let sky = clouds_tex.and_then(|(_, loaded)| match loaded {
            Ok(tex) => {
                let view = upload_texture(&device, &queue, &tex);
                let bind = sky_bind_group(&device, &sky_layout, &view, &view, vclouds.view(), froxel.sky_air_view());
                clouds_view = Some(view);
                let (vertices, indices) = sky_dome(level);
                Some((bind, vertex_buffer(&device, &vertices), index_buffer(&device, &indices), indices.len() as u32))
            }
            Err(e) => {
                eprintln!("облака: {e:#}");
                None
            }
        });

        // --- Ландшафт ---
        let terrain_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain"),
            entries: &[
                texture_entry(0, wgpu::TextureViewDimension::D2, wgpu::TextureSampleType::Uint),
                texture_entry(1, wgpu::TextureViewDimension::D2Array, float),
                sampler_entry(2),
                texture_entry(3, wgpu::TextureViewDimension::D2, wgpu::TextureSampleType::Float { filterable: false }),
            ],
        });
        // Заставка: текстуры ландшафта — ещё часть загрузки карты (`LoadingDots`).
        crate::loading::put(60, "LoadingDots");
        let tile_index = tile_index_texture(&device, &queue, level);
        let heights = height_texture(&device, &queue, level);
        let puddle_basins = puddle_basin_texture(&device, &queue, game, level);
        let tile_array = tile_array_texture(&device, &queue, game, level, &mut stats);
        let ray = raytrace::supported(&device).then(|| raytrace::RayTrace::new(&device, &queue, [tile_index.clone(), tile_array.clone()]));
        let rt_reflections = graphics.ray_traced() && ray.is_some();
        crate::loading::put(100, "LoadingDots");
        let terrain_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terrain"),
            layout: &terrain_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&tile_index) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&tile_array) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&world_sampler(&device, wgpu::AddressMode::Repeat, graphics.filtering)) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&heights) },
            ],
        });
        let (terrain_vertices, terrain_indices, terrain_chunks) = terrain_mesh(&device, level);

        // --- Модели, дороги, трава: один шейдер, разные режимы ---
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material"),
            entries: &[
                texture_entry(0, wgpu::TextureViewDimension::D2, float),
                sampler_entry(1),
                uniform_entry(2),
                texture_entry(3, wgpu::TextureViewDimension::D2, float),
                texture_entry(4, wgpu::TextureViewDimension::D2, float),
                texture_entry(5, wgpu::TextureViewDimension::D2, float),
                texture_entry(6, wgpu::TextureViewDimension::Cube, float),
                grasspress::layout(),
                uniform_entry(8),
            ],
        });
        let (shadow_pipeline, shadow_thin_pipeline, shadow_depth_pipeline) = {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("shadow"),
                source: wgpu::ShaderSource::Wgsl(format!("{}\n{}", crate::render::wgsl::GRASSPRESS, crate::render::wgsl::SHADOW).into()),
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("shadow"),
                bind_group_layouts: &[&cascade_layout, &material_layout],
                push_constant_ranges: &[],
            });
            // Тексель карты теней в координатах отсечения каскада (орто, −1…1) — расширение тонких.
            let constants: HashMap<String, f64> = [("TEXEL".to_string(), 2.0 / f64::from(shadow_size))].into_iter().collect();
            let pipeline = |label, entry| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some(entry), buffers: &MODEL_BUFFERS, compilation_options: wgpu::PipelineCompilationOptions { constants: &constants, ..Default::default() } },
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), targets: &[], compilation_options: Default::default() }),
                // Без отсечения граней: листва и тонкие стенки отбрасывают тень обеими сторонами.
                primitive: wgpu::PrimitiveState { front_face: wgpu::FrontFace::Cw, cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::LessEqual,
                    stencil: Default::default(),
                    // Сдвиг от источника света, растущий с наклоном поверхности: против ряби на освещённых гранях.
                    bias: wgpu::DepthBiasState { constant: 2, slope_scale: 2.5, clamp: 0.0 },
                }),
                multisample: Default::default(),
                multiview: None,
                cache: None,
            });
            // Непрозрачные (№146) — только глубина: без фрагментного шейдера и без материала — ни выборки текстуры на
            // видеокарте, ни смены группы материала на каждый меш у процессора.
            let depth_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("shadow depth"), bind_group_layouts: &[&cascade_layout], push_constant_ranges: &[] });
            let depth = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("shadow depth"),
                layout: Some(&depth_layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &MODEL_BUFFERS, compilation_options: Default::default() },
                fragment: None,
                primitive: wgpu::PrimitiveState { front_face: wgpu::FrontFace::Cw, cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::LessEqual,
                    stencil: Default::default(),
                    bias: wgpu::DepthBiasState { constant: 2, slope_scale: 2.5, clamp: 0.0 },
                }),
                multisample: Default::default(),
                multiview: None,
                cache: None,
            });
            (pipeline("shadow", "vs_mat"), pipeline("shadow thin", "vs_thin"), depth)
        };
        let ScenePipelines { sky: sky_pipeline, stars: stars_pipeline, terrain: terrain_pipeline, model: model_pipeline, model_two_sided: model_pipeline_two_sided, opaque_model, foliage_model, grass: grass_pipeline, road: road_pipeline, road_underlay: road_underlay_pipeline, tracer: tracer_pipeline } =
            scene_pipelines(&device, SCENE_FORMAT, samples, &SceneLayouts { globals: &globals_layout, sky: &sky_layout, terrain: &terrain_layout, material: &material_layout }, rt_reflections);

        let filtering = graphics.filtering;
        let repeat_sampler = world_sampler(&device, wgpu::AddressMode::Repeat, filtering);
        let clamp_sampler = world_sampler(&device, wgpu::AddressMode::ClampToEdge, filtering);
        let flat = upload_texture(&device, &queue, &dds::Texture::from_rgba(1, 1, vec![128, 128, 255, 255]));
        let black = dds::Texture { width: 1, height: 1, format: dds::Format::Rgba8, faces: 6, mips: vec![vec![0, 0, 0, 255]; 6] };
        let cube = upload_texture(&device, &queue, &black);
        // `Level::Load`: ключ `CUBEMAP` уровня, пусто — `lobbycube.dds`.
        let level_cube = game.resolve(level.keys.get("CUBEMAP").map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or("data/models/textures/lobbycube.dds"));
        let mut textures = TextureCache { map: HashMap::new(), white, flat, cube, cubes: HashMap::new(), level_cube,
            #[cfg(windows)]
            game_fx: HashMap::new(),
        };
        // Логотипы группировок (`MeshMaterialManager::Init`): модель скинов-логотипов и группировка → логотип.
        let logos = gam::Model::load(&game.root.join("data/models/Logos/Logos.gam")).ok().map(std::sync::Arc::new);
        let belong_path = game.config_str("pathToBelongsToLogos").unwrap_or("data\\models\\BelongsToLogos.xml").replace('\\', "/");
        let belong_logos: HashMap<i32, usize> = crate::formats::xml::load(&game.root.join(belong_path))
            .map(|doc| doc.children_named("Belong").filter_map(|b| Some((b.attr("id")?.trim().parse().ok()?, b.attr("logo")?.trim().parse().ok()?))).collect())
            .unwrap_or_default();
        let grass_press = grasspress::Press::new(&device);
        let mut factory = MaterialFactory {
            grass: &grass_press,
            device: &device,
            queue: &queue,
            game,
            layout: &material_layout,
            repeat: &repeat_sampler,
            clamp: &clamp_sampler,
            textures: &mut textures,
            logos: logos.as_deref(),
        };

        // Статика по модели, скину и конфигурации (`SgAnimatedModelNode::ReadFromXmlNode`: `skin`, `cfg`; узел
        // встаёт в `STAND1`, а действие задаёт свои скин и конфигурацию, если они у него есть).
        type StaticKey<'a> = (&'a str, usize, usize);
        let mut by_model: HashMap<StaticKey, Vec<[f32; 16]>> = HashMap::new();
        let thin: std::collections::HashSet<&str> = level.placements.iter().filter(|p| p.thin_shadow).map(|p| p.model.as_str()).collect();
        let mut placement_keys = Vec::with_capacity(level.placements.len());
        for p in &level.placements {
            let m = Mat4::from_scale_rotation_translation(p.scale, p.rot, p.pos);
            let (s, c) = game.action_look(&p.model, crate::anim::STAND1);
            let key = (p.model.as_str(), if s >= 0 { s as usize } else { p.skin }, if c >= 0 { c as usize } else { p.cfg });
            let list = by_model.entry(key).or_default();
            placement_keys.push((key, list.len() as u32));
            list.push(m.to_cols_array());
        }
        let mut model_index: HashMap<StaticKey, usize> = HashMap::new();
        // Куда переехал каждый экземпляр после сортировки по клеткам.
        let mut new_slot: HashMap<StaticKey, Vec<u32>> = HashMap::new();
        let mut ids: Vec<_> = by_model.keys().copied().collect();
        ids.sort_unstable();
        let mut models = Vec::new();
        let mut static_keys = Vec::new();
        // Заставка: «Загрузка статических объектов» с ходом по моделям (`SgStaticModelsServer`: `100 * processed / n`).
        let mut counter = crate::loading::Counter::new("Loading+StaticModelsServer", ids.len());
        for (done, id) in ids.into_iter().enumerate() {
            counter.at(done);
            let instances = &by_model[&id];
            let Some(path) = game.model_file(id.0) else { continue };
            let loaded = gam::Model::load(&path).map_err(|e| format!("{e:#}")).and_then(|model| {
                let radius = model_radius(&model);
                let m = factory.model_cfg(&model, id.1, id.2, Shading::Lit, &mut stats).ok_or_else(|| "нет скинов".to_string())?;
                Ok((m, radius, model))
            });
            match loaded {
                Ok(((meshes, materials), radius, model)) => {
                    let bounds = [Vec3::from(model.bbox_min), Vec3::from(model.bbox_max)];
                    let model = std::sync::Arc::new(model);
                    let anim = Animated::new(model.clone(), &meshes).map(Box::new);
                    let shadow_meshes = (anim.is_none() && !thin.contains(id.0)).then(|| shadowmesh::merge(&device, &model, &meshes, &materials)).flatten();
                    stats.models += 1;
                    stats.instances += instances.len();
                    let (order, chunks) = chunk_instances(instances, radius);
                    let sorted: Vec<[f32; 16]> = order.iter().map(|&i| instances[i]).collect();
                    let mut slot = vec![0u32; order.len()];
                    for (new, &old) in order.iter().enumerate() {
                        slot[old] = new as u32;
                    }
                    new_slot.insert(id, slot);
                    // Буфер экземпляров можно дописывать: сбитые объекты двигаются.
                    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: None,
                        contents: bytemuck::cast_slice(&sorted),
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    });
                    model_index.insert(id, models.len());
                    models.push(ModelGpu { meshes, shadow_meshes, materials, instances: buffer, instance_offset: 0, instance_count: instances.len() as u32, casts_shadow: true, thin_shadow: thin.contains(id.0), chunks, anim, cpu: sorted, radius, bounds });
                    static_keys.push((id.0.to_string(), id.1, id.2));
                }
                Err(e) => stats.failed_models.push(format!("{}: {e}", id.0)),
            }
        }

        let placement_slots = placement_keys.iter().map(|(id, instance)| model_index.get(id).map(|&m| (m, new_slot[id][*instance as usize]))).collect();

        let mut grass_models = Vec::new();
        match grass::load(game, &level.grass, &level.terrain, &level.roads) {
            Ok(kinds) => {
                for kind in kinds {
                    let loaded = gam::Model::load(&kind.model).map_err(|e| format!("{e:#}")).and_then(|mut model| {
                        let radius = model_radius(&model);
                        if let Some(density) = grass_density.filter(|&n| n < 100) {
                            grasspress::thin_leaves(&mut model, density);
                        }
                        grasspress::mark_leaves(&mut model);
                        let sparse: Vec<_> = if grass_density.is_none() {
                            model.meshes.iter_mut().map(|mesh| {
                                let indices = grasspress::leaf_indices(mesh, GRASS_DENSITY);
                                grasspress::mark_density(mesh, &indices);
                                indices
                            }).collect()
                        } else {
                            Vec::new()
                        };
                        let (mut meshes, materials) = factory.model(&model, 0, Shading::Ground, &mut stats)
                            .ok_or_else(|| "нет скинов".to_string())?;
                        if grass_density.is_none() {
                            let dense = meshes.clone();
                            for mesh in &mut meshes {
                                let indices = &sparse[mesh.source];
                                if indices.len() < mesh.index_count as usize {
                                    mesh.indices = index_buffer(&device, indices);
                                    mesh.index_count = indices.len() as u32;
                                }
                            }
                            grass_order.add_dense(dense);
                        }
                        Ok(((meshes, materials), radius))
                    });
                    match loaded {
                        Ok(((meshes, materials), radius)) => {
                            stats.grass += kind.instances.len();
                            let (order, chunks) = chunk_instances(&kind.instances, radius);
                            let sorted: Vec<[f32; 16]> = order.iter().map(|&i| kind.instances[i]).collect();
                            grass_models.push(ModelGpu {
                                meshes,
                                shadow_meshes: None,
                                materials,
                                instances: vertex_buffer(&device, &sorted),
                                instance_offset: 0,
                                instance_count: kind.instances.len() as u32,
                                casts_shadow: false,
                                thin_shadow: false,
                                chunks,
                                anim: None,
                                cpu: sorted,
                                radius,
                                bounds: [Vec3::ZERO; 2],
                            });
                        }
                        Err(e) => stats.failed_models.push(format!("{}: {e}", kind.model.display())),
                    }
                }
            }
            Err(e) => eprintln!("трава: {e:#}"),
        }

        let (mut road_batches, mut cliff_batches) = (Vec::new(), Vec::new());
        for batch in &level.roads {
            let (view, has_alpha) = factory.texture(batch.texture.as_deref(), &mut stats);
            let detail = batch.detail.as_deref().map(|p| factory.texture(Some(p), &mut stats).0);
            let uniform = if batch.ground {
                MaterialUniform { diffuse: [1.0; 4], flags: [0.0, 0.0, 0.0, 1.0], extra: [0.0, 0.0, 0.0, if detail.is_none() { 0.0 } else if batch.soft_detail { 2.0 } else { 1.0 }], shade: [0.0; 4], light: [0.0; 4] }
            } else {
                MaterialUniform { diffuse: [1.0; 4], flags: [has_alpha as u8 as f32, 0.0, 0.0, 0.0], extra: [0.0; 4], shade: [0.0; 4], light: [0.0; 4] }
            };
            stats.road_triangles += batch.indices.len() / 3;
            let gpu = BatchGpu {
                vertices: vertex_buffer(&device, &batch.vertices),
                indices: index_buffer(&device, &batch.indices),
                index_count: batch.indices.len() as u32,
                // Полотно дороги не повторяется поперёк: за краем текстуры — её же край (`DECLARE_DIFFUSE_SAMPLER_CLAMP`).
                bind_group: match &detail {
                    Some(d) => factory.bind_layers(&view, d, &factory.textures.white, &factory.textures.flat, &factory.textures.cube, true, uniform),
                    None => factory.bind(&view, batch.ground, uniform),
                },
            };
            if batch.ground {
                road_batches.push(gpu)
            } else {
                cliff_batches.push(gpu)
            }
        }
        stats.textures = factory.textures.map.len();

        // --- Вода ---
        let water_reflection = planar::Planar::new(&device, format, &SceneLayouts { globals: &globals_layout, sky: &sky_layout, terrain: &terrain_layout, material: &material_layout });
        let env_cube = envcube::EnvCube::new(&device, format, &SceneLayouts { globals: &globals_layout, sky: &sky_layout, terrain: &terrain_layout, material: &material_layout });
        let terrain_shadow = terrainshadow::TerrainShadow::new(&device, &queue, level);
        let globals_bind = globals_bind_group(&device, &globals_layout, &globals_buffer, (&lightmap, &lightmap), (&cloud_maps.0, &cloud_maps.1), &shadow_array, &shadow_sampler, &ssr.history, &light_pass, [&env_cube.views[0], &env_cube.views[1]], froxel.view(), terrain_shadow.view(), &ao.view, &puddle_basins, &vehicle_sky_buffer, ray.as_ref());
        let refraction = refraction::Refraction::new(&device, samples);
        let water = water::WaterPass::new(&device, &queue, SCENE_FORMAT, &globals_layout, (samples, rt_reflections), game, level, &water_reflection.view, &refraction);
        let tracer_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tracers"),
            size: (MAX_TRACERS * 6 * 12) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let identity = vertex_buffer(&device, &[Mat4::IDENTITY.to_cols_array()]);

        let depth = attachment(&device, DEPTH_FORMAT, width, height, samples);
        let mut particle_pass = particles::ParticlePass::new(&device, &queue, SCENE_FORMAT, &globals_layout, samples);
        particle_pass.bind_depth(&device, &depth);
        let contour = contour::ContourPass::new(&device, SCENE_FORMAT, &globals_layout, &MODEL_BUFFERS, (width, height), samples);
        let god_rays = godrays::GodRays::new(&device, SCENE_FORMAT, &globals_layout, samples);
        let split_static = std::env::var_os("EXM_PROFILE_STATIC").is_some_and(|v| v == "1");
        let mut renderer = Self {
            prof: [0.0; RENDER_PARTS],
            shadow_draws: 0,
            shadow_bundle_builds: 0,
            shadow_bundle_hits: 0,
            shadow_packing_prof: 0.0,
            shadow_bundles: (0..CASCADES).map(|_| shadow::Cache::default()).collect(),
            scene_bundles: Default::default(),
            static_profile: split_static.then(bundle::Cache::default),
            cascade_prof: [0.0; CASCADES],
            frame_no: 0,
            cascade_cam: [None; CASCADES],
            cascade_projection: None,
            cascade_anchor: [None; CASCADES],
            cascade_age: [0; CASCADES],
            stepped: false,
            clouds_offset: 0.0,
            shadows_drawn: false,
            shadow_size,
            cascade_far: SHADOW_SPLITS.to_vec(),
            gpu_timer: gputime::GpuTimer::new(&device, &queue),
            overdraw: overdraw::Overdraw::new(&device, split_static),
            grass_order,
            anim_prof: [0.0; 2],
            depth,
            color: (samples > 1).then(|| attachment(&device, SCENE_FORMAT, width, height, samples)),
            samples,
            format,
            size: (width, height),
            // Фон залит цветом тумана: в него уходит и горизонт, и край купола неба.
            background: wgpu::Color { r: light.fog.x as f64, g: light.fog.y as f64, b: light.fog.z as f64, a: 1.0 },
            globals,
            vehicle_sky_casters: Vec::new(),
            vehicle_sky_grids: [None; vehicle_sky::COUNT],
            vehicle_sky_rasters: Default::default(),
            globals_buffer,
            vehicle_sky_buffer,
            globals_bind,
            sun_dir: light.sun_dir,
            shadow_pipeline,
            shadow_thin_pipeline,
            shadow_depth_pipeline,
            shadow_layers,
            cascade_buffer,
            cascade_params,
            cascade_stride: cascade_stride / std::mem::size_of::<f32>(),
            cascade_binds,
            sky_pipeline,
            stars_pipeline,
            sky,
            stars: None,
            clouds_prev_view: clouds_view.clone(),
            clouds_view,
            cloud_maps,
            cloud_cache,
            weather_tex: Default::default(),
            stars_path: None,
            stars_view: None,
            vclouds,
            cloud_placement: None,
            calm_light: (light.sky, light.diffuse),
            cloud_paths,
            cloud_skies: (vclouds::Sky::NONE, vclouds::Sky::NONE),
            cloud_profiles: Default::default(),
            random_cloud_cache: HashMap::new(),
            show_stars: false,
            inclement: 0.0,
            rain: 0.0,
            wet: 0.0,
            puddle_basins,
            sky_width: sky_dome_width(level.terrain.n as f32 / 16.0),
            sky_layout,
            globals_layout,
            shadow_array,
            shadow_sampler,
            fog_base: fog,
            shadows_on: true,
            terrain_pipeline,
            terrain_bind,
            terrain_views: [tile_index.clone(), tile_array.clone(), heights.clone()],
            filtering,
            terrain_vertices,
            terrain_indices,
            terrain_chunks,
            model_pipeline,
            model_pipeline_two_sided,
            opaque_model,
            foliage_model,
            grass_pipeline,
            models,
            placement_slots,
            static_keys,
            dynamic: Vec::new(),
            dynamic_instances: Default::default(),
            dynamic_keys: Vec::new(),
            anim_next: HashMap::new(),
            dynamic_world: Vec::new(),
            dynamic_effects: Vec::new(),
            effects_lib: std::sync::Arc::new(crate::effects::Library::load(game)),
            next_effect: 1,
            effect_events: Vec::new(),
            collect_effects: false,
            dynamic_cache: HashMap::new(),
            dynamic_parts: HashMap::new(),
            logos,
            belong_logos,
            logo_materials: HashMap::new(),
            dynamic_logo: HashMap::new(),
            dynamic_dents: HashMap::new(),
            dynamic_free: HashMap::new(),
            material_layout,
            terrain_layout,
            repeat_sampler,
            clamp_sampler,
            textures,
            grass: {
                light_pass.index_grass(&grass_models);
                grass_models
            },
            grass_press,
            road_pipeline,
            road_underlay_pipeline,
            roads: road_batches,
            cliffs: cliff_batches,
            identity,
            tracer_pipeline,
            tracer_buffer,
            tracers: Vec::new(),
            wheel_traces: Default::default(),
            decals: Default::default(),
            smoke: Vec::new(),
            smoke_system: None,
            wind_dust: wind_dust::Dust::new(&level.tiles),
            airflow: Default::default(),
            water,
            water_reflection,
            env_cube,
            ray,
            env_probe: None,
            rays_player: None,
            rt_reflections,
            refraction,
            stats,
            ui: ui::UiPass::new(&device, &queue, format),
            particles: {
                crate::loading::put(0, "Loading+ParticlesServer");
                let mut p = crate::particles::Particles::new(game, Some(&game.root.join("data/maps").join(&level.name)), Some(crate::particles::Ground::new(level)));
                // Частицы обстановки `world.xml` (дым труб, огни): живут всю карту.
                for (i, (node, at)) in level.particles.iter().enumerate() {
                    p.spawn(game, Some(crate::particles::WORLD_KEYS + i as u64), std::slice::from_ref(node), *at, false);
                }
                p
            },
            particle_pass,
            particle_models: HashMap::new(),
            attached: HashMap::new(),
            post: crate::posteffects::PostEffects::load(&game.root),
            shake: crate::camerashake::Shake::load(game),
            post_frame: Default::default(),
            post_pass: post::PostPass::new(&device, SCENE_FORMAT, width, height, game),
            motion_blur: None,
            driving_velocity: Vec3::ZERO,
            film: film::FilmPass::new(&device, &queue, SCENE_FORMAT, &game.root, width, height),
            graphics,
            grade: grade::GradePass::new(&device, format, width, height),
            ssr,
            ao,
            ssr_camera: None,
            god_rays,
            froxel,
            terrain_shadow,
            fog_seconds: 0.0,
            town_fog: town_fog::TownFog::default(),
            contour,
            contours: Vec::new(),
            last_view: None,
            last_camera: None,
            seen: Vec::new(),
            lightmap_prev: lightmap.clone(),
            lightmap_view: lightmap,
            previews: HashMap::new(),
            placement_dynamic: HashMap::new(),
            placement_last: HashMap::new(),
            lights: light_pass,
            dynamic_group: HashMap::new(),
            device,
            queue,
        };
        renderer.preload(game);
        Ok(renderer)
    }

    /// Загрузки на заставке, а не посреди игры: системы частиц всех эффектов карты, их текстуры и модели частиц. Иначе
    /// первый эффект каждого вида (разрыв мины, попадание) читал файлы с диска в кадре — фриз.
    fn preload(&mut self, game: &Game) {
        let t = std::time::Instant::now();
        // Модели и текстуры машин — в файловый кэш фоном (первая встреча машины не ждёт диск).
        crate::perf::warm(&game.root);
        let (textures, models) = self.particles.preload(game);
        for path in &textures {
            self.particle_pass.load(&self.device, &self.queue, path);
        }
        for model in &models {
            self.cached(game, &(model.to_ascii_lowercase(), 0, 0));
        }
        let _ = crate::perf::take();
        println!("заранее: частицы — {} текстур, {} моделей, {:.0} мс", textures.len(), models.len(), t.elapsed().as_secs_f64() * 1000.0);
    }

    /// Свет и туман погоды на время суток (`WeatherManager`): цвета, солнце, тени, туман, облака,
    /// звёзды. Фон кадра — цвет тумана (`SetFrameClearColor`).
    /// Соотношение сторон кадра (ширина к высоте) — для угла обзора камеры (`Drive::camera_fov`).
    pub fn aspect(&self) -> f32 {
        self.size.0 as f32 / self.size.1.max(1) as f32
    }

    pub(crate) fn press_grass(&mut self, seconds: f32, contacts: Vec<grasspress::Contact>) {
        for p in self.grass_press.frame(seconds, contacts) {
            let m = Mat4::from_translation(p).to_cols_array();
            self.lights.moved(&m, &m, 12.0);
        }
    }

    pub fn set_look(&mut self, look: &Look) {
        self.water.weather(look.water_waves, look.water_from, look.water_seconds);
        self.set_dome(look.sky_dome);
        self.globals.wind = wind_term(look.water_seconds, self.globals.wind[3]);
        self.airflow = look.airflow;
        self.fog_seconds = look.water_seconds;
        self.globals.sun = look.sun.extend(0.0).into();
        self.globals.ambient = look.ambient.extend(1.0).into();
        self.globals.diffuse = look.diffuse.extend(1.0).into();
        self.globals.plant = look.plant.extend(1.0).into();
        self.globals.specular = look.specular.extend(1.0).into();
        self.globals.fog = look.fog.extend(self.globals.fog[3]).into();
        self.globals.sky = look.sky.extend((look.sky_shadow_transparency / 128.0).max(0.0)).into();
        self.calm_light = look.calm;
        self.globals.params[2] = self.fog_base.0 * look.fog_reduce;
        self.globals.params[3] = self.fog_base.1 * look.fog_reduce;
        self.clouds_offset = look.clouds_offset;
        self.globals.weather = [look.clouds_offset, look.shadow_transparency / 128.0, if look.shadows { 1.0 } else { 0.0 }, 0.0];
        self.background = wgpu::Color { r: look.fog.x as f64, g: look.fog.y as f64, b: look.fog.z as f64, a: 1.0 };
        self.globals.blend = [look.fade, look.stars, look.shadow_presence, 0.0];
        self.lights.glow = look.lamp_glow;
        self.sun_dir = look.sun;
        self.globals.map_sun = look.map_sun.extend(0.0).into();
        self.shadows_on = look.shadows;
        self.show_stars = look.stars > 0.0;
        self.inclement = look.inclement;
        self.rain = look.rain;
        self.wet = look.wet;
    }

    pub fn sync_town_fog(&mut self, game: &Game, world: &crate::world::World) {
        if self.graphics.fog != crate::graphics::Fog::Original && self.graphics.lights != crate::graphics::Lights::Original {
            self.town_fog.sync(game, world);
        }
    }

    /// Сменить лайтмап земли (`ChangeLightmapTexture`).
    pub fn set_lightmap(&mut self, path: &std::path::Path) {
        self.change_lightmap(path, false);
    }

    /// Новый лайтмап в плавной смене времени суток: прежний остаётся, их смешивает доля `Look::fade`.
    pub fn fade_lightmap(&mut self, path: &std::path::Path) {
        self.change_lightmap(path, true);
    }

    fn change_lightmap(&mut self, path: &std::path::Path, keep_prev: bool) {
        let tex = match self.weather_texture(path) {
            Ok((tex, _)) => tex,
            Err(e) => {
                eprintln!("лайтмап {}: {e:#}", path.display());
                return;
            }
        };
        let view = upload_texture(&self.device, &self.queue, &tex);
        if keep_prev {
            self.lightmap_prev = std::mem::replace(&mut self.lightmap_view, view);
        } else {
            self.lightmap_prev = view.clone();
            self.lightmap_view = view;
        }
        self.rebuild_globals_bind();
    }

    /// Пересборки и повторные использования команд прохода сцены и зеркала воды (`bundle.rs`) — для стенда.
    pub fn scene_bundle_stats(&self) -> [(u64, u64); 2] {
        let scene = self.scene_bundles.iter().chain(self.static_profile.iter())
            .fold((0, 0), |(b, h), c| (b + c.builds, h + c.hits));
        [scene, self.water_reflection.bundle_stats()]
    }

    /// Группа 0 кадра заново: сменился лайтмап или текстура истории SSR.
    fn rebuild_globals_bind(&mut self) {
        self.globals_bind = self.globals_group(&self.globals_buffer, true);
    }

    /// Группа 0 со своим буфером данных кадра (зеркало воды, грани куба окружения): с кубами окружения (`env`) или
    /// с пустыми.
    fn globals_group(&self, buffer: &wgpu::Buffer, env: bool) -> wgpu::BindGroup {
        let cubes = if env { [&self.env_cube.views[0], &self.env_cube.views[1]] } else { [&self.env_cube.dummy; 2] };
        globals_bind_group(&self.device, &self.globals_layout, buffer, (&self.lightmap_view, &self.lightmap_prev), (&self.cloud_maps.0, &self.cloud_maps.1), &self.shadow_array, &self.shadow_sampler, &self.ssr.history, &self.lights, cubes, self.froxel.view(), self.terrain_shadow.view(), &self.ao.view, &self.puddle_basins, &self.vehicle_sky_buffer, self.ray.as_ref())
    }

    /// Куб окружения динамических отражений снимается из `center`; части машины `group` (`set_dynamic_group`) в него не
    /// идут — это машина игрока. `None` — машины нет (главное меню): из камеры.
    pub fn set_env_probe(&mut self, probe: Option<(Vec3, u32)>) {
        self.env_probe = probe;
    }

    /// Машина игрока (середина, `IntersectionRadius`), чья тень в воздухе сумеречных лучей короткая (#102); `None` — нет.
    pub fn set_rays_player(&mut self, player: Option<(Vec3, f32)>) {
        self.rays_player = player;
    }

    /// Снимок дорисовывает кадры, пока не готовы геометрия для лучей или куб окружения.
    pub fn scene_lighting_building(&self) -> bool {
        let rays_pending = self.graphics.ray_traced()
            && self.ray.as_ref().is_some_and(|r| r.pending);
        rays_pending || (!self.graphics.ray_traced()
            && self.graphics.reflections == crate::graphics::Reflections::Dynamic && self.env_cube.building())
    }

    /// Текстура купола неба (облака или звёзды), повторяющаяся по краям.
    fn sky_view(&self, path: &std::path::Path) -> Option<wgpu::TextureView> {
        let (tex, _) = self.weather_texture(path).map_err(|e| eprintln!("небо {}: {e:#}", path.display())).ok()?;
        Some(upload_texture(&self.device, &self.queue, &tex))
    }

    /// Облака (`ChangeCloudsTexture`) и высота купола погоды (`m_weatherSkyDomeFactor`). `fade` — плавная смена
    /// времени суток: прежние облака остаются и смешиваются с новыми по доле `Look::fade`.
    pub fn set_clouds(&mut self, path: Option<&Path>, profile: CloudProfile, dome_height: f32, fade: bool) {
        let profiles = (profile, if fade { self.cloud_profiles.0 } else { profile });
        let changed = profiles != self.cloud_profiles;
        self.cloud_profiles = profiles;
        let random = self.cloud_placement == Some(CloudPlacement::Random);
        if random && changed {
            self.set_random_cloud_maps();
            self.vclouds.restart();
            self.rebuild_globals_bind();
        }
        let Some(path) = path else { return };
        let (tex, pre) = match self.weather_texture(path) {
            Ok(found) => found,
            Err(e) => return eprintln!("небо {}: {e:#}", path.display()),
        };
        let view = upload_texture(&self.device, &self.queue, &tex);
        // Тени от облаков (и объёмные облака) — по тем же облакам и с той же плавной сменой; разбор — готовый заранее.
        if !random {
            let Some((map, sky)) = cloud_map(&self.device, &self.queue, &mut self.cloud_cache, path, Some(&tex), pre.as_deref(), self.cloud_placement.is_some()) else { return };
            let prev_map = if fade { self.cloud_maps.0.clone() } else { map.clone() };
            self.cloud_maps = (map, prev_map);
            self.cloud_skies = (sky, if fade { self.cloud_skies.0 } else { sky });
            self.vclouds.restart();
            self.rebuild_globals_bind();
        }
        self.cloud_paths = (Some(path.to_path_buf()), if fade { self.cloud_paths.0.clone() } else { Some(path.to_path_buf()) });
        let prev = self.clouds_view.clone().filter(|_| fade).unwrap_or_else(|| view.clone());
        self.clouds_view = Some(view);
        self.clouds_prev_view = Some(prev);
        self.make_sky_dome(dome_height);
    }

    fn sky_dome_bind(&self) -> wgpu::BindGroup {
        let white = &self.textures.white;
        let (view, prev) = if self.cloud_placement == Some(CloudPlacement::Random) {
            (white, white)
        } else {
            let view = self.clouds_view.as_ref().unwrap_or(white);
            (view, self.clouds_prev_view.as_ref().unwrap_or(view))
        };
        sky_bind_group(&self.device, &self.sky_layout, view, prev, self.vclouds.view(), self.froxel.sky_air_view())
    }

    fn make_sky_dome(&mut self, dome_height: f32) {
        self.globals.clouds[2] = dome_height;
        let bind = self.sky_dome_bind();
        let (vertices, indices) = sky_dome_mesh(self.sky_width, dome_height);
        self.sky = Some((bind, vertex_buffer(&self.device, &vertices), index_buffer(&self.device, &indices), indices.len() as u32));
    }

    /// Высота купола неба (№330): в смене погоды идёт долей — сетка купола заново, когда сдвиг заметен (0,2%).
    fn set_dome(&mut self, height: f32) {
        let now = self.globals.clouds[2];
        if !(height > 0.0) || (height - now).abs() <= now.abs() * 0.002 {
            return;
        }
        self.globals.clouds[2] = height;
        if let Some(sky) = self.sky.as_mut() {
            let (vertices, indices) = sky_dome_mesh(self.sky_width, height);
            (sky.1, sky.2, sky.3) = (vertex_buffer(&self.device, &vertices), index_buffer(&self.device, &indices), indices.len() as u32);
        }
    }

    /// Текстуры погод карты — читать и разбирать заранее, в потоке чтения (№330, `weathertex.rs`): `(путь, небо ли)`.
    pub fn prepare_weather(&mut self, files: Vec<(std::path::PathBuf, bool)>) {
        self.weather_tex.prepare(files);
    }

    /// Текстура погоды: готовая заранее ([`Renderer::prepare_weather`]) или с диска.
    fn weather_texture(&self, path: &std::path::Path) -> anyhow::Result<(std::sync::Arc<dds::Texture>, Option<std::sync::Arc<weathertex::Prepared>>)> {
        match self.weather_tex.get(path) {
            Some(p) => Ok((p.tex.clone(), Some(p))),
            None => Ok((std::sync::Arc::new(dds::load(path)?), None)),
        }
    }

    /// Звёзды (`starsTexture`): те же — не перечитываются (смена погоды просит их заново, №330).
    pub fn set_stars(&mut self, path: &std::path::Path) {
        if self.stars_path.as_deref() == Some(path) && self.stars.is_some() {
            return;
        }
        let Some(view) = self.sky_view(path) else { return };
        self.stars_path = Some(path.to_path_buf());
        self.stars = Some(sky_bind_group(&self.device, &self.sky_layout, &view, &view, self.vclouds.view(), self.froxel.sky_air_view()));
        self.stars_view = Some(view);
    }

    /// Привязки купола и звёзд заново — сменился кадр объёмных облаков.
    fn rebind_sky(&mut self) {
        if self.sky.is_some() {
            let bind = self.sky_dome_bind();
            if let Some(sky) = self.sky.as_mut() {
                sky.0 = bind;
            }
        }
        if let Some(view) = &self.stars_view {
            self.stars = Some(sky_bind_group(&self.device, &self.sky_layout, view, view, self.vclouds.view(), self.froxel.sky_air_view()));
        }
    }

    /// Сменился режим объёмных облаков: обновить карты покрытия и теней (привязки 11–12 группы 0).
    fn set_vol_clouds(&mut self, placement: Option<CloudPlacement>) {
        self.cloud_placement = placement;
        if placement == Some(CloudPlacement::Random) {
            self.set_random_cloud_maps();
            if self.sky.is_none() {
                self.make_sky_dome(self.globals.clouds[2]);
            }
        } else {
            self.set_weather_cloud_maps(placement.is_some());
            if self.clouds_view.is_none() {
                self.sky = None;
            }
        }
        self.vclouds.invalidate();
        self.rebuild_globals_bind();
        self.rebind_sky();
    }

    fn set_random_cloud_maps(&mut self) {
        let mut map = |profile| self.random_cloud_cache.entry(profile).or_insert_with(|| {
            let (texture, sky) = vclouds::random_map(profile);
            (upload_texture(&self.device, &self.queue, &texture), sky)
        }).clone();
        let (cur, prev) = (map(self.cloud_profiles.0), map(self.cloud_profiles.1));
        self.cloud_maps = (cur.0, prev.0);
        self.cloud_skies = (cur.1, prev.1);
    }

    fn set_weather_cloud_maps(&mut self, volumetric: bool) {
        let (cur, prev) = self.cloud_paths.clone();
        let mut map = |p: Option<std::path::PathBuf>| {
            let path = p?;
            let pre = self.weather_tex.get(&path);
            cloud_map(&self.device, &self.queue, &mut self.cloud_cache, &path, pre.as_ref().map(|p| p.tex.as_ref()), pre.as_deref(), volumetric)
        };
        let cur = map(cur).unwrap_or_else(|| (self.textures.white.clone(), vclouds::Sky::NONE));
        let prev = map(prev).unwrap_or_else(|| cur.clone());
        self.cloud_maps = (cur.0, prev.0);
        self.cloud_skies = (cur.1, prev.1);
    }

    /// Завести подвижную модель; возвращает её номер для `set_dynamic`.
    pub fn add_dynamic(&mut self, game: &Game, model_id: &str) -> Option<usize> {
        self.add_dynamic_skin(game, model_id, 0)
    }

    /// То же с выбором скина модели (у машин скин 8 — обгоревший остов). Пока ей не задано место
    /// (`set_dynamic`), она не рисуется. Модель с диска читается один раз; освобождённая подвижная
    /// той же модели отдаётся снова.
    pub fn add_dynamic_skin(&mut self, game: &Game, model_id: &str, skin: usize) -> Option<usize> {
        self.add_dynamic_look(game, model_id, skin, 0)
    }

    /// То же со скином и конфигурацией мешей (люди: голова, одежда — `cfg` объекта).
    pub fn add_dynamic_look(&mut self, game: &Game, model_id: &str, skin: usize, cfg: usize) -> Option<usize> {
        let key = (model_id.to_ascii_lowercase(), skin, cfg);
        // №510: remove_placement возвращает в пул и модели из статики, миновавшие кэш.
        // Подготовить материалы до выдачи узла, чтобы при ошибке он остался в пуле.
        self.cached(game, &key)?;
        if let Some(handle) = self.dynamic_free.get_mut(&key).and_then(Vec::pop) {
            // Логотип прежнего хозяина — назад к логотипу по умолчанию.
            if self.dynamic_logo.remove(&handle).is_some() {
                self.dynamic[handle].materials = self.dynamic_cache[&key].1.clone();
            }
            // Новый узел — заново с `STAND1` (`SetNodeAnimAction(0, true)`).
            if let Some(a) = self.dynamic[handle].anim.as_mut() {
                a.info.set_action(&a.model, &a.clips, crate::anim::STAND1);
                a.manual = false;
            }
            return Some(handle);
        }
        let (mut meshes, materials, radius, model) = self.dynamic_cache[&key].clone();
        // Анимированной модели — свои буферы вершин двигающихся мешей и правки `SetNextForAnimation` модели.
        let edits = self.anim_next.get(&key.0).cloned().unwrap_or_default();
        let anim = Animated::new(model.clone(), &meshes).map(|mut a| {
            for (action, next) in edits {
                a.clips.set_next(action, next);
            }
            for &i in &a.meshes {
                if let Some(m) = model.meshes.get(meshes[i].source) {
                    meshes[i].vertices = vertex_buffer(&self.device, &m.vertices);
                }
            }
            Box::new(a)
        });
        let (instances, instance_offset) = self.add_dynamic_instance(Mat4::IDENTITY);
        let chunks = vec![Chunk { range: 0..1, center: Vec3::ZERO, radius }];
        // Габариты видимого — след на воде (`ripples.rs`).
        let bounds = model.visible_bounds().map_or([Vec3::from(model.bbox_min), Vec3::from(model.bbox_max)], |(a, b)| [Vec3::from(a), Vec3::from(b)]);
        self.dynamic.push(ModelGpu { meshes, shadow_meshes: None, materials, instances, instance_offset, instance_count: 0, casts_shadow: true, thin_shadow: false, chunks, anim, cpu: Vec::new(), radius, bounds });
        self.dynamic_keys.push((key, radius));
        self.dynamic_world.push(Mat4::IDENTITY);
        self.dynamic_effects.push(Default::default());
        Some(self.dynamic.len() - 1)
    }

    /// Окна с моделями на ближайший кадр (`ModelWnd::OnPaint`): текстура окна в его размер на экране,
    /// модели — в общий кэш подвижных. Окна, которых нет в списке, забываются вместе с текстурой.
    pub fn set_model_views(&mut self, game: &Game, views: Vec<ModelView>) {
        let keep: std::collections::HashSet<&PathBuf> = views.iter().map(|v| &v.key).collect();
        let gone: Vec<PathBuf> = self.previews.keys().filter(|k| !keep.contains(k)).cloned().collect();
        for k in gone {
            self.previews.remove(&k);
            self.ui.gpu.remove(&k);
        }
        let (sw, sh) = self.ui.space;
        for v in views {
            let px = ((v.size.0 * self.size.0 as f32 / sw).ceil().max(1.0) as u32, (v.size.1 * self.size.1 as f32 / sh).ceil().max(1.0) as u32);
            if self.previews.get(&v.key).is_none_or(|p| p.size != px) {
                let resolve = self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("model wnd"),
                    size: wgpu::Extent3d { width: px.0, height: px.1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: SCENE_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                let resolve = resolve.create_view(&Default::default());
                self.ui.gpu.insert(v.key.clone(), self.ui.bind_view(&self.device, &resolve));
                let globals = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("model wnd globals"),
                    size: std::mem::size_of::<Globals>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let preview = Preview {
                    size: px,
                    color: (self.samples > 1).then(|| attachment(&self.device, SCENE_FORMAT, px.0, px.1, self.samples)),
                    depth: attachment(&self.device, DEPTH_FORMAT, px.0, px.1, self.samples),
                    resolve,
                    globals,
                    #[cfg(windows)]
                    game_globals: self.globals,
                    bind: None,
                    items: Vec::new(),
                    own: HashMap::new(),
                    decal_vertices: None,
                    decal_draws: Vec::new(),
                };
                self.previews.insert(v.key.clone(), preview);
            }
            let mut items = Vec::new();
            let (mut decal_vertices, mut decal_draws) = (Vec::new(), Vec::new());
            let mut own = self.previews.get_mut(&v.key).map(|p| std::mem::take(&mut p.own)).unwrap_or_default();
            let mut keep_own = HashMap::new();
            for (n, it) in v.items.iter().enumerate() {
                let key = (it.model.to_ascii_lowercase(), it.skin, it.cfg);
                if !self.model_ready(game, &key) || self.cached(game, &key).is_none() {
                    continue;
                }
                let buffer = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::cast_slice(&[it.matrix.to_cols_array()]),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                // Анимированная: свои буферы двигающихся мешей, вершины — в позе окна. Мятая (часть машины игрока):
                // свои буферы всех мешей под её вмятинами — заводятся заново, когда вмятины сменились.
                let dents = it.dents.as_deref();
                let meshes = (it.bones.is_some() || dents.is_some()).then(|| {
                    let (shared, _, _, model) = &self.dynamic_cache[&key];
                    let moving = if it.bones.is_some() { crate::anim::animated_meshes(model) } else { Default::default() };
                    let mine = match own.remove(&(n, key.clone())) {
                        Some((m, t)) if t == it.dents => m,
                        _ => {
                            let mut m = shared.clone();
                            for g in m.iter_mut().filter(|g| dents.is_some() || moving.contains(&g.source)) {
                                if let Some(src) = model.meshes.get(g.source) {
                                    let mut v = src.vertices.clone();
                                    if let Some(d) = dents {
                                        d.deform(&mut v);
                                    }
                                    g.vertices = vertex_buffer(&self.device, &v);
                                    #[cfg(windows)]
                                    if g.tangents.is_some() {
                                        g.tangents = Some(vertex_buffer(&self.device, &game_material::tangents(&v, &src.indices)));
                                    }
                                }
                            }
                            m
                        }
                    };
                    if let Some(bones) = it.bones.as_ref() {
                        // Смятые в покое, как у подвижной в мире (`Animated::dented`).
                        let dented = dents.map(|d| dent_animated(model, mine.iter().map(|g| g.source).filter(|s| moving.contains(s)), d)).unwrap_or_default();
                        for g in mine.iter().filter(|g| moving.contains(&g.source)) {
                            if let Some(v) = crate::anim::deform(model, g.source, bones, dented.get(&g.source)) {
                                g.write_vertices(&self.queue, &v, &model.meshes[g.source]);
                            }
                        }
                    }
                    keep_own.insert((n, key.clone()), (mine.clone(), it.dents.clone()));
                    mine
                });
                let logo = it.belong
                    .filter(|_| self.dynamic_cache[&key].0.iter().any(|m| self.dynamic_cache[&key].3.meshes[m.source].logo))
                    .map(|belong| self.belong_logos.get(&belong).copied().unwrap_or(0))
                    .filter(|&logo| self.logo_material(game, logo).is_some());
                items.push(PreviewItem { key, instances: buffer, own: meshes, logo,
                    #[cfg(windows)]
                    world: it.matrix,
                });
                // Декали части — за её матрицей в окне (`DecalsList::Render` узла-ребёнка части).
                for (texture, tris) in it.decals.iter().flat_map(|d| d.iter()) {
                    if tris.is_empty() {
                        continue;
                    }
                    let texture = texture.as_ref().map_or(usize::MAX, |p| self.particle_pass.load(&self.device, &self.queue, p));
                    decal_draws.push((texture, decal_vertices.len() as u32, tris.len() as u32));
                    decal_vertices.extend(tris.iter().map(|(p, uv)| crate::particles::Vertex { pos: it.matrix.transform_point3(*p).to_array(), color: 0xFFFF_FFFF, uv: uv.to_array(), shader: crate::particles::DECAL_SHADER, glow_depth: 0.0 }));
                }
            }
            drop(own);
            if !decal_vertices.is_empty() {
                let bytes: &[u8] = bytemuck::cast_slice(&decal_vertices);
                let need = bytes.len() as u64;
                let p = self.previews.get_mut(&v.key).expect("окно с моделью заведено выше");
                if p.decal_vertices.as_ref().is_none_or(|b| b.1 < need) {
                    let size = need.next_power_of_two().max(4096);
                    p.decal_vertices = Some((self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("model wnd decals"), size, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }), size));
                }
                self.queue.write_buffer(&p.decal_vertices.as_ref().expect("заведён выше").0, 0, bytes);
            }
            // `SetTargetTextureLens`: 45° по длинной стороне текстуры, ближняя и дальняя плоскости 1 и 1000,
            // Камера в начале координат смотрит вдоль +Z. Тумана и теней нет, альфа — 1 (`weather.w`).
            let aspect = px.0 as f32 / px.1 as f32;
            let half = 0.785_398_2f32 * 0.5;
            let fov_y = if px.0 >= px.1 { 2.0 * (half.tan() / aspect).atan() } else { half * 2.0 };
            let mut g = self.globals;
            g.blend[3] = 0.0;
            g.fog_opts[0] = g.fog_opts[0].min(1.0);
            let projection = Mat4::perspective_lh(fov_y, aspect, 1.0, 1000.0);
            g.view_proj = projection.to_cols_array_2d();
            g.clip_origin = projection.w_axis.into();
            g.camera = [0.0, 0.0, 0.0, 1.0];
            g.forward = [0.0, 0.0, 1.0, 0.0];
            let light = preview_light::current();
            g.sun = Vec3::from_array(light.key_dir).normalize().extend(0.0).into();
            g.ambient = Vec3::from_array(light.ambient).extend(1.0).into();
            g.diffuse = Vec3::from_array(light.diffuse).extend(1.0).into();
            g.specular = Vec3::from_array(light.specular).extend(1.0).into();
            g.preview_rim = Vec3::from_array(light.rim).extend(0.0).into();
            g.trace[3] = self.graphics.high_materials as u8 as f32;
            g.params[2] = 1.0e6;
            g.params[3] = 2.0e6;
            g.fog[3] = 0.0;
            g.update_fog_layers();
            g.weather = [0.0, 0.0, 0.0, 1.0];
            // №516: в окне нет SSR. Вместо истории кадра привязываем саму подложку UI.
            // Пока она загружается, остаётся куб материала. prev_camera.rgb свободен при выключенном SSR.
            let background = v.environment.as_ref().and_then(|env| {
                let (path, kind, tint) = match env {
                    PreviewBackground::TruckPanel(path) => (path, 1.0, 0xFFFF_FFFF),
                    PreviewBackground::Room(path) => (path, 2.0, light.backdrop(0xFFFF_FFFF)),
                };
                let view = self.ui.background_view(&self.device, &self.queue, path)?;
                g.preview_rim[3] = kind;
                g.prev_camera[..3].copy_from_slice(&[16, 8, 0].map(|shift| ((tint >> shift) & 255) as f32 / 255.0));
                Some(view)
            });
            g.options[2] = 0.0;
            g.prev_camera[3] = 0.0;
            g.ao[0] = 0.0;
            let [l6, l7, l8, l9] = self.lights.entries();
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("model wnd globals"),
                layout: &self.globals_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.previews[&v.key].globals.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.lightmap_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.clamp_sampler) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.shadow_array) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.shadow_sampler) },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(background.unwrap_or(&self.ssr.history)) },
                    l6,
                    l7,
                    l8,
                    l9,
                    wgpu::BindGroupEntry { binding: 10, resource: wgpu::BindingResource::TextureView(&self.lightmap_view) },
                    wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(&self.cloud_maps.0) },
                    wgpu::BindGroupEntry { binding: 12, resource: wgpu::BindingResource::TextureView(&self.cloud_maps.1) },
                    wgpu::BindGroupEntry { binding: 13, resource: wgpu::BindingResource::Sampler(&self.clamp_sampler) },
                    wgpu::BindGroupEntry { binding: 14, resource: wgpu::BindingResource::TextureView(&self.env_cube.dummy) },
                    wgpu::BindGroupEntry { binding: 22, resource: wgpu::BindingResource::TextureView(&self.env_cube.dummy) },
                    // Сетка воздуха (№210): окно её не читает (`fog_opts.x` ≤ 1 выше), но место в группе обязано быть —
                    // без него wgpu падал при первом показе модели в окне (№214).
                    wgpu::BindGroupEntry { binding: 20, resource: wgpu::BindingResource::TextureView(self.froxel.view()) },
                    wgpu::BindGroupEntry { binding: 21, resource: wgpu::BindingResource::TextureView(self.terrain_shadow.view()) },
                    // Затенение окружения (№307): окно его не читает (`ao.x` = 0 выше), место в группе обязано быть.
                    wgpu::BindGroupEntry { binding: 23, resource: wgpu::BindingResource::TextureView(&self.ao.view) },
                    // Низины луж (№319): окно их не читает (погоды нет), место в группе обязано быть.
                    wgpu::BindGroupEntry { binding: 24, resource: wgpu::BindingResource::TextureView(&self.puddle_basins) },
                    wgpu::BindGroupEntry { binding: 27, resource: self.vehicle_sky_buffer.as_entire_binding() },
                ]
                .into_iter()
                .chain(self.ray.iter().flat_map(|r| r.entries()))
                .collect::<Vec<_>>(),
            });
            let p = self.previews.get_mut(&v.key).expect("окно с моделью заведено выше");
            self.queue.write_buffer(&p.globals, 0, bytemuck::bytes_of(&g));
            p.bind = Some(bind);
            p.items = items;
            p.own = keep_own;
            p.decal_draws = decal_draws;
            #[cfg(windows)]
            { p.game_globals = g; }
        }
    }

    /// Нарисовать окна с моделями в их текстуры (`RenderToTexStart` … `RenderToTexFinish`).
    fn draw_previews(&self, encoder: &mut wgpu::CommandEncoder) {
        for p in self.previews.values() {
            let Some(bind) = &p.bind else { continue };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("model wnd"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: p.color.as_ref().unwrap_or(&p.resolve),
                    resolve_target: p.color.as_ref().map(|_| &p.resolve),
                    // `ClearViewport(M3DCLEAR_CZ, 0)`: прозрачный чёрный.
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &p.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, bind, &[]);
            for two_sided in [false, true] {
                pass.set_pipeline(if two_sided { &self.model_pipeline_two_sided } else { &self.model_pipeline });
                for item in &p.items {
                    let Some((shared, materials, _, model)) = self.dynamic_cache.get(&item.key) else { continue };
                    let meshes = item.own.as_ref().unwrap_or(shared);
                    let logo = item.logo.and_then(|index| self.logo_materials.get(&index));
                    pass.set_vertex_buffer(1, item.instances.slice(..));
                    for mesh in meshes {
                        let material = if model.meshes[mesh.source].logo {
                            logo.unwrap_or(&materials[mesh.material])
                        } else {
                            &materials[mesh.material]
                        };
                        if material.two_sided != two_sided {
                            continue;
                        }
                        #[cfg(windows)]
                        if let Some(game) = material.game.as_ref().filter(|game| game.ready(mesh)) {
                            if game.draw(&mut pass, &self.device, SCENE_FORMAT, self.samples, mesh, std::iter::once(item.world), &p.game_globals) {
                                pass.set_pipeline(if two_sided { &self.model_pipeline_two_sided } else { &self.model_pipeline });
                                pass.set_bind_group(0, bind, &[]);
                                pass.set_vertex_buffer(1, item.instances.slice(..));
                                continue;
                            }
                        }
                        pass.set_bind_group(1, &material.bind_group.group, &[]);
                        pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                        pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint16);
                        pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                    }
                }
            }
            if let Some((vertices, _)) = &p.decal_vertices {
                self.particle_pass.draw_decals(&mut pass, vertices, &p.decal_draws);
            }
        }
    }

    /// Окно с моделью при фоновой загрузке (`loader`): модель и текстуры её скина сперва читаются в потоках, а окно
    /// до тех пор рисуется без неё — иначе первое открытие бара читало модели людей и их текстуры в кадре.
    fn model_ready(&self, game: &Game, key: &ModelKey) -> bool {
        if self.dynamic_cache.contains_key(key) || !loader::is_async() {
            return true;
        }
        let Some(file) = game.model_file(&key.0) else { return true };
        if !loader::prefetch_model(&file) {
            return false;
        }
        let paths = loader::with_model(&file, |m| {
            let skin = if key.1 == SKIN_WRECK { game.wreck_skin(&key.0, m.skins.len()) } else { key.1 };
            let skin = m.skins.get(skin.min(m.skins.len().saturating_sub(1)));
            skin.map(|s| s.iter().flat_map(|mat| mat.textures.iter().map(|t| game.texture_path(&m.dir, &t.file))).collect::<Vec<_>>()).unwrap_or_default()
        });
        // Не прочиталась — пусть `cached` попробует сам (и промолчит, как раньше).
        let Some(paths) = paths else { return true };
        let mut ready = true;
        for p in paths {
            let key = TextureCache::key(&p);
            if !self.textures.map.contains_key(&key) && !self.textures.cubes.contains_key(&key) {
                ready &= loader::prefetch_texture(&key);
            }
        }
        ready
    }

    /// Модель и скин — в кэш подвижных (с диска читается один раз).
    fn cached(&mut self, game: &Game, key: &ModelKey) -> Option<()> {
        let (model_id, skin, cfg) = (key.0.as_str(), key.1, key.2);
        if !self.dynamic_cache.contains_key(key) {
            if !self.dynamic_parts.contains_key(model_id) {
                let file = game.model_file(model_id)?;
                let mut model = match loader::take_model(&file) {
                    Some(m) => m.ok()?,
                    None => gam::Model::load(&file).ok()?,
                };
                submarine_clip_speed(game, model_id, &mut model);
                let parts = DynamicParts { model: std::sync::Arc::new(model), skins: HashMap::new(), buffers: Vec::new() };
                self.dynamic_parts.insert(model_id.to_string(), parts);
            }
            let parts = self.dynamic_parts.get_mut(model_id)?;
            let model = parts.model.clone();
            let skin = if skin == SKIN_WRECK { game.wreck_skin(model_id, model.skins.len()) } else { skin };
            let mut factory = MaterialFactory {
                grass: &self.grass_press,
                device: &self.device,
                queue: &self.queue,
                game,
                layout: &self.material_layout,
                repeat: &self.repeat_sampler,
                clamp: &self.clamp_sampler,
                textures: &mut self.textures,
                logos: self.logos.as_deref(),
            };
            if !parts.skins.contains_key(&skin) {
                let built = factory.skin_materials(&model, skin, Shading::Lit, &mut self.stats)?;
                parts.skins.insert(skin, built);
            }
            let (materials, logo) = parts.skins[&skin].clone();
            let meshes = factory.cfg_meshes(&model, cfg, &materials, logo, &mut parts.buffers);
            let radius = model_radius(&model);
            self.dynamic_cache.insert(key.clone(), (meshes, materials, radius, model));
        }
        Some(())
    }

    /// Действие подвижной (`PhysicBody::SetNodeAction`): без `restart` уже играющее (и не вставшее на последнем
    /// кадре) не начинается заново. Нет такой анимации у модели — анимация не меняется. Скин действия
    /// (`<action skin>`: у остовов `DEATH1`, `DEATH2`) ставится всегда (`AnimatedModelsServer::SetItemProperty(8708)`).
    pub fn set_dynamic_action(&mut self, game: &Game, handle: usize, action: usize, restart: bool) {
        let model = self.dynamic_keys.get(handle).map(|k| k.0 .0.clone()).unwrap_or_default();
        let (skin, _) = game.action_look(&model, action);
        if skin >= 0 {
            // Скин гибели (`DEATH1`, `DEATH2`) — остов, то есть последний скин модели.
            let death = matches!(action, crate::anim::DEATH1 | crate::anim::DEATH2);
            self.set_dynamic_skin(game, handle, if death { SKIN_WRECK } else { skin as usize });
        }
        if let Some(a) = self.dynamic.get(handle).and_then(|m| m.anim.as_ref()) {
            if !restart && !a.info.stuck() && a.info.current().is_some_and(|c| a.clips.remap.get(action) == Some(&(c as i32))) {
                return;
            }
        }
        // `PROP_SRV_NODE_ACTION` (8708): эффекты точек действия, потом анимация (8709).
        if let Some(e) = self.dynamic_effects.get_mut(handle) {
            e.actions = vec![action];
        }
        let new = self.effects_lib.action_effects(&model, action);
        self.adjust_effects(game, handle, new);
        let Some(a) = self.dynamic.get_mut(handle).and_then(|m| m.anim.as_mut()) else { return };
        a.info.set_action(&a.model, &a.clips, action);
    }

    /// Список действий эффектов подвижной (`PhysicBody::SetEffectActions` → 8710): эффекты всех действий списка, потом
    /// скин каждого действия по очереди — последний, что его задаёт, остаётся. Так кабина и кузов держат действие езды
    /// (`STAND1`, `MOVE1`, `MOVE2`: выхлоп) вместе с фарами (`RESERVED1` — выключены, `RESERVED2` — включены).
    pub fn set_dynamic_effect_actions(&mut self, game: &Game, handle: usize, actions: &[usize]) {
        let model = self.dynamic_keys.get(handle).map(|k| k.0 .0.clone()).unwrap_or_default();
        if let Some(e) = self.dynamic_effects.get_mut(handle) {
            e.actions = actions.to_vec();
        }
        let mut new: Vec<crate::effects::LpEffect> = actions.iter().flat_map(|&a| self.effects_lib.action_effects(&model, a)).collect();
        new.sort_by(|a, b| (&a.lp, &a.effect).cmp(&(&b.lp, &b.effect)));
        self.adjust_effects(game, handle, new);
        for &a in actions {
            let (skin, _) = game.action_look(&model, a);
            if skin >= 0 {
                self.set_dynamic_skin(game, handle, skin as usize);
            }
        }
    }

    /// `SetNextForAnimation` подвижной (`PhysicBody::SetNextForAnimation`). Оригинал меняет `m_nextAnimation`
    /// самой модели в сервере моделей (`m_srvId` узла общий у всех узлов модели), поэтому правка ложится на все
    /// подвижные этой модели — и на те, что заведут потом.
    pub fn set_dynamic_next(&mut self, handle: usize, action: usize, next: Option<usize>) {
        let Some(model) = self.dynamic_keys.get(handle).map(|k| k.0 .0.clone()) else { return };
        let edits = self.anim_next.entry(model.clone()).or_default();
        edits.retain(|e| e.0 != action);
        edits.push((action, next));
        for (gpu, (key, _)) in self.dynamic.iter_mut().zip(&self.dynamic_keys) {
            if key.0 == model {
                if let Some(a) = gpu.anim.as_mut() {
                    a.clips.set_next(action, next);
                }
            }
        }
    }

    /// `SetNextForAnimation` расстановки, уже вынутой в подвижную (`set_placement_action`); ещё в статике — ничего.
    pub fn set_placement_next(&mut self, placement: usize, action: usize, next: Option<usize>) {
        if let Some(&handle) = self.placement_dynamic.get(&placement) {
            self.set_dynamic_next(handle, action, next);
        }
    }

    /// Только анимация подвижной (`SetNodeAnimAction`, 8709): эффекты не трогаются.
    pub fn set_dynamic_anim_action(&mut self, handle: usize, action: usize, restart: bool) {
        let Some(a) = self.dynamic.get_mut(handle).and_then(|m| m.anim.as_mut()) else { return };
        if !restart && !a.info.stuck() && a.info.current().is_some_and(|c| a.clips.remap.get(action) == Some(&(c as i32))) {
            return;
        }
        a.info.set_action(&a.model, &a.clips, action);
    }

    /// `ModelEffectList::adjustModelEffects` подвижной: эффекты рождаются на точках модели (`GetBoneMatrix(lp)`).
    fn adjust_effects(&mut self, game: &Game, handle: usize, mut new: Vec<crate::effects::LpEffect>) {
        let gam = self.dynamic_gam(handle);
        let Some(effects) = self.dynamic_effects.get_mut(handle) else { return };
        // Эффекты подавленных точек не рождаются (`adjustModelEffects` с `suppressedLPs`).
        if let Some(s) = effects.suppressed.as_ref() {
            new.retain(|e| !s.contains(&e.lp.to_ascii_uppercase()));
        }
        if new.is_empty() && effects.current.is_empty() {
            return;
        }
        let world = self.dynamic_world[handle];
        let at = |lp: &str| world.transform_point3(gam.as_ref().and_then(|g| g.load_point(lp)).map_or(Vec3::ZERO, |m| m.w_axis.truncate()));
        let mut events = Vec::new();
        effects.adjust(new, &mut self.next_effect, at, &mut events);
        let lps: HashMap<u64, (String, String)> = effects.current.iter().map(|(e, k)| (*k, (e.lp.clone(), e.effect.clone()))).collect();
        // Частицы узла эффекта: он ребёнок модели и стоит на её точке.
        for ev in &events {
            match ev {
                crate::effects::Event::Start { key, .. } => {
                    if let Some((lp, effect)) = lps.get(key) {
                        let ids = self.effects_lib.prefab(effect).map(|p| p.particle_ids(*key as u32).to_vec()).unwrap_or_default();
                        let m = self.lp_matrix(handle, lp);
                        if let Some(k) = self.particles.spawn(game, Some(*key), &ids, m, false) {
                            self.particles.attach(k, handle, world.inverse() * m);
                            if lights::is_headlight_lp(lp) {
                                let cfg = self.dynamic_keys[handle].0.2;
                                if let Some(offset) = gam.as_ref().and_then(|g| lights::headlight_glow_offset(g, cfg, lp)) {
                                    self.particles.place_glow_on_lens(k, offset);
                                }
                            }
                        }
                    }
                }
                crate::effects::Event::Restart { key } => self.particles.restart(*key),
                crate::effects::Event::Stop { key, immediate } => self.particles.stop(*key, *immediate),
                crate::effects::Event::Move { .. } | crate::effects::Event::Attach { .. } | crate::effects::Event::Parent { .. } | crate::effects::Event::Volume { .. } => {}
            }
        }
        if self.collect_effects {
            self.effect_events.extend(events.iter().cloned());
            for ev in &events {
                if let crate::effects::Event::Start { key, .. } = ev {
                    if let Some((lp, _)) = lps.get(key) {
                        self.effect_events.push(crate::effects::Event::Attach { key: *key, owner: handle, local: world.inverse() * self.lp_matrix(handle, lp) });
                    }
                }
            }
        }
    }

    /// Модель подвижной — для точек её эффектов. Узел турели, вынутый из статики (`set_placement_action`), в кэше
    /// подвижных не лежит: его модель — у анимации. Без неё точки не находились, и вспышка и гильзы дота вставали в
    /// начало модели (issue #38).
    pub fn dynamic_gam(&self, handle: usize) -> Option<std::sync::Arc<gam::Model>> {
        let cached = self.dynamic_keys.get(handle).and_then(|(k, _)| self.dynamic_cache.get(k)).map(|c| c.3.clone());
        cached.or_else(|| self.dynamic.get(handle)?.anim.as_ref().map(|a| a.model.clone()))
    }

    /// Матрица точки `lp` подвижной модели в мире (`GetBoneMatrix(lp)` под матрицей модели).
    fn lp_matrix(&self, handle: usize, lp: &str) -> Mat4 {
        self.dynamic_world[handle] * self.dented_lp(handle, self.dynamic_gam(handle).and_then(|g| g.load_point(lp)))
    }

    /// Точка модели подвижной с вмятинами: эффекты на мятом месте едут с ним (фары, выхлоп).
    fn dented_lp(&self, handle: usize, lp: Option<Mat4>) -> Mat4 {
        let m = lp.unwrap_or(Mat4::IDENTITY);
        match self.dynamic_dents.get(&handle) {
            Some(d) => Mat4::from_translation(d.offset(m.w_axis.truncate())) * m,
            None => m,
        }
    }

    /// Вмятины подвижной (`deform.rs`): меши заново под ними; пустой список — назад к общим вершинам модели.
    pub fn set_dynamic_dents(&mut self, handle: usize, dents: &crate::deform::Dents) {
        if dents.is_empty() {
            if self.dynamic_dents.remove(&handle).is_none() {
                return;
            }
        } else {
            self.dynamic_dents.insert(handle, dents.clone());
        }
        self.apply_dents(handle);
    }

    /// Вершины мешей подвижной под её вмятинами: у неподвижных мешей — каждый раз новый свой буфер, двигающиеся
    /// пересчитывает анимация с теми же вмятинами. Без вмятин — общие буферы модели. Писать в нынешний буфер меша
    /// нельзя: после смены скина он — общий буфер прежнего ключа кэша (не равен общему нынешнего), и вмятины одной
    /// машины ложились на все машины той же модели, затирая их собственные (issue #73).
    fn apply_dents(&mut self, handle: usize) {
        let Some((key, _)) = self.dynamic_keys.get(handle) else { return };
        let Some((shared, _, _, model)) = self.dynamic_cache.get(key) else { return };
        let dents = self.dynamic_dents.get(&handle);
        let d = &mut self.dynamic[handle];
        let animated: Vec<usize> = d.anim.as_ref().map(|a| a.meshes.clone()).unwrap_or_default();
        if let Some(a) = d.anim.as_mut() {
            a.dented = match dents {
                Some(dents) => dent_animated(model, a.meshes.iter().filter_map(|&i| d.meshes.get(i).map(|m| m.source)), dents),
                None => HashMap::new(),
            };
            a.uploaded.clear();
            a.posed.clear();
            a.upload(&self.queue, &d.meshes);
        }
        for (i, mesh) in d.meshes.iter_mut().enumerate() {
            if animated.contains(&i) {
                continue;
            }
            let Some(base) = shared.get(i) else { continue };
            match (dents, model.meshes.get(mesh.source)) {
                (Some(dents), Some(m)) => {
                    let mut v = m.vertices.clone();
                    dents.deform(&mut v);
                    mesh.vertices = vertex_buffer(&self.device, &v);
                }
                _ => mesh.vertices = base.vertices.clone(),
            }
        }
    }

    /// Разовый эффект в мире (`PhysicBody::CreateEffectNode`, `CreateEffectTTLed`): частицы заготовки; без времени жизни
    /// узел уходит сам, когда опустеет.
    pub fn spawn_effect(&mut self, game: &Game, effect: &str, at: Mat4, ttl: Option<f32>) {
        // Снаряд ушёл в воду (`CollideShellAndWater`) — ямка в ряби улучшенной воды (`ripples.rs`); у пуль мельче.
        if effect.contains("WATERSPLASH") {
            let small = effect.contains("MACHINEGUN") || effect.contains("BULLET");
            self.water.ripples.splash(at.w_axis.truncate(), if small { 0.3 } else { 0.9 }, if small { 0.08 } else { 0.3 });
        }
        let Some(p) = self.effects_lib.prefab(effect) else { return };
        let ids = p.particle_ids(self.next_effect as u32).to_vec();
        self.next_effect += 1;
        if let Some(key) = self.particles.spawn(game, None, &ids, at, ttl.is_none()) {
            if let Some(t) = ttl {
                self.particles.set_ttl(key, t);
            }
        }
    }

    /// Эффект `effect` — ребёнок подвижной модели `handle` на месте `local` в её осях (`PhysicBody::CreateNode` +
    /// `AddChild`): частицы и источники звука едут с моделью. Номер узла — для `detach_effect`.
    pub fn attach_effect(&mut self, game: &Game, handle: usize, effect: &str, local: Mat4) -> Option<u64> {
        let world = *self.dynamic_world.get(handle)?;
        let key = self.next_effect;
        self.next_effect += 1;
        let ids = self.effects_lib.prefab(effect).map(|p| p.particle_ids(key as u32).to_vec()).unwrap_or_default();
        let m = world * local;
        if let Some(k) = self.particles.spawn(game, Some(key), &ids, m, false) {
            self.particles.attach(k, handle, local);
        }
        if self.collect_effects {
            self.effect_events.push(crate::effects::Event::Start { key, effect: effect.to_string(), at: m.w_axis.truncate() });
            self.effect_events.push(crate::effects::Event::Attach { key, owner: handle, local });
        }
        self.attached.entry(handle).or_default().push((key, local));
        Some(key)
    }

    /// Кадр не нарисован (окно свёрнуто или в фоне, поверхность не отдала кадр): записи в буферы, сделанные за кадр
    /// (`write_buffer`), копились бы в очереди до первой отправки — пустая отправка с опросом их отпускает.
    pub fn flush(&mut self) {
        self.queue.submit([]);
        let _ = self.device.poll(wgpu::Maintain::Poll);
    }

    /// Есть ли эффект с таким именем (`effects.xml`): узел `SgNodeObject` бывает не моделью, а эффектом.
    pub fn has_effect(&self, name: &str) -> bool {
        self.effects_lib.prefab(name).is_some()
    }

    /// Узел эффекта в мире, которым ведает бой (`CreateEffectNode` без самоудаления: брызги колеса): номер — для
    /// `move_node` и `free_node`.
    pub fn node_particles_free(&self, key: u64) -> bool { self.particles.node_is_free(key) }
    pub fn remove_world_particle(&mut self, index: usize) { self.particles.stop(crate::particles::WORLD_KEYS + index as u64, true); }

    pub fn dynamic_effect_keys(&self, handle: usize) -> Vec<u64> {
        self.dynamic_effects.get(handle).into_iter().flat_map(|e| e.current.iter().map(|(_, k)| *k))
            .chain(self.attached.get(&handle).into_iter().flat_map(|nodes| nodes.iter().map(|(k, _)| *k))).collect()
    }

    pub fn dynamic_children_free(&self, handle: usize) -> bool {
        self.dynamic_effect_keys(handle).into_iter().all(|key| self.node_particles_free(key))
    }

    /// Узел света создаётся независимо от ночного выключателя фонарей.
    pub fn start_script_node(&mut self, game: &Game, model: &str, at: Mat4) -> u64 {
        if let Some(desc) = self.lights.desc(model) {
            let key = self.next_effect;
            self.next_effect += 1;
            self.lights.world.insert(key, (at, vec![desc]));
            key
        } else { self.start_node(game, &model.to_ascii_uppercase(), at) }
    }

    pub fn start_node(&mut self, game: &Game, effect: &str, at: Mat4) -> u64 {
        let key = self.next_effect;
        self.next_effect += 1;
        let ids = self.effects_lib.prefab(effect).map(|p| p.particle_ids(key as u32).to_vec()).unwrap_or_default();
        self.particles.spawn(game, Some(key), &ids, at, false);
        if self.collect_effects {
            self.effect_events.push(crate::effects::Event::Start { key, effect: effect.to_string(), at: at.w_axis.truncate() });
        }
        // Источники света заготовки (`SgPointLightSourceNode`, `SgProjectorNode`) — с узлом.
        let lights = self.lights.prefab(&self.effects_lib, effect, key as u32);
        if !lights.is_empty() {
            self.lights.world.insert(key, (at, lights));
        }
        key
    }

    /// Пыль от езды (№257, `dust.rs`): узел из одних дымовых систем заготовки брызг грунта `effect`
    /// (`PS_*SPLASH_SMOKE`) — без комьев и звука заноса. Нечего показать — пустой узел.
    pub fn start_dust(&mut self, game: &Game, effect: &str, at: Mat4) -> u64 {
        let key = self.next_effect;
        self.next_effect += 1;
        let ids: Vec<_> = self
            .effects_lib
            .prefab(effect)
            .map(|p| p.particle_ids(key as u32).iter().filter(|node| node.id.ends_with("SPLASH_SMOKE")).cloned().collect())
            .unwrap_or_default();
        self.particles.spawn(game, Some(key), &ids, at, false);
        key
    }

    /// Фонарь `LightObj` (`SgNodeObj` с моделью `ModelFile`: свет `LS_*` или эффект `ET_*`). Горит, пока погода гасит
    /// тени (`set_lamps`, `ai::UpdateLights`: `SetSgNode` / `DeleteSgNode`). Номер — для `remove_lamp`.
    pub fn add_lamp(&mut self, game: &Game, model: &str, at: Mat4) -> u64 {
        let key = self.next_effect;
        self.next_effect += 1;
        self.lights.lamps.insert(key, lights::Lamp { model: model.trim().to_string(), at, node: None });
        if self.lights.lamps_on {
            self.light_lamp(game, key);
        }
        key
    }

    fn light_lamp(&mut self, game: &Game, key: u64) {
        let Some((model, at)) = self.lights.lamps.get(&key).filter(|l| l.node.is_none()).map(|l| (l.model.clone(), l.at)) else { return };
        // Модель узла — имя света сервера (`CreateServerControlledNode` с `0x800000`) или заготовка эффекта.
        let node = match self.lights.desc(&model) {
            Some(d) => {
                let n = self.next_effect;
                self.next_effect += 1;
                self.lights.world.insert(n, (at, vec![d]));
                n
            }
            None => self.start_node(game, &model, at),
        };
        if let Some(l) = self.lights.lamps.get_mut(&key) {
            l.node = Some(node);
        }
    }

    fn put_out_lamp(&mut self, key: u64) {
        if let Some(node) = self.lights.lamps.get_mut(&key).and_then(|l| l.node.take()) {
            self.remove_node(node);
        }
    }

    /// Фонарь убран (`BreakableObject::_StifleChildLights`: столб сорван или снесён; `Remove` скрипта).
    pub fn remove_lamp(&mut self, key: u64) {
        self.put_out_lamp(key);
        self.lights.lamps.remove(&key);
    }

    /// Фонари горят или нет (`ai::UpdateLights`): горят, когда погода не показывает теней — ночью и в ненастье, где у
    /// погоды `ShadowVisibility="0"`.
    pub fn set_lamps(&mut self, game: &Game, on: bool) {
        if self.lights.lamps_on == on {
            return;
        }
        self.lights.lamps_on = on;
        println!("фонари: {} ({})", if on { "горят" } else { "погашены" }, self.lights.lamps.len());
        let mut keys: Vec<u64> = self.lights.lamps.keys().copied().collect();
        keys.sort_unstable();
        for key in keys {
            if on {
                self.light_lamp(game, key);
            } else {
                self.put_out_lamp(key);
            }
        }
    }

    /// Источники кадра: узлы в мире (фонари, эффекты со светом) и эффекты на точках показанных подвижных — фары
    /// (`ET_PS_PROJECTOR_*` на `LP_PROJECTOR` действия `RESERVED2`).
    fn light_sources(&mut self, ultra: bool) -> Vec<lights::Source> {
        let mut out: Vec<lights::Source> = Vec::new();
        // Свет фонарей — с накалом плавной смены времени суток (№55); узлы фонарей — те же ключи `lights.world`.
        let lamps: std::collections::HashSet<u64> = if self.lights.glow < 1.0 { self.lights.lamps.values().filter_map(|l| l.node).collect() } else { Default::default() };
        for (&key, (at, descs)) in &self.lights.world {
            let dim = if lamps.contains(&key) { self.lights.glow } else { 1.0 };
            out.extend(descs.iter().map(|&desc| lights::Source { key, at: *at, desc, group: None, dim }));
        }
        for (h, e) in self.dynamic_effects.iter().enumerate() {
            let headlights = ultra && e.actions.contains(&crate::anim::RESERVED2);
            if self.dynamic[h].instance_count == 0 || (e.current.is_empty() && !headlights) {
                continue;
            }
            let group = self.dynamic_group.get(&h).copied();
            let mut projector = None;
            for (lp, key) in &e.current {
                for desc in self.lights.prefab(&self.effects_lib, &lp.effect, *key as u32) {
                    if headlights && lp.lp.eq_ignore_ascii_case("LP_PROJECTOR") {
                        if let lights::Desc::Projector(i) = desc {
                            projector = Some((*key, self.lights.projectors[i].radius));
                            continue;
                        }
                    }
                    let mut at = self.lp_matrix(h, &lp.lp);
                    let [min, max] = self.dynamic[h].bounds;
                    if matches!(desc, lights::Desc::Point(_)) && lp.lp.is_empty()
                        && min.cmple(Vec3::ZERO).all() && max.cmpge(Vec3::ZERO).all()
                    {
                        // Точечный свет без LP задан в корне. Если корень закрыт геометрией,
                        // выносим свет над ней, чтобы ящик не затенял собственную подсветку.
                        at.w_axis += at.y_axis * (max.y + lights::POINT_NEAR);
                    }
                    out.push(lights::Source { key: *key, at, desc, group, dim: 1.0 });
                }
            }
            if !headlights {
                continue;
            }
            // У части может быть модель фар без отдельного эффекта прожектора.
            let (key, radius) = projector.unwrap_or((h as u64, lights::HEADLIGHT_REACH));
            let Some(gam) = self.dynamic_gam(h) else { continue };
            let first = out.len();
            for (i, bone) in gam.bones.iter().enumerate() {
                if !lights::is_headlight_lp(&bone.name) || e.suppressed.as_ref().is_some_and(|s| s.contains(&bone.name.to_ascii_uppercase())) {
                    continue;
                }
                let at = self.dynamic_world[h] * self.dented_lp(h, Some(gam.bone_matrix(i)));
                out.push(lights::Source { key, at, desc: lights::Desc::Headlight { radius, model: h, lens: bone.parent }, group: None, dim: 1.0 });
            }
            lights::combine_headlights(&mut out, first);
        }
        out
    }

    /// Подвижная — часть машины `group` (номер её тела), для карты теней общего прожектора.
    pub fn set_dynamic_group(&mut self, handle: usize, group: u32) {
        if self.dynamic_group.get(&handle) != Some(&group) {
            self.dynamic_group.insert(handle, group);
        }
    }

    /// Узел `start_node` переехал (`SetOriginAbs`).
    pub fn move_node(&mut self, key: u64, at: Mat4) {
        self.particles.move_to(key, at);
        if let Some(w) = self.lights.world.get_mut(&key) {
            w.0 = at;
        }
        if self.collect_effects {
            self.effect_events.push(crate::effects::Event::Move { key, at: at.w_axis.truncate() });
        }
    }

    /// Доля рождения частиц узла `start_node` (сила дождя, №279).
    pub fn node_density(&mut self, key: u64, density: f32) {
        self.particles.set_density(key, density);
    }

    /// Громкость звука узла `start_node` (0…1; сила дождя, №279).
    pub fn node_volume(&mut self, key: u64, volume: f32) {
        if self.collect_effects {
            self.effect_events.push(crate::effects::Event::Volume { key, volume });
        }
    }

    /// Узел `start_node` отпущен доиграть (`CanBeFree` у потомков, `InsertInRemoveIfFree`).
    pub fn free_node(&mut self, key: u64) {
        self.particles.stop(key, false);
        self.lights.world.remove(&key);
        if self.collect_effects {
            self.effect_events.push(crate::effects::Event::Stop { key, immediate: false });
        }
    }

    /// Узел `start_node` убран сразу (`UnlinkNode` + `RemoveNode`): частицы пропадают, звук глохнет.
    pub fn remove_node(&mut self, key: u64) {
        self.particles.stop(key, true);
        self.lights.world.remove(&key);
        if self.collect_effects {
            self.effect_events.push(crate::effects::Event::Stop { key, immediate: true });
        }
    }

    /// Луч из камеры прошлого кадра через точку экрана (`Renderer::Unproject` оригинала; доли ширины и высоты, верх —
    /// 0): место камеры и направление.
    pub fn screen_ray(&self, x: f32, y: f32) -> Option<(Vec3, Vec3)> {
        let (inverse, eye) = self.last_camera?;
        let (nx, ny) = (x * 2.0 - 1.0, 1.0 - y * 2.0);
        let near = inverse.project_point3(Vec3::new(nx, ny, 0.0));
        let far = inverse.project_point3(Vec3::new(nx, ny, 1.0));
        Some((eye, (far - near).normalize_or_zero()))
    }

    pub fn vehicle_sky_enabled(&self) -> bool {
        self.graphics.shadow_quality != crate::graphics::ShadowQuality::Medium
            || (self.globals.sky[3] > 0.0 && self.ao_power() > 0.0)
    }

    pub fn clear_vehicle_sky(&mut self) {
        self.vehicle_sky_casters.clear();
    }

    pub fn add_vehicle_sky(&mut self, body: (u32, u32), chassis: Mat4, handles: impl Iterator<Item = usize>) {
        self.vehicle_sky_casters.push((body, chassis, handles.collect()));
    }

    fn prepare_vehicle_sky(&mut self, camera: Vec3) -> Option<(vehicle_sky::Placements, [vehicle_sky::Raster; vehicle_sky::COUNT])> {
        if !self.vehicle_sky_enabled()
            || (self.vehicle_sky_casters.is_empty() && self.vehicle_sky_grids.iter().all(Option::is_none))
        {
            return None;
        }
        let casters = &mut self.vehicle_sky_casters;
        let count = casters.len().min(vehicle_sky::COUNT);
        if casters.len() > count {
            let player = self.env_probe.map(|(_, body)| body);
            let score = |body, chassis: Mat4| {
                let distance = chassis.w_axis.truncate().distance_squared(camera);
                // Камера вокруг игрока не должна вытеснять его тень соседней машиной.
                (!player.is_some_and(|id| id == body && distance < ao::FAR * ao::FAR), distance)
            };
            casters.select_nth_unstable_by(count, |a, b| {
                let (other_a, distance_a) = score(a.0.0, a.1);
                let (other_b, distance_b) = score(b.0.0, b.1);
                other_a.cmp(&other_b).then_with(|| distance_a.total_cmp(&distance_b))
            });
        }
        let mut placements = [None; vehicle_sky::COUNT];
        let mut rasters = std::mem::take(&mut self.vehicle_sky_rasters);
        for (slot, (body, chassis, handles)) in casters[..count].iter().enumerate() {
            let center = chassis.w_axis.truncate();
            if center.distance_squared(camera) > ao::FAR * ao::FAR {
                continue;
            }
            let right = glam::Vec2::new(chassis.x_axis.x, chassis.x_axis.z).normalize_or_zero();
            if right == glam::Vec2::ZERO {
                continue;
            }
            let world_to_grid = Mat4::from_cols(
                glam::Vec4::new(right.x, 0.0, -right.y, 0.0),
                glam::Vec4::Y,
                glam::Vec4::new(right.y, 0.0, right.x, 0.0),
                glam::Vec4::W,
            );
            placements[slot] = Some((*body, center, right));
            let raster = &mut rasters[slot];
            raster.clear();
            for &handle in handles {
                let Some(gpu) = self.dynamic.get(handle).filter(|m| m.instance_count > 0) else { continue };
                let cached = self.dynamic_keys.get(handle).and_then(|(key, _)| self.dynamic_cache.get(key));
                let Some(model) = cached.map(|entry| &entry.3).or_else(|| gpu.anim.as_ref().map(|a| &a.model)) else { continue };
                let mut world = self.dynamic_world[handle];
                world.w_axis -= center.extend(0.0);
                let world = world_to_grid * world;
                for (index, mesh) in gpu.meshes.iter().enumerate() {
                    let source = &model.meshes[mesh.source];
                    let vertices = gpu.anim.as_ref().and_then(|a| a.posed.get(&index)).unwrap_or(&source.vertices);
                    raster.add_mesh(
                        vertices.iter().map(|v| world.transform_point3(Vec3::from_array(v.pos))),
                        &source.indices,
                    );
                }
            }
        }
        Some((placements, rasters))
    }

    /// Камера для лучей через экран, когда кадр не рисуется (прогон рисует только последний).
    pub fn remember_camera(&mut self, camera: &Camera) {
        let aspect = self.size.0 as f32 / self.size.1.max(1) as f32;
        self.last_camera = Some((camera.view_proj(aspect).inverse(), camera.pos));
    }

    /// Ширина кадра в точках.
    pub fn width(&self) -> u32 {
        self.size.0
    }

    /// `RemoveNode` прикреплённого эффекта: пропадает сразу.
    pub fn detach_effect(&mut self, handle: usize, key: u64) {
        if let Some(v) = self.attached.get_mut(&handle) {
            v.retain(|(k, _)| *k != key);
        }
        self.particles.stop(key, true);
        if self.collect_effects {
            self.effect_events.push(crate::effects::Event::Stop { key, immediate: true });
        }
    }

    /// Прикреплённые эффекты модели — снять, не гася (модель пересобирается, узлы переезжают на новую).
    pub fn take_attached(&mut self, handle: usize) -> Vec<(u64, Mat4)> {
        self.attached.remove(&handle).unwrap_or_default()
    }

    /// Снятый `take_attached` узел — на модель `handle`.
    pub fn reattach(&mut self, handle: usize, key: u64, local: Mat4) {
        self.particles.attach(key, handle, local);
        if let Some(w) = self.dynamic_world.get(handle) {
            self.particles.move_to(key, *w * local);
        }
        if self.collect_effects {
            self.effect_events.push(crate::effects::Event::Attach { key, owner: handle, local });
        }
        self.attached.entry(handle).or_default().push((key, local));
    }

    /// Модели частиц (`ModelPS::Render`): по подвижной модели на частицу, лишние прячутся.
    pub fn place_particle_models(&mut self, game: &Game) {
        let wanted = self.particles.models();
        let mut used: HashMap<String, usize> = HashMap::new();
        for (model, m) in wanted {
            let n = used.entry(model.clone()).or_insert(0);
            if self.particle_models.get(&model).is_none_or(|v| v.len() <= *n) {
                let Some(h) = self.add_dynamic(game, &model) else { continue };
                self.particle_models.entry(model.clone()).or_default().push(h);
            }
            let h = self.particle_models[&model][*n];
            *n += 1;
            self.set_dynamic(h, m);
        }
        let hide: Vec<usize> = self.particle_models.iter().flat_map(|(k, v)| v.iter().skip(used.get(k).copied().unwrap_or(0)).copied()).collect();
        for h in hide {
            self.set_dynamic(h, Mat4::from_scale(Vec3::ZERO));
        }
    }

    /// Скин подвижной (`PhysicBody::SetSkin` → `PROP_DM_SKIN`): материалы другого скина той же модели, анимация
    /// и место остаются. `SKIN_WRECK` — скин остова модели.
    pub fn set_dynamic_skin(&mut self, game: &Game, handle: usize, skin: usize) {
        let Some((key, _)) = self.dynamic_keys.get(handle).cloned() else { return };
        if key.1 == skin || key.0.is_empty() {
            return;
        }
        let new = (key.0.clone(), skin, key.2);
        if self.cached(game, &new).is_none() {
            return;
        }
        self.dynamic[handle].materials = self.dynamic_cache[&new].1.clone();
        self.dynamic_keys[handle].0 = new;
        self.apply_logo(game, handle);
    }

    /// Логотип группировки `belong` на подвижной (`MeshMaterialManager::GetMaterial`: меш с материалом < 0 берёт у модели
    /// логотипов материал `BelongsToLogos.xml[belong]` её единственного скина; группировки нет в списке — логотип 0).
    pub fn set_dynamic_logo(&mut self, game: &Game, handle: usize, belong: i32) {
        let logo = self.belong_logos.get(&belong).copied().unwrap_or(0);
        self.dynamic_logo.insert(handle, logo);
        self.apply_logo(game, handle);
    }

    fn apply_logo(&mut self, game: &Game, handle: usize) {
        let Some(&logo) = self.dynamic_logo.get(&handle) else { return };
        let Some((key, _)) = self.dynamic_keys.get(handle) else { return };
        if !self.dynamic_cache.get(key).is_some_and(|c| c.3.meshes.iter().any(|m| m.logo)) {
            return;
        }
        let Some(material) = self.logo_material(game, logo).cloned() else { return };
        if let Some(last) = self.dynamic[handle].materials.last_mut() {
            *last = material;
        }
    }

    fn logo_material(&mut self, game: &Game, logo: usize) -> Option<&MaterialGpu> {
        if let std::collections::hash_map::Entry::Vacant(entry) = self.logo_materials.entry(logo) {
            let logos = self.logos.as_deref()?;
            let mat = logos.skins.first().and_then(|s| s.get(logo).or(s.first()))?;
            let mut factory = MaterialFactory {
                grass: &self.grass_press,
                device: &self.device,
                queue: &self.queue,
                game,
                layout: &self.material_layout,
                repeat: &self.repeat_sampler,
                clamp: &self.clamp_sampler,
                textures: &mut self.textures,
                logos: None,
            };
            entry.insert(factory.material(logos, mat, Shading::Lit, &mut self.stats));
        }
        self.logo_materials.get(&logo)
    }

    /// Конфигурация мешей подвижной (`PROP_DM_CFG`: разбитые варианты групп): меши и материалы той же модели и скина
    /// с другим набором мешей; анимация (её кадр и действие) и место остаются.
    pub fn set_dynamic_cfg(&mut self, game: &Game, handle: usize, cfg: usize) {
        let Some((key, _)) = self.dynamic_keys.get(handle).cloned() else { return };
        if key.2 == cfg || key.0.is_empty() {
            return;
        }
        let new = (key.0.clone(), key.1, cfg);
        if self.cached(game, &new).is_none() {
            return;
        }
        let (mut meshes, materials, _, model) = self.dynamic_cache[&new].clone();
        let old = self.dynamic[handle].anim.take();
        let anim = old.and_then(|a| {
            let mut n = Animated::new(model.clone(), &meshes)?;
            for &i in &n.meshes {
                if let Some(m) = model.meshes.get(meshes[i].source) {
                    meshes[i].vertices = vertex_buffer(&self.device, &m.vertices);
                }
            }
            n.info = a.info;
            n.manual = a.manual;
            n.dented = a.dented;
            Some(Box::new(n))
        });
        let d = &mut self.dynamic[handle];
        d.meshes = meshes;
        d.materials = materials;
        d.anim = anim;
        if let Some(a) = d.anim.as_mut() {
            a.upload(&self.queue, &d.meshes);
        }
        self.dynamic_keys[handle].0 = new;
        self.apply_logo(game, handle);
        // Меши нового варианта — снова общие: вмятины на них заново.
        if self.dynamic_dents.contains_key(&handle) {
            self.apply_dents(handle);
        }
        // `DefineSuppressedLPs` после смены конфигурации части.
        if self.dynamic_effects.get(handle).is_some_and(|e| e.suppressed.is_some()) {
            self.define_suppressed_lps(game, handle);
        }
    }

    /// Действие анимации расстановки (узел турели): у статики поза общая на модель, поэтому экземпляр уходит в
    /// подвижную модель со своей анимацией (место ей дальше задаёт `set_placement`).
    pub fn set_placement_action(&mut self, game: &Game, placement: usize, action: usize, restart: bool) {
        if let Some(&handle) = self.placement_dynamic.get(&placement) {
            self.set_dynamic_action(game, handle, action, restart);
            return;
        }
        let Some(&Some((mi, inst))) = self.placement_slots.get(placement) else { return };
        let Some(src) = self.models.get(mi) else { return };
        let Some(a) = src.anim.as_ref() else { return };
        let model = a.model.clone();
        let mut meshes = src.meshes.clone();
        let materials = src.materials.clone();
        let Some(anim) = Animated::new(model.clone(), &meshes) else { return };
        for &i in &anim.meshes {
            if let Some(m) = model.meshes.get(meshes[i].source) {
                meshes[i].vertices = vertex_buffer(&self.device, &m.vertices);
            }
        }
        let radius = model_radius(&model);
        let (casts_shadow, thin_shadow) = (src.casts_shadow, src.thin_shadow);
        // Где экземпляр стоит сейчас: эффекты действия рождаются ниже, до `set_placement` этого кадра, — с единичной
        // матрицей первая вспышка выходила в начале координат мира.
        let at = src.cpu.get(inst as usize).map(Mat4::from_cols_array).or_else(|| self.placement_last.get(&placement).copied()).unwrap_or(Mat4::IDENTITY);
        let (instances, instance_offset) = self.add_dynamic_instance(at);
        let chunks = vec![Chunk { range: 0..1, center: Vec3::ZERO, radius }];
        // Экземпляр в статике сжимается в точку и не виден.
        self.queue.write_buffer(&self.models[mi].instances, inst as u64 * 64, bytemuck::cast_slice(&Mat4::from_scale(Vec3::ZERO).to_cols_array()));
        let radius = self.models[mi].radius;
        if let Some(c) = self.models[mi].cpu.get_mut(inst as usize) {
            let old = std::mem::replace(c, Mat4::from_scale(Vec3::ZERO).to_cols_array());
            self.lights.moved(&old, c, radius);
        }
        self.dynamic.push(ModelGpu { meshes, shadow_meshes: None, materials, instances, instance_offset, instance_count: 0, casts_shadow, thin_shadow, chunks, anim: Some(Box::new(anim)), cpu: Vec::new(), radius, bounds: self.models[mi].bounds });
        // Ключ статики нужен и для смены скина, и для возврата в пул через remove_placement.
        self.dynamic_keys.push((self.static_keys[mi].clone(), radius));
        // Списки подвижных идут вровень по номеру: без этих записей номера всех следующих подвижных в матрицах и
        // эффектах съезжали на единицу, а освобождение последней выходило за край.
        self.dynamic_world.push(at);
        self.dynamic_effects.push(Default::default());
        let handle = self.dynamic.len() - 1;
        self.placement_dynamic.insert(placement, handle);
        self.set_dynamic_action(game, handle, action, true);
    }

    /// Сколько сыграно анимации подвижной (`GetNodeElapsedAnimationTimeInMs`: кадр × время кадра).
    pub fn dynamic_elapsed(&self, handle: usize) -> i32 {
        let Some(a) = self.dynamic.get(handle).and_then(|m| m.anim.as_ref()) else { return 0 };
        a.info.current().and_then(|c| a.model.animations.get(c)).map_or(0, |c| c.fps * a.info.frame() as i32)
    }

    /// Кадр анимации подвижной ставит хозяин (`PROP_DM_MANUAL_ANIMCONTROL`): время его больше не двигает.
    pub fn set_dynamic_manual(&mut self, handle: usize, on: bool) {
        if let Some(a) = self.dynamic.get_mut(handle).and_then(|m| m.anim.as_mut()) {
            a.manual = on;
        }
    }

    /// Действие, анимация которого сейчас играет у подвижной (`PhysicBody::GetNodeRealAnimAction`): встала на
    /// последнем кадре или анимации нет — `None`.
    pub fn dynamic_real_action(&self, handle: usize) -> Option<usize> {
        let a = self.dynamic.get(handle)?.anim.as_ref()?;
        let cur = a.info.current().filter(|_| !a.info.stuck())?;
        a.clips.remap.iter().position(|&r| r == cur as i32)
    }

    /// Ход анимации подвижной: действие, которое играет (встала на последнем кадре — `None`), кадр текущей анимации
    /// (`CurAnimFrame`) и число её кадров (`m_numFrames`).
    pub fn dynamic_anim(&self, handle: usize) -> Option<(Option<usize>, usize, usize)> {
        let a = self.dynamic.get(handle)?.anim.as_ref()?;
        let cur = a.info.current()?;
        let frames = a.model.animations.get(cur).map_or(0, |c| c.frames);
        Some((self.dynamic_real_action(handle), a.info.frame(), frames))
    }

    /// Матрица точки `lp` подвижной в мире по нынешней позе (`GetCurrentLoadpointMatrix` × матрица узла); нет
    /// анимации — по позе покоя.
    pub fn dynamic_lp_pose(&mut self, handle: usize, lp: &str) -> Option<Mat4> {
        let world = *self.dynamic_world.get(handle)?;
        if let Some(a) = self.dynamic.get_mut(handle).and_then(|m| m.anim.as_mut()) {
            let bone = a.model.bones.iter().position(|b| b.name.eq_ignore_ascii_case(lp))?;
            let pose = a.info.pose(&a.model);
            return Some(world * pose[bone]);
        }
        Some(self.lp_matrix(handle, lp))
    }

    /// Поза костей подвижной от хозяина (`SetBoneCurMatrix`): матрицы в осях модели.
    /// Был ли шар виден в последнем кадре (в пирамиде камеры и ближе тумана); кадров не было — не был.
    pub fn sphere_visible(&self, center: Vec3, radius: f32) -> bool {
        self.last_view.is_some_and(|(planes, at, forward, far)| {
            planes.iter().all(|p| p.truncate().dot(center) + p.w >= -radius) && (center - at).dot(forward) - radius <= far
        })
    }

    pub fn set_dynamic_pose(&mut self, handle: usize, matrices: Vec<Mat4>) {
        if let Some(a) = self.dynamic.get_mut(handle).and_then(|m| m.anim.as_mut()) {
            a.info.set_pose(matrices);
            a.manual = true;
        }
    }

    /// Поза костей подвижной сейчас (в осях модели).
    pub fn dynamic_pose(&mut self, handle: usize) -> Option<Vec<Mat4>> {
        let a = self.dynamic.get_mut(handle)?.anim.as_mut()?;
        Some(a.info.pose(&a.model).to_vec())
    }

    /// Кадр текущей анимации подвижной долей её длины (`AnimInfo::SetCurFrame`).
    pub fn set_dynamic_progress(&mut self, handle: usize, progress: f32) {
        if let Some(a) = self.dynamic.get_mut(handle).and_then(|m| m.anim.as_mut()) {
            a.info.set_progress(&a.model, progress);
        }
    }

    /// Кадр текущей анимации подвижной (`SetNodeCurAnimationFrame`: сыграно кадр × время кадра); дальше её конца — на
    /// конец.
    pub fn set_dynamic_frame(&mut self, handle: usize, frame: usize) {
        let Some(a) = self.dynamic.get(handle).and_then(|m| m.anim.as_ref()) else { return };
        let Some(clip) = a.info.current().and_then(|c| a.model.animations.get(c)) else { return };
        let ms = frame.min(clip.frames) as i64 * clip.fps as i64;
        self.set_dynamic_elapsed(handle, ms.min(i32::MAX as i64) as i32);
    }

    /// Сколько уже сыграно (`SetNodeElapsedAnimationTimeInMs`): недостающее время — шагом анимации.
    pub fn set_dynamic_elapsed(&mut self, handle: usize, ms: i32) {
        let Some(m) = self.dynamic.get_mut(handle) else { return };
        let Some(a) = m.anim.as_mut() else { return };
        let Some(fps) = a.info.current().and_then(|c| a.model.animations.get(c)).map(|c| c.fps) else { return };
        let dt = ms - a.info.frame() as i32 * fps;
        if dt > 0 {
            a.step(&self.queue, &m.meshes, dt as u32);
        }
    }

    /// Анимации на кадр (`SgAnimatedModelNode::Think`): статика мира и подвижные идут на `dt` мс.
    pub fn animate(&mut self, dt: u32) {
        let airflow = self.graphics.improved_wind.then_some(self.airflow);
        // Одним потоком: параллельно (частицы рядом с позами, позы по моделям) выходило не быстрее — работа мелкая и
        // упирается в память, а запись в очередь wgpu идёт под замком (замер 24.10.2026).
        let Renderer { particles, models, dynamic, queue, seen, anim_prof, .. } = self;
        let (queue, seen) = (&*queue, &*seen);
        let statics = models.len();
        // Время идёт у всех, вершины пересчитываются у показанных в прошлом кадре (у оригинала узел вне кадра не
        // обновляется, а догоняет время, когда снова виден).
        // Ход анимации у всех; у показанных — вершины новой позы (без записи в буферы).
        let pose = |i: usize, m: &mut ModelGpu| -> Vec<(usize, Vec<gam::Vertex>)> {
            let shown = m.instance_count > 0 && seen.get(i).copied().unwrap_or(true);
            let Some(a) = m.anim.as_mut() else { return Vec::new() };
            if !a.manual {
                a.info.move_frame(&a.model, &a.clips, dt);
            }
            if shown { a.deform(&m.meshes) } else { Vec::new() }
        };
        // Частицы живут временем игры (`SgParticlesNode::Think`).
        let t = std::time::Instant::now();
        particles.update(dt, airflow);
        let particles_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = std::time::Instant::now();
        let mut deformed: Vec<(usize, Vec<(usize, Vec<gam::Vertex>)>)> = models.iter_mut().enumerate().filter(|(_, m)| m.anim.is_some()).map(|(i, m)| (i, pose(i, m))).collect();
        deformed.extend(dynamic.iter_mut().enumerate().filter(|(_, m)| m.anim.is_some()).map(|(i, m)| (statics + i, pose(statics + i, m))));
        let models_ms = t.elapsed().as_secs_f64() * 1000.0;
        for (i, meshes) in deformed {
            let m = if i < statics { &models[i] } else { &dynamic[i - statics] };
            for (mesh, v) in meshes {
                let gpu = &m.meshes[mesh];
                gpu.write_vertices(queue, &v, &m.anim.as_ref().unwrap().model.meshes[gpu.source]);
            }
        }
        anim_prof[0] += particles_ms;
        anim_prof[1] += models_ms;
    }

    /// Подвижная больше не нужна: скрыть и отдать следующему `add_dynamic` той же модели.
    /// `VehiclePart::DefineSuppressedLPs`: точка `LP_…` части подавлена, если хоть один меш на кости-родителе точки не
    /// входит в текущую конфигурацию (точки скрытых вариантов групп — у разбитых и у целых); прожектор (`LP_PROJECTOR`) —
    /// когда не осталось ни одной фары (`LP_LIGHT…`). Эффекты пересобираются по тем же действиям (8715).
    pub fn define_suppressed_lps(&mut self, game: &Game, handle: usize) {
        let Some((key, _)) = self.dynamic_keys.get(handle).cloned() else { return };
        let Some(gam) = self.dynamic_cache.get(&key).map(|c| c.3.clone()) else { return };
        let visible = gam.visible_cfg(key.2);
        let mut suppressed = std::collections::HashSet::new();
        for (i, b) in gam.bones.iter().enumerate() {
            let name = b.name.to_ascii_uppercase();
            if !name.starts_with("LP_") {
                continue;
            }
            let hidden = gam.meshes.iter().enumerate().any(|(j, m)| m.node == b.parent && !visible.get(j).copied().unwrap_or(false));
            // Смещение от собственной вмятины, без движения всей детали и анимации.
            let broken = lights::is_headlight_lp(&name) && self.dynamic_dents.get(&handle)
                .is_some_and(|d| d.broken_lamp(gam.bone_matrix(i).w_axis.truncate()));
            if broken && std::env::var_os("EXM_DEBUG_CRASH").is_some() {
                println!("  разбита фара {} {name}", key.0);
            }
            if hidden || broken {
                suppressed.insert(name);
            }
        }
        let light_left = gam.bones.iter().any(|b| {
            let n = b.name.to_ascii_uppercase();
            n.contains("LP_LIGHT") && !suppressed.contains(&n)
        });
        if !light_left {
            suppressed.insert("LP_PROJECTOR".to_string());
        }
        let Some(e) = self.dynamic_effects.get_mut(handle) else { return };
        e.suppressed = Some(suppressed);
        let actions = e.actions.clone();
        let model = key.0.clone();
        let mut new: Vec<crate::effects::LpEffect> = actions.iter().flat_map(|&a| self.effects_lib.action_effects(&model, a)).collect();
        new.sort_by(|a, b| (&a.lp, &a.effect).cmp(&(&b.lp, &b.effect)));
        self.adjust_effects(game, handle, new);
    }

    pub fn release_dynamic(&mut self, handle: usize) {
        let Some((key, _)) = self.dynamic_keys.get(handle).cloned() else { return };
        self.particles.move_parent(handle, None);
        self.effect_events.push(crate::effects::Event::Parent { owner: handle, world: None });
        for (_, k) in &self.dynamic_effects[handle].current {
            self.particles.stop(*k, true);
        }
        for (k, _) in self.attached.remove(&handle).unwrap_or_default() {
            self.particles.stop(k, true);
            self.effect_events.push(crate::effects::Event::Stop { key: k, immediate: true });
        }
        self.dynamic_effects[handle].clear(&mut self.effect_events);
        if !self.collect_effects {
            self.effect_events.clear();
        }
        self.dynamic[handle].instance_count = 0;
        self.dynamic_group.remove(&handle);
        // Следующему хозяину — гладкая.
        if self.dynamic_dents.remove(&handle).is_some() {
            self.apply_dents(handle);
        }
        self.dynamic_free.entry(key).or_default().push(handle);
    }

    /// Создать расстановку части дота в уже загруженном уровне.
    pub fn add_runtime_placement(&mut self, game: &Game, index: usize, p: &crate::level::Placement) {
        if let Some(handle) = self.add_dynamic_look(game, &p.model, p.skin, p.cfg) {
            self.placement_dynamic.insert(index, handle);
            self.set_placement(index, Mat4::from_scale_rotation_translation(p.scale, p.rot, p.pos));
        }
    }

    pub fn remove_placement(&mut self, game: &Game, index: usize) {
        self.set_placement(index, Mat4::from_scale(Vec3::ZERO));
        if let Some(handle) = self.placement_dynamic.remove(&index) {
            self.set_dynamic_effect_actions(game, handle, &[]);
            self.release_dynamic(handle);
        }
    }

    /// Передвинуть объект уровня (по номеру его расстановки).
    pub fn set_placement(&mut self, placement: usize, transform: Mat4) {
        if let Some(&handle) = self.placement_dynamic.get(&placement) {
            self.set_dynamic(handle, transform);
            return;
        }
        if let Some(Some((model, instance))) = self.placement_slots.get(placement) {
            // Турели и обломки ставятся каждый кадр, а двигаются редко: та же матрица в буфер не пишется.
            if self.placement_last.get(&placement) == Some(&transform) {
                return;
            }
            self.placement_last.insert(placement, transform);
            self.queue.write_buffer(&self.models[*model].instances, *instance as u64 * 64, bytemuck::cast_slice(&transform.to_cols_array()));
            let radius = self.models[*model].radius;
            if let Some(c) = self.models[*model].cpu.get_mut(*instance as usize) {
                let old = std::mem::replace(c, transform.to_cols_array());
                self.lights.moved(&old, c, radius);
            }
        }
    }

    /// Трассеры выстрелов на ближайший кадр: отрезки от дула до точки попадания.
    /// Следы колёс (`WheelTraceMgr::Render`): полосы сечений с текстурой почвы — треугольниками в кадр частиц, со
    /// смешиванием по альфе и альфа-тестом, глубина проверяется, но не пишется.
    /// Клубы дымовой завесы (`smoke.rs`): середина, половина стороны, цвет D3DCOLOR. Рисуются текстурой, смешиванием и
    /// светом системы `smoke::PUFF_SYSTEM`.
    pub fn set_smoke(&mut self, game: &Game, puffs: Vec<(Vec3, f32, u32)>) {
        if !puffs.is_empty() && self.smoke_system.is_none() {
            self.smoke_system = self.particles.system_index(game, crate::smoke::PUFF_SYSTEM);
        }
        self.smoke = puffs;
    }

    pub fn set_wheel_traces<'a>(&mut self, strips: impl Iterator<Item = (Option<PathBuf>, &'a [crate::traces::Section])>) {
        let f = &mut self.wheel_traces;
        f.vertices.clear();
        f.draws.clear();
        for (texture, sections) in strips {
            let first = f.vertices.len() as u32;
            let vertex = |p: Vec3, alpha: u8, u: f32, v: f32| crate::particles::Vertex { pos: p.to_array(), color: (alpha as u32) << 24 | 0x7F7F7F, uv: [u, v], shader: 4.0, glow_depth: 0.0 };
            for w in sections.windows(2) {
                let (a, b) = (w[0], w[1]);
                let (a1, a2) = (vertex(a.p1, a.alpha, 0.0, a.v), vertex(a.p2, a.alpha, 1.0, a.v));
                let (b1, b2) = (vertex(b.p1, b.alpha, 0.0, b.v), vertex(b.p2, b.alpha, 1.0, b.v));
                f.vertices.extend([a1, a2, b1, a2, b2, b1]);
            }
            let count = f.vertices.len() as u32 - first;
            if count > 0 {
                f.draws.push(crate::particles::Draw { texture, blend: crate::particles::Blend::Alpha, soft_glow: false, first, count });
            }
        }
    }

    pub fn particle_diag(&self) -> String { self.particle_pass.diag() }

    /// Декали кадра — заново (их ставит `Drive::sync` каждой части).
    pub fn clear_decals(&mut self) {
        self.decals.vertices.clear();
        self.decals.draws.clear();
    }

    /// Декали одного вида одной части (`DecalsList::Render`): треугольники в мире вершинами подряд, по альфе, без
    /// записи глубины, глубина `LESSEQUAL` (`overlayStart`).
    pub fn push_decals(&mut self, texture: Option<PathBuf>, tris: &[(Vec3, glam::Vec2)]) {
        if tris.is_empty() {
            return;
        }
        let f = &mut self.decals;
        let first = f.vertices.len() as u32;
        f.vertices.extend(tris.iter().map(|(p, uv)| crate::particles::Vertex { pos: p.to_array(), color: 0xFFFF_FFFF, uv: uv.to_array(), shader: crate::particles::DECAL_SHADER, glow_depth: 0.0 }));
        f.draws.push(crate::particles::Draw { texture, blend: crate::particles::Blend::Alpha, soft_glow: false, first, count: tris.len() as u32 });
    }

    pub fn set_tracers(&mut self, segments: impl Iterator<Item = (Vec3, Vec3)>) {
        self.tracers.clear();
        self.tracers.extend(segments.take(MAX_TRACERS));
    }

    /// Кадр ролика `w`×`h` RGBA — в текстуру ролика прохода интерфейса (`UiPass::video_frame`).
    pub fn video_frame(&mut self, w: u32, h: u32, rgba: &[u8]) {
        self.ui.video_frame(&self.device, &self.queue, w, h, rgba);
    }

    /// Спрайты кадра ролика: чёрный фон и кадр во всё пространство интерфейса.
    pub fn video_sprites(&mut self) {
        self.ui.video_sprites();
    }

    fn add_dynamic_instance(&mut self, transform: Mat4) -> (wgpu::Buffer, u64) {
        let (buffer, offset, grew) = self.dynamic_instances.push(&self.device, transform.to_cols_array());
        if grew {
            for model in &mut self.dynamic {
                model.instances = buffer.clone();
            }
        }
        (buffer, offset)
    }

    pub fn set_dynamic(&mut self, handle: usize, transform: Mat4) {
        // Место то же и модель показана — писать нечего: каждая запись в буфер стоит, а частей машин, турелей и
        // обломков за кадр — сотни, и большинство стоит на месте.
        let same = self.dynamic_world.get(handle).is_some_and(|w| *w == transform);
        if same && self.dynamic.get(handle).is_some_and(|m| m.instance_count == 1) {
            return;
        }
        // Эффекты на точках едут с моделью.
        if !same && handle < self.dynamic_world.len() {
            self.dynamic_world[handle] = transform;
            self.particles.move_parent(handle, Some(transform));
            if self.collect_effects {
                self.effect_events.push(crate::effects::Event::Parent { owner: handle, world: Some(transform) });
            }
            if !self.dynamic_effects[handle].current.is_empty() {
                let gam = self.dynamic_gam(handle);
                for (e, key) in &self.dynamic_effects[handle].current {
                    let m = transform * self.dented_lp(handle, gam.as_ref().and_then(|g| g.load_point(&e.lp)));
                    self.particles.move_to(*key, m);
                    if self.collect_effects {
                        self.effect_events.push(crate::effects::Event::Move { key: *key, at: m.w_axis.truncate() });
                    }
                }
            }
            for (key, local) in self.attached.get(&handle).into_iter().flatten() {
                let m = transform * *local;
                self.particles.move_to(*key, m);
                if self.collect_effects {
                    self.effect_events.push(crate::effects::Event::Move { key: *key, at: m.w_axis.truncate() });
                }
            }
        }
        let (Some(model), Some((_, radius))) = (self.dynamic.get_mut(handle), self.dynamic_keys.get(handle)) else { return };
        let scale = transform.x_axis.truncate().length().max(transform.y_axis.truncate().length()).max(transform.z_axis.truncate().length());
        if scale < 1e-6 {
            model.instance_count = 0;
            return;
        }
        model.instance_count = 1;
        model.chunks[0].center = transform.w_axis.truncate();
        model.chunks[0].radius = radius * scale;
        self.dynamic_instances.set(handle, transform.to_cols_array());
    }

    /// Рендер другой карты на том же устройстве, той же цели и размере (переезд, `/nextmap`): ресурсы
    /// прежней карты уходят вместе с прежним рендером.
    /// Просьбы к постэффектам по порядку (часы `now` — для запуска моделей); ответ — удалась ли каждая.
    pub fn post_ask(&mut self, now: u32, asks: impl IntoIterator<Item = crate::posteffects::Ask>) -> Vec<bool> {
        self.post.set_clock(now);
        asks.into_iter().map(|a| self.post.ask(&a)).collect()
    }

    /// Ход постэффектов к часам `now` (`PostEffectManager::Render` до рисования): снимок для следующего кадра. В окне —
    /// раз в кадр, в прогоне — раз в шаг (кадр рисуется только в конце).
    pub fn post_tick(&mut self, now: u32, death_screen: bool) {
        self.post_frame = self.post.game_frame(now, self.graphics.bloom != 0, death_screen);
    }

    pub fn for_level(&self, game: &Game, level: &Level, fog: (f32, f32)) -> Result<Self> {
        let mut r = Renderer::new(self.device.clone(), self.queue.clone(), self.format, self.size, game, level, fog, self.graphics)?;
        r.collect_effects = self.collect_effects;
        Ok(r)
    }

    /// Кадр с камеры без интерфейса, уменьшенный до `w`×`h` (`AddTextureFromBackBuffer` для снимка сейва):
    /// RGBA строками сверху вниз.
    pub fn capture(&mut self, camera: &Camera, w: u32, h: u32) -> Vec<u8> {
        let (width, height) = self.size;
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("capture"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        // Снимок — без плёнки меню (`MakeCurGameScreenshot` — до меню), постэффекты погоды остаются.
        let (sprites, film) = (std::mem::take(&mut self.ui.sprites), self.post_frame.film.take());
        self.render(&target.create_view(&Default::default()), camera);
        (self.ui.sprites, self.post_frame.film) = (sprites, film);
        let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("capture"), size: (row * height) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &target, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(height) } },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.device.poll(wgpu::Maintain::Wait);
        let data = slice.get_mapped_range();
        let bgra = matches!(self.format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb);
        // Уменьшение усреднением клеток.
        let mut out = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            let (y0, y1) = (y * height / h, ((y + 1) * height / h).max(y * height / h + 1));
            for x in 0..w {
                let (x0, x1) = (x * width / w, ((x + 1) * width / w).max(x * width / w + 1));
                let mut acc = [0u32; 3];
                let mut n = 0u32;
                for sy in (y0..y1.min(height)).step_by(((y1 - y0) / 4).max(1) as usize) {
                    for sx in (x0..x1.min(width)).step_by(((x1 - x0) / 4).max(1) as usize) {
                        let i = (sy * row + sx * 4) as usize;
                        for c in 0..3 {
                            acc[c] += data[i + c] as u32;
                        }
                        n += 1;
                    }
                }
                let o = ((y * w + x) * 4) as usize;
                let px = [acc[0] / n.max(1), acc[1] / n.max(1), acc[2] / n.max(1)];
                let px = if bgra { [px[2], px[1], px[0]] } else { px };
                out[o..o + 3].copy_from_slice(&[px[0] as u8, px[1] as u8, px[2] as u8]);
                out[o + 3] = 255;
            }
        }
        drop(data);
        buffer.unmap();
        out
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 && (width, height) != self.size {
            self.size = (width, height);
            self.depth = attachment(&self.device, DEPTH_FORMAT, width, height, self.samples);
            self.particle_pass.bind_depth(&self.device, &self.depth);
            self.color = (self.samples > 1).then(|| attachment(&self.device, SCENE_FORMAT, width, height, self.samples));
            self.film.resize(&self.device, width, height);
            self.post_pass.resize(&self.device, width, height);
            self.motion_blur = None;
            self.grade.resize(&self.device, width, height);
            self.contour.resize(&self.device, width, height);
        }
    }

    /// Сменить число выборок сцены (опция «Сглаживание»): цели кадра и окон с моделями, конвейеры сцены, частиц и
    /// обводки, проход истории SSR (глубину он читает многовыборочной или простой) — заново.
    /// Фильтрация текстур сменилась: сэмплеры мира новые, группы привязок земли, моделей, травы, дорог и скал — с ними.
    fn set_filtering(&mut self, filtering: u32) {
        self.filtering = filtering;
        let device = &self.device;
        self.repeat_sampler = world_sampler(device, wgpu::AddressMode::Repeat, filtering);
        self.clamp_sampler = world_sampler(device, wgpu::AddressMode::ClampToEdge, filtering);
        let (layout, repeat, clamp) = (&self.material_layout, &self.repeat_sampler, &self.clamp_sampler);
        let models = self.models.iter_mut().chain(self.dynamic.iter_mut()).chain(self.grass.iter_mut()).flat_map(|m| m.materials.iter_mut());
        let cached = self.dynamic_cache.values_mut().flat_map(|c| c.1.iter_mut());
        let parts = self.dynamic_parts.values_mut().flat_map(|p| p.skins.values_mut()).flat_map(|s| s.0.iter_mut());
        for m in models.chain(cached).chain(parts).chain(self.logo_materials.values_mut()) {
            m.bind_group.rebuild(device, layout, repeat, clamp);
        }
        for b in self.roads.iter_mut().chain(self.cliffs.iter_mut()) {
            b.bind_group.rebuild(device, layout, repeat, clamp);
        }
        let [index, array, heights] = &self.terrain_views;
        self.terrain_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terrain"),
            layout: &self.terrain_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(index) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(array) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&world_sampler(device, wgpu::AddressMode::Repeat, filtering)) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(heights) },
            ],
        });
    }

    /// Сила затенения окружения моделей (№307, опция `Graphics::ao`): степень видимости неба, 0 — выключено. Прогоны A/B
    /// переопределяют её `EXM_AO` (0 — выкл, 1 — 100%).
    pub fn ao_power(&self) -> f32 {
        static FORCED: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
        let forced = *FORCED.get_or_init(|| std::env::var("EXM_AO").ok().and_then(|v| v.parse::<f32>().ok()).map(|v| v.clamp(0.0, 2.0)));
        forced.unwrap_or_else(|| if self.graphics.ao { self.graphics.ao_power.clamp(crate::graphics::AO_MIN, crate::graphics::AO_MAX) as f32 * 0.01 } else { 0.0 })
    }

    /// Историю читают модели и вода в экранных и динамических отражениях.
    fn ssr_wanted(&self) -> bool {
        !(self.graphics.ray_traced() && self.ray.is_some())
            && matches!(self.graphics.reflections, crate::graphics::Reflections::Ssr | crate::graphics::Reflections::Dynamic)
    }

    fn set_samples(&mut self, samples: u32) {
        let (device, (width, height)) = (&self.device, self.size);
        self.samples = samples;
        self.motion_blur = None;
        self.depth = attachment(device, DEPTH_FORMAT, width, height, samples);
        self.color = (samples > 1).then(|| attachment(device, SCENE_FORMAT, width, height, samples));
        let p = scene_pipelines(device, SCENE_FORMAT, samples, &SceneLayouts { globals: &self.globals_layout, sky: &self.sky_layout, terrain: &self.terrain_layout, material: &self.material_layout }, self.rt_reflections);
        (self.sky_pipeline, self.stars_pipeline, self.terrain_pipeline) = (p.sky, p.stars, p.terrain);
        (self.model_pipeline, self.model_pipeline_two_sided) = (p.model, p.model_two_sided);
        self.opaque_model = p.opaque_model;
        self.foliage_model = p.foliage_model;
        self.grass_pipeline = p.grass;
        (self.road_pipeline, self.road_underlay_pipeline, self.tracer_pipeline) = (p.road, p.road_underlay, p.tracer);
        self.particle_pass.set_samples(device, SCENE_FORMAT, &self.globals_layout, samples);
        self.particle_pass.bind_depth(device, &self.depth);
        self.water.set_samples(device, SCENE_FORMAT, &self.globals_layout, samples, self.rt_reflections);
        self.contour = contour::ContourPass::new(device, SCENE_FORMAT, &self.globals_layout, &MODEL_BUFFERS, self.size, samples);
        self.ssr = ssr::SsrPass::new(device, samples);
        self.ssr_camera = None;
        self.ao = ao::AoPass::new(device, samples);
        self.god_rays = godrays::GodRays::new(device, SCENE_FORMAT, &self.globals_layout, samples);
        self.refraction = refraction::Refraction::new(device, samples);
        self.water.rebind(device, &self.water_reflection.view, &self.refraction);
        self.rebuild_globals_bind();
        // Окна с моделями уже поставлены на этот кадр (`set_model_views`) — их цели меняются на месте.
        for p in self.previews.values_mut() {
            p.color = (samples > 1).then(|| attachment(&self.device, SCENE_FORMAT, p.size.0, p.size.1, samples));
            p.depth = attachment(&self.device, DEPTH_FORMAT, p.size.0, p.size.1, samples);
        }
    }

    /// Обводки кадра (`SceneGraph::InsertInContourList`): узлы объекта, цвет ARGB и ширина — не больше
    /// `contour::SLOTS`.
    pub fn set_contours(&mut self, list: Vec<(Vec<ContourNode>, u32, f32)>) {
        self.contours.clear();
        for (slot, (nodes, color, width)) in list.into_iter().take(contour::SLOTS).enumerate() {
            self.contour.set(&self.queue, slot, color, width);
            self.contours.push((slot, nodes));
        }
    }

    /// Модель и экземпляры узла обводки; невидимого (убранного) — нет.
    fn contour_draw(&self, node: ContourNode) -> Option<(&ModelGpu, std::ops::Range<u32>)> {
        let dynamic = |h: usize| self.dynamic.get(h).filter(|m| m.instance_count > 0).map(|m| (m, 0..m.instance_count));
        match node {
            ContourNode::Dynamic(h) => dynamic(h),
            ContourNode::Placement(p) => match self.placement_dynamic.get(&p) {
                Some(&h) => dynamic(h),
                None => self.placement_slots.get(p).copied().flatten().and_then(|(mi, inst)| self.models.get(mi).map(|m| (m, inst..inst + 1))),
            },
        }
    }

    fn draw_contours(&self, pass: &mut wgpu::RenderPass, slot: Option<usize>) {
        for (s, nodes) in &self.contours {
            if let Some(slot) = slot {
                if *s != slot {
                    continue;
                }
                pass.set_bind_group(1, &self.contour.binds[slot], &[]);
            }
            for (model, range) in nodes.iter().filter_map(|&n| self.contour_draw(n)) {
                pass.set_vertex_buffer(1, model.instances.slice(model.instance_offset..));
                for mesh in &model.meshes {
                    pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                    pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint16);
                    pass.draw_indexed(0..mesh.index_count, 0, range.clone());
                }
            }
        }
    }

    /// Матрицы «мир -> карта теней» для каждого каскада: куб вокруг своего куска пирамиды
    /// видимости, смотрящий вдоль солнечных лучей.
    fn cascades(&mut self, camera: &Camera, aspect: f32) -> Vec<Mat4> {
        let forward = camera.forward();
        let right = camera.right();
        let up = forward.cross(right);
        let tan = (camera.fov_y().to_radians() * 0.5).tan();
        // Оси карты теней: солнце почти никогда не в зените, но на всякий случай есть запасная.
        let dir = -self.sun_dir;
        let axis = if dir.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
        let light_right = axis.cross(dir).normalize();
        let light_up = dir.cross(light_right);

        let mut result = vec![Mat4::IDENTITY; self.cascade_far.len()];
        let mut near = 1.0;
        for (i, &far) in self.cascade_far.iter().enumerate() {
            let mut corners = [Vec3::ZERO; 8];
            for (k, corner) in corners.iter_mut().enumerate() {
                let d = if k < 4 { near } else { far };
                let (sx, sy) = (if k & 1 == 0 { -1.0 } else { 1.0 }, if k & 2 == 0 { -1.0 } else { 1.0 });
                *corner = camera.pos + forward * d + right * (sx * d * tan * aspect) + up * (sy * d * tan);
            }
            let mut center = corners.iter().sum::<Vec3>() / 8.0;
            let radius = corners.iter().map(|c| c.distance(center)).fold(0.0f32, f32::max).ceil();
            // Центр привязан к сетке текселей карты: иначе при движении камеры тени дрожат. Сетка отсчитывается от прежнего
            // центра каскада, а не от начала мира (№313): солнце в постоянной смене суток поворачивает оси карты каждый
            // кадр, и проекция начала мира (за километры) уезжала на текселя за кадр — сетка прыгала под всеми краями
            // теней. От прежнего центра (он в пределах каскада) поворот сдвигает предметы плавно, на доли текселя, а при
            // неподвижном солнце сетка, как и раньше, неподвижна в мире: центр шагает только целыми текселями.
            let texel = radius * 2.0 / self.shadow_size as f32;
            let base = self.cascade_anchor[i].unwrap_or(Vec3::ZERO);
            let d = center - base;
            let (x, y) = (d.dot(light_right), d.dot(light_up));
            center = base + light_right * ((x / texel).floor() * texel) + light_up * ((y / texel).floor() * texel) + dir * d.dot(dir);
            self.cascade_anchor[i] = Some(center);
            let eye = center - dir * (radius + SHADOW_PULLBACK);
            let view = Mat4::look_to_lh(eye, dir, light_up);
            let proj = Mat4::orthographic_lh(-radius, radius, -radius, radius, 0.0, radius * 2.0 + SHADOW_PULLBACK);
            result[i] = proj * view;
            near = if self.graphics.shadow_quality == crate::graphics::ShadowQuality::Medium { far } else { far * CASCADE_BLEND_START };
        }
        result
    }

    /// Что рисовать в каждый каскад (№295, решение пользователя 18.11.2026): только тень, падающую в срез пирамиды камеры
    /// от ближней до дальней границы каскада, — его многоугольник на плоскости поперёк солнца. Квадрат каскада описан
    /// вокруг шара среза и заметно больше его, соседние каскады перекрываются, а цена теней — заполнение (листва с
    /// альфа-тестом): вне прямоугольника вокруг многоугольника растеризация срезается ножницами, клетки экземпляров вне
    /// многоугольника не рисуются вовсе (`CascadeCut`). Тени вне пирамиды камеры (их читают зеркало воды и куб отражений)
    /// от этого пропадают. Ближний каскад рисуется и читается в одном кадре — его срез точный. Прочие живут до двух
    /// кадров (`cascade_age`): срез — описанный вокруг пирамиды конус, шире на угол, после которого каскад
    /// перерисовывается сразу (`CASCADE_TURN_COS`; крен камеры катсцены конусу не важен), и толще на сдвиг до
    /// перерисовки (`CASCADE_MOVE`). Всем — ещё 4 текселя (размытие 4×4 и сдвиг точки по нормали).
    fn cascade_cuts(&self, camera: &Camera, aspect: f32, cascades: &[Mat4]) -> Vec<CascadeCut> {
        let forward = camera.forward();
        let right = camera.right();
        let up = forward.cross(right);
        let tan = (camera.fov_y().to_radians() * 0.5).tan();
        let dir = -self.sun_dir;
        let axis = if dir.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
        let light_right = axis.cross(dir).normalize();
        let light_up = dir.cross(light_right);
        let side = forward.any_orthonormal_vector();
        let side2 = forward.cross(side);
        let half = (tan * (1.0 + aspect * aspect).sqrt()).atan() + CASCADE_TURN_COS.acos();
        // Описанный многоугольник окружности сечения конуса: 8 вершин на радиусе / cos(π/8).
        const RING: usize = 8;
        let widen = (half < std::f32::consts::FRAC_PI_2 - 0.05).then(|| half.tan() / (std::f32::consts::PI / RING as f32).cos());
        let size = self.shadow_size as f32;
        let mut near = 0.0;
        self.cascade_far
            .iter()
            .zip(cascades)
            .enumerate()
            .map(|(i, (&far, c))| {
                let (d0, d1) = (near, far);
                near = if self.graphics.shadow_quality == crate::graphics::ShadowQuality::Medium { far } else { far * CASCADE_BLEND_START };
                // В «Ультра» радиус ближней полутени — до четырёх текселей, плюс
                // запас для билинейной выборки и сдвига по нормали поверхности.
                let filter_margin = if i == 0 && self.graphics.shadow_quality == crate::graphics::ShadowQuality::Ultra { 7.0 } else { 4.0 };
                // Тексель каскада, м: у ортогональной матрицы строка x — 1/радиус (как `sun_texel`).
                let texel = 2.0 / (c.row(0).truncate().length().max(1e-6) * size);
                let mut points = Vec::with_capacity(2 * RING);
                let margin = if i == 0 {
                    for d in [d0, d1] {
                        for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                            points.push(camera.pos + forward * d + right * (sx * d * tan * aspect) + up * (sy * d * tan));
                        }
                    }
                    filter_margin * texel
                } else {
                    let Some(widen) = widen else { return CascadeCut::whole(self.shadow_size) };
                    for d in [d0, d1] {
                        for k in 0..RING {
                            let a = k as f32 / RING as f32 * std::f32::consts::TAU;
                            points.push(camera.pos + forward * d + (side * a.cos() + side2 * a.sin()) * (d * widen));
                        }
                    }
                    CASCADE_MOVE + 4.0 * texel
                };
                // Ножницы: прямоугольник точек среза в текселях карты, с запасом.
                let pad = margin / texel;
                let (mut lo, mut hi) = (glam::Vec2::splat(f32::MAX), glam::Vec2::splat(f32::MIN));
                for p in &points {
                    let q = *c * p.extend(1.0);
                    let t = glam::Vec2::new((q.x * 0.5 + 0.5) * size, (0.5 - q.y * 0.5) * size);
                    lo = lo.min(t);
                    hi = hi.max(t);
                }
                let lo = (lo - pad).floor().clamp(glam::Vec2::ZERO, glam::Vec2::splat(size));
                let hi = (hi + pad).ceil().clamp(glam::Vec2::ZERO, glam::Vec2::splat(size));
                let scissor = (lo.x as u32, lo.y as u32, (hi.x - lo.x) as u32, (hi.y - lo.y) as u32);
                let mut flat: Vec<glam::Vec2> = points.iter().map(|p| glam::Vec2::new(p.dot(light_right), p.dot(light_up))).collect();
                let planes = convex_hull(&mut flat)
                    .windows(2)
                    .map(|e| {
                        // Обход против часовой: внутренняя нормаль ребра — поворот на 90° влево.
                        let edge = (e[1] - e[0]).normalize_or_zero();
                        let n2 = glam::Vec2::new(-edge.y, edge.x);
                        (light_right * n2.x + light_up * n2.y).extend(-n2.dot(e[0]) + margin)
                    })
                    .collect();
                CascadeCut { planes, scissor }
            })
            .collect()
    }

    /// Сумеречные лучи кадра: цвет света солнца погоды (доведённый до яркости 1, как у диска солнца в `sky.wgsl`) и сила,
    /// или `None` — лучей нет: опция выключена, солнце за горизонтом, теней погоды нет. Сила — доля теней в плавной
    /// смене времени суток; в ненастье втрое слабее (как солнце на небе), у горизонта гаснут. Кадр, весь лежащий дальше
    /// `godrays::CONE_EDGE` от солнца (угол взгляда минус полудиагональ обзора), лучей не рисует: там их и так нет (#102).
    fn god_rays_color(&self, camera: &Camera, aspect: f32) -> Option<(Vec3, f32)> {
        let sun = self.sun_dir.normalize_or_zero();
        if !self.graphics.god_rays || !self.shadows_on || sun.y <= 0.0 {
            return None;
        }
        let half_diagonal = ((camera.fov_y().to_radians() * 0.5).tan() * (1.0 + aspect * aspect).sqrt()).atan();
        if camera.forward().dot(sun).clamp(-1.0, 1.0).acos() - half_diagonal > godrays::CONE_EDGE.to_radians() {
            return None;
        }
        let horizon = (sun.y / 0.12).clamp(0.0, 1.0);
        let weather = self.globals.blend[2] * (1.0 - self.globals.blend[1]);
        let power = self.graphics.god_rays_power.clamp(crate::graphics::GOD_RAYS_MIN, crate::graphics::GOD_RAYS_MAX) as f32 * 0.01;
        let strength = horizon * weather * power * (1.0 - 0.65 * self.inclement);
        let light = Vec3::from_slice(&self.globals.diffuse[..3]);
        (strength > 0.001).then(|| (light / light.max_element().max(0.001), strength))
    }

    /// Координаты диска солнца и сила линзовых бликов для постобработки.
    fn sun_flare(&self, sun_dir: Vec3, aspect: f32) -> [f32; 4] {
        if !self.graphics.halo || self.globals.options[1] <= 0.0 || sun_dir.y <= 0.0 {
            return [0.0; 4];
        }
        let clip = Mat4::from_cols_array_2d(&self.globals.view_proj) * sun_dir.extend(0.0);
        if clip.w <= 0.0 {
            return [0.0; 4];
        }
        let x = 0.5 + 0.5 * clip.x / clip.w;
        let y = 0.5 - 0.5 * clip.y / clip.w;
        let edge = x.min(y).min(1.0 - x).min(1.0 - y);
        let edge_fade = (edge / 0.055).clamp(0.0, 1.0).sqrt();
        let strength = edge_fade * (sun_dir.y / 0.12).min(1.0) * self.globals.options[1];
        [x, y, strength, aspect]
    }

    pub fn render(&mut self, target: &wgpu::TextureView, camera: &Camera) {
        self.render_frame(target, camera);
    }

    pub fn render_frame(&mut self, target: &wgpu::TextureView, camera: &Camera) -> wgpu::SubmissionIndex {
        let shown_camera = self.shake.camera(camera);
        let camera = &shown_camera;
        let grass_far = self.graphics.grass_quality.distance();
        let [dense_start, dense_end] = self.grass_order.density_range(self.graphics.grass_quality);
        if self.globals.grass_quality[0] != grass_far {
            self.lights.invalidate_cached_shadows();
        }
        self.globals.grass_quality = [grass_far, dense_start, dense_end, 0.0];
        let fog_end = self.globals.params[3];
        // На прежнем конце тумана возвышенности ещё видны. Дальняя геометрия тает перед новой границей отсечения.
        let draw_far = match self.graphics.fog {
            crate::graphics::Fog::Original => fog_end,
            _ => (fog_end * 2.2).min(camera.far),
        };
        self.globals.fog[3] = draw_far;
        let fog_octaves = (draw_far.max(froxel::NEAR * 2.0) / froxel::NEAR).log2();
        let fog_layers = froxel::SIZE.2 as f32;
        self.globals.fog_grid[0] = fog_layers / fog_octaves;
        self.globals.fog_grid[1] = (froxel::NEAR * (fog_octaves / fog_layers).exp2()).recip();
        let mut clock = std::time::Instant::now();
        self.dynamic_instances.upload(&self.queue);
        self.grass_press.upload(&self.queue);
        let mut lap = |slot: usize, prof: &mut [f64; RENDER_PARTS]| {
            let now = std::time::Instant::now();
            prof[slot] += (now - clock).as_secs_f64() * 1000.0;
            clock = now;
        };
        // Частицы кадра: билборды к камере (её право и верх).
        let (fwd, right) = (camera.forward(), camera.right());
        self.particles.pixel = 2.0 * (camera.fov_y().to_radians() * 0.5).tan() / self.size.1.max(1) as f32;
        // Только списки в пирамиде камеры и ближе границы отрисовки (у оригинала узел вне кадра не рисуется).
        let aspect_now = self.size.0 as f32 / self.size.1.max(1) as f32;
        let view_planes = side_planes(camera.view_proj(aspect_now));
        let ultra = self.graphics.lights == crate::graphics::Lights::Ultra;
        let up = fwd.cross(right).normalize_or(Vec3::Y);
        let mut pframe = self.particles.frame(camera.pos, right, up, Some((&view_planes, fwd, draw_far)), ultra);
        let airflow = self.airflow;
        self.globals.airflow = if self.graphics.improved_wind {
            if let Some(ground) = self.particles.ground() {
                self.wind_dust.draw(ground, camera.pos, fwd, right, up, airflow,
                    self.fog_seconds, self.wet.max(self.rain), &mut pframe);
            }
            [airflow.velocity.x, airflow.velocity.y, airflow.travel.x, airflow.travel.y]
        } else {
            self.wind_dust.clear();
            [0.0; 4]
        };
        // Знак фазы отличает режимы и при полном штиле.
        self.globals.wind[2] = if self.graphics.improved_wind {
            -1.0 - 2.0 * self.fog_seconds
        } else {
            (self.fog_seconds as f64 * 2.0).rem_euclid(std::f64::consts::TAU) as f32
        };
        lap(0, &mut self.prof);
        // Следы колёс — у оригинала с ландшафтом, до объектов; глубину они не пишут, так что рисуются первыми в кадре
        // частиц.
        // Декали на машинах — за ними: глубину тоже не пишут, а частицы (дым, огонь попаданий) ложатся поверх.
        // Клубы завесы — после частиц, от дальних к ближним (смешивание по альфе). Клуб у самой камеры — ровный слой на
        // весь экран, пелену и так дают дальние: он гаснет к расстоянию в половину своего размера и не рисуется.
        if let (Some(sys), false) = (self.smoke_system, self.smoke.is_empty()) {
            let mut puffs: Vec<(Vec3, f32, u32, f32)> = self
                .smoke
                .iter()
                .filter_map(|&(p, size, clr)| {
                    let d = p.distance(camera.pos);
                    let near = ((d - size * 0.5) / (size * 0.5)).clamp(0.0, 1.0);
                    let a = ((clr >> 24) as f32 * near) as u32;
                    (a > 2).then_some((p, size, (clr & 0x00ff_ffff) | a << 24, d))
                })
                .collect();
            puffs.sort_by(|a, b| b.3.total_cmp(&a.3));
            let items: Vec<(Vec3, f32, u32)> = puffs.into_iter().map(|(p, s, c, _)| (p, s, c)).collect();
            self.particles.billboards(sys, &items, right, fwd.cross(right).normalize_or(Vec3::Y), &mut pframe);
        }
        self.particle_pass.prepare(&self.device, &self.queue, &[&self.wheel_traces, &self.decals, &pframe]);
        // Полоса трассера шириной в несколько сантиметров, развёрнутая к камере.
        let mut tracer_vertices: Vec<[f32; 3]> = Vec::with_capacity(self.tracers.len() * 6);
        for &(a, b) in &self.tracers {
            let side = (b - a).cross(camera.pos - a).normalize_or_zero() * 0.04;
            let quad = [a - side, a + side, b + side, a - side, b + side, b - side];
            tracer_vertices.extend(quad.iter().map(|v| v.to_array()));
        }
        if !tracer_vertices.is_empty() {
            self.queue.write_buffer(&self.tracer_buffer, 0, bytemuck::cast_slice(&tracer_vertices));
        }
        lap(1, &mut self.prof);
        let aspect = self.size.0 as f32 / self.size.1 as f32;
        // Улучшенная вода в кадре — проход сцены делится надвое, под воду снимается преломление (`refraction.rs`).
        let refract_on = self.graphics.water_improved() && self.water.has_surface();
        let refract_rect = refract_on
            .then(|| self.water.screen_rect(camera.view_proj(aspect), camera.pos, camera.forward(), draw_far, self.size))
            .flatten();
        // Зеркальная сцена воды (`planar.rs`) нужна только там, где на экране вода: её читают по точке кадра, поэтому
        // нет воды в кадре — нет и прохода, а сам проход режется тем же прямоугольником (№196).
        let water_plane = (self.graphics.water_improved() && self.ssr_wanted() && refract_rect.is_some())
            .then(|| self.water.plane(camera, &view_planes, draw_far)).flatten();
        let mut rebind = self.refraction.ensure(&self.device, refract_on.then_some(self.size));
        if water_plane.is_some() {
            rebind |= self.water_reflection.ensure(&self.device, self.size);
        }
        if rebind {
            self.water.rebind(&self.device, &self.water_reflection.view, &self.refraction);
        }
        let refract = refract_rect.is_some();
        // Рябь от объектов в улучшенной воде (`ripples.rs`): показанные подвижные модели — с габаритами.
        let bodies = self
            .dynamic
            .iter()
            .zip(&self.dynamic_world)
            .enumerate()
            .filter(|(_, (m, _))| m.instance_count == 1)
            .map(|(i, (m, w))| (i, *w, m.bounds));
        self.water.ripple_frame(&self.queue, camera, bodies, refract);
        self.water.prepare(&self.queue, self.graphics.water, water_plane, refract);
        lap(2, &mut self.prof);
        self.globals.view_proj = camera.view_proj(aspect).to_cols_array_2d();
        self.globals.clip_origin = camera.projection(aspect).w_axis.into();
        self.globals.camera = camera.pos.extend(1.0).into();
        let contact_shadows = self.prepare_vehicle_sky(camera.pos).map(|(placements, rasters)| {
            let grids = self.vehicle_sky_grids;
            // SAFETY: работа владеет входными данными. Перед отправкой команд
            // join возвращает сетки и буферы, прочие команды записываются параллельно.
            unsafe { crate::worker::start(crate::worker::VEHICLE_SKY, move || vehicle_sky::Frame::project(rasters, placements, grids)) }
        });
        self.globals.forward = camera.forward().extend(0.0).into();
        // Ближний каскад — каждый кадр, средний и дальний — через кадр по очереди: у не перерисованного остаются и карта,
        // и матрица, с которой она нарисована, так что выборка с ней согласна. Дальние тени отстают на кадр (при 144 Гц —
        // 7 мс), а их запись стоила процессору и видеокарте почти половину теней. Камера прыгнула (катсцена, телепорт),
        // солнце сменилось или тени только что включились — перерисовываются все. В кадре с шагом мира очередной каскад
        // ждёт кадра без шага, но не больше двух кадров (№146): так шаг и запись теней реже сходятся в одном кадре.
        let far = cascade_splits(self.graphics.shadow_distance as f32);
        let shadow_quality = self.graphics.shadow_quality as u8 as f32;
        if self.globals.ao[3] != shadow_quality {
            self.shadows_drawn = false;
        }
        if far != self.cascade_far {
            self.cascade_far = far;
            self.shadows_drawn = false;
            for (i, f) in self.cascade_far.iter().enumerate() {
                self.globals.splits[i / 4][i % 4] = *f;
            }
            self.globals.splits[1][1] = self.cascade_far.len() as f32;
            self.globals.splits[1][2] = *self.cascade_far.last().unwrap();
        }
        let projection = (camera.fov_y(), aspect);
        if self.cascade_projection.replace(projection) != Some(projection) {
            self.shadows_drawn = false;
        }
        let cascades = self.cascades(camera, aspect);
        let cuts = self.cascade_cuts(camera, aspect, &cascades);
        self.frame_no += 1;
        let fwd_now = camera.forward();
        let mut redraw = vec![false; cascades.len()];
        let stepped = std::mem::take(&mut self.stepped);
        let mut last_redraw = None;
        for (i, cascade) in cascades.iter().enumerate() {
            let age = self.cascade_age[i];
            // Очередной в кадре с шагом пропущен — к следующему кадру ему два кадра, и он рисуется там.
            let due = i == 0 || age >= 2 || (!stepped && self.frame_no % 2 == (i % 2) as u64);
            // Солнце — с допуском (~0,3°): в плавной смене времени суток оно движется каждый шаг (№121), а каскады и
            // так перерисовываются через кадр.
            let jumped = self.cascade_cam[i].is_none_or(|(p, f, s)| p.distance(camera.pos) > CASCADE_MOVE || f.dot(fwd_now) < CASCADE_TURN_COS || s.dot(self.sun_dir) < 0.99999);
            redraw[i] = self.shadows_on && (due || jumped || !self.shadows_drawn);
            // При переиспользовании слоя размер текселя остаётся от его матрицы. Ночью он нужен источникам света.
            if redraw[i] || !self.shadows_on {
                self.globals.sun_texel[i / 4][i % 4] = 2.0 / (cascade.row(0).truncate().length().max(1e-6) * self.shadow_size as f32);
            }
            if redraw[i] {
                self.globals.shadow_vp[i] = cascade.to_cols_array_2d();
                let wind = self.globals.wind;
                let start = i * self.cascade_stride;
                self.cascade_params[start..start + 16].copy_from_slice(&cascade.to_cols_array());
                self.cascade_params[start + 16..start + CASCADE_PARAMS].copy_from_slice(&[wind[0], wind[1], 0.0, 1.0]);
                last_redraw = Some(i);
                self.cascade_cam[i] = Some((camera.pos, fwd_now, self.sun_dir));
            }
            self.cascade_age[i] = if redraw[i] { 0 } else { age.saturating_add(1) };
        }
        if let Some(last) = last_redraw {
            // Ближний каскад обновлён всегда. Пропущенные слои сохраняют прежнюю матрицу и ветер.
            let end = last * self.cascade_stride + CASCADE_PARAMS;
            self.queue.write_buffer(&self.cascade_buffer, 0, bytemuck::cast_slice(&self.cascade_params[..end]));
        }
        self.shadows_drawn = self.shadows_on;
        lap(3, &mut self.prof);
        // Солнца нет ночью (погода показывает звёзды, а свет «солнца» у неё — луна на горизонте; диск гаснет у горизонта
        // в `sky.wgsl`); в ненастье оно втрое тусклее — тучи текстуры неба закрывают его не везде.
        // Прежнее «гаснет, пока проявляются звёзды» убрано (issue #72): в переходе ночь ↔ утро солнце было полупрозрачным
        // и под звёздами, а в смене на весь цикл — часами.
        let sun = if !self.graphics.sun {
            0.0
        } else {
            1.0 - 0.65 * self.inclement
        };
        let samples = self.graphics.samples();
        let rays = self.graphics.ray_traced() && self.ray.is_some();
        if samples != self.samples || rays != self.rt_reflections {
            self.rt_reflections = rays;
            self.set_samples(samples);
        }
        if self.graphics.filtering != self.filtering {
            self.set_filtering(self.graphics.filtering);
        }
        // При трассировке и модели, и вода получают отражение из сцены лучей.
        let ssr_on = self.ssr_wanted();
        if self.ssr.ensure(&self.device, ssr_on.then_some(self.size)) {
            self.rebuild_globals_bind();
        }
        match self.ssr_camera.filter(|_| ssr_on && self.ssr.valid) {
            Some((vp, pos, fwd)) => {
                self.globals.prev_view_proj = vp.to_cols_array_2d();
                self.globals.prev_camera = pos.extend(1.0).into();
                self.globals.prev_forward = fwd.extend(0.0).into();
            }
            None => self.globals.prev_camera[3] = 0.0,
        }
        // Затенение окружения моделей (№307): карта прошлого кадра и камера, с которой она снята.
        let ao_power = self.ao_power();
        if self.ao.ensure(&self.device, (ao_power > 0.0).then_some(self.size)) {
            self.rebuild_globals_bind();
        }
        match self.ao.camera {
            Some((vp, pos)) => {
                self.globals.ao_view_proj = vp.to_cols_array_2d();
                self.globals.ao_camera = pos.extend(1.0).into();
                let step = ao::scale(self.size.1) as f32;
                self.globals.ao_frame = [self.size.0 as f32, self.size.1 as f32, step, step.recip()];
                let debug = std::env::var("EXM_DEBUG_AO").is_ok_and(|v| v == "1");
                self.globals.ao = [ao_power, debug as u8 as f32, ao::FAR, 0.0];
            }
            None => self.globals.ao = [0.0; 4],
        }
        self.globals.ao[3] = shadow_quality;
        if shadow_quality > 0.0 {
            self.globals.ao[2] = if contact_shadows.is_some() { ao::FAR } else { 0.0 };
        }
        // x — сила Ground Ambient (0 — выключен, 1 — 100%).
        let ambient = if self.graphics.lighting == crate::graphics::Lighting::Enhanced { self.graphics.lighting_power.clamp(crate::graphics::AMBIENT_MIN, crate::graphics::AMBIENT_MAX) as f32 * 0.01 } else { 0.0 };
        // z — отражения: 0 кубическая, 1 небо, 2 SSR, 3 динамические, 4 трассировка (№208, №209).
        let reflections = if rays { 4.0 } else { self.graphics.reflections as u8 as f32 };
        self.globals.options = [ambient, sun, reflections, 0.0];
        let dynamic = !rays && self.graphics.reflections == crate::graphics::Reflections::Dynamic;
        if !dynamic {
            self.env_cube.reset();
        }
        // Кубы, которые увидят шейдеры кадра: `draw` ниже может закончить круг и положить новый (№250).
        let probe_at = self.env_probe.map_or(camera.pos, |(p, _)| p);
        (self.globals.probe, self.globals.probe_b) = dynamic.then(|| self.env_cube.begin(probe_at)).flatten().unwrap_or_default();
        static MIRROR: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
        let mirror = *MIRROR.get_or_init(|| std::env::var("EXM_DEBUG_MIRROR").ok().and_then(|v| v.parse::<u8>().ok()).unwrap_or(0));
        let improved = self.graphics.lights != crate::graphics::Lights::Original;
        self.globals.trace = [
            self.globals.params[3].min(800.0),
            improved as u8 as f32,
            mirror as f32,
            self.graphics.high_materials as u8 as f32,
        ];
        // Дымка подхватывает свет уже у горизонта. Низкое солнце приподнимает слой плавно, и ночью подъём спадает.
        let sun_dir = self.sun_dir.normalize_or_zero();
        let horizon = ((sun_dir.y + 0.055) / 0.085).clamp(0.0, 1.0);
        let low_sun_fog = ((0.39 - sun_dir.y) / 0.34).clamp(0.0, 1.0);
        let daylight = horizon * horizon * (3.0 - 2.0 * horizon) * (1.0 - self.globals.blend[1]);
        let clear = 1.0 - 0.65 * self.inclement;
        let scatter = daylight * clear;
        self.globals.fog_opts[3] = scatter * low_sun_fog * low_sun_fog * (3.0 - 2.0 * low_sun_fog);
        // x — 0 оригинальный, 1 «Высокое», 2 «Ультра» (сетка воздуха, №210).
        self.globals.fog_opts[0] = match self.graphics.fog {
            crate::graphics::Fog::Original => 0.0,
            crate::graphics::Fog::Volumetric => 1.0,
            crate::graphics::Fog::Froxel => 2.0,
        };
        self.globals.update_fog_layers();
        if self.froxel.ensure(&self.device, self.graphics.fog == crate::graphics::Fog::Froxel) {
            self.rebuild_globals_bind();
        }
        // Тени рельефа (№233) — только под переопределённое солнце: под солнце карты они уже в лайтмапе.
        if self.terrain_shadow.ensure(&self.device, self.graphics.sun_override) {
            self.rebuild_globals_bind();
        }
        // В ненастье туман заметнее подхватывает солнечный свет (№388). Высота дымки по-прежнему берётся из `scatter`.
        self.globals.fog_opts[2] = daylight * (1.0 - 0.45 * self.inclement);
        // Объёмные облака (№226): режим определяет карту покрытия; цвет неба и
        // толщина слоя — с прежними облаками по доле плавной смены, как карта. Солнце в облаках — как в тумане.
        let placement = self.graphics.vol_clouds.then_some(self.graphics.cloud_placement)
            .filter(|&mode| mode == CloudPlacement::Random || self.clouds_view.is_some());
        let vol = placement.is_some();
        // Снос облаков — купол, тени от облаков и карта объёмных облаков вместе.
        self.globals.weather[0] = self.clouds_offset * if vol { VOL_CLOUDS_DRIFT } else { 1.0 };
        if placement != self.cloud_placement {
            self.set_vol_clouds(placement);
        }
        if self.vclouds.ensure(&self.device, &self.queue, vol) {
            self.rebind_sky();
        }
        let (cur_sky, prev_sky) = self.cloud_skies;
        let fade = self.globals.blend[0].clamp(0.0, 1.0);
        let clear = std::array::from_fn::<f32, 3, _>(|i| prev_sky.clear[i] + (cur_sky.clear[i] - prev_sky.clear[i]) * fade);
        let vol_slab = vclouds::layer(self.globals.fog_opts[1], self.globals.clouds[2], prev_sky.thickness + (cur_sky.thickness - prev_sky.thickness) * fade);
        let cloud_range = self.sky_width * 0.3535;
        self.globals.vclouds = if vol { [1.0, 0.5 * (vol_slab.0 + vol_slab.1), vclouds::period(cloud_range), cloud_range] } else { [0.0; 4] };
        // w — снос облаков ветром, м (`m_cloudsOffset` в метрах): карта облаков — в системе облаков (`vclouds.rs`).
        let vol_shift = self.globals.weather[0] / self.globals.clouds[1].max(1.0e-9);
        self.globals.vsky = [clear[0], clear[1], clear[2], vol_shift];
        // Прежняя и новая карты объёмных облаков и доля новой (№309): набранная за круг карта сменяет их до записи кадра.
        self.globals.vblend = self.vclouds.advance();
        // Лужи (№319): мокрость и дождь погоды; опции нет (убрана пользователем 20.11.2026).
        // w — угол точки экрана (№323): кольца ряби не тоньше точки и гаснут, когда точка сравнима с клеткой капли.
        self.globals.puddles = [self.wet, self.rain, self.fog_seconds, self.particles.pixel];
        // Тени от облаков (№170) — там же, где тени погоды: ночью и без теней их нет, в плавной смене проявляются с
        // тенями, у горизонта гаснут (слой облаков вдоль низкого солнца уходил бы за километры). В ненастье — тоже
        // (№254, решение пользователя 12.11.2026): сплошной слой туч гасит солнце по своему покрытию, тени объектов
        // пропадают в режиме «Сильные». В режиме «Слабые» даже плотное облако снимает только 35% прямого света (№386).
        let (cloud_max, cloud_edge) = crate::graphics::CLOUD_SHADOWS[(self.graphics.cloud_shadows as usize).min(crate::graphics::CLOUD_SHADOWS.len() - 1)];
        let low_sun = ((sun_dir.y - 0.08) / 0.17).clamp(0.0, 1.0);
        self.globals.clouds[0] = if self.shadows_on { cloud_max * low_sun * self.globals.blend[2] } else { 0.0 };
        // С опцией узор купола привязан к миру (решение пользователя 05.11.2026) — и ночью, и в ненастье, чтобы небо не
        // прыгало при смене погоды (`clouds.w > 0`); без опции — как у оригинала, за камерой.
        self.globals.clouds[3] = cloud_edge;
        lap(4, &mut self.prof);
        // Источники света (`lights.rs`). Сила прожектора — `1,3 − CI_SPECULAR/255` (`ProjectorsServer::RenderItem`:
        // младший байт цвета погоды): днём 0,3, ночью ~1.
        let sources = self.light_sources(ultra);
        let strength = 1.3 - self.globals.specular[2];
        let air = self.graphics.fog == crate::graphics::Fog::Froxel;
        let (light_count, light_views, headlight_far, headlight_count) = self.lights.prepare(&self.queue, &sources, camera.pos, &view_planes, strength, improved, ultra, air);
        self.globals.forward[3] = headlight_far;
        self.globals.fog_grid[2] = (light_count - headlight_count) as f32;
        let sky_air = air && !ultra && light_count > headlight_count && self.sky.is_some();
        self.globals.fog_grid[3] = u8::from(sky_air) as f32;
        self.globals.lights = [light_count as f32, if improved { 2.0 } else { 1.0 }, lights::FADE_END, u8::from(ultra) as f32];
        self.town_fog.fill(&mut self.globals, &view_planes);
        self.queue.write_buffer(&self.globals_buffer, 0, bytemuck::bytes_of(&self.globals));
        // Проход вывода применяет яркость и дизеринг после всех постэффектов.
        let gamma = self.graphics.gamma();
        // Постэффекты: сцена сводится в текстуру прохода `post`, плёнка — после него в свою.
        let post_frame = self.post_frame;
        let sun_flare = self.sun_flare(sun_dir, aspect);
        let post_on = post_frame.any() || sun_flare[2] > 0.0 || self.graphics.chromatic_aberration;
        let blur_travel = if self.graphics.motion_blur {
            motion_blur::travel(self.driving_velocity)
        } else {
            Vec3::ZERO
        };
        let blur_on = blur_travel != Vec3::ZERO;
        if blur_on && self.motion_blur.is_none() {
            self.motion_blur = Some(motion_blur::MotionBlur::new(
                &self.device, SCENE_FORMAT, self.size, self.samples, &self.depth, &self.globals_layout, &self.material_layout,
            ));
        }
        let fxaa = self.graphics.fxaa();
        let scene_out = if post_on { &self.post_pass.scene } else { &self.grade.scene };
        lap(5, &mut self.prof);

        let mut encoder = self.device.create_command_encoder(&Default::default());
        // Сначала сцена со стороны солнца — в каждый каскад. Тени отбрасывают модели и обрывы;
        // тени рельефа уже нарисованы в лайтмапе, трава слишком мелкая. Без теней (ночь у погоды)
        // каскады не рисуются.
        // №266: каскады пишутся в потоке теней своим набором команд, пока этот поток пишет весь остальной кадр; набор
        // теней уходит видеокарте первым (`submit` ниже), так что всё, что их читает, видит их готовыми.
        let mut shadow_caches = std::mem::take(&mut self.shadow_bundles);
        let shadow_work = ShadowWork {
            device: &self.device,
            queue: &self.queue,
            layers: &self.shadow_layers,
            binds: &self.cascade_binds,
            cascades: &cascades,
            cuts: &cuts,
            redraw: &redraw,
            models: &self.models,
            dynamic: &self.dynamic,
            world: &self.dynamic_world,
            pipelines: [&self.shadow_depth_pipeline, &self.shadow_pipeline, &self.shadow_thin_pipeline],
            cliffs: &self.cliffs,
            identity: &self.identity,
        };
        let mut shadow_stats = None;
        let cascade_count = redraw.iter().filter(|&&r| r).count();
        let shadows_pending = if cascade_count > 0 {
            let (work, caches) = (&shadow_work, &mut shadow_caches);
            let mut marks = self.gpu_timer.as_mut().and_then(|t| t.shadow_marks(cascade_count));
            // SAFETY: `shadows_pending` ждётся ниже (`join` до `submit`) в этой же функции и не утекает.
            Some(unsafe {
                crate::worker::start(crate::worker::SHADOWS, move || {
                    let mut enc = work.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("sun shadows") });
                    if let Some(m) = marks.as_mut() { m.mark(&mut enc); }
                    let stats = encode_shadows(work, caches, &mut enc, marks);
                    (enc.finish(), stats)
                })
            })
        } else {
            if let Some(t) = self.gpu_timer.as_mut() { t.mark(&mut encoder, "начало"); }
            None
        };
        self.water.ripples.encode(&mut encoder);
        if let Some(t) = self.gpu_timer.as_mut() { t.mark(&mut encoder, "рябь воды"); }
        lap(6, &mut self.prof);
        if !light_views.is_empty() {
            let terrain = (&self.terrain_vertices, &self.terrain_indices, self.terrain_chunks.as_slice());
            self.lights.draw_shadows(&mut encoder, &self.queue, &self.shadow_pipeline, &self.models, &self.grass, &self.dynamic, &self.dynamic_group, &light_views, camera.pos, grass_far, terrain);
            if let Some(t) = self.gpu_timer.as_mut() { t.mark(&mut encoder, "тени источников света"); }
        }
        lap(7, &mut self.prof);
        // Горизонт рельефа (№233): только когда солнце ушло по азимуту, до всего, что читает тень солнца.
        if self.terrain_shadow.update(&self.device, &self.queue, &mut encoder, self.sun_dir) {
            if let Some(t) = self.gpu_timer.as_mut() { t.mark(&mut encoder, "тени рельефа"); }
        }
        // Сетка воздуха (№210): после теней солнца и источников, до сцены, которая её читает.
        if self.graphics.fog == crate::graphics::Fog::Froxel {
            let vp = Mat4::from_cols_array_2d(&self.globals.view_proj);
            self.froxel.draw(&self.device, &self.queue, &mut encoder, &self.globals_bind, vp, camera.pos, camera.forward(), draw_far, self.fog_seconds);
            if let Some(t) = self.gpu_timer.as_mut() { t.mark(&mut encoder, "туман"); }
            if light_count > 0 {
                self.froxel.draw_air_lights(&self.device, &mut encoder, &self.globals_bind, light_count > headlight_count, ultra);
                if let Some(t) = self.gpu_timer.as_mut() { t.mark(&mut encoder, "свет в тумане"); }
            }
            if sky_air {
                self.froxel.draw_sky_air(&mut encoder, &self.globals_bind);
                if let Some(t) = self.gpu_timer.as_mut() { t.mark(&mut encoder, "ореолы неба"); }
            }
        }
        // Объёмные облака (№226): очередные строки карты полусферы — до сцены, купол её читает.
        if vol {
            let sun = Vec3::from_slice(&self.globals.sun[..3]);
            let cover = (self.globals.clouds[1], self.globals.blend[0].clamp(0.0, 1.0));
            self.vclouds.draw(&self.device, &self.queue, &mut encoder, &self.globals_bind, camera.pos, vol_slab, cloud_range, scatter, vol_shift, self.calm_light, sun, cover);
            if let Some(t) = self.gpu_timer.as_mut() { t.mark(&mut encoder, "облака"); }
        }
        lap(8, &mut self.prof);
        // Куб окружения (№208) — очередные грани до кадра; лучи (№209) — сцена кадра.
        if dynamic {
            self.env_cube.draw(self, &mut encoder, self.env_probe.map(|(_, g)| g));
            if let Some(t) = self.gpu_timer.as_mut() { t.mark(&mut encoder, "куб окружения"); }
        }
        if rays {
            if let Some(mut ray) = self.ray.take() {
                let rebind = ray.update(self, &mut encoder, camera.pos, self.globals.trace[0]);
                self.ray = Some(ray);
                if rebind {
                    // Как `rebuild_globals_bind`, но полем: поток теней (№266) держит чтения других полей.
                    let bind = self.globals_group(&self.globals_buffer, true);
                    self.globals_bind = bind;
                }
            }
            if let Some(t) = self.gpu_timer.as_mut() { t.mark(&mut encoder, "сцена для лучей"); }
        }
        lap(9, &mut self.prof);
        if let Some(height) = water_plane {
            self.water_reflection.draw(self, &mut encoder, camera, height, refract_rect);
            if let Some(t) = self.gpu_timer.as_mut() { t.mark(&mut encoder, "отражение воды"); }
        }
        // Волны «Ультра» (`ocean.rs`) — только когда вода в кадре.
        if refract && self.graphics.water == crate::graphics::Water::Ultra {
            self.water.ocean.compute(&mut encoder);
            if let Some(t) = self.gpu_timer.as_mut() { t.mark(&mut encoder, "волны"); }
        }
        lap(10, &mut self.prof);
        // Силуэты обводимых узлов — до кадра, в маску: кайма потом рисуется только вне них.
        if !self.contours.is_empty() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("contour mask"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.contour.mask,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.contour.mask_pipeline);
            pass.set_bind_group(0, &self.globals_bind, &[]);
            self.draw_contours(&mut pass, None);
            drop(pass);
            if let Some(t) = self.gpu_timer.as_mut() { t.mark(&mut encoder, "маска обводки"); }
        }
        {
            // С постэффектами кадр сводится в их текстуру, иначе сразу в текстуру прохода вывода.
            let final_out = scene_out;
            let blur = self.motion_blur.as_mut().filter(|_| blur_on);
            let out = blur.as_ref().map_or(final_out, |blur| &blur.scene);
            let soft_glows = self.particle_pass.has_soft_glows();
            // Если цвет нужен только для вывода, сводим MSAA один раз после свечений.
            let resolve_before_overlays = !soft_glows || ssr_on || blur_on;
            let resolve_opaque = resolve_before_overlays || refract_rect.is_some();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.color.as_ref().unwrap_or(out),
                    resolve_target: self.color.as_ref().filter(|_| ao_power <= 0.0 && resolve_opaque).map(|_| out),
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(self.background), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &self.globals_bind, &[]);
            if let Some(t) = self.gpu_timer.as_mut() {
                t.mark_pass(&mut pass, "очистка");
            }

            let planes = side_planes(camera.view_proj(aspect));
            let far = draw_far;
            self.last_view = Some((planes, camera.pos, camera.forward(), far));
            self.last_camera = Some((camera.view_proj(aspect).inverse(), camera.pos));
            let visible: Vec<Vec<std::ops::Range<u32>>> = self
                .models
                .iter()
                .chain(&self.dynamic)
                .map(|m| visible_ranges(m, &planes, Some((camera.pos, camera.forward(), far))))
                .chain(self.grass.iter().map(|m| visible_ranges(m, &planes, Some((camera.pos, camera.forward(), grass_far)))))
                .collect();
            self.seen = visible.iter().take(self.models.len() + self.dynamic.len()).map(|r| !r.is_empty()).collect();
            static INSTANCES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *INSTANCES.get_or_init(|| std::env::var_os("EXM_PROFILE_INSTANCES").is_some()) {
                let all: u32 = self.models.iter().chain(&self.dynamic).chain(&self.grass).map(|m| m.instance_count).sum();
                let drawn: u32 = visible.iter().flatten().map(|r| r.end - r.start).sum();
                println!("экземпляров в кадре: {drawn} из {all}");
            }
            // Статика мира, подвижные, трава — по группам (непрозрачное: порядок на картинку не влияет), чтобы замер
            // видеокарты видел каждую.
            let groups: [(&[ModelGpu], usize, &'static str); 3] = [
                (&self.models, 0, "статика мира"),
                (&self.dynamic, self.models.len(), "подвижные модели"),
                (&self.grass, self.models.len() + self.dynamic.len(), "трава"),
            ];
            // Команды групп и земли — из кэша (`bundle.rs`, №197): вызовы стоили процессору при каждом закрытии прохода.
            let target = (Some(SCENE_FORMAT), DEPTH_FORMAT, self.samples);
            let ordered = self.grass_order.enabled || dense_end > 0.0;
            if ordered {
                let first = self.models.len() + self.dynamic.len();
                self.grass_order.update(&self.device, &self.queue, &self.grass, &visible[first..], camera.pos, grass_far, &planes);
            }
            for (gi, (group, first, label)) in groups.into_iter().enumerate() {
                if gi == 2 && ao_power > 0.0 {
                    // Сохраняем границу проходов MSAA перед травой. Без этого перехода глубины с AO
                    // на проверенной камере Rustic 0.0.18.25 терялся почти весь цвет сцены.
                    drop(pass);
                    if let Some(t) = self.gpu_timer.as_mut() {
                        t.mark(&mut encoder, if t.inside_passes { "завершение прохода моделей" } else { "проход моделей" });
                    }
                    self.ao.capture_models(&self.device, &mut encoder, &self.depth);
                    if let Some(t) = self.gpu_timer.as_mut() {
                        t.mark(&mut encoder, "глубина моделей для AO");
                    }
                    pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("scene after model depth"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: self.color.as_ref().unwrap_or(out),
                            resolve_target: self.color.as_ref().filter(|_| resolve_opaque).map(|_| out),
                            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.depth,
                            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                            stencil_ops: None,
                        }),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    });
                }
                let two_sided = if gi == 2 { &self.grass_pipeline } else { &self.model_pipeline_two_sided };
                let pipelines = [&self.model_pipeline, two_sided];
                let split_static = gi == 0 && self.static_profile.is_some();
                let label = if split_static { "статика: непрозрачная" } else { label };
                let opaque = self.opaque_model.as_ref().filter(|_| gi != 2);
                let foliage = self.foliage_model.as_ref().filter(|_| gi == 0);
                let bundle = if gi == 2 && ordered {
                    self.scene_bundles[gi].prepare(&self.device, label, target, &self.globals_bind, self.grass_order.commands(pipelines, &self.grass, dense_end))
                } else {
                    let commands = group_commands(pipelines, opaque, foliage, split_static.then_some(false), group, &visible[first..],
                        (gi != 2).then_some((&self.device, SCENE_FORMAT, self.samples)));
                    self.scene_bundles[gi].prepare(&self.device, label, target, &self.globals_bind, commands)
                };
                if let Some(o) = self.overdraw.as_mut() {
                    o.begin(&mut pass, gi);
                }
                pass.execute_bundles(std::iter::once(bundle));
                if let Some(o) = self.overdraw.as_ref() {
                    o.end(&mut pass);
                }
                if let Some(t) = self.gpu_timer.as_mut() {
                    t.mark_pass(&mut pass, label);
                }
                if let Some(cache) = self.static_profile.as_mut().filter(|_| split_static) {
                    let label = "статика: альфа-тест";
                    let commands = group_commands(pipelines, opaque, foliage, Some(true), group, &visible[first..],
                        Some((&self.device, SCENE_FORMAT, self.samples)));
                    let bundle = cache.prepare(&self.device, label, target, &self.globals_bind, commands);
                    if let Some(o) = self.overdraw.as_mut() {
                        o.begin(&mut pass, overdraw::STATIC_CUTOUT);
                    }
                    pass.execute_bundles(std::iter::once(bundle));
                    if let Some(o) = self.overdraw.as_ref() {
                        o.end(&mut pass);
                    }
                    if let Some(t) = self.gpu_timer.as_mut() {
                        t.mark_pass(&mut pass, label);
                    }
                }
                #[cfg(windows)]
                if gi != 2 {
                    game_material::draw(&mut pass, &self.device, SCENE_FORMAT, self.samples, group, &visible[first..],
                        (gi == 1).then_some(self.dynamic_world.as_slice()), &self.globals);
                }
            }
            // Земля — после непрозрачных моделей и травы: её шейдер (четыре тайла, лайтмап, тень 3×3) не тратится на
            // пиксели, которые они закрыли (ранний тест глубины). Непрозрачное с тестом глубины от порядка не зависит.
            let ground_ranges = chunk_ranges(&self.terrain_chunks, &planes, Some((camera.pos, camera.forward(), far)));
            let ground = std::iter::once(bundle::Cmd {
                pipeline: &self.terrain_pipeline,
                material: &self.terrain_bind,
                vertices: &self.terrain_vertices,
                indices: &self.terrain_indices,
                format: wgpu::IndexFormat::Uint32,
                instances: None,
                draws: bundle::Draws::Indices(&ground_ranges),
            });
            let bundle = self.scene_bundles[3].prepare(&self.device, "земля", target, &self.globals_bind, ground);
            if let Some(o) = self.overdraw.as_mut() {
                o.begin(&mut pass, 3);
            }
            pass.execute_bundles(std::iter::once(bundle));
            if let Some(o) = self.overdraw.as_ref() {
                o.end(&mut pass);
            }
            // `execute_bundles` сбросил состояние прохода.
            pass.set_bind_group(0, &self.globals_bind, &[]);
            if let Some(t) = self.gpu_timer.as_mut() {
                t.mark_pass(&mut pass, "земля");
            }
            // Небо — после всего непрозрачного, что пишет глубину (№294): его глубина — 1 (`clip.z = clip.w`), и тест
            // глубины пускает его только в незакрытые выборки, а не на весь экран под перекраску (купол, облака, ореолы
            // фонарей). Цвет тот же: непрозрачное его и так закрывало целиком, а незакрытые выборки (и прорехи покрытия
            // листвы) — фон, на который небо ложилось и раньше. До подложки дорог, полотна, воды, частиц — всего, что
            // глубину не пишет: они должны лечь поверх неба, как прежде. Обрывы ниже непрозрачны и пишут глубину.
            if let Some((bind, vertices, indices, count)) = &self.sky {
                pass.set_pipeline(&self.sky_pipeline);
                pass.set_bind_group(1, bind, &[]);
                pass.set_vertex_buffer(0, vertices.slice(..));
                pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint16);
                pass.draw_indexed(0..*count, 0, 0..1);
                if let (true, Some(stars)) = (self.show_stars, &self.stars) {
                    pass.set_pipeline(&self.stars_pipeline);
                    pass.set_bind_group(1, stars, &[]);
                    pass.draw_indexed(0..*count, 0, 0..1);
                }
            }
            if let Some(t) = self.gpu_timer.as_mut() {
                t.mark_pass(&mut pass, "небо");
            }

            lap(11, &mut self.prof);
            // Обрывы — непрозрачные, полотно дорог — поверх ландшафта со смешиванием.
            pass.set_vertex_buffer(1, self.identity.slice(..));
            // Под полотном дорог земля рисуется заново — с тенью, лежащей на дороге.
            pass.set_pipeline(&self.road_underlay_pipeline);
            pass.set_bind_group(1, &self.terrain_bind, &[]);
            for batch in &self.roads {
                pass.set_bind_group(2, &batch.bind_group.group, &[]);
                pass.set_vertex_buffer(0, batch.vertices.slice(..));
                pass.set_index_buffer(batch.indices.slice(..), wgpu::IndexFormat::Uint16);
                pass.draw_indexed(0..batch.index_count, 0, 0..1);
            }
            if let Some(t) = self.gpu_timer.as_mut() {
                t.mark_pass(&mut pass, "подложка дорог");
            }
            for (pipeline, batches) in [(&self.model_pipeline, &self.cliffs), (&self.road_pipeline, &self.roads)] {
                pass.set_pipeline(pipeline);
                for batch in batches {
                    pass.set_bind_group(1, &batch.bind_group.group, &[]);
                    pass.set_vertex_buffer(0, batch.vertices.slice(..));
                    pass.set_index_buffer(batch.indices.slice(..), wgpu::IndexFormat::Uint16);
                    pass.draw_indexed(0..batch.index_count, 0, 0..1);
                }
            }
            if let Some(t) = self.gpu_timer.as_mut() {
                t.mark_pass(&mut pass, "обрывы и полотно дорог");
            }

            if let Some(rect) = refract_rect {
                // Непрозрачное сведено в `out` — оно и глубина уходят под воду, потом сцена продолжается поверх.
                drop(pass);
                if let Some(t) = self.gpu_timer.as_mut() {
                    t.mark(&mut encoder, if t.inside_passes { "завершение непрозрачного прохода" } else { "непрозрачная сцена" });
                }
                let vp = camera.view_proj(aspect);
                self.refraction.draw(&self.device, &self.queue, &mut encoder, out, &self.depth, vp.inverse(), camera.pos, camera.forward(), rect);
                if let Some(t) = self.gpu_timer.as_mut() {
                    t.mark(&mut encoder, "преломление воды");
                }
                pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("scene over water"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: self.color.as_ref().unwrap_or(out),
                        resolve_target: self.color.as_ref().filter(|_| resolve_before_overlays).map(|_| out),
                        ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.depth,
                        depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                pass.set_bind_group(0, &self.globals_bind, &[]);
            }
            self.water.draw(&mut pass);
            if let Some(t) = self.gpu_timer.as_mut() {
                t.mark_pass(&mut pass, "вода");
            }
            if ssr_on || blur_on || soft_glows {
                // Сведённый кадр до плёнки и яркости — в историю следующего кадра, но до трассеров, частиц и обводки
                // (#70): они глубину не пишут, и в истории дым выхлопа стоял на глубине того, что за ним, — отражение
                // на машинах мерцало с каждой новой частицей. Проход сцены делится, как у преломления воды.
                // Свечения читают глубину как текстуру только в проходе без записи в неё.
                drop(pass);
                if let Some(t) = self.gpu_timer.as_mut() {
                    t.mark(&mut encoder, if t.inside_passes { "завершение прохода воды" } else { "сцена до частиц" });
                }
                if ssr_on {
                    let vp = camera.view_proj(aspect);
                    self.ssr.draw(&self.device, &self.queue, &mut encoder, out, &self.depth, vp.inverse(), camera.pos, camera.forward());
                    if let Some(t) = self.gpu_timer.as_mut() {
                        t.mark(&mut encoder, "история SSR");
                    }
                    self.ssr_camera = Some((vp, camera.pos, camera.forward()));
                }
                if let Some(blur) = blur {
                    let dynamic = self.models.len()..self.models.len() + self.dynamic.len();
                    blur.capture_mask(&self.device, &mut encoder, &self.depth, &self.globals_bind, &self.dynamic, &visible[dynamic]);
                    blur.draw(
                        &self.queue, &mut encoder, self.color.as_ref().unwrap_or(final_out),
                        camera, self.size, blur_travel, self.graphics.motion_blur_power,
                    );
                    if let Some(t) = self.gpu_timer.as_mut() {
                        t.mark(&mut encoder, "размытие при езде");
                    }
                }
                pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("scene overlays"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: self.color.as_ref().unwrap_or(final_out),
                        resolve_target: self.color.as_ref().map(|_| final_out),
                        ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.depth,
                        depth_ops: None,
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                pass.set_bind_group(0, &self.globals_bind, &[]);
            }
            if !tracer_vertices.is_empty() {
                pass.set_pipeline(&self.tracer_pipeline);
                pass.set_vertex_buffer(0, self.tracer_buffer.slice(..));
                pass.draw(0..tracer_vertices.len() as u32, 0..1);
            }
            // Частицы — после всего прозрачного (`RenderNodeSet` частиц): глубина не пишется.
            pass.set_bind_group(0, &self.globals_bind, &[]);
            self.particle_pass.draw(&mut pass);
            if let Some(t) = self.gpu_timer.as_mut() {
                t.mark_pass(&mut pass, "трассеры и частицы");
            }
            // Обводка — последней, поверх прозрачного и частиц (`RenderContouredNodes` после оверлеев).
            if !self.contours.is_empty() {
                pass.set_pipeline(&self.contour.outline_pipeline);
                pass.set_bind_group(0, &self.globals_bind, &[]);
                for slot in 0..contour::SLOTS {
                    self.draw_contours(&mut pass, Some(slot));
                }
            }
        }
        if let Some(t) = self.gpu_timer.as_mut() {
            let label = if t.inside_passes { "обводка и завершение сцены" } else { "сцена" };
            t.mark(&mut encoder, label);
        }
        if !ssr_on {
            self.ssr_camera = None;
        }
        // Затенение по глубине, снятой до травы. Теперь старую карту можно перезаписать.
        if ao_power > 0.0 {
            self.ao.draw(&self.queue, &mut encoder, camera, self.size);
            if let Some(t) = self.gpu_timer.as_mut() {
                t.mark(&mut encoder, "затенение окружения");
            }
        }
        lap(12, &mut self.prof);
        // Сумеречные лучи — после истории SSR (воздух между камерой и предметом не отражается), до постэффектов: блум
        // берёт и их. Без теней погоды (ночь, ненастье) каскадов нет — нет и лучей.
        let rays = self.god_rays_color(&camera, aspect);
        if let Some((color, strength)) = rays {
            self.god_rays.ensure(&self.device, self.size);
            let vp = camera.view_proj(aspect);
            self.god_rays.draw(&self.device, &self.queue, &mut encoder, scene_out, &self.depth, self.terrain_shadow.heights(), &self.globals_bind, vp.inverse(), camera.pos, camera.forward(), color, strength, self.rays_player, Vec3::from_slice(&self.globals.sun[..3]));
            if let Some(t) = self.gpu_timer.as_mut() {
                t.mark(&mut encoder, "сумеречные лучи");
            }
        }
        lap(13, &mut self.prof);
        if post_on {
            let out = if post_frame.film.is_some() {
                &self.film.scene
            } else {
                &self.grade.scene
            };
            self.post_pass.draw(&self.device, &self.queue, &mut encoder, out, &post_frame, &self.graphics, sun_flare, 0.5 / (0.5 * camera.fov_y().to_radians()).tan());
            if let Some(t) = self.gpu_timer.as_mut() {
                t.mark(&mut encoder, "постэффекты");
            }
        }
        if let Some(film) = &post_frame.film {
            self.film.draw(&self.device, &self.queue, &mut encoder, &self.grade.scene, film, post_frame.sepia_film);
            if let Some(t) = self.gpu_timer.as_mut() {
                t.mark(&mut encoder, "плёнка");
            }
        }
        if !self.ui.sprites.is_empty() {
            self.draw_previews(&mut encoder);
            if let Some(t) = self.gpu_timer.as_mut().filter(|_| !self.previews.is_empty()) {
                t.mark(&mut encoder, "окна с моделями");
            }
        }
        self.grade.prepare(&self.queue, gamma, fxaa);
        self.ui.prepare_draw(&self.device, &self.queue);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("grade and ui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target, resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            self.grade.draw(&mut pass);
            if let Some(t) = self.gpu_timer.as_mut() {
                t.mark_pass(&mut pass, "яркость и вывод сцены");
            }
            self.ui.draw_prepared(&mut pass);
        }
        if let Some(t) = self.gpu_timer.as_mut() {
            t.resolve(&mut encoder);
        }
        if let Some(o) = self.overdraw.as_ref() {
            o.resolve(&mut encoder);
        }
        lap(14, &mut self.prof);
        let shadow_buffer = shadows_pending.map(|p| {
            let (buffer, stats) = p.join();
            shadow_stats = Some(stats);
            buffer
        });
        lap(15, &mut self.prof);
        drop(shadow_work);
        self.shadow_bundles = shadow_caches;
        if let Some(s) = shadow_stats {
            self.shadow_packing_prof += s.packing;
            self.shadow_draws += s.draws;
            self.shadow_bundle_builds += s.builds;
            self.shadow_bundle_hits += s.hits;
            for (sum, ms) in self.cascade_prof.iter_mut().zip(s.cascade_ms) {
                *sum += ms;
            }
        }
        if let Some(pending) = contact_shadows {
            let frame = pending.join();
            self.vehicle_sky_rasters = frame.rasters;
            self.vehicle_sky_grids = frame.grids;
            self.queue.write_buffer(&self.vehicle_sky_buffer, 0, bytemuck::cast_slice(&frame.projections));
            self.prof[18] += frame.ms;
        }
        lap(17, &mut self.prof);
        let submission = self.queue.submit(shadow_buffer.into_iter().chain(std::iter::once(encoder.finish())));
        if let Some(t) = self.gpu_timer.as_mut() { t.submitted(); }
        lap(16, &mut self.prof);
        submission
    }
}

/// Что нужно записи каскадов теней солнца — одни чтения из `Renderer` (№266: пишется в потоке теней).
struct ShadowWork<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    layers: &'a [wgpu::TextureView],
    binds: &'a [wgpu::BindGroup],
    cascades: &'a [Mat4],
    /// Что рисовать в каждый каскад (`Renderer::cascade_cuts`, №295).
    cuts: &'a [CascadeCut],
    redraw: &'a [bool],
    models: &'a [ModelGpu],
    dynamic: &'a [ModelGpu],
    world: &'a [Mat4],
    /// Глубина, обычный, тонкий (провода) — порядок `shadow::Cache::prepare`.
    pipelines: [&'a wgpu::RenderPipeline; 3],
    cliffs: &'a [BatchGpu],
    identity: &'a wgpu::Buffer,
}

/// Срез каскада теней (`Renderer::cascade_cuts`, №295): грани отбора клеток и ножницы в текселях карты.
struct CascadeCut {
    planes: Vec<glam::Vec4>,
    scissor: (u32, u32, u32, u32),
}

impl CascadeCut {
    /// Без среза: весь каскад.
    fn whole(size: u32) -> Self {
        CascadeCut { planes: Vec::new(), scissor: (0, 0, size, size) }
    }
}

/// Счётчики записи теней для стенда.
#[derive(Default)]
struct ShadowStats {
    packing: f64,
    draws: u64,
    builds: u64,
    hits: u64,
    cascade_ms: [f64; CASCADES],
}

/// Сцена со стороны солнца — в каждый перерисовываемый каскад. Тени отбрасывают модели и обрывы; тени рельефа уже
/// нарисованы в лайтмапе, трава слишком мелкая.
fn encode_shadows(w: &ShadowWork, caches: &mut [shadow::Cache], encoder: &mut wgpu::CommandEncoder, mut marks: Option<gputime::ShadowMarks>) -> ShadowStats {
    let mut st = ShadowStats::default();
    for (ci, ((layer, bind), cascade)) in w.layers.iter().zip(w.binds).zip(w.cascades).enumerate() {
        if !w.redraw[ci] {
            continue;
        }
        let cascade_clock = std::time::Instant::now();
        // Грани квадрата каскада и среза пирамиды камеры (№295).
        let cut = &w.cuts[ci];
        let planes: Vec<glam::Vec4> = side_planes(*cascade).into_iter().chain(cut.planes.iter().copied()).collect();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shadow"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: layer,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        // Видимые в каскаде модели — один раз: обычные, потом тонкие (провода). В дальнем каскаде провода нет:
        // тексель там 0,6 м, и расширенная тень легла бы полосой шире самого провода на экране.
        let shown: Vec<shadow::Shown<'_>> = w
            .models
            .iter()
            .filter(|m| m.casts_shadow && !m.thin_shadow)
            .map(|m| (false, None, m))
            .chain(w.dynamic.iter().enumerate().filter(|(_, m)| m.casts_shadow && !m.thin_shadow).map(|(h, m)| (false, Some(h), m)))
            .chain(w.models.iter().filter(|m| m.thin_shadow && ci + 1 < w.cascades.len()).map(|m| (true, None, m)))
            .map(|(thin, handle, m)| (thin, handle, m, visible_ranges(m, &planes, None)))
            .filter(|(_, _, _, r)| !r.is_empty())
            .collect();
        // Ножницы — состояние прохода: набор команд их не сбрасывает.
        let (x, y, sw, sh) = cut.scissor;
        pass.set_scissor_rect(x, y, sw, sh);
        let (bundle, draws, rebuilt, packing_ms) = caches[ci].prepare(w.device, w.queue, bind, w.pipelines, &shown, w.world);
        st.packing += packing_ms;
        st.draws += draws;
        if rebuilt { st.builds += 1; } else { st.hits += 1; }
        pass.execute_bundles(std::iter::once(bundle));
        // execute_bundles сбрасывает состояние прохода; обрывы ниже рисуются обычными командами.
        pass.set_bind_group(0, bind, &[]);
        pass.set_pipeline(w.pipelines[1]);
        pass.set_vertex_buffer(1, w.identity.slice(..));
        for batch in w.cliffs {
            pass.set_bind_group(1, &batch.bind_group.group, &[]);
            pass.set_vertex_buffer(0, batch.vertices.slice(..));
            pass.set_index_buffer(batch.indices.slice(..), wgpu::IndexFormat::Uint16);
            pass.draw_indexed(0..batch.index_count, 0, 0..1);
        }
        drop(pass);
        st.cascade_ms[ci] += cascade_clock.elapsed().as_secs_f64() * 1000.0;
        if let Some(m) = marks.as_mut() {
            m.mark(encoder);
        }
    }
    st
}

struct TextureCache {
    map: HashMap<PathBuf, (wgpu::TextureView, bool)>,
    white: wgpu::TextureView,
    /// Ровная карта нормалей (0,5; 0,5; 1) и чёрная кубическая карта — материалам без своих.
    flat: wgpu::TextureView,
    cube: wgpu::TextureView,
    cubes: HashMap<PathBuf, wgpu::TextureView>,
    /// Кубическая карта уровня (`CUBEMAP` в `.ssl`, по умолчанию `lobbycube.dds`) — всем отражающим материалам.
    level_cube: PathBuf,
    #[cfg(windows)]
    game_fx: HashMap<String, Option<std::sync::Arc<game_material::Program>>>,
}

impl TextureCache {
    /// Ключ кэша: путь строчными (у фонового чтения — тот же).
    fn key(path: &Path) -> PathBuf {
        PathBuf::from(path.to_string_lossy().to_ascii_lowercase())
    }

    /// Текстура и признак «в ней есть осмысленная альфа».
    /// Кубическая карта (`texCUBE`); файл не кубический или не читается — чёрная.
    fn get_cube(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, path: &Path, stats: &mut Stats) -> wgpu::TextureView {
        let key = Self::key(path);
        if let Some(found) = self.cubes.get(&key) {
            return found.clone();
        }
        let view = match loader::take_texture(&key).unwrap_or_else(|| dds::load(path)) {
            Ok(tex) if tex.faces == 6 => upload_texture(device, queue, &tex),
            Ok(_) => self.cube.clone(),
            Err(_) => {
                stats.missing_textures.push(path.display().to_string());
                self.cube.clone()
            }
        };
        self.cubes.insert(key, view.clone());
        view
    }

    fn get(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, path: &Path, stats: &mut Stats) -> (wgpu::TextureView, bool) {
        let key = Self::key(path);
        if let Some(found) = self.map.get(&key) {
            return found.clone();
        }
        let entry = match loader::take_texture(&key).unwrap_or_else(|| dds::load(path)) {
            Ok(tex) => {
                let has_alpha = tex.has_alpha();
                (upload_texture(device, queue, &tex), has_alpha)
            }
            Err(_) => {
                stats.missing_textures.push(path.display().to_string());
                (self.white.clone(), false)
            }
        };
        self.map.insert(key, entry.clone());
        entry
    }
}

/// Купол неба: сетка 20x20, параболоид над камерой, прозрачность спадает к краю.
fn sky_dome(level: &Level) -> (Vec<SkyVertex>, Vec<u16>) {
    sky_dome_mesh(sky_dome_width(level.terrain.n as f32 / 16.0), level.sky_dome_height)
}

/// Сетка купола (`SetupSkyParams`): сторона `w`, высота в середине `height`.
fn sky_dome_mesh(w: f32, height: f32) -> (Vec<SkyVertex>, Vec<u16>) {
    let step = w * 0.05;
    let lerp_half = w * 0.3535;
    let (fade_start, fade_length) = (lerp_half * 0.25, lerp_half * 0.75);
    let mut vertices = Vec::with_capacity(SKY_GRID * SKY_GRID);
    for row in 0..SKY_GRID {
        for col in 0..SKY_GRID {
            let (dx, dz) = (col as f32 * step - w * 0.5, row as f32 * step - w * 0.5);
            let r2 = dx * dx + dz * dz;
            let alpha = 1.0 - ((r2.sqrt() - fade_start) / fade_length).clamp(0.0, 1.0);
            vertices.push(SkyVertex {
                pos: [dx, height - r2 / ATMO_RADIUS, dz],
                uv: [col as f32 * 0.25, row as f32 * 0.25],
                alpha,
            });
        }
    }
    let mut indices = Vec::with_capacity((SKY_GRID - 1) * (SKY_GRID - 1) * 6);
    for row in 0..SKY_GRID - 1 {
        for col in 0..SKY_GRID - 1 {
            let a = (row * SKY_GRID + col) as u16;
            let (b, c, d) = (a + 1, a + SKY_GRID as u16, a + SKY_GRID as u16 + 1);
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    sky_skirt(&mut vertices, &mut indices, w);
    (vertices, indices)
}

/// Обвес купола (№234, у оригинала нет): стенка вниз от края сетки и дно под камерой, прозрачные. Под краем купола
/// раньше был фон прохода — ровный цвет тумана `g.fog`, а край купола и далёкие горы с объёмным туманом берут
/// `fog_color_dir` (к солнцу — в цвет его света): при низком солнце между ними светлела полоса. Обвес с прозрачностью 0
/// даёт шейдеру неба туман своего направления (и ореол солнца) везде под куполом; без объёмного тумана — прежний фон.
fn sky_skirt(vertices: &mut Vec<SkyVertex>, indices: &mut Vec<u16>, w: f32) {
    let n = SKY_GRID;
    // Край сетки по кругу: верхний ряд, правый столбец, нижний ряд назад, левый столбец назад.
    let ring: Vec<usize> = (0..n - 1).map(|c| c)
        .chain((0..n - 1).map(|r| r * n + n - 1))
        .chain((0..n - 1).map(|c| (n - 1) * n + n - 1 - c))
        .chain((0..n - 1).map(|r| (n - 1 - r) * n))
        .collect();
    let base = vertices.len() as u16;
    for &i in &ring {
        let top = vertices[i];
        vertices.push(SkyVertex { pos: top.pos, uv: top.uv, alpha: 0.0 });
        vertices.push(SkyVertex { pos: [top.pos[0], -w, top.pos[2]], uv: top.uv, alpha: 0.0 });
    }
    let k = ring.len() as u16;
    for j in 0..k {
        let (a, b) = (base + 2 * j, base + 2 * ((j + 1) % k));
        indices.extend_from_slice(&[a, a + 1, b, b, a + 1, b + 1]);
    }
    // Дно — по нижним вершинам углов.
    let corner = |j: usize| base + 2 * (j * (n - 1)) as u16 + 1;
    indices.extend_from_slice(&[corner(0), corner(1), corner(2), corner(0), corner(2), corner(3)]);
}

/// Сторона блока рельефа для отсечения, клеток сетки высот (`CELL` = 8 м): 256 м, как клетки экземпляров.
const TERRAIN_BLOCK: usize = 32;

/// Сетка рельефа: вершины, индексы и блоки индексов с шарами (№197: кадр и зеркальная сцена воды рисуют только блоки в
/// пирамиде камеры — раньше весь рельеф одним вызовом; на 2K вершины рельефа стоили до 0,3 мс в каждом проходе).
fn terrain_mesh(device: &wgpu::Device, level: &Level) -> (wgpu::Buffer, wgpu::Buffer, Vec<Chunk>) {
    let n = level.terrain.n;
    let heights = water::drawn_heights(level);
    let mut vertices = Vec::with_capacity(n * n * 3);
    for row in 0..n {
        for col in 0..n {
            vertices.extend_from_slice(&[col as f32 * CELL, heights[row * n + col], row as f32 * CELL]);
        }
    }
    let mut indices: Vec<u32> = Vec::with_capacity((n - 1) * (n - 1) * 6);
    let mut chunks = Vec::new();
    for row0 in (0..n - 1).step_by(TERRAIN_BLOCK) {
        for col0 in (0..n - 1).step_by(TERRAIN_BLOCK) {
            let start = indices.len() as u32;
            let (row1, col1) = ((row0 + TERRAIN_BLOCK).min(n - 1), (col0 + TERRAIN_BLOCK).min(n - 1));
            for row in row0..row1 {
                for col in col0..col1 {
                    let a = (row * n + col) as u32;
                    let (b, c, d) = (a + 1, a + n as u32, a + n as u32 + 1);
                    // Сверху (взгляд по -Y) обход по часовой: a -> c (на север) -> b (на восток).
                    indices.extend_from_slice(&[a, c, b, b, c, d]);
                }
            }
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for row in row0..=row1 {
                for &h in &heights[row * n + col0..=row * n + col1] {
                    lo = lo.min(h);
                    hi = hi.max(h);
                }
            }
            let min = Vec3::new(col0 as f32 * CELL, lo, row0 as f32 * CELL);
            let max = Vec3::new(col1 as f32 * CELL, hi, row1 as f32 * CELL);
            chunks.push(Chunk { range: start..indices.len() as u32, center: (min + max) * 0.5, radius: (max - min).length() * 0.5 });
        }
    }
    // Дно под водой за краем карты (#71) — своим блоком.
    let pieces = water::beyond_edge(&level.water, |x, z| level.terrain.height(x, z));
    let (more, more_indices) = water::seabed_beyond(level, &heights, &pieces, (vertices.len() / 3) as u32);
    if !more_indices.is_empty() {
        let (mut min, mut max) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for p in more.chunks_exact(3) {
            min = min.min(Vec3::new(p[0], p[1], p[2]));
            max = max.max(Vec3::new(p[0], p[1], p[2]));
        }
        let start = indices.len() as u32;
        indices.extend_from_slice(&more_indices);
        chunks.push(Chunk { range: start..indices.len() as u32, center: (min + max) * 0.5, radius: (max - min).length() * 0.5 });
    }
    vertices.extend_from_slice(&more);
    (vertex_buffer(device, &vertices), index_buffer(device, &indices), chunks)
}

/// Поверхность воды: вершины, индексы, число индексов.
pub(crate) type WaterMesh = (wgpu::Buffer, wgpu::Buffer, u32);

/// Сетка воды тайла: вершины через `TILE / 8` (4 м) позволяют шейдеру приподнимать поверхность волн.
const WATER_GRID: usize = 8;

/// Вершины (`[x, y, z]`) и индексы воды: в каждом тайле с водой сетка `WATER_GRID`² квадратов на общих вершинах
/// (№267: раньше 6 своих вершин на квадрат — 4,6 КБ на тайл, карта 256×256 из воды просила буфер 302 МБ при пределе
/// 256 МБ). Треугольники и их порядок прежние.
fn water_geometry(water: &crate::level::Water) -> (Vec<f32>, Vec<u32>) {
    const ROW: usize = WATER_GRID + 1;
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    for row in 0..water.side {
        for col in 0..water.side {
            let level_q = water.levels[row * water.side + col];
            if level_q == 0 {
                continue;
            }
            let y = level_q as f32 * WATER_STEP;
            let (x0, z0) = (col as f32 * TILE, row as f32 * TILE);
            let base = (vertices.len() / 3) as u32;
            for dz in 0..ROW {
                for dx in 0..ROW {
                    // Целые метры — точны в f32, общая вершина та же, что у каждого из соседних квадратов.
                    let step = TILE / WATER_GRID as f32;
                    vertices.extend_from_slice(&[x0 + dx as f32 * step, y, z0 + dz as f32 * step]);
                }
            }
            for dz in 0..WATER_GRID {
                for dx in 0..WATER_GRID {
                    let at = |x: usize, z: usize| base + (z * ROW + x) as u32;
                    let (a, b, c, d) = (at(dx, dz), at(dx, dz + 1), at(dx + 1, dz), at(dx + 1, dz + 1));
                    indices.extend_from_slice(&[a, b, c, c, b, d]);
                }
            }
        }
    }
    (vertices, indices)
}

fn water_mesh(device: &wgpu::Device, level: &Level) -> Option<WaterMesh> {
    let (vertices, indices) = water_geometry(&level.water);
    if indices.is_empty() {
        return None;
    }
    Some((vertex_buffer(device, &vertices), index_buffer(device, &indices), indices.len() as u32))
}

/// Лужи (№319): на каких видах тайлов палитры карты стоит вода — бит на номер (до 256, первый канал текстуры индексов тайлов). Тип
/// грунта — как у физики (`Physics::load_soil`): `TilesProps.xml`, свой `type` тайла, неизвестный — трава. Вода стоит
/// на земле и камне (`GROUND_GENERAL`, `ROCK_GENERAL`: грунт, бетон, асфальт), траву и песок она пропитывает.
fn puddle_tiles(game: &Game, level: &Level) -> [[u32; 4]; 2] {
    let mut bits = [[0u32; 4]; 2];
    for (i, _) in crate::puddles::water_tiles(game, level).iter().enumerate().take(256).filter(|(_, &w)| w) {
        bits[i / 128][(i / 32) % 4] |= 1 << (i % 32);
    }
    bits
}

fn tile_index_texture(device: &wgpu::Device, queue: &wgpu::Queue, level: &Level) -> wgpu::TextureView {
    let n = level.tiles.side;
    let side = n as u32;
    // Рельеф смешивает палитру четырёх соседей. Один тексель содержит
    // весь квадрат 2×2, а его первый канал остаётся индексом для лучей.
    let cells = &level.tiles.cells;
    let mut quads = Vec::with_capacity(cells.len());
    for y in 0..n {
        let next_y = (y + 1).min(n - 1);
        for x in 0..n {
            let next_x = (x + 1).min(n - 1);
            quads.push([
                cells[y * n + x], cells[y * n + next_x],
                cells[next_y * n + x], cells[next_y * n + next_x],
            ]);
        }
    }
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("tile index"),
                size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Uint,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&quads),
        )
        .create_view(&Default::default())
}

/// Сетка высот рельефа (`displace.bin`, вершины через `CELL`): по ней подложка дороги находит землю за полотном.
fn height_texture(device: &wgpu::Device, queue: &wgpu::Queue, level: &Level) -> wgpu::TextureView {
    let n = level.terrain.n as u32;
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("heights"),
                size: wgpu::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&level.terrain.heights),
        )
        .create_view(&Default::default())
}

/// Низины для луж (№319, решение пользователя 19.11.2026: в 0.0.14.8 лужи ложились и на выпуклости рельефа и дорог):
/// узел сетки высот ниже средней окрестности ±[`BASIN_RADIUS`] узлов — 1, выше — 0, ровное — немного (вода стоит
/// и в ровных колеях, но меньше). Вода собирается в низинах; одна выборка с фильтрацией на точку, и для полотна дорог
/// (лежит на рельефе) — тоже. Строки — по z, столбцы — по x, как `height_texture`.
fn puddle_basin_texture(device: &wgpu::Device, queue: &wgpu::Queue, game: &Game, level: &Level) -> wgpu::TextureView {
    let n = level.terrain.n as u32;
    // Слой 0 — низина и наклон (`puddles::basin_map`), слой 1 — лужицы полотна дорог (`puddles::road_spot_cells`).
    // В `a` слоя 0 — держит ли грунт воду в узле (`Field::soil_map`): трава мокнет в луже, а её шейдер грунта не знает.
    let mut data = crate::puddles::basin_map(level.terrain.n, &level.terrain.heights);
    for (texel, soil) in data.chunks_exact_mut(4).zip(crate::puddles::Field::new(game, level).soil_map()) {
        texel[3] = soil;
    }
    data.extend(crate::puddles::road_spot_cells(level.terrain.n, &level.road_spots));
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("puddle basins"),
                size: wgpu::Extent3d { width: n, height: n, depth_or_array_layers: 2 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &data,
        )
        .create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() })
}

/// Палитра тайлов карты одним массивом текстур: слой = индекс в палитре.
fn tile_array_texture(device: &wgpu::Device, queue: &wgpu::Queue, game: &Game, level: &Level, stats: &mut Stats) -> wgpu::TextureView {
    let size = TILE_TEXTURE_SIZE;
    let layers = level.tiles.palette.len().max(1) as u32;
    let mip_count = size.ilog2() + 1;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tiles"),
        size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: layers },
        mip_level_count: mip_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for layer in 0..layers {
        let rgba = level
            .tiles
            .palette
            .get(layer as usize)
            .map(|name| game.root.join("data/tiles").join(name.replace('\\', "/")))
            .and_then(|path| match dds::load(&path) {
                Ok(tex) => Some(dds::resize_rgba(&tex.decode_rgba(), tex.width, tex.height, size)),
                Err(_) => {
                    stats.missing_textures.push(path.display().to_string());
                    None
                }
            })
            // Нет текстуры — нейтральный серый: tile * lightmap * 2 оставит чистый лайтмап.
            .unwrap_or_else(|| vec![128; (size * size * 4) as usize]);
        let mut mip_size = size;
        for (mip, data) in dds::build_mips(size, size, rgba).iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: mip as u32,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: layer },
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(mip_size * 4), rows_per_image: Some(mip_size) },
                wgpu::Extent3d { width: mip_size, height: mip_size, depth_or_array_layers: 1 },
            );
            mip_size = (mip_size / 2).max(1);
        }
    }
    texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() })
}

/// Направление взгляда по углам камеры (градусы): рыск 0 — на север (+Z).
pub fn look_dir(yaw: f32, pitch: f32) -> Vec3 {
    let (y, p) = (yaw.to_radians(), pitch.to_radians());
    Vec3::new(y.sin() * p.cos(), p.sin(), y.cos() * p.cos())
}

#[cfg(test)]
mod cascade_cut_tests {
    use super::*;
    use glam::Vec2;

    /// Оболочка — против часовой, замкнута, внутренние и повторные точки отброшены; каждая исходная точка — по
    /// внутреннюю сторону каждого ребра (на ней держится отбор каскадов, №295).
    #[test]
    fn convex_hull_keeps_every_point_inside() {
        let mut points = vec![
            Vec2::new(0.0, 0.0), Vec2::new(4.0, 0.0), Vec2::new(4.0, 3.0), Vec2::new(0.0, 3.0),
            Vec2::new(2.0, 1.0), Vec2::new(4.0, 0.0), Vec2::new(2.0, 0.0), Vec2::new(1.0, 2.5),
        ];
        let all = points.clone();
        let hull = convex_hull(&mut points);
        assert_eq!(hull.len(), 5, "{hull:?}");
        assert_eq!(hull.first(), hull.last());
        let area: f32 = hull.windows(2).map(|e| e[0].perp_dot(e[1])).sum::<f32>() * 0.5;
        assert!((area - 12.0).abs() < 1e-4, "площадь {area} — обход против часовой");
        for e in hull.windows(2) {
            let edge = (e[1] - e[0]).normalize();
            let inward = Vec2::new(-edge.y, edge.x);
            for p in &all {
                assert!(inward.dot(*p - e[0]) >= -1e-4, "{p:?} вне ребра {e:?}");
            }
        }
        assert!(convex_hull(&mut [Vec2::ZERO, Vec2::ONE, Vec2::ONE]).is_empty());
    }
}

#[cfg(test)]
mod water_mesh_tests {
    use super::*;

    /// Прежнее построение (до №267): 6 своих вершин на квадрат.
    fn old(water: &crate::level::Water) -> Vec<f32> {
        let mut vertices = Vec::new();
        for row in 0..water.side {
            for col in 0..water.side {
                let level_q = water.levels[row * water.side + col];
                if level_q == 0 {
                    continue;
                }
                let y = level_q as f32 * WATER_STEP;
                let (x0, z0) = (col as f32 * TILE, row as f32 * TILE);
                for dz in 0..8 {
                    for dx in 0..8 {
                        let (x, z) = (x0 + dx as f32 * TILE / 8.0, z0 + dz as f32 * TILE / 8.0);
                        let (x1, z1) = (x + TILE / 8.0, z + TILE / 8.0);
                        for (vx, vz) in [(x, z), (x, z1), (x1, z), (x1, z), (x, z1), (x1, z1)] {
                            vertices.extend_from_slice(&[vx, y, vz]);
                        }
                    }
                }
            }
        }
        vertices
    }

    #[test]
    fn indexed_water_same_triangles_and_fits() {
        // Край самой большой карты и тайлы разной высоты рядом: общие вершины — только внутри тайла.
        let side = 256;
        let levels = (0..side * side).map(|i| if i % 7 == 3 { 0 } else { 1 + (i % 5) as u16 * 40 }).collect();
        let water = crate::level::Water { side, levels };
        let (vertices, indices) = water_geometry(&water);
        let unrolled: Vec<f32> =
            indices.iter().flat_map(|&i| vertices[i as usize * 3..i as usize * 3 + 3].iter().copied()).collect();
        let before = old(&water);
        assert_eq!(unrolled.len(), before.len());
        assert!(unrolled.iter().zip(&before).all(|(a, b)| a.to_bits() == b.to_bits()), "треугольники воды другие");
        // Вся карта из воды укладывается в предел буфера wgpu по умолчанию (256 МБ).
        let full = 65536usize;
        let per_tile = |n: usize| n / (side * side - (0..side * side).filter(|i| i % 7 == 3).count());
        let (v, i) = (per_tile(vertices.len() * 4), per_tile(indices.len() * 4));
        assert!(full * v < 256 << 20 && full * i < 256 << 20, "вершины {} МБ, индексы {} МБ", full * v >> 20, full * i >> 20);
    }
}
