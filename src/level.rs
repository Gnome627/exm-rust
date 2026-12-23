//! Уровень: всё, что лежит в `data/maps/<карта>` и нужно, чтобы его показать.
//!
//! Оси как в игре: левая система, Y вверх, +Z север. Ячейка высот 8 юнитов, тайл покрытия
//! и воды — 32. Форматы сняты в vibemapper (`FORMAT.md`) и сверены с исходниками retruxx.

use crate::formats::{gam, tagged::Tagged, xml};
use crate::game::Game;
use crate::vehicle;
use anyhow::{ensure, Context, Result};
use glam::{Mat3, Quat, Vec3};
use std::collections::HashMap;
use std::path::PathBuf;

pub const CELL: f32 = 8.0;
pub const TILE: f32 = 32.0;
/// Квант высоты воды в `water.raw`.
pub const WATER_STEP: f32 = 0.12;

#[derive(Clone)]
pub struct Terrain {
    /// Сторона сетки высот в вершинах.
    pub n: usize,
    pub heights: Vec<f32>,
}

impl Terrain {
    pub fn world_size(&self) -> f32 {
        self.n as f32 * CELL
    }

    pub fn at(&self, col: usize, row: usize) -> f32 {
        self.heights[row.min(self.n - 1) * self.n + col.min(self.n - 1)]
    }

    /// Высота рельефа в мировой точке, билинейно — так стоят объекты оригинала.
    pub fn height(&self, x: f32, z: f32) -> f32 {
        let max = (self.n - 1) as f32;
        let (fx, fz) = ((x / CELL).clamp(0.0, max), (z / CELL).clamp(0.0, max));
        let (c, r) = (fx.floor() as usize, fz.floor() as usize);
        let (tx, tz) = (fx - c as f32, fz - r as f32);
        let top = self.at(c, r) * (1.0 - tx) + self.at(c + 1, r) * tx;
        let bottom = self.at(c, r + 1) * (1.0 - tx) + self.at(c + 1, r + 1) * tx;
        top * (1.0 - tz) + bottom * tz
    }

    /// Высота нарисованной поверхности: клетка — два треугольника с диагональью от (col+1, row) к (col, row+1), как в
    /// сетке рендера (`terrain_mesh`). Отличается от билинейной на неровной клетке.
    pub fn surface(&self, x: f32, z: f32) -> f32 {
        let max = (self.n - 1) as f32;
        let (fx, fz) = ((x / CELL).clamp(0.0, max), (z / CELL).clamp(0.0, max));
        let (c, r) = ((fx.floor() as usize).min(self.n - 2), (fz.floor() as usize).min(self.n - 2));
        let (tx, tz) = (fx - c as f32, fz - r as f32);
        let (a, b, cc, d) = (self.at(c, r), self.at(c + 1, r), self.at(c, r + 1), self.at(c + 1, r + 1));
        if tx + tz <= 1.0 {
            a + (b - a) * tx + (cc - a) * tz
        } else {
            d + (cc - d) * (1.0 - tx) + (b - d) * (1.0 - tz)
        }
    }
}

#[derive(Clone)]
pub struct Water {
    pub side: usize,
    /// Уровень в квантах `WATER_STEP`; ноль — воды в тайле нет.
    pub levels: Vec<u16>,
}

impl Water {
    /// Уровень воды в мировой точке; ноль — воды здесь нет.
    pub fn level_at(&self, x: f32, z: f32) -> f32 {
        if x < 0.0 || z < 0.0 {
            return 0.0;
        }
        let (col, row) = ((x / TILE) as usize, (z / TILE) as usize);
        if col >= self.side || row >= self.side {
            return 0.0;
        }
        self.levels[row * self.side + col] as f32 * WATER_STEP
    }
}

pub struct TileMap {
    pub side: usize,
    /// Пути текстур относительно `data/tiles`.
    pub palette: Vec<String>,
    /// Индекс в палитре на каждую ячейку 32x32.
    pub cells: Vec<u8>,
}

/// Модель, поставленная в мир.
pub struct Placement {
    /// id из `animmodels.xml`.
    pub model: String,
    pub pos: Vec3,
    pub rot: Quat,
    pub scale: Vec3,
    /// Твёрдая обстановка из `world.xml`: в неё упираются. Объекты сцены (деревья, ящики)
    /// в оригинале ломаются и двигаются — пока сквозь них проезжают.
    pub solid: bool,
    /// Ломаемый объект сцены: дерево, забор, столб, бочка.
    pub breakable: Option<Breakable>,
    /// Тонкий (провод): тоньше текселя карты теней, тень — расширенной до текселя (`shadow.wgsl`, `vs_thin`).
    pub thin_shadow: bool,
    /// Часть составной цели (турели): номер в `Level::targets`.
    pub owner: Option<usize>,
    /// Имя объекта сцены, который поставил эту модель (ломаемым — для сейва).
    pub object: String,
    /// Ломаемый объект уже сорван (`State="1"` сейва, `BreakableObject::ENABLED`): с места — сразу.
    pub loose: bool,
    /// Прототип и группировка объекта (детям заготовок по ним заводятся объекты реестра).
    pub prototype: String,
    pub belong: i32,
    /// Скин и конфигурация мешей узла (`skin`, `cfg` в `world.xml`).
    pub skin: usize,
    pub cfg: usize,
}

/// Цель со здоровьем, собранная из нескольких расстановок: турель (дот и орудие).
pub struct Target {
    /// Имя объекта сцены (у детей заготовок — `<заготовка>_Child<N>`, как в `ObjPrefab::CreateChildren`)
    /// и прототип.
    pub name: String,
    pub prototype: String,
    pub max_health: f32,
    /// Модель обломков и место, где она встаёт.
    pub wreck: Option<String>,
    pub pos: Vec3,
    pub rot: Quat,
    /// Группировка (`Belong`) и радиус обзора (`LookRadius`).
    pub belong: i32,
    pub look_radius: f32,
    /// Радиус препятствия для ИИ (`IntersectionRadius`).
    pub intersection: f32,
    /// Расстановки корпуса и орудия.
    pub parts: std::ops::Range<usize>,
    /// Орудие и номера расстановок его основания и ствола.
    pub gun: Option<(vehicle::GunSpec, usize, usize)>,
}

/// Числа ломаемого объекта из его прототипа (`breakableobjects.xml`).
#[derive(Clone, Copy)]
pub struct Breakable {
    /// Коробка столкновений: полные размеры, стоит на земле.
    pub size: Vec3,
    pub mass: f32,
    /// Энергия удара (масса машины на квадрат скорости сближения), после которой объект срывается с места; волна его
    /// сносит, если сила больше `ai_bo_activate_coeff` от неё.
    pub critical_energy: f32,
    /// `Destroyable` прототипа: сорванный или снесённый объект сменяется обломками (`BrokenModel`, `DestroyedModel`).
    pub destroyable: bool,
    /// Радиус препятствия для ИИ (`IntersectionRadius`), 0 — не препятствие.
    pub intersection: f32,
}

/// Цвета погоды на одно время суток, 0..1.
#[derive(Clone, Copy)]
pub struct Light {
    pub sky: Vec3,
    pub fog: Vec3,
    pub ambient: Vec3,
    pub diffuse: Vec3,
    /// Направление на солнце.
    pub sun_dir: Vec3,
    /// Множитель высоты купола неба из погоды.
    pub sky_dome_factor: f32,
}

/// Провод (`RopeObj`): его расстановка (растянутая модель), столбы — имя ломаемого объекта (`ServerObjName`, у опор
/// статики пусто) и точка привязки (`PostTiePos`), модель оборванного (`BrokenModel` прототипа).
pub struct Wire {
    pub placement: usize,
    pub posts: [(String, Vec3); 2],
    pub broken_model: Option<String>,
}

pub struct Level {
    pub name: String,
    pub dir: PathBuf,
    pub keys: HashMap<String, String>,
    pub terrain: Terrain,
    pub water: Water,
    pub tiles: TileMap,
    pub lightmap: Option<PathBuf>,
    /// Текстура облаков на куполе неба.
    pub clouds: Option<PathBuf>,
    /// Высота купола неба над камерой в его середине.
    pub sky_dome_height: f32,
    pub light: Light,
    /// Скины, которые карта грузит моделям (`servers.xml`: `AnimatedModelsServer`, `params="skins: …;"`,
    /// `DefineSkinsToLoad`); нет модели — все скины.
    pub skins_to_load: HashMap<String, Vec<usize>>,
    /// Дороги и обрывы готовой геометрией: по ней и рисуют, и ездят.
    pub roads: Vec<crate::roads::RoadBatch>,
    /// Лужицы полотна дорог (№319, `roads::RoadSpot`).
    pub road_spots: Vec<crate::roads::RoadSpot>,
    pub road_axes: Vec<([glam::Vec3; 2], f32)>,
    pub grass: PathBuf,
    pub placements: Vec<Placement>,
    pub wires: Vec<Wire>,
    /// Источники звука обстановки из `world.xml` (`SgSoundSourceNode`: ветер, вода): звук, место, петля.
    pub sounds: Vec<(String, Vec3, bool)>,
    /// Частицы обстановки из `world.xml` (`SgParticlesNode`: дым, огонь): система и матрица узла.
    pub particles: Vec<(crate::effects::ParticleNode, glam::Mat4)>,
    /// Стартовая камера из секции CAMERA: позиция и углы в градусах.
    pub camera: Option<(Vec3, f32, f32)>,
    /// Машина игрока из `dynamicscene.xml`.
    pub player: Option<PlayerStart>,
    /// Чужие машины, записанные в сцене: охрана баррикад, машины поселений.
    pub vehicles: Vec<PlayerStart>,
    /// Обломки машин из сейва (`vehicleSplinter`, №338): бой возвращает их остовам.
    pub debris: Vec<SavedDebris>,
    pub targets: Vec<Target>,
    /// Невидимые стены для машины игрока (`player_passmap.bin`, `LinkPassMapCellToCollisionCell`): клетки 16 м со
    /// значением 0 (номер по X, номер по Z). Берутся только те, что граничат с проходимыми: внутрь запретной области
    /// машина не попадает.
    pub pass_walls: Vec<(u32, u32)>,
}

/// Сторона клетки `player_passmap.bin`, м (`passCellEdgeLen`: `landSize·128 / (4·landSize) · 0,5`).
pub const PASS_CELL: f32 = 16.0;

/// `PlayerPassMap::LoadFromBinaryFile`: версия 1 — бит на блок 2×2 клетки, версия 2 — бит на клетку; бит клетки (x, z) —
/// номер `z + x·сторона`, 1 — проезд, 0 — стена. Нет файла — стен нет.
fn load_pass_walls(path: &std::path::Path) -> Vec<(u32, u32)> {
    let Ok(data) = std::fs::read(path) else { return Vec::new() };
    let Ok(file) = Tagged::parse(&data) else { return Vec::new() };
    let Some(chunk) = file.chunk(0x0BAD_F00D) else { return Vec::new() };
    let words: Vec<u32> = chunk.rest().chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    let Some((&stored, bits)) = words.split_first() else { return Vec::new() };
    let stored = stored as usize;
    let half = match file.version() {
        1 => true,
        2 => false,
        v => {
            eprintln!("{}: неизвестная версия {v}", path.display());
            return Vec::new();
        }
    };
    let side = if half { stored * 2 } else { stored };
    if side == 0 || side > 4096 {
        return Vec::new();
    }
    let bit = |i: usize| bits.get(i >> 5).is_some_and(|w| w & (1 << (i & 31)) != 0);
    let open = |x: usize, z: usize| if half { bit(z / 2 + (x / 2) * stored) } else { bit(z + x * stored) };
    let mut walls = Vec::new();
    for x in 0..side {
        for z in 0..side {
            if open(x, z) {
                continue;
            }
            let near_open = [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)].iter().any(|&(dx, dz)| {
                let (nx, nz) = (x as i64 + dx, z as i64 + dz);
                (0..side as i64).contains(&nx) && (0..side as i64).contains(&nz) && open(nx as usize, nz as usize)
            });
            if near_open {
                walls.push((x as u32, z as u32));
            }
        }
    }
    walls
}

pub struct PlayerStart {
    /// Прототип машины, например `Bug01`.
    pub prototype: String,
    pub pos: Vec3,
    pub rot: Quat,
    pub belong: i32,
    /// Имя объекта сцены: по нему его находят скрипты.
    pub name: String,
    /// Части из `<Parts>` объекта (гнездо, прототип): `<Part id Prototype>` сцены карты или узлы-гнёзда
    /// сейва (`<CABIN present Prototype>`); пусто — части прототипа.
    pub parts: Vec<(String, String)>,
    /// Здоровье машины из сейва (`Runtime` шасси).
    pub health: Option<f32>,
    /// Остов из сейва (`Vehicle::LoadRuntimeValues`): сколько прошло с гибели, вид смертельного урона,
    /// сколько частей уже слетело.
    pub wreck: Option<(f32, usize, usize)>,
    /// Гнёзда, чьих частей уже нет (`present="0"` сейва: слетели с остова).
    pub absent: Vec<String>,
    /// Фары включены (`Headlights` в `Runtime` сейва).
    pub headlights: bool,
    /// Колёса, которых уже нет (`<Wheels><WheelInfo Id present="0">` в `Runtime`).
    pub absent_wheels: Vec<usize>,
    /// Номер объекта из сейва (`ObjectId`): по нему, а не по имени, машина связывается с реестром —
    /// у странников имена одинаковые (`Wanderer`).
    pub id: Option<i32>,
    /// Анимации частей из сейва (`PhysicBody::LoadRuntimeValues`: `AnimAction`, `CurAnimTime` в `Runtime` гнезда).
    pub anims: Vec<(String, usize, i32)>,
    /// Действия тел из сейва (`PhysicBody::LoadRuntimeValues`: `AnimAction`, `EffectAction`): части по гнёздам и
    /// колёса по номерам — огонь остова (№338).
    pub actions: BodyActions,
    /// Повреждения мешей частей из сейва (`VehiclePart::LoadRuntimeValues`): гнездо, `MpHealth<i>`, `Cfg`,
    /// `JadedEffect<i>`, декали (`LoadDecalsRuntime`).
    pub groups: Vec<crate::drive::SavedGroups>,
    /// Прочность частей из сейва (`Durability`, `MaxDurability` узла гнезда — свойства, отличные от прототипа): гнездо,
    /// текущая, наибольшая. У машин ИИ — урон и `SetProperty` скриптов (№162).
    pub durability: Vec<(String, Option<f32>, Option<f32>)>,
    /// Внешний путь из сейва (`Vehicle::LoadRuntimeValues`: `IsMovingAlongExternalPath`, `PathNum`, `PathIndex` и
    /// `<Path PathPoints>`): точки, следующая точка, номер пути.
    pub path: Option<(Vec<glam::Vec2>, usize, i32)>,
    /// Ход из сейва: скорости корпуса и колёс, передача, обороты (`motion_of`).
    pub motion: Option<crate::physics::SavedMotion>,
}

/// Повреждения мешей частей машины сейва.
pub fn scene_groups(obj: &xml::Element) -> Vec<crate::drive::SavedGroups> {
    let Some(ps) = obj.child("Parts") else { return Vec::new() };
    ps.children
        .iter()
        .filter_map(|p| {
            let rt = p.child("Runtime")?;
            let health: Vec<Option<f32>> = (0..).map_while(|i| rt.attr(&format!("MpHealth{i}")).map(|v| v.trim().parse().ok())).collect();
            let cfg = rt.attr("Cfg").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
            // `JadedEffect<i>` — ребёнок `Runtime` с именем заготовки и местом в осях части.
            let jaded: crate::breakage::Jaded = (0..health.len())
                .map(|i| {
                    let n = rt.child(&format!("JadedEffect{i}"))?;
                    let pos = n.attr_floats("Pos").filter(|v| v.len() >= 3).map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], v[2]));
                    Some((n.attr("Name")?.trim().to_string(), pos))
                })
                .collect();
            let decals = scene_decals(rt);
            let dents = crate::deform::read(rt);
            (!health.is_empty() || cfg != 0 || !decals.is_empty() || !dents.is_empty()).then(|| (p.name.clone(), health, cfg, jaded, decals, dents))
        })
        .collect()
}

/// Прочность частей из сейва: гнёзда с `Durability` или `MaxDurability`.
pub fn scene_durability(obj: &xml::Element) -> Vec<(String, Option<f32>, Option<f32>)> {
    let Some(ps) = obj.child("Parts") else { return Vec::new() };
    ps.children
        .iter()
        .map(|p| (p.name.clone(), p.attr_f32("Durability"), p.attr_f32("MaxDurability")))
        .filter(|(_, c, m)| c.is_some() || m.is_some())
        .collect()
}

/// Декали части из сейва (`LoadDecalsRuntime`): `<Decals Name Size Id>` в `Runtime`, у каждой — `Center<i>`,
/// `Normal<i>`, `Tangent<i>`, `Mesh<i>` (без номера меша — прежний).
fn scene_decals(rt: &xml::Element) -> crate::decals::Saved {
    let vec = |n: &xml::Element, k: &str| n.attr_floats(k).filter(|v| v.len() >= 3).map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], v[2]));
    rt.children_named("Decals")
        .filter(|n| n.attr("Id").and_then(|v| v.trim().parse::<i32>().ok()).is_some_and(|id| id != -1))
        .filter_map(|n| {
            let size = n.attr("Size").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0).max(0) as usize;
            let mut mesh = 0;
            let items = (0..size)
                .map(|i| {
                    if let Some(m) = n.attr(&format!("Mesh{i}")).and_then(|v| v.trim().parse::<i32>().ok()).filter(|&m| m >= 0) {
                        mesh = m as usize;
                    }
                    let s = crate::decals::Source { center: vec(n, &format!("Center{i}")), normal: vec(n, &format!("Normal{i}")), tangent: vec(n, &format!("Tangent{i}")) };
                    (s, mesh)
                })
                .collect();
            Some((n.attr("Name")?.trim().to_string(), items))
        })
        .collect()
}

/// Анимации частей машины сейва: гнездо, действие, сколько сыграно.
pub fn scene_anims(obj: &xml::Element) -> Vec<(String, usize, i32)> {
    let Some(ps) = obj.child("Parts") else { return Vec::new() };
    ps.children
        .iter()
        .filter_map(|p| {
            let rt = p.child("Runtime")?;
            let num = |k: &str| rt.attr(k).and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0);
            let (action, ms) = (num("AnimAction"), num("CurAnimTime"));
            (action != 0 || ms > 0).then(|| (p.name.clone(), action.max(0) as usize, ms))
        })
        .collect()
}

/// Действия тел машины: части (гнездо → `AnimAction`, `EffectAction`) и колёса (номер → то же).
#[derive(Clone, Debug, Default)]
pub struct BodyActions {
    pub parts: Vec<(String, (usize, usize))>,
    pub wheels: Vec<(usize, (usize, usize))>,
}

/// Действия тел машины сейва (`PhysicBody::LoadRuntimeValues`): `AnimAction` и `EffectAction` в `Runtime` гнезда и
/// колеса (`Runtime/Wheels/WheelInfo/Wheel/Runtime`; `WheelInfo` без `Id` — следующий номер, как `motion_of`).
pub fn scene_actions(obj: &xml::Element) -> BodyActions {
    fn pair(rt: &xml::Element) -> Option<(usize, usize)> {
        let num = |k: &str| rt.attr(k).and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0).max(0) as usize;
        let a = (num("AnimAction"), num("EffectAction"));
        (a != (0, 0)).then_some(a)
    }
    let parts = obj.child("Parts").map_or(Vec::new(), |ps| ps.children.iter().filter_map(|p| Some((p.name.clone(), pair(p.child("Runtime")?)?))).collect());
    let mut wheels = Vec::new();
    if let Some(ws) = obj.child("Runtime").and_then(|r| r.child("Wheels")) {
        let mut next = 0usize;
        for info in ws.children_named("WheelInfo") {
            let i = info.attr("Id").and_then(|v| v.trim().parse().ok()).unwrap_or(next);
            next = i + 1;
            if let Some(a) = info.child("Wheel").and_then(|w| w.child("Runtime")).and_then(pair) {
                wheels.push((i, a));
            }
        }
    }
    BodyActions { parts, wheels }
}

/// Фары из сейва (`Vehicle::LoadRuntimeValues`: `Headlights` в `Runtime`).
fn headlights_of(obj: &xml::Element) -> bool {
    obj.child("Runtime").and_then(|r| r.attr("Headlights")).is_some_and(|v| matches!(v.trim(), "1" | "true" | "yes"))
}

/// Ход машины из сейва (`PhysicObj::LoadRuntimeValues`: `LinearVelocity`, `AngularVelocity`; `Vehicle`: `CurrentGear`,
/// `EngineRPM`, колёса `Wheels/WheelInfo/Wheel` со своим `Runtime`). Скорость не записана — она меньше порога
/// `SaveRuntimeValues` (квадрат 0,01), то есть ноль. `WheelInfo` без `Id` берёт прежний номер, как у оригинала.
fn motion_of(obj: &xml::Element) -> Option<crate::physics::SavedMotion> {
    let rt = obj.child("Runtime")?;
    let vec = |n: &xml::Element, k: &str| n.attr_floats(k).filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2]));
    let mut m = crate::physics::SavedMotion {
        lin: vec(rt, "LinearVelocity").unwrap_or(Vec3::ZERO),
        ang: vec(rt, "AngularVelocity").unwrap_or(Vec3::ZERO),
        wheels: Vec::new(),
        gear: rt.attr("CurrentGear").and_then(|v| v.trim().parse::<i32>().ok()).map(|g| g.clamp(0, 4) as usize),
        rpm: rt.attr_f32("EngineRPM"),
    };
    let mut id = 0usize;
    for info in rt.child("Wheels").into_iter().flat_map(|w| w.children_named("WheelInfo")) {
        id = info.attr("Id").and_then(|v| v.trim().parse().ok()).unwrap_or(id);
        let Some(w) = info.child("Wheel") else { continue };
        let wrt = w.child("Runtime");
        let pos = vec(w, "Pos").unwrap_or(Vec3::ZERO);
        let lin = wrt.and_then(|r| vec(r, "LinearVelocity")).unwrap_or(Vec3::ZERO);
        let ang = wrt.and_then(|r| vec(r, "AngularVelocity")).unwrap_or(Vec3::ZERO);
        if m.wheels.len() <= id {
            m.wheels.resize(id + 1, None);
        }
        m.wheels[id] = Some((pos, parse_rot(w.attr_floats("Rot")), lin, ang));
    }
    let any = ["LinearVelocity", "AngularVelocity", "CurrentGear", "EngineRPM"].iter().any(|k| rt.attr(k).is_some());
    (any || !m.wheels.is_empty()).then_some(m)
}

/// Внешний путь машины из сейва (`Runtime`: `IsMovingAlongExternalPath="1"`, `PathNum`, `PathIndex`, `<Path PathPoints>`).
fn ext_path_of(obj: &xml::Element) -> Option<(Vec<glam::Vec2>, usize, i32)> {
    let rt = obj.child("Runtime")?;
    if !rt.attr("IsMovingAlongExternalPath").is_some_and(|v| matches!(v.trim(), "1" | "true" | "yes")) {
        return None;
    }
    let text = rt.child("Path")?.attr("PathPoints")?;
    let points: Vec<glam::Vec2> = text
        .split(';')
        .filter_map(|xy| {
            let (x, z) = xy.split_once(',')?;
            Some(glam::Vec2::new(x.trim().parse().ok()?, z.trim().parse().ok()?))
        })
        .collect();
    let int = |k: &str| rt.attr(k).and_then(|v| v.trim().parse::<i32>().ok());
    (!points.is_empty()).then(|| (points, int("PathNum").unwrap_or(0).max(0) as usize, int("PathIndex").unwrap_or(0)))
}

/// Остов из сейва: `TimeAfterDeath` в `Runtime` (у живой машины его нет или он меньше нуля) или здоровье шасси 0 —
/// кроме бессмертной (`ImmortalMode` в `Runtime`): у оригинала `Vehicle::Update` с нулём здоровья зовёт
/// `_EvaluateToDead` только без `m_bImmortalMode`, и такая машина после загрузки живёт с нулём (№169: LisaCar
/// взрывалась после сейв-лоада).
pub(crate) fn wreck_of(obj: &xml::Element) -> Option<(f32, usize, usize)> {
    let rt = obj.child("Runtime");
    let since = rt.and_then(|r| r.attr_f32("TimeAfterDeath")).filter(|&t| t >= 0.0);
    let immortal = rt.and_then(|r| r.attr("ImmortalMode")).is_some_and(|v| matches!(v.trim(), "1" | "true"));
    let dead = since.is_some() || (!immortal && scene_parts(obj).1.is_some_and(|h| h <= 0.0));
    dead.then(|| {
        let int = |k: &str| rt.and_then(|r| r.attr(k)).and_then(|v| v.trim().parse::<usize>().ok());
        (since.unwrap_or(0.0), int("DeathDamage").unwrap_or(0), int("NumBlownParts").unwrap_or(0))
    })
}

/// Части машины из её `<Parts>` (`Vehicle::LoadFromXML`) и здоровье шасси из сейва.
pub fn scene_parts(obj: &xml::Element) -> (Vec<(String, String)>, Option<f32>) {
    let Some(ps) = obj.child("Parts") else { return (Vec::new(), None) };
    let mut health = None;
    let parts = ps
        .children
        .iter()
        .filter_map(|p| {
            let slot = if p.name.eq_ignore_ascii_case("Part") {
                p.attr("id")?
            } else {
                // Гнездо сейва: `present` — часть стоит.
                if !p.attr("present").is_some_and(|v| matches!(v.trim(), "1" | "yes" | "true")) {
                    return None;
                }
                p.name.as_str()
            };
            if slot.eq_ignore_ascii_case("CHASSIS") {
                health = health.or_else(|| p.child("Runtime").and_then(|r| r.attr_f32("Health")));
            }
            Some((slot.to_string(), p.attr("Prototype")?.to_string()))
        })
        .collect();
    (parts, health)
}

/// Файлы карты по её `.ssl`, как их ищет `CLevel` оригинала. Папка карты — ключ `PATH`, а свои файлы карта
/// называет ключами (`SERVERDYN`, `TRIGGERSNAME`, `DLGSTRINGS`...): миссии ARMADA живут на чужом рельефе
/// (`tutorial` — `PATH = data\maps\archipelago`, `TRIGGERSNAME = tutorial\triggers.xml`), и папки
/// `data/maps/<карта>` у них нет вовсе. Значение ключа — от `PATH`, а начатое с `data\` — от корня игры
/// (`SERVERS = data\maps\archipelago\servers.xml`).
pub struct MapFiles {
    root: PathBuf,
    /// Папка `PATH`: рельеф, `world.xml`, пути камер.
    pub dir: PathBuf,
    keys: HashMap<String, String>,
}

impl MapFiles {
    /// По папке `data/maps/<карта>`, как её передают загрузчики (её может и не быть — `.ssl` лежит рядом).
    pub fn of(map_dir: &std::path::Path) -> MapFiles {
        let root = map_dir.ancestors().nth(3).unwrap_or(map_dir).to_path_buf();
        let name = map_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let ssl = map_dir.with_file_name(format!("{name}.ssl"));
        let mut keys = HashMap::new();
        if let Ok(ini) = xml::load(&ssl) {
            for section in ini.children_named("Section").filter(|s| s.attr("name") == Some("LEVEL")) {
                for key in section.children_named("Key") {
                    if let Some(k) = key.attr("name") {
                        keys.insert(k.to_ascii_uppercase(), key.text.trim().to_string());
                    }
                }
            }
        }
        let dir = match keys.get("PATH") {
            Some(p) if !p.is_empty() => root.join(p.replace('\\', "/")),
            _ => map_dir.to_path_buf(),
        };
        MapFiles { root, dir, keys }
    }

    /// Файл карты по имени, под которым он лежит у обычной карты (`triggers.xml`): из ключа `.ssl`, если
    /// он задан, иначе в папке `PATH`.
    pub fn file(&self, default: &str) -> PathBuf {
        let key = match default.to_ascii_lowercase().as_str() {
            "dynamicscene.xml" => "SERVERDYN",
            "triggers.xml" => "TRIGGERSNAME",
            "cinematriggers.xml" => "CINEMATRIGGERSNAME",
            "strings.xml" => "DLGSTRINGS",
            "icons.xml" => "ICONS",
            "object_names.xml" => "OBJECTNAMES",
            "external_paths.xml" => "SERVEREXTERNALPATHS",
            "queststates.xml" => "SERVERQUESTSTATES",
            "servers.xml" => "SERVERS",
            "passmap.raw" => "PASSMAP",
            "player_passmap.bin" => "PLAYERPASSMAP",
            "static_obstacles.xml" => "STATICOBSTACLES",
            "weatherdetail.xml" => "WEATHERDETAIL",
            _ => "",
        };
        match self.keys.get(key).filter(|v| !v.is_empty()) {
            Some(v) => {
                let v = v.replace('\\', "/");
                let from_root = v.split('/').next().is_some_and(|c| c.eq_ignore_ascii_case("data"));
                if from_root { self.root.join(v) } else { self.dir.join(v) }
            }
            None => self.dir.join(default),
        }
    }
}

/// Файл карты `map_dir` (`data/maps/<карта>`) по имени у обычной карты — см. [`MapFiles`].
pub fn map_file(map_dir: &std::path::Path, default: &str) -> PathBuf {
    MapFiles::of(map_dir).file(default)
}

thread_local! {
    /// Сцены, подменяющие `dynamicscene.xml` карт (загрузка сейва: `LoadMap` со сценой из
    /// `currentmap.xml`), по папке карты.
    static SCENES: std::cell::RefCell<HashMap<PathBuf, xml::Element>> = std::cell::RefCell::new(HashMap::new());
    static DEBRIS: std::cell::RefCell<HashMap<PathBuf, Vec<xml::Element>>> = std::cell::RefCell::new(HashMap::new());
}

/// Ключ сцены — имя папки карты (её читают и по `PATH` из `.ssl`, и как `data/maps/<карта>`).
fn scene_key(path: &std::path::Path) -> PathBuf {
    PathBuf::from(path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default())
}

/// Ключ сцены карты `map_dir` — по папке её `SERVERDYN` (так же, как его найдёт [`read_scene`] по файлу).
fn scene_dir_key(map_dir: &std::path::Path) -> PathBuf {
    let file = map_file(map_dir, "dynamicscene.xml");
    scene_key(file.parent().unwrap_or(map_dir))
}

/// Подменить сцену карты `map_dir` (папка с `dynamicscene.xml`); `None` — вернуть сцену карты.
/// Обломки машин (`vehicleSplinter`) уходят из сцены в своё хранилище: реестр и расстановки их не видят, бой
/// возвращает их остовам (`scene_debris`, №338).
pub fn set_scene(map_dir: &std::path::Path, scene: Option<xml::Element>) {
    let key = scene_dir_key(map_dir);
    let debris = scene.as_ref().map(|e| e.children.iter().filter(|o| is_debris(o)).cloned().collect::<Vec<_>>());
    DEBRIS.with(|d| match debris {
        Some(list) => {
            d.borrow_mut().insert(key.clone(), list);
        }
        None => {
            d.borrow_mut().remove(&key);
        }
    });
    SCENES.with(|s| match scene {
        Some(mut e) => {
            e.children.retain(|o| !is_debris(o));
            s.borrow_mut().insert(key, e);
        }
        None => {
            s.borrow_mut().remove(&key);
        }
    });
}

/// Прототип обломка части машины (`ComplexPhysicObj::_TearOffPart` → `_CreateSplinterFromSgNode`).
pub const DEBRIS_PROTOTYPE: &str = "vehicleSplinter";

fn is_debris(o: &xml::Element) -> bool {
    o.name == "Object" && o.attr("Prototype").is_some_and(|p| p.trim().eq_ignore_ascii_case(DEBRIS_PROTOTYPE))
}

/// Обломок машины в сейве: объект `vehicleSplinter` (`DummyObject`, `_CreateSplinterFromSgNode`): место — поза
/// модели, в `Runtime` — `ModelName`, `DeadTimer`, `AnimAction`/`EffectAction` (огонь) и свои атрибуты движка —
/// коробка тела (`ExmCenter`, `ExmHalf` в осях модели) и масса (`ExmMass`); без них (сейв оригинала) — по прототипу.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedDebris {
    pub model: String,
    pub pos: Vec3,
    pub rot: Quat,
    pub life: f32,
    pub anim: usize,
    pub effect: usize,
    pub center: Vec3,
    pub half: Vec3,
    pub mass: f32,
}

impl SavedDebris {
    /// Узел объекта для сейва.
    pub fn node(&self) -> xml::Element {
        let v = |v: Vec3| format!("{:.3} {:.3} {:.3}", v.x, v.y, v.z);
        let mut n = xml::Element::new("Object");
        n.set("Prototype", DEBRIS_PROTOTYPE).set("Pos", v(self.pos)).set("Rot", format!("{:.4} {:.4} {:.4} {:.4}", self.rot.x, self.rot.y, self.rot.z, self.rot.w));
        let rt = n.add(xml::Element::new("Runtime"));
        rt.set("ModelName", &self.model).set("DeadTimeActive", 1).set("DeadTimer", format!("{:.3}", self.life.max(0.0)));
        if self.anim != 0 {
            rt.set("AnimAction", self.anim);
        }
        if self.effect != 0 {
            rt.set("EffectAction", self.effect);
        }
        rt.set("ExmCenter", v(self.center)).set("ExmHalf", v(self.half)).set("ExmMass", format!("{:.3}", self.mass));
        n
    }

    /// Обломок из узла сейва; без модели — нет.
    pub fn read(o: &xml::Element) -> Option<Self> {
        let rt = o.child("Runtime")?;
        let model = rt.attr("ModelName").or_else(|| o.attr("ModelName")).unwrap_or("").trim().to_string();
        let p = o.attr_floats("Pos").filter(|p| p.len() >= 3)?;
        if model.is_empty() {
            return None;
        }
        let num = |k: &str| rt.attr(k).and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0).max(0) as usize;
        let vec = |k: &str| rt.attr_floats(k).filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2]));
        let active = rt.attr("DeadTimeActive").is_none_or(|v| !matches!(v.trim(), "0" | "false"));
        Some(SavedDebris {
            model,
            pos: Vec3::new(p[0], p[1], p[2]),
            rot: parse_rot(o.attr_floats("Rot")),
            life: if active { rt.attr_f32("DeadTimer").unwrap_or(60.0).max(0.0) } else { 60.0 },
            anim: num("AnimAction"),
            effect: num("EffectAction"),
            center: vec("ExmCenter").unwrap_or(Vec3::ZERO),
            half: vec("ExmHalf").unwrap_or(Vec3::splat(0.3)).max(Vec3::splat(0.05)),
            mass: rt.attr_f32("ExmMass").filter(|m| *m > 0.0).unwrap_or(2.0),
        })
    }
}

/// Обломки сцены, подменённой сейвом (`set_scene`); у своей сцены карты — нет.
fn scene_debris(file: &std::path::Path) -> Vec<SavedDebris> {
    let Some(dir) = file.parent() else { return Vec::new() };
    let list = DEBRIS.with(|d| d.borrow().get(&scene_key(dir)).cloned()).unwrap_or_default();
    list.iter().filter_map(SavedDebris::read).collect()
}

/// Сцена посещённой карты к загрузке (`CServer::LoadVisitedMap`): баррикады записанной при отъезде сцены
/// убираются, а из сцены самой карты читаются заново — так каждая снова бросает `Probability` и встаёт целой.
pub fn visited_scene(game: &crate::game::Game, map_dir: &std::path::Path, mut saved: xml::Element) -> xml::Element {
    let barricade = |o: &xml::Element| o.name == "Object" && o.attr("Prototype").and_then(|p| game.prototype_attr(p, "Class")) == Some("Barricade");
    saved.children.retain(|o| !barricade(o));
    if let Ok(own) = xml::load(&map_file(map_dir, "dynamicscene.xml")) {
        saved.children.extend(own.children.into_iter().filter(|o| barricade(o)));
    }
    saved
}

/// Сцена карты подменена сейвом (загрузка `SAVE_FULL`), а не своя (`SAVE_LEVEL`).
pub fn scene_is_saved(map_dir: &std::path::Path) -> bool {
    SCENES.with(|s| s.borrow().contains_key(&scene_dir_key(map_dir)))
}

/// Сцена карты (`dynamicscene.xml` или подменённая сейвом): её читают уровень, реестр, города,
/// странники и зоны.
pub fn read_scene(game: &Game, file: &std::path::Path) -> Result<xml::Element> {
    let mut scene = read_scene_raw(file)?;
    if file.parent().is_some_and(|dir| SCENES.with(|s| s.borrow().contains_key(&scene_key(dir)))) {
        validate_saved_gang_parts(game, &mut scene);
    }
    inherit_settlement_belong(game, &mut scene, None);
    Ok(scene)
}

/// В старом сейве у машины банды могло остаться орудие с прежней кабины (№351).
fn validate_saved_gang_parts(game: &Game, node: &mut xml::Element) {
    let proto = node.attr("Prototype").unwrap_or("");
    let is_gang = game.prototype_attr(proto, "Class") == Some("InfectionTeam");
    for child in node.children.iter_mut().filter(|c| c.name == "Object") {
        if is_gang && wreck_of(child).is_none() {
            let proto = child.attr("Prototype").unwrap_or("");
            let slots = crate::generator::slots(game, proto);
            if !slots.is_empty() {
                let mut parts: HashMap<_, _> = scene_parts(child).0.into_iter().collect();
                let before = parts.clone();
                crate::generator::validate_parts(game, &slots, &mut parts);
                if let Some(saved) = child.children.iter_mut().find(|c| c.name == "Parts") {
                    saved.children.retain(|p| !before.contains_key(&p.name) || parts.contains_key(&p.name));
                }
            }
        }
        validate_saved_gang_parts(game, child);
    }
}

fn read_scene_raw(file: &std::path::Path) -> Result<xml::Element> {
    if let Some(dir) = file.parent() {
        if let Some(e) = SCENES.with(|s| s.borrow().get(&scene_key(dir)).cloned()) {
            return Ok(e);
        }
    }
    xml::load(file)
}

/// `Settlement::AddChild`/`Town::AddChild` → `LinkToParent` → `SetBelong`.
/// Общая загрузка для реестра и боевых целей: явный Belong ребёнка в XML городом заменяется.
fn inherit_settlement_belong(game: &Game, node: &mut xml::Element, forced: Option<i32>) {
    if let Some(belong) = forced {
        node.set("Belong", belong);
        // Части — компоненты того же объекта (`ComplexPhysicObj::SetBelong`).
        if let Some(parts) = node.children.iter_mut().find(|c| c.name == "Parts") {
            for part in &mut parts.children {
                inherit_settlement_belong(game, part, Some(belong));
            }
        }
    }
    let class = game.prototype_attr(node.attr("Prototype").unwrap_or(""), "Class").unwrap_or("");
    let belong = node.attr("Belong").and_then(|b| b.trim().parse::<i32>().ok()).unwrap_or(-1);
    for child in node.children.iter_mut().filter(|c| c.name == "Object") {
        let child_class = game.prototype_attr(child.attr("Prototype").unwrap_or(""), "Class").unwrap_or("");
        let links = (crate::script::is_kind_of(class, "Settlement")
            && ["StaticAutoGun", "Location", "Team"].iter().any(|base| crate::script::is_kind_of(child_class, base)))
            || (crate::script::is_kind_of(class, "Town") && crate::script::is_kind_of(child_class, "Building"));
        // SetBelong родителя проходит по всему уже загруженному поддереву ребёнка.
        inherit_settlement_belong(game, child, forced.or_else(|| links.then_some(belong)));
    }
}

impl Level {
    pub fn load(game: &Game, name: &str) -> Result<Self> {
        // Заставка: «ЗАГРУЗКА ...» (`Level::Load`, `LoadingDots`) — карта, рельеф, дороги, сцена.
        crate::loading::put(0, "LoadingDots");
        let ssl = game.root.join("data/maps").join(format!("{name}.ssl"));
        let ini = xml::load(&ssl)?;
        let mut keys = HashMap::new();
        let mut camera_keys = HashMap::new();
        for section in ini.children_named("Section") {
            let target = match section.attr("name") {
                Some("LEVEL") => &mut keys,
                Some("CAMERA") => &mut camera_keys,
                _ => continue,
            };
            for key in section.children_named("Key") {
                if let Some(k) = key.attr("name") {
                    target.insert(k.to_string(), key.text.clone());
                }
            }
        }
        let dir = match keys.get("PATH") {
            Some(p) if !p.is_empty() => game.resolve(p),
            _ => game.root.join("data/maps").join(name),
        };
        let file = |key: &str, default: &str| {
            dir.join(keys.get(key).filter(|v| !v.is_empty()).map(String::as_str).unwrap_or(default))
        };

        let terrain = load_terrain(&file("HIGHMAP", "displace.bin"))?;
        let water = load_water(&file("DETMAP", "water.raw"), terrain.n)?;
        let tiles = load_tiles(&file("TILES", "level.tile"), terrain.n)?;

        let weather = keys.get("WEATHERTYPE").cloned().unwrap_or_default();
        let detail = file("WEATHERDETAIL", "weatherdetail.xml");
        let lightmap = weather_detail(&detail, &weather, "day", "LightmapTexture").map(|f| dir.join(f)).filter(|p| p.is_file());
        let clouds = weather_detail(&detail, &weather, "day", "CloudsTexture")
            .map(|f| game.root.join("data/weathertexs").join(f))
            .filter(|p| p.is_file());
        let light = load_light(game, &keys, &weather, "day");
        // Купол неба: ширина по размеру уровня в патчах, высота — через делитель карты и погоды.
        let patches = terrain.n as f32 / 16.0;
        let divider = keys.get("SKYDOMEDIVIDER").and_then(|v| v.trim().parse::<f32>().ok()).filter(|d| *d > 0.0).unwrap_or(8.0);
        let sky_dome_height = sky_dome_width(patches) / (divider * light.sky_dome_factor);
        crate::loading::put(20, "LoadingDots");
        let (roads, road_spots, road_axes) = crate::roads::build(game, &file("ROADSET", "roads.xml"), &file("ROADMAP", "levelroads.xml"), &terrain);
        crate::loading::put(40, "LoadingDots");
        let grass = dir.join("grass.xml");

        let mut placements = Vec::new();
        let mut sounds = Vec::new();
        let mut particles = Vec::new();
        match xml::load(&dir.join("world.xml")) {
            Ok(world) => {
                for node in &world.children {
                    collect_world(node, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE, &terrain, game, &mut placements, &mut sounds, &mut particles);
                }
            }
            Err(e) => eprintln!("world.xml: {e:#}"),
        }
        let mut player = None;
        let mut wires = Vec::new();
        let mut vehicles = Vec::new();
        let mut targets = Vec::new();
        let debris = scene_debris(&file("SERVERDYN", "dynamicscene.xml"));
        match read_scene(game, &file("SERVERDYN", "dynamicscene.xml")) {
            Ok(scene) => {
                collect_scene(&scene, game, &terrain, &mut placements, &mut targets);
                collect_wires(&scene, game, &mut placements, &mut wires);
                player = find_player(&scene);
                collect_vehicles(&scene, game, scene_is_saved(&dir), &mut vehicles);
            }
            Err(e) => eprintln!("dynamicscene.xml: {e:#}"),
        }

        let cam = |k: &str| camera_keys.get(k).and_then(|v| v.trim().parse::<f32>().ok());
        let camera = match (cam("X"), cam("Y"), cam("Z")) {
            (Some(x), Some(y), Some(z)) => {
                Some((Vec3::new(x, y, z), cam("B").unwrap_or(0.0), cam("A").unwrap_or(0.0)))
            }
            _ => None,
        };

        let skins_to_load = skins_to_load(&dir);
        let pass_walls = load_pass_walls(&file("PLAYERPASSMAP", "player_passmap.bin"));
        Ok(Self {
            pass_walls,
            skins_to_load,
            name: name.to_string(),
            dir,
            keys,
            terrain,
            water,
            tiles,
            lightmap,
            clouds,
            sky_dome_height,
            light,
            roads,
            road_spots,
            road_axes,
            grass,
            placements,
            wires,
            sounds,
            particles,
            camera,
            player,
            vehicles,
            debris,
            targets,
        })
    }
}

fn load_terrain(path: &std::path::Path) -> Result<Terrain> {
    let bytes = std::fs::read(path).with_context(|| format!("не открыть {}", path.display()))?;
    let n = ((bytes.len() / 4) as f64).sqrt() as usize;
    ensure!(n >= 2 && n * n * 4 == bytes.len(), "{}: размер {} не квадрат float32", path.display(), bytes.len());
    let heights = bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
    Ok(Terrain { n, heights })
}

fn load_water(path: &std::path::Path, n: usize) -> Result<Water> {
    let side = n / 4;
    let levels = match std::fs::read(path) {
        Ok(bytes) if bytes.len() == side * side * 2 => {
            bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect()
        }
        // Воды может не быть вовсе — карта от этого не ломается.
        _ => vec![0; side * side],
    };
    Ok(Water { side, levels })
}

fn load_tiles(path: &std::path::Path, n: usize) -> Result<TileMap> {
    let bytes = std::fs::read(path).with_context(|| format!("не открыть {}", path.display()))?;
    let file = Tagged::parse(&bytes).with_context(|| format!("{}", path.display()))?;
    let mut r = file.require(0x0bad_f00d)?;
    let side = r.u32()? as usize;
    ensure!(side == n / 4, "сторона тайлмапа {side}, по рельефу ожидалось {}", n / 4);
    let _base = r.len_str()?;
    let count = r.u32()? as usize;
    let mut palette = Vec::with_capacity(count);
    for _ in 0..count {
        palette.push(r.len_str()?);
    }
    // Младший байт ячейки — индекс в палитре, старшие почти всегда нули.
    let cells = r.bytes(side * side * 4)?.chunks_exact(4).map(|c| c[0]).collect();
    Ok(TileMap { side, palette, cells })
}

/// Сторона купола неба: уровень в патчах по 128 юнитов плюс запас в два патча.
pub fn sky_dome_width(patches: f32) -> f32 {
    (patches + 2.0) * 128.0
}

/// Текстура погоды на время суток (лайтмап, облака) — у каждой карты имена свои и лежат
/// в weatherdetail.xml.
fn weather_detail(detail: &std::path::Path, weather: &str, time: &str, attr: &str) -> Option<String> {
    let root = xml::load(detail).ok()?;
    let items: Vec<_> = root.children_named("WeatherItem").collect();
    let item = items
        .iter()
        .find(|i| i.attr("name").is_some_and(|n| n.eq_ignore_ascii_case(weather)))
        .or(items.first())?;
    let file = item
        .children_named("ColorType")
        .find(|c| c.attr("name") == Some(time))
        .and_then(|c| c.attr(attr))
        .map(str::to_string);
    file
}

fn load_light(game: &Game, keys: &HashMap<String, String>, weather: &str, time: &str) -> Light {
    let mut light = Light {
        sky: Vec3::new(0.48, 0.57, 0.69),
        fog: Vec3::new(0.91, 0.90, 0.82),
        ambient: Vec3::splat(0.6),
        diffuse: Vec3::splat(0.9),
        sun_dir: Vec3::new(0.5, 0.7, 0.5).normalize(),
        sky_dome_factor: 1.0,
    };
    if let Ok(root) = xml::load(&game.root.join("data/weather.xml")) {
        let item = root
            .children_named("WeatherItem")
            .find(|i| i.attr("name").is_some_and(|n| n.eq_ignore_ascii_case(weather)));
        if let Some(item) = item {
            let attr = format!("{time}Color");
            let color = |tag: &str| {
                let v = item.child(tag)?.attr_floats(&attr)?;
                (v.len() >= 3).then(|| Vec3::new(v[0], v[1], v[2]) / 255.0)
            };
            light.sky = color("Sky").unwrap_or(light.sky);
            light.fog = color("Fog").unwrap_or(light.fog);
            light.ambient = color("Ambient").unwrap_or(light.ambient);
            light.diffuse = color("Diffuse").unwrap_or(light.diffuse);
            light.sky_dome_factor = item.attr_f32("skyDomeFactor").filter(|f| *f > 0.0).unwrap_or(1.0);
        }
    }
    // Азимут от севера (+Z) к востоку (+X), возвышение от горизонта.
    let num = |k: &str, d: f32| keys.get(k).and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(d);
    let (az, asc) = (num("SUN_AZIMUTH", 45.0).to_radians(), num("SUN_DAY_ASCENTION", 55.0).to_radians());
    light.sun_dir = Vec3::new(az.sin() * asc.cos(), asc.sin(), az.cos() * asc.cos()).normalize();
    light
}

/// `servers.xml` карты: скины моделей из `params` (`skins: 0 1 2;`); пустой список — все.
fn skins_to_load(dir: &std::path::Path) -> HashMap<String, Vec<usize>> {
    let mut out = HashMap::new();
    let Ok(doc) = xml::load(&dir.join("servers.xml")) else { return out };
    for server in doc.children_named("AnimatedModelsServer") {
        for item in server.children_named("Item") {
            let (Some(id), Some(params)) = (item.attr("id"), item.attr("params")) else { continue };
            let Some(start) = params.find("skins:") else { continue };
            let Some(len) = params[start + 6..].find(';') else { continue };
            let list: Vec<usize> = params[start + 6..start + 6 + len].split(|c: char| "(), ;\t".contains(c)).filter_map(|t| t.trim().parse().ok()).collect();
            if !list.is_empty() {
                out.insert(id.to_ascii_lowercase(), list);
            }
        }
    }
    out
}

pub(crate) fn parse_rot(v: Option<Vec<f32>>) -> Quat {
    match v.as_deref() {
        Some([x, y, z, w]) => {
            let q = Quat::from_xyzw(*x, *y, *z, *w);
            if q.length_squared() > 1e-6 { q.normalize() } else { Quat::IDENTITY }
        }
        _ => Quat::IDENTITY,
    }
}

/// Статичная обстановка из `world.xml`: дерево узлов, координаты детей — от родителя.
#[allow(clippy::too_many_arguments)]
fn collect_world(node: &xml::Element, parent_pos: Vec3, parent_rot: Quat, parent_scale: Vec3, terrain: &Terrain, game: &Game, out: &mut Vec<Placement>, sounds: &mut Vec<(String, Vec3, bool)>, particles: &mut Vec<(crate::effects::ParticleNode, glam::Mat4)>) {
    if !node.name.eq_ignore_ascii_case("Node") {
        return;
    }
    let org = node.attr_floats("org").filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2])).unwrap_or(Vec3::ZERO);
    let mut pos = parent_pos + parent_rot * org;
    // orgRel="1": высота отсчитывается от рельефа, а не от нуля мира.
    if node.attr("orgRel") == Some("1") {
        pos.y = terrain.height(pos.x, pos.z) + org.y;
    }
    let rot = parent_rot * parse_rot(node.attr_floats("rot"));
    let class = node.attr("class").unwrap_or("");
    if matches!(class, "SgAnimatedModelNode" | "SgGameUnitNode" | "SgStaticModelNode") {
        if let Some(id) = node.attr("id") {
            let scale = node.attr_floats("scale").filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2])).unwrap_or(Vec3::ONE);
            if game.model_file(id).is_some() {
                let num = |k: &str| node.attr(k).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                out.push(Placement { model: id.to_ascii_lowercase(), pos, rot, scale, solid: true, breakable: None, thin_shadow: false, owner: None, object: String::new(), loose: false, prototype: String::new(), belong: -1, skin: num("skin"), cfg: num("cfg") });
            }
        }
    }
    if class == "SgSoundSourceNode" {
        if let Some(id) = node.attr("id") {
            let looped = node.attr("looped").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(1) != 0;
            sounds.push((id.trim().to_string(), pos, looped));
        }
    }
    let particle_scale = parent_scale * crate::effects::node_scale(node);
    if matches!(class, "SgParticlesNode" | "SgParticlesOpaqueNode") {
        if let Some(id) = node.attr("id") {
            let spec = crate::effects::ParticleNode {
                id: id.trim().to_string(), opaque: class == "SgParticlesOpaqueNode", scale: particle_scale,
            };
            particles.push((spec, glam::Mat4::from_rotation_translation(rot, pos)));
        }
    }
    for child in &node.children {
        collect_world(child, pos, rot, particle_scale, terrain, game, out, sounds, particles);
    }
}

/// Игрок — объект с прототипом `player`; его машина лежит внутри него.
fn find_player(scene: &xml::Element) -> Option<PlayerStart> {
    let player = scene.children_named("Object").find(|o| o.attr("Prototype").is_some_and(|p| p.eq_ignore_ascii_case("player")))?;
    let car = player.children_named("Object").find(|o| o.attr("Pos").is_some())?;
    let p = car.attr_floats("Pos").filter(|p| p.len() >= 3)?;
    Some(PlayerStart {
        prototype: car.attr("Prototype")?.to_string(),
        parts: Vec::new(),
        health: None,
        wreck: None,
        absent: Vec::new(),
        headlights: headlights_of(car),
        absent_wheels: Vec::new(),
        anims: scene_anims(car),
        actions: scene_actions(car),
        groups: scene_groups(car),
        durability: scene_durability(car),
        path: None,
        motion: motion_of(car),
        id: car.attr("ObjectId").and_then(|v| v.trim().parse().ok()),
        name: car.attr("Name").unwrap_or("").to_string(),
        belong: car.attr("Belong").and_then(|b| b.trim().parse().ok()).unwrap_or(1100),
        pos: Vec3::new(p[0], p[1], p[2]),
        rot: parse_rot(car.attr_floats("Rot")),
    })
}

/// Машины сцены, кроме машины игрока. Лежат внутри команд (`settlementTeam`) на любой глубине,
/// координаты у них мировые.
fn collect_vehicles(node: &xml::Element, game: &Game, saved: bool, out: &mut Vec<PlayerStart>) {
    for obj in node.children_named("Object") {
        let Some(proto) = obj.attr("Prototype") else { continue };
        if proto.eq_ignore_ascii_case("player") {
            continue;
        }
        let pos = obj.attr_floats("Pos").filter(|p| p.len() >= 3);
        match pos {
            Some(p) if game.prototype_attr(proto, "Class").is_some_and(|c| crate::script::is_kind_of(c, "Vehicle")) => {
                let mut start = vehicle_start(obj, proto, &p);
                // `SAVE_FULL`: пропущенную часть не восстанавливают из прототипа. Остовам нужны
                // модели оторванных частей для восстановления их состояния в `wreck_loaded`.
                if saved && start.wreck.is_none() && !start.parts.is_empty() {
                    let missing: Vec<_> = crate::generator::default_parts(game, proto).into_keys()
                        .filter(|s| !start.parts.iter().any(|(slot, _)| slot == s))
                        .map(|slot| (slot, String::new()))
                        .collect();
                    start.parts.extend(missing);
                }
                out.push(start);
            }
            _ => collect_vehicles(obj, game, saved, out),
        }
    }
}

/// Машина сцены или сейва по своему узлу (`Vehicle::LoadFromXML`): части, здоровье, гибель, ход, повреждения.
pub fn vehicle_start(obj: &xml::Element, proto: &str, p: &[f32]) -> PlayerStart {
    PlayerStart {
        prototype: proto.to_string(),
        parts: scene_parts(obj).0,
        health: scene_parts(obj).1,
        wreck: wreck_of(obj),
        headlights: headlights_of(obj),
        absent_wheels: obj
            .child("Runtime")
            .and_then(|r| r.child("Wheels"))
            .map_or(Vec::new(), |w| w.children_named("WheelInfo").filter(|i| i.attr("present").is_some_and(|v| matches!(v.trim(), "0" | "no" | "false"))).filter_map(|i| i.attr("Id")?.trim().parse().ok()).collect()),
        absent: obj.child("Parts").map_or(Vec::new(), |ps| ps.children.iter().filter(|p| !p.name.eq_ignore_ascii_case("Part") && p.attr("present").is_some_and(|v| matches!(v.trim(), "0" | "no" | "false"))).map(|p| p.name.clone()).collect()),
        id: obj.attr("ObjectId").and_then(|v| v.trim().parse().ok()),
        anims: scene_anims(obj),
        actions: scene_actions(obj),
        groups: scene_groups(obj),
        durability: scene_durability(obj),
        path: ext_path_of(obj),
        motion: motion_of(obj),
        name: obj.attr("Name").unwrap_or("").to_string(),
        belong: obj.attr("Belong").and_then(|b| b.trim().parse().ok()).unwrap_or(-1),
        pos: Vec3::new(p[0], p[1], p[2]),
        rot: parse_rot(obj.attr_floats("Rot")),
    }
}

/// Числа ломаемого объекта, если прототип — `BreakableObject`.
pub(crate) fn breakable_of(game: &Game, proto: &str) -> Option<Breakable> {
    game.prototype_attr(proto, "Class").is_some_and(|c| c == "BreakableObject").then(|| {
        let size = game
            .prototype_attr(proto, "Size")
            .map(|s| s.split_whitespace().filter_map(|v| v.parse::<f32>().ok()).collect::<Vec<_>>())
            .filter(|v| v.len() >= 3)
            .map(|v| Vec3::new(v[0], v[1], v[2]))
            .unwrap_or(Vec3::new(1.0, 2.0, 1.0));
        Breakable {
            size: size.max(Vec3::splat(0.2)),
            // `SimplePhysicObjPrototypeInfo::m_massValue`: без `Mass` — 1.
            mass: game.prototype_f32(proto, "Mass").unwrap_or(1.0),
            critical_energy: game.prototype_f32(proto, "CriticalHitEnergy").unwrap_or(0.0),
            destroyable: game.prototype_f32(proto, "Destroyable").unwrap_or(0.0) > 0.0,
            intersection: game.prototype_f32(proto, "IntersectionRadius").unwrap_or(0.0),
        }
    })
}

/// Поставить один объект по прототипу: простую модель, турель из частей (дот и орудие).
/// Машины и ящики здесь не ставятся — у них своя сборка с физикой.
#[allow(clippy::too_many_arguments)]
/// Классы, которые ставит бой своей логикой (боссы, станции и дроны тарелки, грузы крана), а не расстановка уровня.
pub const BOSS_CLASSES: [&str; 7] = ["Boss02", "Boss03", "Boss04", "Boss04Station", "Boss04Drone", "BossMetalArm", "BossMetalArmLoad"];

pub(crate) fn place_prototype(game: &Game, proto: &str, name: &str, belong: i32, pos: Vec3, rot: Quat, out: &mut Vec<Placement>, targets: &mut Vec<Target>) {
    let wreck = |attr: &str| game.prototype_attr(proto, attr).filter(|m| game.model_file(m).is_some()).map(|m| m.to_ascii_lowercase());
    let class = game.prototype_attr(proto, "Class").unwrap_or("");
    // Ящики — подвижные тела со складом, их ставит `Drive`; боссы, их части и грузы — тоже (`bosses.rs`); пешеходы
    // (`PhysicUnit`) ходят и гибнут куклой — их модель подвижная, как у поставленных скриптом.
    if crate::script::is_kind_of(class, "Vehicle") || class == "RopeObj" || class == "Chest" || class == "PhysicUnit" || class == "Submarine" || BOSS_CLASSES.contains(&class) {
        return;
    }
    if let Some(model) = game.prototype_model(proto) {
        if game.model_file(model).is_some() {
            // Город (`Town` — `SimplePhysicObj`, `m_bCollisionTrimeshAllowed = true`) твёрдый своей моделью: сеткой и
            // примитивами. У большинства городов постройки стоят в `world.xml`, а Минин (`minintown`) и заправки — одной
            // моделью прототипа, и без этого были проходимы насквозь.
            let solid = class == "Town";
            out.push(Placement { model: model.to_ascii_lowercase(), pos, rot, scale: Vec3::ONE, solid, breakable: breakable_of(game, proto), thin_shadow: false, owner: None, object: name.to_string(), loose: false, prototype: proto.to_string(), belong, skin: 0, cfg: 0 });
        }
        return;
    }
    if game.prototype_chain(proto).iter().any(|p| p.child("MainPartDescription").is_some()) {
        match vehicle::static_parts(game, proto) {
            Ok(spec) => {
                let base = glam::Mat4::from_rotation_translation(rot, pos);
                let first = out.len();
                targets.push(Target {
                    name: name.to_string(),
                    prototype: proto.to_string(),
                    max_health: game.prototype_f32(proto, "MaxHealth").unwrap_or(100.0),
                    wreck: wreck("DestroyedModel"),
                    pos,
                    rot,
                    belong,
                    look_radius: game.prototype_f32(proto, "LookRadius").unwrap_or(0.0),
                    intersection: game.prototype_f32(proto, "IntersectionRadius").unwrap_or(0.0),
                    parts: first..first + spec.parts.len(),
                    gun: spec.guns.into_iter().next().map(|g| {
                        let (b, r) = (first + g.base, first + g.barrel);
                        (g, b, r)
                    }),
                });
                let owner = Some(targets.len() - 1);
                for part in spec.parts {
                    let (scale, rot, pos) = (base * part.local).to_scale_rotation_translation();
                    out.push(Placement { model: part.model, pos, rot, scale, solid: true, breakable: None, thin_shadow: false, owner, object: String::new(), loose: false, prototype: String::new(), belong: -1, skin: 0, cfg: 0 });
                }
            }
            Err(e) => eprintln!("объект {proto}: {e:#}"),
        }
    }
}

/// Объекты сцены из `dynamicscene.xml` на любой глубине вложенности: деревья, ящики, турели,
/// а также записанные в сцену дети заготовок (баррикады, `ObjPrefab`). Из `ObjInfos` заводятся только части
/// заготовки, созданной скриптом и пришедшей из сейва (модели без объекта, `ObjPrefab::CreateChildren`).
fn collect_scene(node: &xml::Element, game: &Game, terrain: &Terrain, out: &mut Vec<Placement>, targets: &mut Vec<Target>) {
    for obj in node.children_named("Object") {
        collect_scene(obj, game, terrain, out, targets);
        let (Some(proto), Some(p)) = (obj.attr("Prototype"), obj.attr_floats("Pos")) else { continue };
        if p.len() < 3 {
            continue;
        }
        let pos = Vec3::new(p[0], p[1], p[2]);
        let rot = parse_rot(obj.attr_floats("Rot"));
        let belong = obj.attr("Belong").and_then(|b| b.trim().parse().ok()).unwrap_or(-1);
        let name = obj.attr("Name").unwrap_or("");
        let first = out.len();
        place_prototype(game, proto, name, belong, pos, rot, out, targets);
        // `SimplePhysicObj::SetScale` применяет NodeScale и к модели, и к формам столкновений.
        if let (Some(scale), [placement]) = (obj.attr_f32("NodeScale"), &mut out[first..]) {
            placement.scale = Vec3::splat(scale);
        }
        // Сейв: сорванный ломаемый объект (`State="1"`) стоит, где упал, и сразу подвижен.
        if obj.child("Runtime").and_then(|r| r.attr("State")).is_some_and(|v| v.trim() == "1") {
            for p in out[first..].iter_mut().filter(|p| p.breakable.is_some()) {
                p.loose = true;
            }
        }

        let Some(infos) = game.prototype_chain(proto).iter().find_map(|p| p.child("ObjInfos")) else { continue };
        // Что из заготовки уже записано в сцену своим объектом — второй раз не ставится.
        let saved: Vec<&str> = obj
            .children_named("Object")
            .filter(|c| c.attr("Pos").is_some())
            .filter_map(|c| c.attr("Prototype").and_then(|p| game.prototype_attr(p, "Class")))
            .collect();
        // Заготовка из сейва (`ObjectId`): её стены и турели — объекты, записанные в сейв сами (или
        // убранные — тогда их нет); заводятся заново только безымянные части без объекта (модели).
        let from_save = obj.attr("ObjectId").is_some() && !name.is_empty();
        // Заготовка сцены карты (`SAVE_LEVEL`): оригинал грузит её через `CreateEntityForLoad` без `CreateChildren` —
        // детей у неё ровно столько, сколько записано в сцене. Части, удалённые в редакторе (мешки и заборы засад r3m2,
        // вместо которых стоят свои, повёрнутые), второй раз с нулевым углом не встают (issue #4).
        if !from_save {
            continue;
        }
        for (n, info) in infos.children_named("ObjInfo").enumerate() {
            let Some(child) = info.attr("Prototype") else { continue };
            let child_name = format!("{name}_Child{}", n + 1);
            let class = game.prototype_attr(child, "Class").unwrap_or("");
            if saved.contains(&class) {
                continue;
            }
            let object = class == "BreakableObject" || game.prototype_chain(child).iter().any(|p| p.child("MainPartDescription").is_some());
            if from_save && object && info.attr("ModelName").is_none_or(|m| m.is_empty()) {
                continue;
            }
            let rel = info.attr_floats("RelPos").filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2])).unwrap_or(Vec3::ZERO);
            let mut at = pos + rot * rel;
            let child_rot = rot * parse_rot(info.attr_floats("RelRot"));
            match info.attr("ModelName").filter(|m| !m.is_empty() && game.model_file(m).is_some()) {
                // Обстановка без прототипа с моделью: модель и масштаб заданы прямо в заготовке.
                Some(model) => out.push(Placement {
                    model: model.to_ascii_lowercase(),
                    pos: at,
                    rot: child_rot,
                    scale: Vec3::splat(info.attr_f32("Scale").unwrap_or(1.0)),
                    solid: true,
                    breakable: None,
                    thin_shadow: false,
                    owner: None,
                    object: String::new(),
                    loose: false,
                    prototype: String::new(),
                    belong: -1,
                    skin: 0,
                    cfg: 0,
                }),
                None => {
                    // Стены и турели баррикад стоят на земле, каждая на своей высоте.
                    if class == "BreakableObject" || class == "StaticAutoGun" {
                        at.y = terrain.height(at.x, at.z) + rel.y;
                    }
                    place_prototype(game, child, &child_name, belong, at, child_rot, out, targets);
                }
            }
        }
    }
}

/// Провода (`Class="RopeObj"`): модель лежит вдоль своей оси Z и растягивается от одной точки
/// привязки (`PostTiePos`) до другой, как в `ropeobj.cpp` оригинала. Провис — в самой модели.
fn collect_wires(scene: &xml::Element, game: &Game, out: &mut Vec<Placement>, wires: &mut Vec<Wire>) {
    // Протяжённость модели по Z: (начало, длина).
    let mut spans: HashMap<String, Option<(f32, f32)>> = HashMap::new();
    for obj in scene.children_named("Object") {
        let Some(proto) = obj.attr("Prototype") else { continue };
        if !game.prototype_attr(proto, "Class").is_some_and(|c| c == "RopeObj") {
            continue;
        }
        let posts: Vec<(String, Vec3)> = obj
            .children_named("Post")
            .filter_map(|post| post.attr_floats("PostTiePos").filter(|p| p.len() >= 3).map(|p| (post.attr("ServerObjName").unwrap_or("").trim().to_string(), Vec3::new(p[0], p[1], p[2]))))
            .collect();
        let ties: Vec<Vec3> = posts.iter().map(|p| p.1).collect();
        let (Some(model), [from, to]) = (game.prototype_model(proto), ties.as_slice()) else { continue };
        let model = model.to_ascii_lowercase();
        let span = *spans.entry(model.clone()).or_insert_with(|| {
            let loaded = gam::Model::load(&game.model_file(&model)?).ok()?;
            let length = loaded.bbox_max[2] - loaded.bbox_min[2];
            (length > 0.01).then_some((loaded.bbox_min[2], length))
        });
        let Some((start, length)) = span else { continue };
        let along = *to - *from;
        let distance = along.length();
        if distance < 0.01 {
            continue;
        }
        let z = along / distance;
        let x = Vec3::Y.cross(z).try_normalize().unwrap_or(Vec3::X);
        let rot = Quat::from_mat3(&Mat3::from_cols(x, z.cross(x), z));
        let stretch = distance / length;
        let broken_model = game.prototype_attr(proto, "BrokenModel").map(|m| m.trim().to_ascii_lowercase()).filter(|m| game.model_file(m).is_some());
        wires.push(Wire { placement: out.len(), posts: [posts[0].clone(), posts[1].clone()], broken_model });
        out.push(Placement {
            model,
            pos: *from - z * (start * stretch),
            rot,
            scale: Vec3::new(1.0, 1.0, stretch),
            solid: false,
            breakable: None,
            thin_shadow: true,
            owner: None,
            object: String::new(),
            loose: false,
            prototype: String::new(),
            belong: -1,
            skin: 0,
            cfg: 0,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn world_particle_scale_reaches_fire_and_ring() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let root = xml::parse(r#"<Node scale="2 2 2" org="10 15 20">
            <Node class="SgParticlesOpaqueNode" id="PS_VEN_WSPLASH_RING" scale="3 3 3"/>
            <Node class="SgParticlesNode" id="PS_WHEEL_FIRE_BIG_MAIN1" scale="0.25 0.25 0.25"/>
        </Node>"#).unwrap();
        let terrain = Terrain { n: 2, heights: vec![0.0; 4] };
        let mut nodes = Vec::new();
        collect_world(&root, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE, &terrain, &game,
            &mut Vec::new(), &mut Vec::new(), &mut nodes);
        assert_eq!(nodes.len(), 2);
        assert!(nodes[0].0.opaque && !nodes[1].0.opaque);
        for ((spec, at), scale) in nodes.into_iter().zip([6.0, 0.5]) {
            assert_eq!(spec.scale, Vec3::splat(scale));
            assert_eq!(at.w_axis.truncate(), Vec3::new(10.0, 15.0, 20.0));
            let mut ps = crate::particles::Particles::new(&game, None, None);
            let key = ps.spawn(&game, None, &[spec], at, false).unwrap();
            assert!((0..60).any(|_| {
                ps.update(17, None);
                ps.node_particles(key) > 0
            }));
        }
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn saved_gang_does_not_restore_unattachable_storm() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let dir = std::env::temp_dir().join("exm_test_351_scene");
        let file = dir.join("dynamicscene.xml");
        let scene = xml::parse(r#"<DynamicScene><Object Prototype="FelixsSmallGang">
            <Object Prototype="Molokovoz01" Pos="0 0 0"><Parts>
                <CHASSIS Prototype="molokovozChassis" present="1"/>
                <CABIN Prototype="molokovozCab01" present="1"/>
                <BASKET Prototype="molokovozCargo01" present="1"/>
                <CABIN_SMALL_GUN Prototype="storm01" present="1"/>
                <BASKET_SMALL_GUN_0 Prototype="storm01" present="1"/>
            </Parts></Object>
        </Object></DynamicScene>"#).unwrap();
        set_scene(&dir, Some(scene));
        let scene = read_scene(&game, &file).unwrap();
        set_scene(&dir, None);
        let parts = scene.child("Object").unwrap().child("Object").unwrap().child("Parts").unwrap();
        assert!(parts.child("CABIN_SMALL_GUN").is_none());
        assert!(parts.child("BASKET_SMALL_GUN_0").is_some());
        let mut vehicles = Vec::new();
        collect_vehicles(&scene, &game, true, &mut vehicles);
        let truck = &vehicles[0];
        let spec = crate::vehicle::build_with(&game, &truck.prototype, &truck.parts).unwrap();
        assert!(spec.guns.iter().all(|g| g.slot != "CABIN_SMALL_GUN"));
        assert!(spec.guns.iter().any(|g| g.slot == "BASKET_SMALL_GUN_0"));
    }

    /// Ход машины из сейва в виде оригинала: скорости корпуса, передача, обороты, колёса; `WheelInfo` без `Id`
    /// берёт прежний номер; скорости ниже порога не записаны — ноль.
    #[test]
    fn saved_motion_reads_original_runtime() {
        let car = xml::parse(
            r#"<Object Prototype="Bug01" Pos="0 0 0"><Runtime LinearVelocity="1 2 30" CurrentGear="7" EngineRPM="3500">
            <Wheels><WheelInfo Id="1" present="1"><Wheel Pos="1 2 3" Rot="0 0 0 1"><Runtime AngularVelocity="-40 0 0"/></Wheel></WheelInfo>
            <WheelInfo present="0"/></Wheels></Runtime></Object>"#,
        )
        .unwrap();
        let m = motion_of(&car).unwrap();
        assert_eq!(m.lin, Vec3::new(1.0, 2.0, 30.0));
        assert_eq!(m.ang, Vec3::ZERO);
        assert_eq!((m.gear, m.rpm), (Some(4), Some(3500.0)));
        assert_eq!(m.wheels.len(), 2);
        assert!(m.wheels[0].is_none());
        let (pos, _, lin, ang) = m.wheels[1].unwrap();
        assert_eq!((pos, lin, ang), (Vec3::new(1.0, 2.0, 3.0), Vec3::ZERO, Vec3::new(-40.0, 0.0, 0.0)));
        let still = xml::parse(r#"<Object Prototype="Bug01"><Runtime Headlights="1"/></Object>"#).unwrap();
        assert!(motion_of(&still).is_none());
    }
    /// Обломок и огонь остова в сейве (№338, #124): обломок `vehicleSplinter` записывается и читается без потерь,
    /// сцена сейва отдаёт его не реестру, а в `scene_debris`; `AnimAction`/`EffectAction` гнёзд и колёс читаются.
    #[test]
    fn wreck_debris_and_fire_roundtrip() {
        let d = SavedDebris { model: "sml3Cab01".into(), pos: Vec3::new(1.0, 2.0, 3.0), rot: Quat::IDENTITY, life: 41.5, anim: 8, effect: 9, center: Vec3::new(0.0, 0.5, 0.0), half: Vec3::new(1.0, 0.5, 2.0), mass: 12.0 };
        let node = d.node();
        assert_eq!(SavedDebris::read(&node), Some(d.clone()));
        // Сейв оригинала: без своих атрибутов — коробка и масса по умолчанию, огонь и срок — свои.
        let vanilla = xml::parse(r#"<Object Prototype="vehicleSplinter" Pos="5 6 7"><Runtime ModelName="w.gam" DeadTimeActive="1" DeadTimer="12.0" EffectAction="8"/></Object>"#).unwrap();
        let v = SavedDebris::read(&vanilla).unwrap();
        assert_eq!((v.life, v.effect, v.mass), (12.0, 8, 2.0));
        let dir = std::env::temp_dir().join("exm_test_338_scene");
        let mut scene = xml::Element::new("DynamicScene");
        scene.children.push(node);
        scene.children.push(xml::parse(r#"<Object Prototype="Bug01" Pos="0 0 0"/>"#).unwrap());
        set_scene(&dir, Some(scene));
        let file = map_file(&dir, "dynamicscene.xml");
        let kept = read_scene_raw(&file).unwrap();
        assert_eq!(kept.children.len(), 1, "обломок не должен попасть в реестр");
        assert_eq!(scene_debris(&file), vec![d]);
        set_scene(&dir, None);
        assert!(scene_debris(&file).is_empty());
        let car = xml::parse(
            r#"<Object Prototype="Sml301"><Parts><CABIN present="1"><Runtime AnimAction="8" EffectAction="9"/></CABIN><BASKET present="1"><Runtime MpHealth0="1"/></BASKET></Parts>
            <Runtime TimeAfterDeath="3"><Wheels><WheelInfo Id="0" present="1"><Wheel><Runtime AnimAction="9" EffectAction="9"/></Wheel></WheelInfo><WheelInfo present="0"/><WheelInfo present="1"><Wheel><Runtime EffectAction="8"/></Wheel></WheelInfo></Wheels></Runtime></Object>"#,
        )
        .unwrap();
        let a = scene_actions(&car);
        assert_eq!(a.parts, vec![("CABIN".to_string(), (8, 9))]);
        assert_eq!(a.wheels, vec![(0, (9, 9)), (2, (0, 8))]);
    }
    /// Машина сейва с нулём здоровья шасси — остов, а бессмертная (`ImmortalMode`) — живая (№169); записанная
    /// гибель (`TimeAfterDeath`) — остов и у бессмертной.
    #[test]
    fn immortal_with_zero_health_loads_alive() {
        let car = |rt: &str| {
            xml::parse(&format!(r#"<Object Prototype="Sml301">{rt}<Parts><CHASSIS present="1" Prototype="sml3chassis"><Runtime Health="0"/></CHASSIS></Parts></Object>"#)).unwrap()
        };
        assert!(wreck_of(&car("")).is_some());
        assert!(wreck_of(&car(r#"<Runtime ImmortalMode="0"/>"#)).is_some());
        assert!(wreck_of(&car(r#"<Runtime ImmortalMode="1"/>"#)).is_none());
        assert!(wreck_of(&car(r#"<Runtime ImmortalMode="1" TimeAfterDeath="3.0"/>"#)).is_some());
    }
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn settlement_children_inherit_belong_in_scene_and_save() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let dir = std::env::temp_dir().join(format!("exm_test_town_belong_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = r#"<DynamicScene><Object Name="TestTown" Prototype="TownSouth" Belong="1008">
            <Object Name="TestGun" Prototype="staticAutoGun04" Belong="1013" Pos="0 0 0">
                <Parts><CANNON Prototype="pkt01" Belong="1013" /></Parts>
                <Object Name="Nested" Prototype="genericLocation" Belong="1013" />
            </Object>
            <Object Name="TestLocation" Prototype="genericLocation" Belong="1013" />
        </Object><Object Name="IndependentGun" Prototype="staticAutoGun04" Belong="1013" Pos="0 0 0" /></DynamicScene>"#;
        let file = dir.join("dynamicscene.xml");
        std::fs::write(&file, source).unwrap();
        let terrain = Level::load(&game, "r1m1").unwrap().terrain;
        for saved in [false, true] {
            if saved {
                let mut scene = xml::load(&file).unwrap();
                scene.children[0].set("ObjectId", 5);
                set_scene(&dir, Some(scene));
            }
            let scene = read_scene(&game, &file).unwrap();
            let town = &scene.children[0];
            assert_eq!(town.children[0].attr("Belong"), Some("1008"));
            assert_eq!(town.children[0].children[1].attr("Belong"), Some("1008"));
            assert_eq!(town.children[0].children[0].children[0].attr("Belong"), Some("1008"));
            assert_eq!(town.children[1].attr("Belong"), Some("1008"));
            let mut placements = Vec::new();
            let mut targets = Vec::new();
            collect_scene(&scene, &game, &terrain, &mut placements, &mut targets);
            assert_eq!(targets.iter().find(|t| t.name == "TestGun").unwrap().belong, 1008);
            assert_eq!(targets.iter().find(|t| t.name == "IndependentGun").unwrap().belong, 1013);
            let world = crate::world::World::load(&game, &dir, "test", 4096.0);
            assert_eq!(world.get(world.find("TestGun").unwrap()).unwrap().belong, 1008);
            assert_eq!(world.get(world.find("IndependentGun").unwrap()).unwrap().belong, 1013);
        }
        set_scene(&dir, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Заготовки сцены карты — только с записанными в сцену детьми (`CreateEntityForLoad` без `CreateChildren`, issue
    /// #4): у `js_brickbar57` r3m2 записан один дот — стен `Breakable_BrickWall1` из `ObjInfos` с нулевым углом нет,
    /// у `js_barrelbar44` (записана только команда) — ни одного ребёнка; турели засад на месте.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn scene_prefab_children_only_written() {
        let root = crate::test_snapshot();
        let game = Game::open(root).expect("игра");
        let level = Level::load(&game, "r3m2").expect("карта");
        let names = level.placements.iter().map(|p| &p.object).chain(level.targets.iter().map(|t| &t.name));
        let of = |prefix: &str| names.clone().filter(|n| n.to_ascii_lowercase().starts_with(prefix)).cloned().collect::<std::collections::BTreeSet<_>>();
        assert_eq!(of("js_brickbar57_child").into_iter().collect::<Vec<_>>(), ["js_brickbar57_Child1"]);
        assert!(of("js_barrelbar44_child").is_empty());
        assert_eq!(of("barricade5_gwg79_child").len(), 2);
    }
}
