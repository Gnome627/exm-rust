//! Источники света — опция «Источники света» (`graphics::Lights`). У оригинала их два вида: точечный свет
//! (`SgPointLightSourceNode`, описание `<Light Radius Color Ttl>` в `LightsServer`) — фонари на столбах (объекты `LightObj`,
//! прототип `LightObject2` → `LS_LIGHT_TEST2`), и прожектор (`SgProjectorNode`, `<Projector Radius Texture>` в
//! `ProjectorsServer`) — пятно фар на точке `LP_PROJECTOR` кабины (эффекты `ET_PS_PROJECTOR_*` действия `RESERVED2`).
//!
//! «Оригинальные» — как `LightsServer::RenderItem` и `ProjectorsServer::RenderItem`: оверлей со смешиванием
//! `DESTCOLOR, ONE` поверх готового кадра (кадр × (1 + свет)), свет по вершине — `lslight.fx`, `objectlight.fx`,
//! `objectprojector.fx` CR, без теней. У нас — те же формулы в шейдерах моделей и земли (`light_sum` в `globals.wgsl`),
//! после тумана. «Улучшенные» — свет добавляется к цвету поверхности (текстура × свет) до тумана, с затуханием по
//! расстоянию, и предметы на его пути отбрасывают тень: фонарь — шесть граней кубической карты, фара — одна карта по её
//! конусу. «Ультра» берёт лучи с видимых `LP_LIGHT` и добавляет рельеф в карты этих лучей.
//!
//! Тени фонарей ([`POINT_SHADOWS`] ближайших): статика рисуется в свой кэш граней, когда фонарь получил место или рядом
//! сдвинулась статика (сбитый объект); пока рядом есть подвижные модели (машина под фонарём), грань кадра — копия кэша и
//! поверх подвижные, иначе остаётся прежняя. Все грани кадра — клетки одного атласа ([`TILES_X`] × [`TILES_Y`]), кэш
//! хранит только фонари. За кадр два прохода: кэш и кадр. Ближайшие фары обновляют тени каждый кадр. Отбрасывающие тень
//! экземпляры статики отбираются поштучно по шару света и пирамиде грани (у модели — копия матриц на процессоре).

use super::{side_planes, ModelGpu, DEPTH_FORMAT};
use crate::formats::{dds, gam, xml};
use crate::game::Game;
use glam::{Mat4, Vec3, Vec4};
use std::collections::HashMap;

/// Сколько источников уходит шейдерам за кадр (ближайшие к камере в её пирамиде).
pub const MAX_LIGHTS: usize = 128;
// Сетка XZ вокруг камеры, по 20 м на клетку. Четыре слова маски соответствуют 128 источникам.
const GRID_SIDE: usize = 32;
const GRID_CELL: f32 = 20.0;
const AIR_GRID_SIDE: usize = 8;
const AIR_GRID_FACES: usize = 6;
type LightMask = [u32; MAX_LIGHTS / 32];
const LIGHT_ARRAY_SIZE: usize = MAX_LIGHTS * std::mem::size_of::<GpuLight>();
const AIR_GRID_OFFSET: usize = LIGHT_ARRAY_SIZE + GRID_SIDE * GRID_SIDE * std::mem::size_of::<LightMask>();
const AIR_HEADLIGHTS_OFFSET: usize = AIR_GRID_OFFSET + AIR_GRID_FACES * AIR_GRID_SIDE * AIR_GRID_SIDE * std::mem::size_of::<LightMask>();
pub(super) const LIGHT_FRAME_SIZE: usize = AIR_HEADLIGHTS_OFFSET + std::mem::size_of::<LightMask>();
/// Сторона карты теней источника.
const SHADOW_SIZE: u32 = 512;
/// Фонарей с тенями (по шесть слоёв) и фар с тенями (по слою).
const POINT_SHADOWS: usize = 6;
const SPOT_SHADOWS: usize = 6;
// Динамические карты ближайших фар. Остальные сохраняют свои лучи без отдельной карты.
const HEADLIGHT_SHADOWS: usize = 8;
/// Граней кэша статики фонарей за кадр: фонарь, вошедший в ближайшие, набирает их за несколько кадров и до того
/// светит без тени (кэш фонаря целиком — ~1 мс процессора, несколько сразу давали кадр в 5 мс).
const CACHE_FACES_PER_FRAME: u32 = 2;
/// Все шесть граней кэша нарисованы.
const ALL_FACES: u8 = 0x3F;
const LAYERS: usize = POINT_SHADOWS * 6 + SPOT_SHADOWS + HEADLIGHT_SHADOWS;
/// Атлас карт теней: клеток по ширине и высоте (клетка = слой `LAYERS`, строками). Шейдер (`light_visibility`) делит так же.
const TILES_X: usize = 7;
const TILES_Y: usize = LAYERS.div_ceil(TILES_X);
/// Конец затухания света с расстоянием от камеры (`FadeEnd` шейдеров): `(g_projectorsFarDist − 0,5) · 128` при
/// `g_projectorsFarDist = 3` (`config.cfg`, `ProjectorsServer::RenderItem`); начало — 0,7 конца.
pub const FADE_END: f32 = 320.0;
/// Ближняя плоскость карт теней. Своя машина фару не закрывает не по расстоянию, а по принадлежности (`Source::group`):
/// прежние 2,5 м у фары гасили тень всего, что ближе (папоротник перед бампером терял тень, когда к нему подъезжали).
pub(super) const POINT_NEAR: f32 = 0.3;
const SPOT_NEAR: f32 = 0.1;
/// Сторона слоя массива текстур прожекторов.
const PROJECTOR_TEXTURE: u32 = 128;
/// Экземпляров статики в картах теней за кадр.
const CASTERS: usize = 16384;
/// Клетка сетки травы для отбора в карты теней, м.
const GRASS_CELL: f32 = 16.0;
/// Дальше этого от источника трава в его карту теней не идёт: её тень там уже не разглядеть, а кустиков на 80 м
/// конуса фары — тысячи.
const GRASS_SHADOW_REACH: f32 = 40.0;
/// Угол прожектора по вертикали (`ProjectorsServer::RenderItem`: `SetFovY(π/3)`).
const PROJECTOR_FOV: f32 = std::f32::consts::FRAC_PI_3;
const HEADLIGHT_ASPECT: f32 = 1.65;
pub const HEADLIGHT_REACH: f32 = 80.0;

pub fn is_headlight_lp(name: &str) -> bool {
    name.get(..8).is_some_and(|prefix| prefix.eq_ignore_ascii_case("LP_LIGHT"))
}

/// `LP_LIGHT` может лежать внутри стекла. Находим его переднюю поверхность вдоль оси фары.
/// Проверяем только меши кости стекла. Перекрытие остальными частями определяет глубина кадра.
pub fn headlight_glow_offset(model: &gam::Model, cfg: usize, name: &str) -> Option<f32> {
    let index = model.bones.iter().position(|bone| bone.name.eq_ignore_ascii_case(name))?;
    let lens = model.bones[index].parent;
    if lens < 0 {
        return None;
    }
    let lp = model.bone_matrix(index);
    let origin = lp.w_axis.truncate();
    let forward = lp.y_axis.truncate();
    model.meshes.iter().zip(model.visible_cfg(cfg))
        .filter(|(mesh, visible)| *visible && mesh.node == lens)
        .flat_map(|(mesh, _)| mesh.indices.chunks_exact(3).filter_map(move |tri| {
            let vertex = |i: u16| mesh.vertices.get(i as usize).map(|v| Vec3::from(v.pos));
            crate::breakage::ray_triangle(origin, forward, vertex(tri[0])?, vertex(tri[1])?, vertex(tri[2])?)
        }))
        .filter(|&t| t.is_finite() && t >= 0.0)
        .reduce(f32::max)
        .map(|t| t + 0.002) // 2 мм перед стеклом, чтобы глубина не совпадала с ним.
}

/// Точечный свет (`PointLightModel`): радиус и цвет. `Ttl` движок для узлов `LightObj` не применяет — фонари горят,
/// пока их не снимет погода или поломка столба.
#[derive(Clone, Copy, Debug)]
pub struct LightDesc {
    pub radius: f32,
    pub color: Vec3,
}

/// Прожектор (`ProjectorProto`): радиус, слой текстуры в массиве и её стороны (угол по горизонтали — по ним).
#[derive(Clone, Copy, Debug)]
pub struct ProjectorDesc {
    pub radius: f32,
    pub layer: u32,
    pub aspect: f32,
}

/// Описание источника: точечный, прожектор с текстурой или луч фары из модели.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Desc {
    Point(usize),
    Projector(usize),
    Headlight { radius: f32, model: usize, lens: i32 },
}

/// Источник кадра: номер узла, матрица, описание. Группа исключает свою машину из карты общего прожектора.
#[derive(Clone, Copy)]
pub struct Source {
    pub key: u64,
    pub at: Mat4,
    pub desc: Desc,
    pub group: Option<u32>,
    /// Множитель силы (накал фонаря в плавной смене времени суток).
    pub dim: f32,
}

/// Соседние параллельные лампы одной линзы дают общее пятно и одну карту глубины.
/// Точки целой и разбитой конфигураций отфильтрованы до объединения.
pub fn combine_headlights(sources: &mut Vec<Source>, first: usize) {
    const PAIR_RADIUS: f32 = 0.30;
    const PAIR_DIRECTION: f32 = 0.996;
    let strength = 2.0 / (sources.len() - first).max(2) as f32;
    let mut end = first;
    for i in first..sources.len() {
        let next = sources[i];
        let pos = next.at.w_axis;
        let dir = next.at.y_axis.truncate().normalize_or_zero();
        if let Some(pair) = sources[first..end].iter_mut().find(|s| {
            s.desc == next.desc && s.at.w_axis.distance_squared(pos) <= PAIR_RADIUS * PAIR_RADIUS
                && s.at.y_axis.truncate().normalize_or_zero().dot(dir) >= PAIR_DIRECTION
        }) {
            pair.dim += 1.0;
            pair.at.w_axis = pair.at.w_axis.lerp(pos, 1.0 / pair.dim);
        } else {
            sources[end] = next;
            end += 1;
        }
    }
    sources.truncate(end);
    for s in &mut sources[first..] {
        s.dim *= strength;
    }
}

/// Источник для шейдера (`globals.wgsl`, `Light`).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuLight {
    /// Место и радиус.
    pos: [f32; 4],
    /// Цвет и вид: 0 — точечный, 1 — прожектор.
    color: [f32; 4],
    /// Прожектор: куда светит и сила (`Intensity`).
    dir: [f32; 4],
    /// x — первый слой карты теней (−1 — без теней), y — слой текстуры прожектора (−1 — луч фары).
    info: [f32; 4],
    /// Прожектор: матрица «мир → его экран» (текстура пятна).
    vp: [[f32; 4]; 4],
}

/// Габариты света в плоскости земли. Эллиптическое пятно фары целиком лежит в её пирамиде.
fn light_bounds(light: &GpuLight) -> (Vec3, Vec3) {
    let pos = Vec3::from_array([light.pos[0], light.pos[1], light.pos[2]]);
    let r = light.pos[3];
    if light.color[3] < 0.5 {
        return (pos - Vec3::splat(r), pos + Vec3::splat(r));
    }
    let vp = Mat4::from_cols_array_2d(&light.vp).transpose();
    let dir = vp.w_axis.truncate();
    let edge = vp.x_axis.truncate().abs() / vp.x_axis.truncate().length_squared()
        + vp.y_axis.truncate().abs() / vp.y_axis.truncate().length_squared();
    (pos + ((dir - edge) * r).clamp(Vec3::splat(-r), Vec3::ZERO),
     pos + ((dir + edge) * r).clamp(Vec3::ZERO, Vec3::splat(r)))
}

fn light_grid(lights: &[GpuLight], eye: Vec3) -> Vec<LightMask> {
    let mut grid = vec![[0; MAX_LIGHTS / 32]; GRID_SIDE * GRID_SIDE];
    let cell = |x: f32| ((x + FADE_END) / GRID_CELL).floor() as i32;
    for (i, l) in lights.iter().enumerate() {
        let (lo, hi) = light_bounds(l);
        // Запас для округления на границе клетки при вычислениях на GPU.
        let lo = lo - eye - Vec3::splat(0.01);
        let hi = hi - eye + Vec3::splat(0.01);
        for z in cell(lo.z).max(0)..=cell(hi.z).min(GRID_SIDE as i32 - 1) {
            for x in cell(lo.x).max(0)..=cell(hi.x).min(GRID_SIDE as i32 - 1) {
                grid[z as usize * GRID_SIDE + x as usize][i / 32] |= 1 << (i % 32);
            }
        }
    }
    grid
}

/// Угловые клетки куба вокруг камеры. Для лучей тумана важны источники вдоль всего луча,
/// поэтому ограничиваем их направлением, а глубину по-прежнему проверяет шейдер.
fn air_light_grid(lights: &[GpuLight], eye: Vec3) -> Vec<LightMask> {
    let mut grid = vec![[0; MAX_LIGHTS / 32]; AIR_GRID_FACES * AIR_GRID_SIDE * AIR_GRID_SIDE];
    for (i, light) in lights.iter().enumerate() {
        let pos = Vec4::from_array(light.pos).truncate() - eye;
        let radius = light.pos[3];
        // Шар фонаря или объёмлющая пирамида прожектора. Дальняя грань стоит на расстоянии
        // радиуса вдоль оси, поэтому даже углы пятна с учётом крена попадают в пирамиду.
        let beam = (light.color[3] > 0.5).then(|| {
            let vp = Mat4::from_cols_array_2d(&light.vp).transpose();
            let axis = vp.w_axis.truncate();
            let right = vp.x_axis.truncate() * (radius / vp.x_axis.truncate().length_squared());
            let up = vp.y_axis.truncate() * (radius / vp.y_axis.truncate().length_squared());
            let far = pos + axis * radius;
            [pos, far + right + up, far + right - up, far - right + up, far - right - up]
        });
        let support = |normal: Vec3| {
            let farthest = match &beam {
                Some(points) => points.iter().map(|p| p.dot(normal)).fold(f32::NEG_INFINITY, f32::max),
                None => pos.dot(normal) + radius * normal.length(),
            };
            // Вычисление направления на GPU и координаты пирамиды округляются независимо.
            farthest >= -0.02
        };
        for axis in 0..3 {
            let depth = [Vec3::X, Vec3::Y, Vec3::Z][axis];
            let u = [Vec3::Y, Vec3::Z, Vec3::X][axis];
            let v = [Vec3::Z, Vec3::X, Vec3::Y][axis];
            for (sign, forward) in [depth, -depth].into_iter().enumerate() {
                if !support(forward) {
                    continue;
                }
                let strip_range = |side: Vec3| {
                    let edge = |j| 2.0 * j as f32 / AIR_GRID_SIDE as f32 - 1.0;
                    let start = (0..AIR_GRID_SIDE).find(|&j| support(forward * edge(j + 1) - side))?;
                    let end = (start..AIR_GRID_SIDE).rev().find(|&j| support(side - forward * edge(j)))?;
                    Some(start..=end)
                };
                let (Some(xs), Some(ys)) = (strip_range(u), strip_range(v)) else { continue };
                let face = (axis * 2 + sign) * AIR_GRID_SIDE * AIR_GRID_SIDE;
                for y in ys {
                    for x in xs.clone() {
                        grid[face + y * AIR_GRID_SIDE + x][i / 32] |= 1 << (i % 32);
                    }
                }
            }
        }
    }
    grid
}

/// Фонарь `LightObj`: модель узла (`ModelFile`: свет `LS_*` или эффект `ET_*`), место и узел, пока горит.
pub struct Lamp {
    pub model: String,
    pub at: Mat4,
    pub node: Option<u64>,
}

/// Место фонаря в картах теней.
#[derive(Clone, Copy)]
struct Slot {
    key: u64,
    at: Vec3,
    /// Грани (биты), чей кэш статики нарисован; грани кадра, в которых были подвижные модели.
    built: u8,
    dynamic: u8,
}

/// Клетка атласа к рисованию: в кэш статики или в карту кадра; с чего начать (очистить или скопировать кэш) и что
/// нарисовать поверх.
struct Op {
    origin: Vec3,
    cache: bool,
    layer: usize,
    vp: Mat4,
    copy: bool,
    statics: Vec<(usize, u32, u32)>,
    dynamics: Vec<usize>,
    terrain: Vec<std::ops::Range<u32>>,
    lens: Option<(usize, i32)>,
}

/// Очистка клетки атласа и копия клетки кэша в атлас кадра: треугольник во всю область вывода пишет глубину.
const BLIT: &str = r#"
@group(0) @binding(0) var cache: texture_depth_2d;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn clear() -> @builtin(frag_depth) f32 {
    return 1.0;
}

@fragment
fn copy(@builtin(position) p: vec4<f32>) -> @builtin(frag_depth) f32 {
    return textureLoad(cache, vec2<i32>(p.xy), 0);
}
"#;

/// Карта теней кадра: источник и его слои.
pub struct View {
    pos: Vec3,
    radius: f32,
    /// Фонарь: место в `slots`; фара — `None`.
    slot: Option<usize>,
    /// Боковые грани конуса фары (у фонаря — только шар).
    planes: Option<[Vec4; 4]>,
    /// Слои и матрицы «мир → карта».
    faces: Vec<(usize, Mat4)>,
    /// Машина фары: её части тени не отбрасывают.
    group: Option<u32>,
    /// Меши кости со стеклом фары пропускаются в её карте. Остальная машина может заслонить луч.
    lens: Option<(usize, i32)>,
}

pub struct LightPass {
    pub points: Vec<LightDesc>,
    pub projectors: Vec<ProjectorDesc>,
    by_id: HashMap<String, Desc>,
    /// Узлы света в мире (эффекты `start_node`, фонари): место и источники.
    pub world: HashMap<u64, (Mat4, Vec<Desc>)>,
    /// Фонари `LightObj` по своему номеру.
    pub lamps: HashMap<u64, Lamp>,
    pub lamps_on: bool,
    /// Накал фонарей (`Look::lamp_glow`).
    pub glow: f32,
    /// Источники заготовок эффектов по имени эффекта (пусто — эффект без света; не разбирать каждый кадр).
    prefab_lights: HashMap<String, Vec<Desc>>,
    /// Где сдвинулась статика с прошлых карт (`set_placement`): место и радиус — кэш фонарей рядом рисуется заново.
    moved: Vec<(Vec3, f32)>,
    slots: [Option<Slot>; POINT_SHADOWS],
    lights: wgpu::Buffer,
    faces: wgpu::Buffer,
    /// Атлас карт теней кадра и кэш статики граней фонарей (те же клетки).
    pub shadow_atlas: wgpu::TextureView,
    cache: wgpu::TextureView,
    clear_pipeline: wgpu::RenderPipeline,
    copy_pipeline: wgpu::RenderPipeline,
    terrain_pipeline: wgpu::RenderPipeline,
    copy_bind: wgpu::BindGroup,
    face_buffers: Vec<wgpu::Buffer>,
    /// Что записано в буфер матрицы каждой клетки (у фонарей матрицы не меняются — не писать каждый кадр).
    face_written: Vec<[f32; 20]>,
    face_binds: Vec<wgpu::BindGroup>,
    pub projector_texture: wgpu::TextureView,
    casters: wgpu::Buffer,
    /// Трава по клеткам [`GRASS_CELL`]: номера экземпляров каждого вида (в порядке `ModelGpu::cpu`).
    grass_cells: Vec<HashMap<(i32, i32), Vec<u32>>>,
    /// Вызовов отрисовки в картах теней с начала работы (замер).
    pub draws: u64,
}

/// `<Item id file>` серверов `LightsServer` и `ProjectorsServer` из `commonservers.xml` и `servers.xml` карты; первое
/// имя остаётся (`AddItem` с известным именем). Описание — корень файла или его ребёнок (`GetFirstChild`).
pub(crate) fn server_items(game: &Game, map_dir: Option<&std::path::Path>, server: &str, node: &str) -> Vec<(String, xml::Element)> {
    let mut paths = vec![game.root.join("data/models/commonservers.xml")];
    if let Some(d) = map_dir {
        paths.push(crate::level::map_file(d, "servers.xml"));
    }
    let mut out: Vec<(String, xml::Element)> = Vec::new();
    for p in paths {
        let Ok(doc) = xml::load(&p) else { continue };
        for s in std::iter::once(&doc).chain(doc.children.iter()).filter(|e| e.name == server) {
            for it in s.children_named("Item") {
                let (Some(id), Some(f)) = (it.attr("id"), it.attr("file")) else { continue };
                let id = id.trim().to_ascii_uppercase();
                if out.iter().any(|(i, _)| *i == id) {
                    continue;
                }
                match xml::load(&game.resolve(f.trim())) {
                    Ok(d) if d.name == node => out.push((id, d)),
                    Ok(d) => match d.child(node) {
                        Some(c) => out.push((id, c.clone())),
                        None => eprintln!("{server}: нет <{node}> в {f}"),
                    },
                    Err(e) => eprintln!("{server}: {f}: {e:#}"),
                }
            }
        }
    }
    out
}

impl LightPass {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, game: &Game, map_dir: Option<&std::path::Path>, face_layout: &wgpu::BindGroupLayout) -> LightPass {
        let mut points = Vec::new();
        let mut projectors = Vec::new();
        let mut by_id = HashMap::new();
        for (id, d) in server_items(game, map_dir, "LightsServer", "Light") {
            // Без атрибута — значения `LightsServer::AddItem`: радиус 10 (целый), цвет белый.
            let radius = d.attr("Radius").and_then(|v| v.trim().parse::<f32>().ok()).map_or(10.0, f32::trunc);
            let color = d.attr_floats("Color").filter(|c| c.len() >= 3).map_or(Vec3::ONE, |c| Vec3::new(c[0], c[1], c[2]));
            by_id.insert(id, Desc::Point(points.len()));
            points.push(LightDesc { radius, color });
        }
        // Текстуры прожекторов — одним массивом в свою сторону (у игры одна, `light_my_fire.dds`).
        let mut texels: Vec<u8> = Vec::new();
        for (id, d) in server_items(game, map_dir, "ProjectorsServer", "Projector") {
            let radius = d.attr("Radius").and_then(|v| v.trim().parse::<f32>().ok()).map_or(0.0, f32::trunc);
            let tex = d.attr("Texture").map(|t| game.resolve(t.trim())).and_then(|p| dds::load(&p).map_err(|e| eprintln!("прожектор {id}: {e:#}")).ok());
            let (layer, aspect) = match tex {
                Some(t) => {
                    let rgba = t.decode_rgba();
                    texels.extend(dds::resize_rgba(&rgba, t.width, t.height, PROJECTOR_TEXTURE));
                    ((texels.len() / (PROJECTOR_TEXTURE * PROJECTOR_TEXTURE * 4) as usize - 1) as u32, t.width as f32 / t.height.max(1) as f32)
                }
                None => (0, 1.0),
            };
            by_id.insert(id, Desc::Projector(projectors.len()));
            projectors.push(ProjectorDesc { radius, layer, aspect });
        }
        if texels.is_empty() {
            texels = vec![255; (PROJECTOR_TEXTURE * PROJECTOR_TEXTURE * 4) as usize];
        }
        let projector_layers = (texels.len() / (PROJECTOR_TEXTURE * PROJECTOR_TEXTURE * 4) as usize) as u32;
        let projector_texture = wgpu::util::DeviceExt::create_texture_with_data(
            device,
            queue,
            &wgpu::TextureDescriptor {
                label: Some("projectors"),
                size: wgpu::Extent3d { width: PROJECTOR_TEXTURE, height: PROJECTOR_TEXTURE, depth_or_array_layers: projector_layers },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &texels,
        )
        .create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });

        let storage = |label, size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: size as u64, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
        };
        let lights = storage("lights", LIGHT_FRAME_SIZE);
        let faces = storage("light faces", LAYERS * 64);
        let atlas = |label, rows| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: SHADOW_SIZE * TILES_X as u32, height: SHADOW_SIZE * rows as u32, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: DEPTH_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let shadow_atlas = atlas("light shadows", TILES_Y);
        let cache = atlas("light shadow cache", (POINT_SHADOWS * 6).div_ceil(TILES_X));
        let terrain_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("terrain light shadows"),
            source: wgpu::ShaderSource::Wgsl("
                struct Face { vp: mat4x4<f32>, origin: vec4<f32> }
                @group(0) @binding(0) var<uniform> face: Face;
                @vertex fn vs(@location(0) p: vec3<f32>) -> @builtin(position) vec4<f32> {
                    return face.vp * vec4<f32>(p - face.origin.xyz, 1.0);
                }
            ".into()),
        });
        let terrain_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("terrain light shadows"), bind_group_layouts: &[face_layout], push_constant_ranges: &[],
        });
        let terrain_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("terrain light shadows"),
            layout: Some(&terrain_layout),
            vertex: wgpu::VertexState { module: &terrain_shader, entry_point: Some("vs"), buffers: &[super::POSITION_LAYOUT], compilation_options: Default::default() },
            fragment: None,
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT, depth_write_enabled: true, depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: Default::default(),
                bias: wgpu::DepthBiasState { constant: 2, slope_scale: 2.5, clamp: 0.0 },
            }),
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let blit = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("light blit"), source: wgpu::ShaderSource::Wgsl(BLIT.into()) });
        let copy_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("light blit"),
            entries: &[super::texture_entry(0, wgpu::TextureViewDimension::D2, wgpu::TextureSampleType::Depth)],
        });
        let copy_bind = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("light blit"), layout: &copy_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&cache) }] });
        let blit_pipeline = |entry: &str, layouts: &[&wgpu::BindGroupLayout]| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("light blit"), bind_group_layouts: layouts, push_constant_ranges: &[] });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("light blit"),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &blit, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState { module: &blit, entry_point: Some(entry), targets: &[], compilation_options: Default::default() }),
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH_FORMAT, depth_write_enabled: true, depth_compare: wgpu::CompareFunction::Always, stencil: Default::default(), bias: Default::default() }),
                multisample: Default::default(),
                multiview: None,
                cache: None,
            })
        };
        let clear_pipeline = blit_pipeline("clear", &[]);
        let copy_pipeline = blit_pipeline("copy", &[&copy_layout]);
        // Матрица грани и `Cascade::wind` `shadow.wgsl` (xyz — начало координат, w = −1, без ветра).
        let face_buffers: Vec<wgpu::Buffer> = (0..LAYERS)
            .map(|_| device.create_buffer(&wgpu::BufferDescriptor { label: Some("light face"), size: 80, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }))
            .collect();
        let face_binds = face_buffers
            .iter()
            .map(|b| device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("light face"), layout: face_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: b.as_entire_binding() }] }))
            .collect();
        let casters = device.create_buffer(&wgpu::BufferDescriptor { label: Some("light casters"), size: (CASTERS * 64) as u64, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        LightPass {
            points,
            projectors,
            by_id,
            world: HashMap::new(),
            lamps: HashMap::new(),
            lamps_on: false,
            glow: 1.0,
            prefab_lights: HashMap::new(),
            moved: Vec::new(),
            slots: [None; POINT_SHADOWS],
            lights,
            faces,
            shadow_atlas,
            cache,
            clear_pipeline,
            copy_pipeline,
            terrain_pipeline,
            copy_bind,
            face_buffers,
            face_written: vec![[f32::NAN; 20]; LAYERS],
            face_binds,
            projector_texture,
            casters,
            grass_cells: Vec::new(),
            draws: 0,
        }
    }

    /// Сетка травы для карт теней (вызывается раз, когда трава загружена).
    pub(super) fn index_grass(&mut self, grass: &[ModelGpu]) {
        self.grass_cells = grass
            .iter()
            .map(|g| {
                let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
                for (i, m) in g.cpu.iter().enumerate() {
                    cells.entry(((m[12] / GRASS_CELL).floor() as i32, (m[14] / GRASS_CELL).floor() as i32)).or_default().push(i as u32);
                }
                cells
            })
            .collect();
    }

    /// Кустики травы в карту теней источника: по клеткам сетки не дальше [`GRASS_SHADOW_REACH`] от него, в пирамиде
    /// `planes` и не дальше дальности травы от камеры `eye` (дальше она не рисуется — и тени не даёт). Номер модели в
    /// ответе — `base + вид травы` (`draw_shadows` берёт её из травы).
    fn gather_grass(&self, grass: &[ModelGpu], base: usize, pos: Vec3, radius: f32, planes: &[Vec4; 4], eye: Vec3, grass_far: f32, matrices: &mut Vec<[f32; 16]>) -> Vec<(usize, u32, u32)> {
        let reach = radius.min(GRASS_SHADOW_REACH);
        let mut out = Vec::new();
        for (gi, g) in grass.iter().enumerate() {
            let Some(cells) = self.grass_cells.get(gi) else { continue };
            let start = matrices.len();
            let r = reach + g.radius;
            let (x0, x1) = (((pos.x - r) / GRASS_CELL).floor() as i32, ((pos.x + r) / GRASS_CELL).floor() as i32);
            let (z0, z1) = (((pos.z - r) / GRASS_CELL).floor() as i32, ((pos.z + r) / GRASS_CELL).floor() as i32);
            for cx in x0..=x1 {
                for cz in z0..=z1 {
                    for &i in cells.get(&(cx, cz)).into_iter().flatten() {
                        let a = &g.cpu[i as usize];
                        let c = Vec3::new(a[12], a[13], a[14]);
                        let rr = g.radius * Vec3::new(a[0], a[1], a[2]).length();
                        if c.distance(pos) > reach + rr || c.distance(eye) > grass_far || !planes.iter().all(|p| p.truncate().dot(c) + p.w >= -rr) {
                            continue;
                        }
                        if matrices.len() >= CASTERS {
                            break;
                        }
                        matrices.push(*a);
                    }
                }
            }
            if matrices.len() > start {
                out.push((base + gi, start as u32, (matrices.len() - start) as u32));
            }
        }
        out
    }

    /// Описание по имени узла сервера (`LS_LIGHT_TEST2`, `PS_PROJECTOR`).
    pub fn desc(&self, id: &str) -> Option<Desc> {
        self.by_id.get(&id.trim().to_ascii_uppercase()).copied()
    }

    /// Источники варианта `r` заготовки эффекта (`effects.xml`); без света — пусто.
    pub fn prefab(&mut self, lib: &crate::effects::Library, effect: &str, r: u32) -> Vec<Desc> {
        if let Some(v) = self.prefab_lights.get(effect) {
            if v.is_empty() {
                return Vec::new();
            }
        }
        let Some(p) = lib.prefab(effect) else {
            self.prefab_lights.insert(effect.to_string(), Vec::new());
            return Vec::new();
        };
        let all: Vec<Desc> = p.lights.iter().flatten().filter_map(|(id, _)| self.desc(id)).collect();
        self.prefab_lights.insert(effect.to_string(), all);
        p.light_ids(r).iter().filter_map(|(id, _)| self.desc(id)).collect()
    }

    fn radius(&self, d: Desc) -> f32 {
        match d {
            Desc::Point(i) => self.points[i].radius,
            Desc::Projector(i) => self.projectors[i].radius,
            Desc::Headlight { radius, .. } => radius,
        }
    }

    /// Источники кадра — шейдерам: ближайшие к камере в её пирамиде и не дальше конца затухания. С тенями
    /// (`shadows`) — места в картах теней: фонарь держит своё, пока остаётся среди ближайших. `strength` — сила
    /// прожектора (`1,3 − CI_SPECULAR/255`). Для воздуха возвращает также глубину до конца света фар и их число.
    pub fn prepare(&mut self, queue: &wgpu::Queue, sources: &[Source], eye: Vec3, planes: &[Vec4; 4], strength: f32, shadows: bool, ultra: bool, air: bool) -> (u32, Vec<View>, f32, u32) {
        let mut near: Vec<(f32, Source)> = sources
            .iter()
            .filter_map(|s| {
                let pos = s.at.w_axis.truncate();
                let r = self.radius(s.desc);
                let d = pos.distance(eye);
                (r > 0.0 && d - r < FADE_END && planes.iter().all(|p| p.truncate().dot(pos) + p.w >= -r)).then_some((d, *s))
            })
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.key.cmp(&b.1.key)));
        near.truncate(MAX_LIGHTS);

        // Фонари с тенями: ближайшие; кто уже на месте — остаётся, новые — на свободные.
        let mut slot_of: HashMap<u64, usize> = HashMap::new();
        if shadows {
            let chosen: Vec<u64> = near.iter().filter(|(_, s)| matches!(s.desc, Desc::Point(_))).map(|(_, s)| s.key).take(POINT_SHADOWS).collect();
            for s in self.slots.iter_mut() {
                if s.is_some_and(|s| !chosen.contains(&s.key)) {
                    *s = None;
                }
            }
            for key in chosen {
                let i = match self.slots.iter().position(|s| s.is_some_and(|s| s.key == key)) {
                    Some(i) => i,
                    None => {
                        let Some(i) = self.slots.iter().position(Option::is_none) else { continue };
                        self.slots[i] = Some(Slot { key, at: Vec3::NAN, built: 0, dynamic: 0 });
                        i
                    }
                };
                slot_of.insert(key, i);
            }
        } else {
            self.slots = [None; POINT_SHADOWS];
        }

        let mut gpu = Vec::with_capacity(near.len());
        let mut faces = vec![[0.0f32; 16]; LAYERS];
        let mut views = Vec::new();
        let mut spots = 0;
        let mut projectors = 0;
        let mut headlights = 0;
        for (_, s) in &near {
            let pos = s.at.w_axis.truncate();
            let mut l = GpuLight { pos: pos.extend(self.radius(s.desc)).into(), color: [0.0; 4], dir: [0.0; 4], info: [-1.0, 0.0, 0.0, 0.0], vp: Mat4::IDENTITY.to_cols_array_2d() };
            match s.desc {
                Desc::Point(i) => {
                    let d = self.points[i];
                    l.color = (d.color * s.dim).extend(0.0).into();
                    if let Some(&slot) = slot_of.get(&s.key) {
                        // Готовую карту при движении обновим целиком перед освещением кадра.
                        // Сброс здесь гасил тень на несколько кадров при каждом толчке ящика.
                        let base = slot * 6;
                        let proj = Mat4::perspective_lh(std::f32::consts::FRAC_PI_2, 1.0, POINT_NEAR, d.radius);
                        // Грани: +X, −X, +Y, −Y, +Z, −Z — так же их выбирает шейдер по главной оси.
                        let axes = [(Vec3::X, Vec3::Y), (Vec3::NEG_X, Vec3::Y), (Vec3::Y, Vec3::NEG_Z), (Vec3::NEG_Y, Vec3::Z), (Vec3::Z, Vec3::Y), (Vec3::NEG_Z, Vec3::Y)];
                        let mut list = Vec::with_capacity(6);
                        for (f, (fwd, up)) in axes.iter().enumerate() {
                            let vp = proj * Mat4::look_to_lh(pos, *fwd, *up);
                            faces[base + f] = vp.to_cols_array();
                            list.push((base + f, vp));
                        }
                        // Пока кэш граней не набран — без тени.
                        if self.slots[slot].is_some_and(|sl| sl.built == ALL_FACES) {
                            l.info[0] = base as f32;
                        }
                        views.push(View { pos, radius: d.radius, slot: Some(slot), planes: None, faces: list, group: None, lens: None });
                    }
                }
                Desc::Projector(_) | Desc::Headlight { .. } => {
                    let (radius, aspect, texture, lens) = match s.desc {
                        Desc::Projector(i) => {
                            let d = self.projectors[i];
                            (d.radius, d.aspect, d.layer as f32, None)
                        }
                        Desc::Headlight { radius, model, lens } => (radius, HEADLIGHT_ASPECT, -1.0, Some((model, lens))),
                        Desc::Point(_) => unreachable!(),
                    };
                    // Луч идёт по оси Y точки, у фары верх по −Z точки следует за креном машины.
                    let Some(dir) = s.at.y_axis.truncate().try_normalize() else { continue };
                    let world_up = if dir.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
                    let up = if lens.is_some() { (-s.at.z_axis.truncate()).normalize_or(world_up) } else { world_up };
                    let fov = if lens.is_some() { 2.0 * ((PROJECTOR_FOV * 0.5).tan() / aspect).atan() } else { PROJECTOR_FOV };
                    // №508. У фар и прожекторов считаем глубину относительно источника.
                    // В мировых координатах ошибки округления z и w дают полосы самозатенения.
                    let vp = Mat4::perspective_lh(fov, aspect, SPOT_NEAR, radius.max(SPOT_NEAR + 1.0)) * Mat4::look_to_lh(Vec3::ZERO, dir, up);
                    l.color = [1.0, 1.0, 1.0, 1.0];
                    l.dir = dir.extend(strength * s.dim).into();
                    l.info[1] = texture;
                    l.vp = vp.to_cols_array_2d();
                    if ultra {
                        let (lo, hi) = light_bounds(&l);
                        let center = (lo + hi) * 0.5;
                        let extent = (hi - lo) * 0.5;
                        if planes.iter().any(|p| p.truncate().dot(center) + p.w < -p.truncate().abs().dot(extent)) {
                            continue;
                        }
                    }
                    let has_shadow = shadows && if lens.is_some() { headlights < HEADLIGHT_SHADOWS } else { projectors < SPOT_SHADOWS };
                    if has_shadow {
                        let layer = POINT_SHADOWS * 6 + spots;
                        spots += 1;
                        projectors += usize::from(lens.is_none());
                        headlights += usize::from(lens.is_some());
                        faces[layer] = vp.to_cols_array();
                        l.info[0] = layer as f32;
                        views.push(View { pos, radius, slot: None, planes: Some(side_planes(vp * Mat4::from_translation(-pos))), faces: vec![(layer, vp)], group: s.group, lens });
                    }
                }
            }
            gpu.push(l);
        }
        let mut headlight_far: f32 = 0.0;
        let mut headlight_count = 0;
        if !gpu.is_empty() {
            queue.write_buffer(&self.lights, 0, bytemuck::cast_slice(&gpu));
            if ultra {
                let grid = light_grid(&gpu, eye);
                queue.write_buffer(&self.lights, LIGHT_ARRAY_SIZE as u64, bytemuck::cast_slice(&grid));
            }
            if air {
                let grid = air_light_grid(&gpu, eye);
                queue.write_buffer(&self.lights, AIR_GRID_OFFSET as u64, bytemuck::cast_slice(&grid));
                let mut headlights: LightMask = [0; MAX_LIGHTS / 32];
                for (i, light) in gpu.iter().enumerate().filter(|(_, l)| l.info[1] < 0.0) {
                    headlights[i / 32] |= 1 << (i % 32);
                    headlight_count += 1;
                    let pos = Vec4::from_array(light.pos).truncate();
                    // Дальше полной длины шара ни отрезок интеграла, ни точка ослабления не меняются.
                    headlight_far = headlight_far.max(pos.distance(eye) + light.pos[3]);
                }
                queue.write_buffer(&self.lights, AIR_HEADLIGHTS_OFFSET as u64, bytemuck::bytes_of(&headlights));
            }
        }
        if views.is_empty() {
            self.moved.clear();
        } else {
            queue.write_buffer(&self.faces, 0, bytemuck::cast_slice(&faces));
        }
        (gpu.len() as u32, views, headlight_far, headlight_count)
    }

    /// Кэш теней какого-то фонаря ещё набирается (`CACHE_FACES_PER_FRAME`).
    pub fn building(&self) -> bool {
        self.slots.iter().flatten().any(|s| s.built != ALL_FACES)
    }

    /// Экземпляр статики сдвинулся (`set_placement`): прежняя и новая матрицы, радиус модели.
    pub fn moved(&mut self, old: &[f32; 16], new: &[f32; 16], radius: f32) {
        if self.slots.iter().all(Option::is_none) {
            return;
        }
        for m in [old, new] {
            let m = Mat4::from_cols_array(m);
            let scale = m.x_axis.truncate().length().max(m.y_axis.truncate().length()).max(m.z_axis.truncate().length());
            if scale > 1e-6 {
                self.moved.push((m.w_axis.truncate(), radius * scale));
            }
        }
    }

    /// Экземпляры статики, отбрасывающие тень в карту источника в `pos` радиуса `radius`: шар экземпляра задевает шар
    /// света и пирамиду `planes`; свет внутри габаритов экземпляра (столб своего фонаря) — не тень. Матрицы — в
    /// `matrices`, возвращает (модель, начало, число).
    fn gather(models: &[ModelGpu], pos: Vec3, radius: f32, planes: &[Vec4; 4], skip_enclosing: bool, matrices: &mut Vec<[f32; 16]>) -> Vec<(usize, u32, u32)> {
        let inside = |c: Vec3, r: f32| c.distance(pos) <= r + radius && planes.iter().all(|p| p.truncate().dot(c) + p.w >= -r);
        let mut out = Vec::new();
        for (mi, m) in models.iter().enumerate().filter(|(_, m)| m.casts_shadow && !m.cpu.is_empty()) {
            let start = matrices.len();
            for c in m.chunks.iter().filter(|c| inside(c.center, c.radius)) {
                for i in c.range.clone() {
                    let a = &m.cpu[i as usize];
                    let mat = Mat4::from_cols_array(a);
                    let scale = mat.x_axis.truncate().length().max(mat.y_axis.truncate().length()).max(mat.z_axis.truncate().length());
                    if scale < 1e-6 || !inside(mat.w_axis.truncate(), m.radius * scale) {
                        continue;
                    }
                    if skip_enclosing {
                        let local = mat.inverse().transform_point3(pos);
                        if local.cmpge(m.bounds[0] - Vec3::splat(0.05)).all() && local.cmple(m.bounds[1] + Vec3::splat(0.05)).all() {
                            continue;
                        }
                    }
                    if matrices.len() >= CASTERS {
                        break;
                    }
                    matrices.push(*a);
                }
            }
            if matrices.len() > start {
                out.push((mi, start as u32, (matrices.len() - start) as u32));
            }
        }
        out
    }

    pub(super) fn invalidate_cached_shadows(&mut self) {
        for slot in self.slots.iter_mut().flatten() {
            slot.built = 0;
        }
    }

    /// Карты теней кадра. Фонарь: статика — в кэш граней, когда он получил место или рядом сдвинулась статика; грань с
    /// подвижными моделями (или с ними в прошлой карте) — копия кэша и поверх подвижные, остальные остаются. Фара —
    /// статика и подвижные в её конусе каждый кадр. Сначала проход кэша, потом проход кадра. Трава отбрасывает тень
    /// вместе со статикой — вырезом по альфе своей текстуры (`shadow.wgsl`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_shadows(&mut self, encoder: &mut wgpu::CommandEncoder, queue: &wgpu::Queue, pipeline: &wgpu::RenderPipeline, models: &[ModelGpu], grass: &[ModelGpu], dynamic: &[ModelGpu], groups: &HashMap<usize, u32>, views: &[View], eye: Vec3, grass_far: f32, terrain: (&wgpu::Buffer, &wgpu::Buffer, &[super::Chunk])) {
        let moved = std::mem::take(&mut self.moved);
        let mut matrices: Vec<[f32; 16]> = Vec::new();
        let mut ops = Vec::new();
        let mut budget = CACHE_FACES_PER_FRAME;
        let touches = |c: &super::Chunk, planes: &[Vec4; 4]| planes.iter().all(|p| p.truncate().dot(c.center) + p.w >= -c.radius);
        for v in views {
            let dynamics: Vec<usize> = dynamic
                .iter()
                .enumerate()
                .filter(|(_, m)| m.casts_shadow && m.instance_count == 1)
                .filter(|(i, _)| v.group.is_none() || groups.get(i) != v.group.as_ref())
                .filter(|(_, m)| m.chunks.first().is_some_and(|c| c.center.distance(v.pos) <= c.radius + v.radius && v.planes.is_none_or(|ps| touches(c, &ps))))
                .map(|(i, _)| i)
                .collect();
            let Some(slot) = v.slot else {
                let (layer, vp) = v.faces[0];
                let planes = v.planes.expect("плоскости прожектора");
                let mut statics = Self::gather(models, v.pos, v.radius, &planes, v.lens.is_none(), &mut matrices);
                if v.lens.is_none() {
                    statics.extend(self.gather_grass(grass, models.len(), v.pos, v.radius, &planes, eye, grass_far, &mut matrices));
                }
                let ground = if v.lens.is_some() {
                    terrain.2.iter().filter(|c| c.center.distance(v.pos) <= c.radius + v.radius && touches(c, &planes))
                        .map(|c| c.range.clone()).collect()
                } else {
                    Vec::new()
                };
                ops.push(Op { origin: v.pos, cache: false, layer, vp, copy: false, statics, dynamics, terrain: ground, lens: v.lens });
                continue;
            };
            let s = self.slots[slot].expect("место фонаря выдано в prepare");
            // Рядом сдвинулась статика (сбит объект) — кэш готового фонаря заново целиком и сразу (это редко); новый фонарь
            // набирает грани по `CACHE_FACES_PER_FRAME` за кадр.
            let moved_near = s.built == ALL_FACES && (s.at != v.pos || moved.iter().any(|(p, r)| p.distance(v.pos) <= r + v.radius));
            let mut built = if moved_near || s.at != v.pos { 0 } else { s.built };
            let s = Slot { at: v.pos, ..s };
            let fresh = built != ALL_FACES;
            for (f, &(layer, vp)) in v.faces.iter().enumerate() {
                if built & (1 << f) != 0 || (!moved_near && budget == 0) {
                    continue;
                }
                if !moved_near {
                    budget -= 1;
                }
                let planes = side_planes(vp);
                let mut statics = Self::gather(models, v.pos, v.radius, &planes, true, &mut matrices);
                statics.extend(self.gather_grass(grass, models.len(), v.pos, v.radius, &planes, eye, grass_far, &mut matrices));
                ops.push(Op { origin: Vec3::ZERO, cache: true, layer, vp, copy: false, statics, dynamics: Vec::new(), terrain: Vec::new(), lens: None });
                built |= 1 << f;
            }
            if built != ALL_FACES {
                self.slots[slot] = Some(Slot { built, ..s });
                continue;
            }
            if !fresh && dynamics.is_empty() && s.dynamic == 0 {
                continue;
            }
            let mut mask = 0u8;
            for (f, &(layer, vp)) in v.faces.iter().enumerate() {
                let planes = side_planes(vp);
                let mine: Vec<usize> = dynamics.iter().copied().filter(|&h| touches(&dynamic[h].chunks[0], &planes)).collect();
                if !mine.is_empty() {
                    mask |= 1 << f;
                }
                if fresh || !mine.is_empty() || s.dynamic & (1 << f) != 0 {
                    ops.push(Op { origin: Vec3::ZERO, cache: false, layer, vp, copy: true, statics: Vec::new(), dynamics: mine, terrain: Vec::new(), lens: None });
                }
            }
            self.slots[slot] = Some(Slot { built, dynamic: mask, ..s });
        }
        if ops.is_empty() {
            return;
        }
        if !matrices.is_empty() {
            queue.write_buffer(&self.casters, 0, bytemuck::cast_slice(&matrices));
        }
        for op in &ops {
            let mut m = [0.0; 20];
            m[..16].copy_from_slice(&op.vp.to_cols_array());
            m[16..].copy_from_slice(&op.origin.extend(-1.0).to_array());
            if self.face_written[op.layer] != m {
                self.face_written[op.layer] = m;
                queue.write_buffer(&self.face_buffers[op.layer], 0, bytemuck::cast_slice(&m));
            }
        }
        for cache in [true, false] {
            let mine: Vec<&Op> = ops.iter().filter(|o| o.cache == cache).collect();
            if mine.is_empty() {
                continue;
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(if cache { "light shadow cache" } else { "light shadows" }),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: if cache { &self.cache } else { &self.shadow_atlas },
                    // Клетки, которые кадр не трогает, остаются: каждая клетка к рисованию очищается сама.
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            for op in mine {
                let (x, y) = ((op.layer % TILES_X) as u32 * SHADOW_SIZE, (op.layer / TILES_X) as u32 * SHADOW_SIZE);
                pass.set_viewport(x as f32, y as f32, SHADOW_SIZE as f32, SHADOW_SIZE as f32, 0.0, 1.0);
                pass.set_scissor_rect(x, y, SHADOW_SIZE, SHADOW_SIZE);
                if op.copy {
                    pass.set_pipeline(&self.copy_pipeline);
                    pass.set_bind_group(0, &self.copy_bind, &[]);
                } else {
                    pass.set_pipeline(&self.clear_pipeline);
                }
                pass.draw(0..3, 0..1);
                if !op.terrain.is_empty() {
                    pass.set_pipeline(&self.terrain_pipeline);
                    pass.set_bind_group(0, &self.face_binds[op.layer], &[]);
                    pass.set_vertex_buffer(0, terrain.0.slice(..));
                    pass.set_index_buffer(terrain.1.slice(..), wgpu::IndexFormat::Uint32);
                    for range in &op.terrain {
                        pass.draw_indexed(range.clone(), 0, 0..1);
                        self.draws += 1;
                    }
                }
                if op.statics.is_empty() && op.dynamics.is_empty() {
                    continue;
                }
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &self.face_binds[op.layer], &[]);
                for &(mi, start, count) in &op.statics {
                    let m = models.get(mi).unwrap_or_else(|| &grass[mi - models.len()]);
                    pass.set_vertex_buffer(1, self.casters.slice(start as u64 * 64..(start + count) as u64 * 64));
                    for mesh in &m.meshes {
                        pass.set_bind_group(1, &m.materials[mesh.material].bind_group.group, &[]);
                        pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                        pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint16);
                        pass.draw_indexed(0..mesh.index_count, 0, 0..count);
                        self.draws += 1;
                    }
                }
                for &h in &op.dynamics {
                    let m = &dynamic[h];
                    pass.set_vertex_buffer(1, m.instances.slice(m.instance_offset..));
                    for mesh in &m.meshes {
                        if mesh.node >= 0 && op.lens == Some((h, mesh.node)) {
                            continue;
                        }
                        pass.set_bind_group(1, &m.materials[mesh.material].bind_group.group, &[]);
                        pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                        pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint16);
                        pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                        self.draws += 1;
                    }
                }
            }
        }
    }

    /// Привязки группы 0 (`globals.wgsl`): источники, матрицы слоёв, карты теней, текстуры прожекторов.
    pub fn entries(&self) -> [wgpu::BindGroupEntry<'_>; 4] {
        [
            wgpu::BindGroupEntry { binding: 6, resource: self.lights.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 7, resource: self.faces.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&self.shadow_atlas) },
            wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::TextureView(&self.projector_texture) },
        ]
    }
}

/// Записи раскладки группы 0 для [`LightPass::entries`].
pub fn layout_entries() -> [wgpu::BindGroupLayoutEntry; 4] {
    let storage = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    };
    [
        storage(6),
        storage(7),
        super::texture_entry(8, wgpu::TextureViewDimension::D2, wgpu::TextureSampleType::Depth),
        super::texture_entry(9, wgpu::TextureViewDimension::D2Array, wgpu::TextureSampleType::Float { filterable: true }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn bug_headlight_glows_reach_the_lens_surface() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let model = crate::breakage::model(&game, "bugcab01").expect("кабина Жука");
        let visible = model.default_visible();
        let lamps = model.bones.iter().filter(|bone| is_headlight_lp(&bone.name)
            && model.meshes.iter().zip(&visible).any(|(mesh, &visible)| visible && mesh.node == bone.parent));
        let mut checked = 0;
        for lamp in lamps {
            let offset = headlight_glow_offset(&model, 0, &lamp.name);
            assert!(offset.is_some_and(|d| d > 0.002), "{}: {offset:?}", lamp.name);
            checked += 1;
        }
        assert_eq!(checked, 4);
    }

    #[test]
    fn nearby_lamps_share_a_beam_only_with_the_same_lens() {
        let lamp = |x, lens| Source {
            key: 0,
            at: Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
            desc: Desc::Headlight { radius: HEADLIGHT_REACH, model: 0, lens },
            group: None,
            dim: 1.0,
        };
        let mut sources = vec![lamp(0.0, 1), lamp(0.25, 1), lamp(0.27, 2), lamp(1.0, 1)];
        combine_headlights(&mut sources, 0);
        assert_eq!(sources.len(), 3);
        assert_eq!(sources[0].at.w_axis.x, 0.125);
        assert_eq!(sources.iter().map(|s| s.dim).collect::<Vec<_>>(), [1.0, 0.5, 0.5]);
    }

    #[test]
    fn light_grids_cover_rolled_beam_without_adding_cells_behind_it() {
        let eye = Vec3::new(4000.0, 300.0, 6000.0);
        let pos = eye + Vec3::new(15.0, -1.0, 10.0);
        let dir = Vec3::new(1.0, -0.1, 1.0).normalize();
        let view = Mat4::look_to_lh(pos, dir, Vec3::new(0.3, 1.0, 0.0));
        let fov = 2.0 * ((PROJECTOR_FOV * 0.5).tan() / HEADLIGHT_ASPECT).atan();
        let vp = Mat4::perspective_lh(fov, HEADLIGHT_ASPECT, SPOT_NEAR, HEADLIGHT_REACH) * view;
        let light = GpuLight {
            pos: pos.extend(HEADLIGHT_REACH).into(),
            color: [1.0; 4],
            dir: dir.extend(1.0).into(),
            info: [36.0, -1.0, 0.0, 0.0],
            vp: vp.to_cols_array_2d(),
        };
        let grid = light_grid(&[light; MAX_LIGHTS], eye);
        let air_grid = air_light_grid(&[light; MAX_LIGHTS], eye);
        let mask_at = |p: Vec3| {
            let x = ((p.x - eye.x + FADE_END) / GRID_CELL) as usize;
            let z = ((p.z - eye.z + FADE_END) / GRID_CELL) as usize;
            grid[z * GRID_SIDE + x]
        };
        let air_mask_at = |p: Vec3| {
            let ray = p - eye;
            let a = ray.abs();
            let axis = if a.x >= a.y && a.x >= a.z { 0 } else if a.y >= a.z { 1 } else { 2 };
            let depth = ray[axis];
            let cell = |i| {
                let uv = ray[i] / depth.abs() * 0.5 + 0.5;
                ((uv * AIR_GRID_SIDE as f32) as usize).min(AIR_GRID_SIDE - 1)
            };
            let face = axis * 2 + usize::from(depth < 0.0);
            air_grid[(face * AIR_GRID_SIDE + cell((axis + 2) % 3)) * AIR_GRID_SIDE + cell((axis + 1) % 3)]
        };
        let inv = vp.inverse();
        for x in [-0.9, 0.0, 0.9] {
            for y in [-0.9, 0.0, 0.9] {
                for z in [0.0, 0.5, 0.99, 1.0] {
                    let p = inv.project_point3(Vec3::new(x, y, z));
                    if pos.distance(p) < HEADLIGHT_REACH {
                        assert_eq!(mask_at(p), [u32::MAX; 4]);
                        assert_eq!(air_mask_at(p), [u32::MAX; 4]);
                    }
                }
            }
        }
        assert_eq!(mask_at(pos - dir * 40.0), [0; 4]);
        assert_eq!(air_mask_at(eye - dir), [0; 4]);
    }

    /// Описания `commonservers.xml`: фонарь столба `LS_LIGHT_TEST2` (`LightObject2`) и прожектор фар `PS_PROJECTOR`.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn server_descriptors() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let lights = server_items(&game, None, "LightsServer", "Light");
        let lamp = &lights.iter().find(|(id, _)| id == "LS_LIGHT_TEST2").expect("LS_LIGHT_TEST2").1;
        assert_eq!(lamp.attr("Radius").map(str::trim), Some("30"));
        assert_eq!(lamp.attr_floats("Color"), Some(vec![1.0, 1.0, 0.9]));
        let projectors = server_items(&game, None, "ProjectorsServer", "Projector");
        let p = &projectors.iter().find(|(id, _)| id == "PS_PROJECTOR").expect("PS_PROJECTOR").1;
        assert_eq!(p.attr("Radius").map(str::trim), Some("80"));
        assert!(game.resolve(p.attr("Texture").unwrap().trim()).is_file());
    }
}
