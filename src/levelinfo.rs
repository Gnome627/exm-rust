//! Сведения о картах для интерфейса по `game/uimisc/levelinfo.cpp` и `visibilitymap.cpp`:
//! описания карт (`LevelInfo`: `levelinfo_hd.xml` из `pathToLevelInfo` — полное имя, картинки
//! локальной и глобальной карты, север), размеры карт (`LEVELSIZE` в `.ssl`), известные и
//! посещённые карты, объекты на картах (`ObjectInfo`: города, логова и выезды — что видно на
//! локальной карте и чем карты связаны на глобальной), цены городов, запомненные при выезде, и
//! видимость карт (`VisibilityMap`): туман неизведанного.
//!
//! Видимость карты — сетка клеток по 128 м: клетка под машиной игрока открывается каждый кадр,
//! скрипты открывают круги и прямоугольники (`AddVisibilityCircleForLevel`). Открытая клетка
//! вычитает из непрозрачности тумана (картинка по 16 м на точку, серая) круг `VisibilityCircle`
//! диаметром в два радиуса видимости (`minimapVisibilityRadius`, 512 м).

use crate::formats::{dds, xml};
use crate::world::World;
use glam::Vec3;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// Клетка видимости и точка картинки тумана, м (`* 0.0078125`, `* 0.0625`).
pub const VIS_CELL: f32 = 128.0;
pub const VIS_PIXEL: f32 = 16.0;
/// Туман нетронутой карты (`ClearBg`: `0xFF808080` — серый, непрозрачный).
pub const FOG_GREY: u8 = 0x80;
/// Точка картинки видна, если её непрозрачность не больше этого (`IsWorldPositionVisible`).
const VISIBLE_ALPHA: u8 = 0xC8;

/// Описание карты (`LevelInfo`).
#[derive(Clone, Debug)]
pub struct LevelInfo {
    pub name: String,
    pub file: String,
    pub full_name: String,
    /// Картинка локальной карты (`image0`) и значок на глобальной (`image1`).
    pub image0: Option<PathBuf>,
    pub image1: Option<PathBuf>,
    /// Куда на карте север (`north`, без него −Z).
    pub north: Vec3,
    /// Блоки музыки карты (`musicBlocks`, через пробел): `BlockMusicManager::Reset` берёт случайный.
    pub music_blocks: Vec<String>,
}

/// Объект на карте (`ObjectInfo`): город, логово или выезд.
#[derive(Clone, Debug, Default)]
pub struct ObjectInfo {
    pub name: String,
    pub full_name: String,
    pub prototype: String,
    /// Класс прототипа (`GetObjectClass`).
    pub class: String,
    pub level: String,
    pub pos: Vec3,
    pub belong: i32,
    pub ruined: bool,
    /// Адрес перехода выезда (`m_passageAddress`) и активна ли локация (свойство 53).
    pub passage: String,
    pub active: bool,
    /// Номер объекта, пока игрок на его карте (`m_objectId`, иначе −1).
    pub id: Option<i32>,
    /// Цены товаров, запомненные при выезде из города (`m_savedPrices`: по номеру прототипа —
    /// прототип, почём город продаёт и почём покупает), и не забываются ли они при переезде.
    pub prices: BTreeMap<usize, (String, i32, i32)>,
    pub prices_persistent: bool,
}

impl ObjectInfo {
    /// `IsTown`: прототип — город (`PetrolStationTown` тоже `Town`).
    pub fn is_town(&self) -> bool {
        self.class == "Town"
    }

    pub fn is_location(&self) -> bool {
        self.class == "Location"
    }

    /// `GetPassageAddress`: только у активной локации.
    pub fn passage_address(&self) -> Option<&str> {
        (self.is_location() && self.active).then_some(self.passage.as_str())
    }
}

/// Карта из адреса перехода (`Location::GetLevelNameFromPassageAddress`): первое слово.
pub fn level_from_passage(address: &str) -> String {
    address.split(|c: char| "(), ;\t".contains(c)).find(|t| !t.is_empty()).unwrap_or("").to_string()
}

/// Видимость карты (`VisibilityMap`).
#[derive(Clone, Debug)]
pub struct VisMap {
    /// Сетка клеток по 128 м (`m_grid`): открыта ли клетка; ещё не нарисованные (`m_newCellIds`).
    pub grid_size: usize,
    pub grid: Vec<bool>,
    new_cells: BTreeSet<usize>,
    /// Непрозрачность тумана по точкам 16 м (альфа `m_bgBits`), строки по +Z.
    pub bg_size: usize,
    pub bg: Vec<u8>,
    /// Счётчик перерисовок картинки: окно карты заводит новую текстуру, когда он сдвинулся.
    pub version: u64,
}

impl VisMap {
    /// `SetUpForLevel`: всё закрыто.
    fn new(level_size: f32) -> Option<VisMap> {
        let grid_size = (level_size / VIS_CELL).round_ties_even() as usize;
        let bg_size = (level_size / VIS_PIXEL) as usize;
        if grid_size == 0 || bg_size == 0 {
            return None;
        }
        Some(VisMap { grid_size, grid: vec![false; grid_size * grid_size], new_cells: BTreeSet::new(), bg_size, bg: vec![0xFF; bg_size * bg_size], version: 0 })
    }

    /// `GetCellCoordByWorldPos`: клетка по столбцу и строке, вне сетки — `None` по этой оси.
    fn cell_coord(&self, x: f32, z: f32) -> (Option<usize>, Option<usize>) {
        let n = self.grid_size as i64;
        let c = |v: f32| {
            let i = (v / VIS_CELL) as i64;
            (0..n).contains(&i).then_some(i as usize)
        };
        (c(x), c(z))
    }

    /// `GetCellIdByWorldPos`.
    pub fn cell_at(&self, pos: Vec3) -> Option<usize> {
        match self.cell_coord(pos.x, pos.z) {
            (Some(x), Some(z)) => Some(x + z * self.grid_size),
            _ => None,
        }
    }

    /// `MarkCell`: закрытая клетка открывается и ждёт рисования.
    fn mark(&mut self, cell: usize) {
        if cell < self.grid.len() && !self.grid[cell] {
            self.grid[cell] = true;
            self.new_cells.insert(cell);
        }
    }

    /// Клетки прямоугольника от угла `(x0, z0)` до `(x1, z1)` (не включая), вне сетки — мимо.
    fn mark_rect(&mut self, x0: f32, z0: f32, x1: f32, z1: f32, keep: impl Fn(usize) -> bool) {
        let (tl, br) = (self.cell_coord(x0, z0), self.cell_coord(x1 - 1.0, z1 - 1.0));
        // Угол вне сетки по оси (−1 в оригинале): цикл от −1 идёт как от нуля, до −1 — пустой.
        let lo = |v: Option<usize>| v.map_or(-1, |v| v as i64);
        for x in lo(tl.0)..=lo(br.0) {
            for z in lo(tl.1)..=lo(br.1) {
                if x < 0 || z < 0 {
                    continue;
                }
                let cell = x as usize + z as usize * self.grid_size;
                if keep(cell) {
                    self.mark(cell);
                }
            }
        }
    }

    /// `GetWorldPosByCellId`: середина клетки.
    fn cell_center(&self, cell: usize) -> (f32, f32) {
        let n = self.grid_size;
        ((cell % n) as f32 * VIS_CELL + VIS_CELL * 0.5, (cell / n) as f32 * VIS_CELL + VIS_CELL * 0.5)
    }

    /// `ShowArea(origin, radius)`: клетки квадрата вокруг круга, чьи середины в круге.
    fn show_circle(&mut self, origin: Vec3, radius: f32) {
        let centers: Vec<(f32, f32)> = (0..self.grid.len()).map(|c| self.cell_center(c)).collect();
        self.mark_rect(origin.x - radius, origin.z - radius, origin.x + radius, origin.z + radius, |c| {
            let (x, z) = centers[c];
            radius >= ((x - origin.x).powi(2) + (z - origin.z).powi(2)).sqrt()
        });
    }

    /// `ShowArea(rect)`: прямоугольник, обрезанный по карте.
    fn show_rect(&mut self, level_size: f32, x0: f32, z0: f32, w: f32, h: f32) {
        let (right, bottom) = (x0 + w, z0 + h);
        if x0 > level_size || right < 0.0 || z0 > level_size || bottom < 0.0 {
            return;
        }
        let (x0, z0) = (x0.max(0.0), z0.max(0.0));
        let (right, bottom) = (right.min(level_size), bottom.min(level_size));
        if right - x0 == 0.0 || bottom - z0 == 0.0 {
            return;
        }
        self.mark_rect(x0, z0, right, bottom, |_| true);
    }

    /// `UpdateBg` → `DrawCircle`: каждая новая клетка вычитает круг из непрозрачности тумана
    /// вокруг своей середины (точки картинки — по 8 на клетку). Круг обходится столбцами картинки
    /// снаружи и строками внутри, номер точки круга растёт подряд — как в оригинале.
    fn update_bg(&mut self, circle: &[u8], size: usize) {
        if self.new_cells.is_empty() || circle.len() != size * size {
            return;
        }
        let n = self.bg_size as i64;
        for cell in std::mem::take(&mut self.new_cells) {
            let (col, row) = ((cell % self.grid_size) as i64, (cell / self.grid_size) as i64);
            let (cx, cy) = ((8 + 2 * col * 8) / 2, (8 + 2 * row * 8) / 2);
            let half = size as i64 / 2;
            let mut i = 0usize;
            for x in cx - half..cx + half {
                for y in cy - half..cy + half {
                    if (0..n).contains(&x) && (0..n).contains(&y) && i < circle.len() {
                        let a = &mut self.bg[(x + y * n) as usize];
                        *a = a.saturating_sub(circle[i]);
                    }
                    i += 1;
                }
            }
        }
        self.version += 1;
    }

    /// `IsWorldPositionVisible`: туман в точке почти снят.
    pub fn visible(&self, pos: Vec3) -> bool {
        let px = ((pos.x as i32) as f32 * (1.0 / VIS_PIXEL)) as i64;
        let pz = ((pos.z as i32) as f32 * (1.0 / VIS_PIXEL)) as i64;
        let i = px + pz * self.bg_size as i64;
        i >= 0 && (i as usize) < self.bg.len() && self.bg[i as usize] <= VISIBLE_ALPHA
    }

    /// Сколько клеток открыто.
    pub fn marked(&self) -> usize {
        self.grid.iter().filter(|&&c| c).count()
    }

    /// Картинка тумана RGBA (`$VisMapTex`): серый, альфа — непрозрачность.
    pub fn rgba(&self) -> Vec<u8> {
        self.bg.iter().flat_map(|&a| [FOG_GREY, FOG_GREY, FOG_GREY, a]).collect()
    }
}

/// Менеджер сведений о картах (`LevelInfoManager`).
#[derive(Default, Debug)]
pub struct LevelInfos {
    /// Описания карт по порядку файла (номер описания — место в списке плюс один).
    pub levels: Vec<LevelInfo>,
    /// Размеры карт, м (`LEVELSIZE` × 128).
    sizes: HashMap<String, f32>,
    /// Объекты карт по карте и имени (`m_levelObjects`).
    pub objects: BTreeMap<String, BTreeMap<String, ObjectInfo>>,
    pub vis: BTreeMap<String, VisMap>,
    pub known: BTreeSet<String>,
    pub visited: BTreeSet<String>,
    /// Радиус видимости (`minimapVisibilityRadius`) и круг, который открывает клетка: непрозрачность
    /// по точкам (`CreateCircle`: красный канал `VisibilityCircle` в размер двух радиусов / 16).
    pub radius: i32,
    circle: Vec<u8>,
    circle_size: usize,
    /// Города, чьи цены игрок запомнил кнопкой карты (`SaveSellList`: карта и имя по порядку), и
    /// показывать ли имена объектов на карте (`PP_MINIMAP_ENABLE_OBJECT_NAMES` профиля) — живут
    /// дольше окна карты, которое заводится заново на каждой карте.
    pub saved: Vec<(String, String)>,
    pub names_enabled: bool,
    /// Счётчик перемен (известные и посещённые карты, объекты, цены, видимость).
    pub version: u64,
}

impl LevelInfos {
    /// `LevelInfoManager::Init`: описания из `pathToLevelInfo`, размеры из `.ssl` карт, круг видимости.
    pub fn load(root: &Path) -> LevelInfos {
        let config = crate::game::read_config(root);
        let path = |p: &str| root.join(p.trim().replace('\\', "/"));
        let mut m = LevelInfos { radius: config.get("minimapvisibilityradius").and_then(|v| v.trim().parse().ok()).unwrap_or(512), names_enabled: true, ..Default::default() };
        let file = config.get("pathtolevelinfo").map(String::as_str).unwrap_or("data\\if\\diz\\levelinfo.xml");
        if let Ok(doc) = xml::load(&path(file)) {
            for n in doc.children_named("LevelInfo") {
                let (Some(name), Some(f)) = (n.attr("name").filter(|v| !v.is_empty()), n.attr("file").filter(|v| !v.is_empty())) else { continue };
                let image = |a: &str| n.attr(a).map(str::trim).filter(|v| !v.is_empty()).map(path);
                let north = n.attr_floats("north").filter(|v| v.len() == 3).map_or(Vec3::new(0.0, 0.0, -1.0), |v| Vec3::new(v[0], v[1], v[2]));
                m.levels.push(LevelInfo {
                    name: name.to_string(),
                    file: f.to_string(),
                    full_name: n.attr("fullName").unwrap_or("").to_string(),
                    image0: image("image0"),
                    image1: image("image1"),
                    north,
                    music_blocks: n.attr("musicBlocks").unwrap_or("").split_whitespace().map(str::to_string).collect(),
                });
            }
        }
        // `LoadLevelSizeFromXml`: `LEVELNAME` и `LEVELSIZE` из `.ssl` (ини в XML).
        for l in &m.levels {
            let Ok(ini) = xml::load(&path(&l.file)) else { continue };
            let key = |k: &str| ini.children_named("Section").filter(|s| s.attr("name") == Some("LEVEL")).flat_map(|s| s.children_named("Key")).find(|e| e.attr("name") == Some(k)).map(|e| e.text.trim().to_string());
            if let (Some(name), Some(size)) = (key("LEVELNAME"), key("LEVELSIZE").and_then(|v| v.parse::<i32>().ok())) {
                m.sizes.entry(name).or_insert(size as f32 * 128.0);
            }
        }
        m.circle_size = 2 * (m.radius as f32 * (1.0 / VIS_PIXEL)).round_ties_even() as usize;
        if let Some(tex) = icon_file(root, &config, "VisibilityCircle").and_then(|p| dds::load(&p).ok()) {
            let rgba = dds::resize_rgba(&tex.decode_rgba(), tex.width, tex.height, m.circle_size as u32);
            m.circle = rgba.chunks_exact(4).map(|p| p[0]).collect();
        }
        m
    }

    pub fn info(&self, level: &str) -> Option<&LevelInfo> {
        self.levels.iter().find(|l| l.name == level)
    }

    /// `GetLevelSize` (неизвестная карта — 0).
    pub fn size(&self, level: &str) -> f32 {
        self.sizes.get(level).copied().unwrap_or(0.0)
    }

    /// Север карты (`LocalChartWnd::GetNorth`).
    pub fn north(&self, level: &str) -> Vec3 {
        self.info(level).map_or(Vec3::new(0.0, 0.0, -1.0), |l| l.north)
    }

    /// `AddKnownLevel`: только карта из описаний.
    pub fn add_known(&mut self, level: &str) -> bool {
        if self.info(level).is_none() {
            return false;
        }
        if self.known.insert(level.to_string()) {
            self.version += 1;
        }
        true
    }

    fn add_visited(&mut self, level: &str) -> bool {
        if self.info(level).is_none() {
            return false;
        }
        if self.visited.insert(level.to_string()) {
            self.version += 1;
        }
        true
    }

    /// `AddVisibilityMapForLevel`: карта видимости заводится при первой нужде.
    fn vis_map(&mut self, level: &str) -> Option<&mut VisMap> {
        if level.is_empty() {
            return None;
        }
        if !self.vis.contains_key(level) {
            let v = VisMap::new(self.size(level))?;
            self.vis.insert(level.to_string(), v);
        }
        self.vis.get_mut(level)
    }

    /// `LevelInfoManager::LoadFromXml` сейва: известные и посещённые карты, видимость (открытые клетки
    /// рисуются заново), объекты карт с запомненными ценами.
    pub fn load_save(&mut self, node: &crate::formats::xml::Element) {
        let words = |a: &str| node.attr(a).unwrap_or("").split_whitespace().map(str::to_string).collect::<Vec<_>>();
        self.known = words("KnownLevels").into_iter().collect();
        self.visited = words("VisitedLevels").into_iter().collect();
        if let Some(vm) = node.child("VisibilityMaps") {
            for l in vm.children_named("Level") {
                let level = l.attr("LevelName").unwrap_or("").to_string();
                let Some(v) = self.vis_map(&level) else { continue };
                let grid: Vec<&str> = l.attr("Grid").unwrap_or("").split_whitespace().collect();
                for (i, g) in grid.iter().enumerate() {
                    if *g != "0" {
                        v.mark(i);
                    }
                }
            }
        }
        if let Some(lo) = node.child("LevelObjects") {
            for l in lo.children_named("Level") {
                let level = l.attr("LevelName").unwrap_or("").to_string();
                let objects = self.objects.entry(level.clone()).or_default();
                for o in l.child("Objects").into_iter().flat_map(|os| os.children_named("Object")) {
                    let name = o.attr("Name").unwrap_or("").to_string();
                    let pos = o.attr_floats("Position").filter(|v| v.len() >= 3).map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], v[2]));
                    let flag = |a: &str| o.attr(a).is_some_and(|v| matches!(v.trim(), "1" | "true"));
                    let mut prices = BTreeMap::new();
                    for p in o.child("SavePrices").into_iter().flat_map(|sp| sp.children_named("Price")) {
                        let (Some(pid), Some(v)) = (p.attr("PrototypeId").and_then(|v| v.trim().parse::<usize>().ok()), p.attr_floats("Value")) else { continue };
                        prices.insert(pid, (String::new(), v.first().copied().unwrap_or(0.0) as i32, v.get(1).copied().unwrap_or(0.0) as i32));
                    }
                    let passage = o.attr("PassageAddress").unwrap_or("").to_string();
                    let class = if o.attr("IsRuined").is_some() { "Town" } else if o.attr("PassageAddress").is_some() { "Location" } else { "" };
                    objects.insert(
                        name.clone(),
                        ObjectInfo {
                            name,
                            full_name: o.attr("FullName").unwrap_or("").to_string(),
                            prototype: o.attr("PrototypeName").unwrap_or("").to_string(),
                            class: class.to_string(),
                            level: o.attr("LevelName").unwrap_or(&level).to_string(),
                            pos,
                            belong: o.attr("Belong").and_then(|v| v.trim().parse().ok()).unwrap_or(-1),
                            ruined: flag("IsRuined"),
                            passage,
                            active: o.attr("IsActive").is_none_or(|v| matches!(v.trim(), "1" | "true")),
                            id: None,
                            prices,
                            prices_persistent: flag("IsPricesPersistant"),
                        },
                    );
                }
            }
        }
        self.version += 1;
    }

    /// `SaveSellList::GameDataLoad` (после `load_save`): список запомненных городов заново из `<SaveSellList>` — кнопка
    /// только тем, чьи сведения есть. Узла нет — сейв движка до №213 (список не писался): список из городов с
    /// `IsPricesPersistant` (их запомнил игрок, порядок кнопок потерян). У сейвов оригинала узел есть всегда.
    pub fn load_saved_list(&mut self, gui: Option<&crate::formats::xml::Element>) {
        self.saved.clear();
        match gui.and_then(|g| g.child("SaveSellList")) {
            Some(n) => {
                for b in n.children_named("SaveButton") {
                    let key = (b.attr("LevelName").unwrap_or("").to_string(), b.attr("ObjName").unwrap_or("").to_string());
                    if self.object(&key.0, &key.1).is_some() && !self.saved.contains(&key) {
                        self.saved.push(key);
                    }
                }
            }
            None => {
                for (level, objects) in &self.objects {
                    for o in objects.values().filter(|o| o.prices_persistent && o.is_town()) {
                        self.saved.push((level.clone(), o.name.clone()));
                    }
                }
            }
        }
        self.version += 1;
    }

    /// `AddVisibilityCircleForLevel`.
    pub fn add_circle(&mut self, level: &str, origin: Vec3, radius: f32) -> bool {
        if self.size(level) == 0.0 {
            println!("видимость: нет карты {level}");
            return false;
        }
        let Some(v) = self.vis_map(level) else { return false };
        v.show_circle(origin, radius);
        self.version += 1;
        true
    }

    /// `AddVisibilityRectForLevel`.
    pub fn add_rect(&mut self, level: &str, x0: f32, z0: f32, w: f32, h: f32) -> bool {
        let size = self.size(level);
        let Some(v) = self.vis_map(level) else { return false };
        v.show_rect(size, x0, z0, w, h);
        self.version += 1;
        true
    }

    /// `ClearVisibilityMapForLevel`: всё снова закрыто.
    pub fn clear_vis(&mut self, level: &str) {
        let size = self.size(level);
        if let (Some(v), Some(new)) = (self.vis.get_mut(level), VisMap::new(size)) {
            *v = new;
            v.version += 1;
            self.version += 1;
        }
    }

    /// `UpdateVisibilityMaps` (каждый кадр): клетка под машиной игрока на его карте.
    pub fn update_grid(&mut self, level: &str, player: Option<Vec3>) {
        let Some(p) = player else { return };
        if let Some(v) = self.vis.get_mut(level) {
            if let Some(c) = v.cell_at(p).filter(|&c| !v.grid[c]) {
                v.mark(c);
                self.version += 1;
            }
        }
    }

    /// `VisibilityMap::UpdateBg`: нарисовать новые клетки (перед показом карты).
    pub fn update_bg(&mut self, level: &str) {
        let (circle, size) = (std::mem::take(&mut self.circle), self.circle_size);
        if let Some(v) = self.vis.get_mut(level) {
            v.update_bg(&circle, size);
        }
        self.circle = circle;
    }

    /// `OnStartLevel` (каждая загрузка карты, и новой, и посещённой): карта посещена, у неё есть
    /// карта видимости, объекты карты записаны (`UpdateObjectInfoForCurrentLevel`), известны карта
    /// и карты её активных выездов (`UpdateKnownLevels`).
    pub fn on_start_level(&mut self, world: &World, map_dir: &Path) {
        let level = world.level_name.clone();
        self.add_visited(&level);
        self.vis_map(&level);
        let names = full_names(&crate::level::map_file(map_dir, "object_names.xml"));
        for e in world.entities.iter().filter(|e| e.alive && !e.name.is_empty()) {
            if !charted(world, e) {
                continue;
            }
            let objects = self.objects.entry(level.clone()).or_default();
            // `SaveObjectInfoForObject`: уже записанный объект получает только номер.
            if let Some(oi) = objects.get_mut(&e.name) {
                oi.id = Some(e.id);
                continue;
            }
            objects.insert(
                e.name.clone(),
                ObjectInfo {
                    name: e.name.clone(),
                    full_name: names.get(&e.name.to_ascii_lowercase()).cloned().unwrap_or_default(),
                    prototype: e.prototype.clone(),
                    class: e.class.clone(),
                    level: level.clone(),
                    pos: e.pos,
                    belong: e.belong,
                    ruined: world.ruined.contains(&e.id),
                    passage: world.passages.get(&e.id).cloned().unwrap_or_default(),
                    active: !world.inactive.contains(&e.id),
                    id: Some(e.id),
                    prices: BTreeMap::new(),
                    prices_persistent: false,
                },
            );
        }
        self.add_known(&level);
        let targets: Vec<String> = self.objects.get(&level).into_iter().flat_map(|o| o.values()).filter_map(|o| o.passage_address()).map(level_from_passage).collect();
        for t in targets {
            self.add_known(&t);
        }
        self.version += 1;
    }

    /// `ClearBeforeContinuousLevel` (игрок уезжает на другую карту): цены, которые игрок не
    /// запомнил кнопкой, забываются, номера объектов карты — тоже.
    pub fn on_leave_level(&mut self, level: &str) {
        if let Some(objects) = self.objects.get_mut(level) {
            for o in objects.values_mut() {
                if !o.prices_persistent {
                    o.prices.clear();
                }
                o.id = None;
            }
        }
        self.version += 1;
    }

    /// `OnLocationStateChanged` (сообщение 66556 → 71, когда скрипт сменил `Active` выезда): локация на карте
    /// активна или нет; ставшая активной открывает карту, куда ведёт (`AddKnownLevel`).
    pub fn on_location_state_changed(&mut self, level: &str, name: &str, active: bool) {
        let Some(o) = self.object_mut(level, name) else { return };
        o.active = active;
        let target = o.passage_address().map(level_from_passage);
        if let Some(l) = target {
            self.add_known(&l);
        }
    }

    /// `OnTownRuined` (сообщение 66565 → 78, `Town::SetRuined`): город на карте разрушен или нет; у
    /// разрушенного забываются запомненные цены (`DeleteSavedPrices`).
    pub fn on_town_ruined(&mut self, level: &str, name: &str, ruined: bool) {
        if let Some(o) = self.object_mut(level, name) {
            o.ruined = ruined;
            if ruined {
                o.prices.clear();
            }
        }
    }

    /// Совместимость со старыми сейвами: после восстановления города карта уже хранила
    /// новое состояние, а узел сцены мог унаследовать IsRuined из предыдущего сейва.
    pub fn restore_repaired_towns(&self, world: &mut World) {
        let Some(towns) = self.objects.get(&world.level_name) else { return };
        let entities = &world.entities;
        world.ruined.retain(|&id| {
            let town = &entities[id as usize];
            !towns.get(&town.name).is_some_and(|saved| {
                saved.is_town() && !saved.ruined && saved.prototype.eq_ignore_ascii_case(&town.prototype)
            })
        });
    }

    pub fn object(&self, level: &str, name: &str) -> Option<&ObjectInfo> {
        self.objects.get(level)?.get(name)
    }

    pub fn object_mut(&mut self, level: &str, name: &str) -> Option<&mut ObjectInfo> {
        self.version += 1;
        self.objects.get_mut(level)?.get_mut(name)
    }

    /// `ObjectInfo::SavePrices` при выезде из города: цены его товаров сейчас.
    pub fn save_prices(&mut self, level: &str, town: &str, prices: BTreeMap<usize, (String, i32, i32)>) {
        if let Some(o) = self.object_mut(level, town).filter(|o| o.is_town()) {
            o.prices = prices;
        }
    }

    /// Строки для проверки без окна.
    pub fn dump(&self, level: &str) -> String {
        let mut s = format!("карты: известны {:?}, посещены {:?}\n", self.known, self.visited);
        for (l, v) in &self.vis {
            s += &format!("видимость {l}: открыто клеток {} из {}\n", v.marked(), v.grid.len());
        }
        if let Some(objects) = self.objects.get(level) {
            for o in objects.values() {
                let extra = if o.is_location() { format!(" выезд «{}»{}", o.passage, if o.active { "" } else { " (неактивен)" }) } else { String::new() };
                let prices = if o.prices.is_empty() { String::new() } else { format!(", цены: {}{}", o.prices.len(), if o.prices_persistent { " (запомнены)" } else { "" }) };
                let ruined = if o.ruined { " (разрушен)" } else { "" };
                s += &format!("  {} «{}» {} ({:.0} {:.0}){ruined}{extra}{prices}\n", o.name, o.full_name, o.prototype, o.pos.x, o.pos.z);
            }
        }
        s
    }
}

/// `IsObjectCharted`: города и логова — всегда, локации — только выезды (`LOCATION_PASSAGE`: с
/// адресом перехода и не локации войск по имени).
fn charted(world: &World, e: &crate::world::Entity) -> bool {
    match e.class.as_str() {
        "Town" | "Lair" => true,
        "Location" => world.passages.contains_key(&e.id) && !["_enter", "_defend", "_attack", "_deploy", "_caravan"].iter().any(|k| e.name.contains(k)),
        _ => false,
    }
}

/// Полные имена объектов карты (`object_names.xml`, в том числе во вложенных узлах).
fn full_names(path: &Path) -> HashMap<String, String> {
    fn walk(e: &xml::Element, out: &mut HashMap<String, String>) {
        for o in e.children_named("Object") {
            if let (Some(n), Some(f)) = (o.attr("Name"), o.attr("FullName")) {
                out.entry(n.to_ascii_lowercase()).or_insert_with(|| f.to_string());
            }
        }
        for c in &e.children {
            walk(c, out);
        }
    }
    let mut out = HashMap::new();
    if let Ok(doc) = xml::load(path) {
        walk(&doc, &mut out);
    }
    out
}

/// Файл иконки интерфейса по имени (`GetIcoByName(name, 0)`) — из общих списков `uiicons.xml`.
fn icon_file(root: &Path, config: &HashMap<String, String>, id: &str) -> Option<PathBuf> {
    let list = config.get("pathtouiicons").map(String::as_str).unwrap_or("data\\if\\ico_hd\\uiicons.xml");
    let doc = xml::load(&root.join(list.replace('\\', "/"))).ok()?;
    // Как `ObjectsIcons`: имя с учётом регистра, повтор заменяет прежнюю; без точного — без учёта регистра.
    let (mut exact, mut loose) = (None, None);
    for item in doc.children_named("Item").filter(|i| i.attr("loadType") != Some("AT_LEVEL_START")) {
        let Some(file) = item.attr("file") else { continue };
        let Ok(icons) = xml::load(&root.join(file.replace('\\', "/"))) else { continue };
        for i in icons.children_named("Item") {
            let (Some(v), Some(f)) = (i.attr("id"), i.attr("file")) else { continue };
            let path = root.join(f.trim().replace('\\', "/"));
            if v == id {
                exact = Some(path);
            } else if loose.is_none() && v.eq_ignore_ascii_case(id) {
                loose = Some(path);
            }
        }
    }
    exact.or(loose)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
    }

    #[test]
    fn levels_and_sizes() {
        let m = LevelInfos::load(&root());
        let r1m1 = m.info("r1m1").expect("r1m1 в описаниях");
        assert_eq!(r1m1.north, Vec3::new(0.0, 0.0, 1.0));
        assert!(r1m1.image0.as_ref().is_some_and(|p| p.is_file()));
        assert_eq!(m.size("r1m1"), 4096.0);
        assert_eq!(m.radius, 512);
        // Круг видимости — 64×64, середина открыта, угол нет.
        assert_eq!(m.circle_size, 64);
        assert_eq!(m.circle.len(), 64 * 64);
        assert!(m.circle[32 * 64 + 32] > 200, "середина круга {}", m.circle[32 * 64 + 32]);
        assert!(m.circle[0] < 30);
    }

    #[test]
    fn visibility() {
        let mut m = LevelInfos::load(&root());
        // Круг радиусом 300 вокруг (1000, 2000): середины клеток в круге.
        assert!(m.add_circle("r1m1", Vec3::new(1000.0, 0.0, 2000.0), 300.0));
        let v = &m.vis["r1m1"];
        assert_eq!(v.grid_size, 32);
        assert!(v.grid[v.cell_at(Vec3::new(1000.0, 0.0, 2000.0)).unwrap()]);
        assert!(!v.grid[v.cell_at(Vec3::new(1000.0, 0.0, 2400.0)).unwrap()]);
        let n = v.marked();
        assert!((14..=24).contains(&n), "открыто {n}");
        // До рисования туман цел, после — снят в середине круга.
        assert!(!v.visible(Vec3::new(1000.0, 0.0, 2000.0)));
        m.update_bg("r1m1");
        let v = &m.vis["r1m1"];
        assert!(v.visible(Vec3::new(1000.0, 0.0, 2000.0)));
        assert!(!v.visible(Vec3::new(3000.0, 0.0, 300.0)));
        // Прямоугольник на всю карту (`ShowMap` из `cheats.lua`) открывает все клетки.
        m.add_rect("r1m1", 1.0, 1.0, 4096.0, 4096.0);
        assert_eq!(m.vis["r1m1"].marked(), 32 * 32);
        m.clear_vis("r1m1");
        assert_eq!(m.vis["r1m1"].marked(), 0);
        // Неизвестная карта.
        assert!(!m.add_circle("нет", Vec3::ZERO, 100.0));
    }

    /// №213: список запомненных городов возвращается из `<SaveSellList>` сейва в порядке кнопок; кнопка без сведений
    /// о городе пропадает (`GameDataLoad`); сейв движка без узла берёт города с `IsPricesPersistant`.
    #[test]
    fn saved_towns_from_save() {
        let objects = r#"<LevelInfoManager KnownLevels="r1m1 r1m2" VisitedLevels="r1m1 r1m2"><LevelObjects>
            <Level LevelName="r1m1"><Objects><Object Name="Bunker" FullName="Бункер" LevelName="r1m1" IsRuined="0" IsPricesPersistant="1" /></Objects></Level>
            <Level LevelName="r1m2"><Objects>
                <Object Name="Kef" FullName="Кеф" LevelName="r1m2" IsRuined="0" IsPricesPersistant="1" />
                <Object Name="Gazgen" FullName="Газген" LevelName="r1m2" IsRuined="0" IsPricesPersistant="0" />
            </Objects></Level></LevelObjects></LevelInfoManager>"#;
        let gui = |list: &str| crate::formats::xml::parse(&format!("<GUI>{objects}{list}</GUI>")).unwrap();
        let mut m = LevelInfos::default();
        let g = gui(r#"<SaveSellList><SaveButton LevelName="r1m2" ObjName="Kef" /><SaveButton LevelName="r1m3" ObjName="Pesht" /><SaveButton LevelName="r1m1" ObjName="Bunker" /></SaveSellList>"#);
        m.load_save(g.child("LevelInfoManager").unwrap());
        m.load_saved_list(Some(&g));
        assert_eq!(m.saved, [("r1m2".to_string(), "Kef".to_string()), ("r1m1".to_string(), "Bunker".to_string())]);
        // Пустой узел оригинала — пустой список, даже если флаг стоит.
        m.load_saved_list(Some(&gui("<SaveSellList />")));
        assert!(m.saved.is_empty());
        // Сейв движка до №213.
        m.load_saved_list(Some(&gui("")));
        assert_eq!(m.saved, [("r1m1".to_string(), "Bunker".to_string()), ("r1m2".to_string(), "Kef".to_string())]);
    }

    #[test]
    fn old_scene_keeps_ruins_but_recovers_repaired_town() {
        use crate::world::{Entity, Kind};

        let mut world = World::default();
        world.level_name = "somalia".into();
        let mut add = |name: &str| {
            let id = world.add(Entity::new(name.into(), "PetrolStationTown".into(), "Town".into(), Kind::Other, 1080, None));
            world.ruined.insert(id);
            id
        };
        let repaired = add("Repaired");
        let ruined = add("Ruined");
        let uncharted = add("Uncharted");
        let mut levels = LevelInfos::default();
        let saved = crate::formats::xml::parse(r#"<LevelInfoManager><LevelObjects><Level LevelName="somalia"><Objects>
            <Object Name="Repaired" PrototypeName="PetrolStationTown" IsRuined="0" />
            <Object Name="Ruined" PrototypeName="PetrolStationTown" IsRuined="1" />
        </Objects></Level></LevelObjects></LevelInfoManager>"#).unwrap();
        levels.load_save(&saved);
        levels.restore_repaired_towns(&mut world);
        assert!(!world.ruined.contains(&repaired));
        assert!(world.ruined.contains(&ruined));
        assert!(world.ruined.contains(&uncharted));
    }

    #[test]
    fn passage_level() {
        assert_eq!(level_from_passage("r1m2 FromR1M1"), "r1m2");
        assert_eq!(level_from_passage("(r4m1, FromR1M1)"), "r4m1");
    }
}
