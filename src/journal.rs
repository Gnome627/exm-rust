//! Журнал игрока по `game/uimisc/questinfo.cpp`, `navpoint.cpp` и окнам `palmwindows/`: описания
//! квестов для интерфейса (`QuestInfoManager`, `questinfoglobal.xml`), взятые квесты в порядке
//! взятия (`TruxxUiManager::m_takenQuestIds`), точки маршрута (`NavPointManager`), история и книги
//! (`HistoryWnd`, `BooksWnd`), записи энциклопедии.
//!
//! Описание квеста знает, на каких картах у квеста цель: точка (`coordinate`), объект
//! (`targetObjName` — его место берётся живьём, пока игрок на той карте) или просто карта. Точка
//! маршрута — метка квеста на радаре и карте: на карте не больше одной каждого вида (главный квест,
//! побочный, своя метка); новая метка вида вытесняет старую. Метки ставятся сами по событиям
//! квестов («взят» — `66538`, «решён» — `66539`), а игрок ставит и снимает их кнопкой в журнале.

use crate::formats::xml;
use crate::dynquests::{Quest as DynQuest, Status as DynStatus, Type as DynType};
use crate::quests::{QuestStates, Status};
use crate::script::MsgParam;
use crate::world::{Kind, World};
use glam::Vec3;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Где у квеста цель на карте (`AuxLevelInfo::CoordType`).
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Точка мира (`COORDTYPE_DIRECT`).
    Point(Vec3),
    /// Объект сцены по имени (`COORDTYPE_OBJECT`): машина, здание, локация или команда (её первая
    /// машина).
    Object(String),
    /// Только карта, без точки (`COORDTYPE_NONE`).
    None,
}

/// Цель квеста на одной карте (`QuestInfo::AuxLevelInfo`).
#[derive(Clone, Debug)]
pub struct LevelTarget {
    pub level: String,
    pub target: Target,
    /// Последнее найденное место объекта: на другой карте отдаётся оно (сначала — нуль), как
    /// `m_coordinate` у `COORDTYPE_OBJECT`.
    cached: Cell<Option<Vec3>>,
}

/// Описание квеста (`QuestInfo`).
#[derive(Clone, Debug, Default)]
pub struct QuestInfo {
    pub name: String,
    pub brief: String,
    pub full: String,
    pub literary: String,
    pub small_image: String,
    pub large_image: String,
    pub hirer: String,
    pub main: bool,
    /// Карты по имени (как `std::map` оригинала — по возрастанию имени), на каждой — первая запись.
    pub levels: Vec<LevelTarget>,
    /// Цель меняли скрипты (`SetCoordinateForQuest`) — она пойдёт в сохранение.
    pub modified: bool,
}

/// Класс объекта — физический (`PhysicObj`): у него есть место. Не физические — команды, люди,
/// игрок, здания, зоны, триггеры, динамические квесты.
fn is_physic(class: &str) -> bool {
    !(crate::script::is_team(class)
        || matches!(class, "Npc" | "Player" | "Building" | "Bar" | "Workshop" | "Shop" | "InfectionZone" | "Trigger" | "Obj" | "")
        || class.starts_with("DynamicQuest"))
}

/// Место объекта для цели квеста (`AuxLevelInfo::GetCoordinate`): физический — его место, команда —
/// место её первой машины.
fn object_position(world: &World, name: &str) -> Option<Vec3> {
    let id = world.find(name)?;
    let e = world.get(id)?;
    if crate::script::is_team(&e.class) {
        let v = e.children.iter().copied().find(|&c| world.get(c).is_some_and(|c| c.alive && matches!(c.kind, Kind::Vehicle(_))))?;
        return world.get(v).map(|v| v.pos);
    }
    (is_physic(&e.class) || matches!(e.kind, Kind::Vehicle(_) | Kind::Location | Kind::Chest)).then_some(e.pos)
}

impl LevelTarget {
    /// `AuxLevelInfo::GetCoordinate`: точка — сама; объект — его место, пока игрок на этой карте
    /// (объекта нет — нет и цели), на другой — последнее найденное (или нуль); без точки — нет.
    pub fn coordinate(&self, current_level: &str, world: &World) -> Option<Vec3> {
        match &self.target {
            Target::Point(p) => Some(*p),
            Target::None => None,
            Target::Object(name) => {
                if self.level.eq_ignore_ascii_case(current_level) {
                    let p = object_position(world, name)?;
                    self.cached.set(Some(p));
                    Some(p)
                } else {
                    Some(*self.cached.get().get_or_insert(Vec3::ZERO))
                }
            }
        }
    }
}

impl QuestInfo {
    /// `QuestInfo::LoadFromXml`.
    fn read(n: &xml::Element) -> Option<QuestInfo> {
        let a = |k: &str| n.attr(k).unwrap_or("").to_string();
        let name = a("questName");
        if name.is_empty() {
            println!("описания квестов: запись без имени квеста");
            return None;
        }
        let mut info = QuestInfo {
            brief: a("briefDiz"),
            full: a("fullDiz"),
            literary: a("literaryDiz"),
            small_image: a("smallImage"),
            large_image: a("largeImage"),
            hirer: a("hirerName"),
            main: n.attr("isMainQuest").is_some_and(|v| matches!(v.trim(), "1" | "true")),
            name,
            ..Default::default()
        };
        // `LoadCoordinatesFromXml`: на каждой карте — первая запись.
        let mut levels: BTreeMap<String, LevelTarget> = BTreeMap::new();
        for m in n.children_named("Map") {
            let level = m.attr("name").unwrap_or("").trim().to_string();
            if level.is_empty() {
                println!("описания квестов: у '{}' карта без имени", info.name);
                continue;
            }
            let coord = m.attr("coordinate").unwrap_or("").trim();
            let obj = m.attr("targetObjName").unwrap_or("").trim();
            let target = if !obj.is_empty() {
                Target::Object(obj.to_string())
            } else if coord.is_empty() {
                Target::None
            } else {
                let v: Vec<f32> = coord.split_whitespace().filter_map(|t| t.parse().ok()).collect();
                Target::Point(Vec3::new(v.first().copied().unwrap_or(0.0), v.get(1).copied().unwrap_or(0.0), v.get(2).copied().unwrap_or(0.0)))
            };
            levels.entry(level.clone()).or_insert(LevelTarget { level, target, cached: Cell::new(None) });
        }
        info.levels = levels.into_values().collect();
        Some(info)
    }

    /// `ExistsOnMap`/`GetCoordinateForMap`: цель на карте.
    pub fn level(&self, level: &str) -> Option<&LevelTarget> {
        self.levels.iter().find(|l| l.level == level)
    }

    pub fn coordinate(&self, level: &str, current_level: &str, world: &World) -> Option<Vec3> {
        self.level(level)?.coordinate(current_level, world)
    }
}

/// Все описания квестов (`QuestInfoManager`).
#[derive(Default, Debug)]
pub struct QuestInfos {
    pub map: HashMap<String, QuestInfo>,
}

impl QuestInfos {
    /// `QuestInfoManager::LoadFromFile`: `QuestInfoResource`, при повторе имени — первое описание.
    pub fn load(path: &Path) -> QuestInfos {
        let mut infos = QuestInfos::default();
        let doc = match xml::load(path) {
            Ok(d) => d,
            Err(e) => {
                println!("описания квестов: {}: {e:#}", path.display());
                return infos;
            }
        };
        let root = if doc.name == "QuestInfoResource" { Some(&doc) } else { doc.child("QuestInfoResource") };
        for n in root.into_iter().flat_map(|r| r.children_named("QuestInfo")) {
            if let Some(info) = QuestInfo::read(n) {
                infos.map.entry(info.name.clone()).or_insert(info);
            }
        }
        infos
    }

    pub fn get(&self, quest: &str) -> Option<&QuestInfo> {
        self.map.get(quest)
    }

    /// `QuestInfoManager::SetCoordinateForQuest` → `SetCoordinateForMap`: цель на карте, которая у
    /// квеста уже есть, становится точкой.
    pub fn set_coordinate(&mut self, quest: &str, level: &str, pos: Vec3) {
        let Some(info) = self.map.get_mut(quest) else {
            println!("описания квестов: нет квеста '{quest}' (SetCoordinateForQuest)");
            return;
        };
        let Some(l) = info.levels.iter_mut().find(|l| l.level == level) else {
            println!("описания квестов: у квеста '{quest}' нет карты '{level}' (SetCoordinateForQuest)");
            return;
        };
        l.target = Target::Point(pos);
        l.cached.set(None);
        info.modified = true;
    }
}

/// Номера квестов в журнале и метках: статический — свой номер, динамический — `DYNAMIC` плюс
/// номер объекта квеста (`help::QUESTTYPE_DYNAMIC`).
pub const DYNAMIC: i32 = 1 << 30;

pub fn is_dynamic(key: i32) -> bool {
    key >= DYNAMIC
}

/// Описание динамического квеста (`CreateQuestInfoForDynamicQuest`): копия случайного образца
/// `Dynamic_<Вид>_N` с целью на этой карте; тексты подставляются параметрами квеста при показе.
#[derive(Clone, Debug)]
pub struct DynInfo {
    pub info: QuestInfo,
    pub params: Vec<MsgParam>,
}

/// Вид точки маршрута (`NavPoint::NavPointType`): номер — номер табло расстояния на радаре.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NavKind {
    MainQuest = 0,
    UserQuest = 1,
    UserLocation = 2,
}

impl NavKind {
    /// `NavPointType2Str`.
    pub fn name(self) -> &'static str {
        match self {
            NavKind::MainQuest => "MAIN_QUEST",
            NavKind::UserQuest => "USER_QUEST",
            NavKind::UserLocation => "USER_LOCATION",
        }
    }
}

/// Точка маршрута (`NavPoint`): метка квеста (статического или динамического — номер `DYNAMIC +
/// объект`) или своя метка игрока в точке.
#[derive(Clone, Debug)]
pub struct NavPoint {
    pub id: i32,
    pub kind: NavKind,
    pub quest: Option<i32>,
    pub level: String,
    pub point: Vec3,
}

/// Что журналу нужно знать об игре: квесты, реестр объектов и карта, на которой игрок.
pub struct Ctx<'a> {
    pub quests: &'a QuestStates,
    pub world: &'a World,
    pub level: &'a str,
}

impl Ctx<'_> {
    fn dyn_quest(&self, key: i32) -> Option<&DynQuest> {
        // Поручения гостей у хоста (№220) — не его журнала.
        is_dynamic(key).then(|| self.world.dynamic.get(key - DYNAMIC)).flatten().filter(|q| q.owner.is_none())
    }

    fn info(&self, infos: &QuestInfos, id: i32) -> Option<QuestInfo> {
        let q = self.quests.quests.list.get(usize::try_from(id).ok()?)?;
        infos.get(&q.name).cloned()
    }
}

/// Итог квеста для журнала (`help::UnifyQuestStatus`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unify {
    NonComplete,
    Complete,
    Failed,
}

/// `help::GetQuestUnifyStatusByQuestId` для статического квеста.
pub fn unify(quests: &QuestStates, id: i32) -> Option<Unify> {
    quests.state(id).map(|s| match s.status {
        Status::NotComplete => Unify::NonComplete,
        Status::Complete => Unify::Complete,
        Status::Failed => Unify::Failed,
    })
}

/// Журнал: взятые квесты, точки маршрута, история, книги, энциклопедия.
#[derive(Default, Debug)]
pub struct Journal {
    pub infos: QuestInfos,
    /// Взятые квесты в порядке взятия, без повторов (`m_takenQuestIds`).
    pub taken: Vec<i32>,
    pub points: BTreeMap<i32, NavPoint>,
    next_point: i32,
    /// История (`HistoryWnd::Record`): `id` строки и игровое время (5 чисел `GetGameTime`).
    pub history: Vec<(String, Vec<i32>)>,
    /// Книги (`BooksWnd::Book`): `id` названия и текста.
    pub books: Vec<(String, String)>,
    /// Энциклопедия (`EncyclopaediaWnd`): прототипы по темам и группировки, о которых узнал игрок.
    pub enc: Encyclopaedia,
    pub clans: Vec<i32>,
    /// Счётчик перемен: окна журнала перестраиваются, когда он сдвинулся.
    pub version: u64,
    /// Описания динамических квестов по номеру объекта (`m_dynamicQuestInfos`).
    pub dynamic: BTreeMap<i32, DynInfo>,
}

impl Journal {
    pub fn new(infos: QuestInfos) -> Journal {
        Journal { infos, ..Default::default() }
    }

    /// Событие квеста для интерфейса (`TruxxUiManager::GameDataUpdate`): взятый — в список взятых и
    /// метки (`UpdateOnQuestTaken`), решённый — метки (`UpdateOnQuestStateChanged`).
    pub fn on_quest_event(&mut self, ctx: &Ctx, id: i32, taken: bool) {
        if taken {
            if !self.taken.contains(&id) {
                self.taken.push(id);
            }
            self.on_quest_taken(ctx, id);
        } else {
            self.on_quest_state_changed(ctx, id);
        }
        self.version += 1;
    }

    /// `NavPointManager::UpdateOnQuestTaken`: метка на каждой карте описания.
    fn on_quest_taken(&mut self, ctx: &Ctx, id: i32) {
        let Some(info) = ctx.info(&self.infos, id) else { return };
        let kind = if info.main { NavKind::MainQuest } else { NavKind::UserQuest };
        for l in &info.levels {
            self.add_for_quest(ctx, &l.level, kind, id, false);
        }
    }

    /// `NavPointManager::UpdateOnQuestStateChanged`: метки решённого квеста снимаются; на их место —
    /// метка последнего взятого квеста того же рода (главный/побочный), у которого цель на этой
    /// карте.
    fn on_quest_state_changed(&mut self, ctx: &Ctx, id: i32) {
        if ctx.quests.state(id).is_none() {
            return;
        }
        let Some(info) = ctx.info(&self.infos, id) else { return };
        let ids: Vec<i32> = self.points.values().filter(|p| p.quest == Some(id)).map(|p| p.id).collect();
        for np in ids {
            self.remove(np);
            if info.coordinate(ctx.level, ctx.level, ctx.world).is_none() {
                continue;
            }
            let kind = if info.main { NavKind::MainQuest } else { NavKind::UserQuest };
            if self.can_kind_be_added(ctx.level, kind, false) && self.first_fit_static(ctx, ctx.level, info.main).is_none() && !info.main {
                self.first_fit_dynamic(ctx);
            }
        }
    }

    /// `MakeNavPointOnFirstFitStaticQuest`: с конца списка взятых — первый квест того же рода с целью
    /// на карте, которому удалось поставить метку.
    fn first_fit_static(&mut self, ctx: &Ctx, level: &str, main: bool) -> Option<i32> {
        for &q in self.taken.clone().iter().rev() {
            let Some(info) = ctx.info(&self.infos, q) else { continue };
            if info.main == main && info.coordinate(level, ctx.level, ctx.world).is_some() {
                let kind = if main { NavKind::MainQuest } else { NavKind::UserQuest };
                if let Some(np) = self.add_for_quest(ctx, level, kind, q, false) {
                    return Some(np);
                }
            }
        }
        None
    }

    /// Точки маршрута карты (`GetNavPointsForLevel`).
    pub fn level_points<'a>(&'a self, level: &'a str) -> impl Iterator<Item = &'a NavPoint> + 'a {
        self.points.values().filter(move |p| p.level == level)
    }

    /// `MakeNavPointOnFirstFitDynamicQuest`: первый по номеру динамический квест, которому удалось
    /// поставить побочную метку на этой карте.
    fn first_fit_dynamic(&mut self, ctx: &Ctx) -> Option<i32> {
        let ids: Vec<i32> = ctx.world.dynamic.quests.values().filter(|q| q.owner.is_none()).map(|q| q.id).collect();
        ids.into_iter().find_map(|q| self.add_for_quest(ctx, ctx.level, NavKind::UserQuest, DYNAMIC + q, false))
    }

    /// Смена состояния динамического квеста (`66547`): описание заводится, когда квест пошёл, и
    /// уходит в любом другом (`OnDynamicQuestStateChanged`); метка — так же
    /// (`UpdateOnDynamicQuestStateChanged`): ушла последняя побочная — её получает последний взятый
    /// статический или первый динамический.
    pub fn on_dynamic_event(&mut self, ctx: &Ctx, id: i32, rand: &mut crate::combat::Rand) {
        let Some(q) = ctx.world.dynamic.quests.get(&id) else { return };
        if q.status == DynStatus::Processing {
            self.add_for_quest(ctx, ctx.level, NavKind::UserQuest, DYNAMIC + id, false);
            self.dynamic_info(q, ctx.world, rand);
        } else {
            self.dynamic.remove(&id);
            if let Some(np) = self.quest_point(ctx.level, DYNAMIC + id).map(|p| p.id) {
                self.remove(np);
                if !self.points.values().any(|p| p.level == ctx.level && p.kind == NavKind::UserQuest) && self.first_fit_static(ctx, ctx.level, false).is_none() {
                    self.first_fit_dynamic(ctx);
                }
            }
        }
        self.version += 1;
    }

    /// `GetQuestInfoForDynamicQuest`: описание квеста, а нет его — заводится (`rand() %` образцов).
    pub fn dynamic_info(&mut self, q: &DynQuest, world: &World, rand: &mut crate::combat::Rand) -> Option<&DynInfo> {
        if !self.dynamic.contains_key(&q.id) {
            let base = format!("Dynamic_{}", q.kind.suffix());
            let names: Vec<String> = (0..5).map(|i| format!("{base}_{i}")).filter(|n| self.infos.map.contains_key(n)).collect();
            if names.is_empty() {
                return None;
            }
            let pattern = &self.infos.map[&names[rand.next() as usize % names.len()]];
            let mut info = pattern.clone();
            info.hirer = q.hirer_name.clone();
            let level = world.level_name.clone();
            // Цель на нынешней карте: объект цели, караван (если он есть) или только карта.
            let target = match q.kind {
                DynType::Destroy | DynType::Reach | DynType::Peace => Some(Target::Object(q.target_name.clone())),
                DynType::Convoy => world.get(q.caravan).filter(|c| !c.name.is_empty()).map(|c| Target::Object(c.name.clone())),
                DynType::Hunt => Some(Target::None),
            };
            info.levels = target.map(|target| LevelTarget { level, target, cached: Cell::new(None) }).into_iter().collect();
            self.dynamic.insert(q.id, DynInfo { info, params: q.params() });
            self.version += 1;
        }
        self.dynamic.get(&q.id)
    }

    /// Метка квеста на карте (`GetNavPointByObjectId`): последняя из подходящих.
    pub fn quest_point(&self, level: &str, quest: i32) -> Option<&NavPoint> {
        self.points.values().filter(|p| p.quest == Some(quest) && p.level == level).last()
    }

    /// `CanNavPointOfTypeBeAdded`: побочная метка на карте одна, вторую ставит только игрок.
    fn can_kind_be_added(&self, level: &str, kind: NavKind, by_user: bool) -> bool {
        kind != NavKind::UserQuest || by_user || !self.points.values().any(|p| p.level == level && p.kind == kind)
    }

    /// `CanNavPointBeAdded` для статического квеста: метки ещё нет, квест взят и не решён, у него
    /// есть цель на карте.
    fn can_be_added(&self, ctx: &Ctx, level: &str, quest: i32, kind: NavKind, by_user: bool) -> bool {
        if !self.can_kind_be_added(level, kind, by_user) || self.quest_point(level, quest).is_some() {
            return false;
        }
        // Динамический — только на нынешней карте и пока идёт.
        if is_dynamic(quest) {
            return level == ctx.level && ctx.dyn_quest(quest).is_some_and(|q| q.status == DynStatus::Processing);
        }
        let Some(s) = ctx.quests.state(quest) else { return false };
        if s.status != Status::NotComplete || !s.taken {
            return false;
        }
        ctx.info(&self.infos, quest).is_some_and(|i| i.coordinate(level, ctx.level, ctx.world).is_some())
    }

    /// `AddNavPointObjectDependend` для статического квеста; `by_user` — кнопкой журнала.
    pub fn add_for_quest(&mut self, ctx: &Ctx, level: &str, kind: NavKind, quest: i32, by_user: bool) -> Option<i32> {
        if !self.can_be_added(ctx, level, quest, kind, by_user) {
            return None;
        }
        self.add(NavPoint { id: 0, kind, quest: Some(quest), level: level.to_string(), point: Vec3::ZERO })
    }

    /// `AddNavPointUserLocation`: своя метка игрока.
    pub fn add_user_location(&mut self, level: &str, point: Vec3) -> Option<i32> {
        self.add(NavPoint { id: 0, kind: NavKind::UserLocation, quest: None, level: level.to_string(), point })
    }

    /// `NavPointManager::AddNavPoint`: метка того же вида на той же карте уходит.
    fn add(&mut self, mut np: NavPoint) -> Option<i32> {
        if np.level.is_empty() {
            return None;
        }
        np.id = self.next_point;
        if let Some(&old) = self.points.values().filter(|p| p.level == np.level && p.kind == np.kind).map(|p| &p.id).next() {
            self.remove(old);
        }
        self.next_point += 1;
        let id = np.id;
        self.points.insert(id, np);
        self.version += 1;
        Some(id)
    }

    /// `RemoveNavPointById`.
    pub fn remove(&mut self, id: i32) -> bool {
        let gone = self.points.remove(&id).is_some();
        if gone {
            self.version += 1;
        }
        gone
    }

    /// `NavPoint::GetCoordinate`: у метки квеста — цель квеста на её карте, у своей — её точка.
    pub fn point_coordinate(&self, ctx: &Ctx, np: &NavPoint) -> Option<Vec3> {
        match np.quest {
            Some(q) if is_dynamic(q) => self.dynamic.get(&(q - DYNAMIC))?.info.coordinate(&np.level, ctx.level, ctx.world),
            Some(q) => ctx.info(&self.infos, q)?.coordinate(&np.level, ctx.level, ctx.world),
            None => Some(np.point),
        }
    }

    /// `help::CanNavPointBeAddedOnQuest`: квест не решён и у него есть цель на этой карте.
    pub fn can_mark_quest(&self, ctx: &Ctx, quest: i32) -> bool {
        if is_dynamic(quest) {
            return ctx.dyn_quest(quest).is_some_and(|q| q.status == DynStatus::Processing)
                && self.dynamic.get(&(quest - DYNAMIC)).is_some_and(|i| i.info.coordinate(ctx.level, ctx.level, ctx.world).is_some());
        }
        unify(ctx.quests, quest) == Some(Unify::NonComplete) && ctx.info(&self.infos, quest).is_some_and(|i| i.coordinate(ctx.level, ctx.level, ctx.world).is_some())
    }

    /// Журнал из сейва (`GUI`): точки маршрута (`NavPointManager`), изменённые цели квестов
    /// (`QuestInfoManager`), история, книги, энциклопедия.
    pub fn load_save(&mut self, gui: &xml::Element) {
        if let Some(np) = gui.child("NavPointManager") {
            self.points.clear();
            for p in np.children_named("NavPoint") {
                let kind = match p.attr("NavPointType").unwrap_or("") {
                    "MAIN_QUEST" => NavKind::MainQuest,
                    "USER_QUEST" => NavKind::UserQuest,
                    _ => NavKind::UserLocation,
                };
                let obj = p.attr("ObjectId").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(-1);
                let point = p.attr_floats("Coordinate").filter(|v| v.len() >= 3).map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], v[2]));
                let id = self.next_point;
                self.next_point += 1;
                let quest = (kind != NavKind::UserLocation && obj >= 0).then_some(obj);
                self.points.insert(id, NavPoint { id, kind, quest, level: p.attr("LevelName").unwrap_or("").to_string(), point });
            }
        }
        if let Some(qi) = gui.child("QuestInfoManager") {
            for q in qi.children_named("QuestInfo") {
                let Some(info) = q.attr("questName").and_then(|n| self.infos.map.get_mut(n)) else { continue };
                for m in q.children_named("Map") {
                    let level = m.attr("name").unwrap_or("").to_string();
                    let target = if let Some(o) = m.attr("targetObjName").filter(|o| !o.is_empty()) {
                        Target::Object(o.to_string())
                    } else if let Some(v) = m.attr_floats("coordinate").filter(|v| v.len() >= 3) {
                        Target::Point(Vec3::new(v[0], v[1], v[2]))
                    } else {
                        Target::None
                    };
                    match info.levels.iter_mut().find(|l| l.level == level) {
                        Some(l) => {
                            l.target = target;
                            l.cached.set(None);
                        }
                        None => info.levels.push(LevelTarget { level, target, cached: Cell::new(None) }),
                    }
                }
                info.modified = true;
            }
        }
        if let Some(rs) = gui.child("History").and_then(|h| h.child("Records")) {
            self.history = rs
                .children_named("Record")
                .map(|r| {
                    let ms = r.child("Time").and_then(|t| t.attr("Seconds")).and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(0);
                    (r.attr("TextId").unwrap_or("").to_string(), crate::world::GameTime { ms, ms0: ms }.list().to_vec())
                })
                .collect();
        }
        if let Some(bs) = gui.child("BooksWnd").and_then(|b| b.child("Books")) {
            self.books = bs.children_named("Book").map(|b| (b.attr("NameId").unwrap_or("").to_string(), b.attr("TextId").unwrap_or("").to_string())).collect();
        }
        if let Some(enc) = gui.child("Encyclopaedia") {
            // Прототипы добавятся по каталогу (`GameDataLoad` → `AddPrototype`), когда он будет под рукой.
            self.enc = Encyclopaedia::default();
            self.enc.pending = enc
                .child("Prototypes")
                .into_iter()
                .flat_map(|p| p.children_named("Theme"))
                .filter(|t| THEMES.contains(&t.attr("ThemeName").unwrap_or("")))
                .flat_map(|t| t.attr("PrototypeNames").unwrap_or("").split_whitespace().map(str::to_string).collect::<Vec<_>>())
                .collect();
            self.clans = enc.child("Clans").and_then(|c| c.attr("Belongs")).unwrap_or("").split_whitespace().filter_map(|v| v.parse().ok()).collect();
        }
        self.version += 1;
    }

    /// `HistoryWnd::AddRecord`.
    pub fn add_history(&mut self, text_id: &str, time: Vec<i32>) -> bool {
        if text_id.is_empty() {
            return false;
        }
        let valid = time.is_empty() || time.len() == 5;
        self.history.push((text_id.to_string(), time));
        self.version += 1;
        valid
    }

    /// `BooksWnd::AddBook`: уже есть — ничего; новая — `true` (окно выделит её и скажет игроку).
    pub fn add_book(&mut self, name_id: &str, text_id: &str) -> Option<bool> {
        if name_id.is_empty() || text_id.is_empty() {
            return None;
        }
        if self.book_exists(name_id) {
            return Some(false);
        }
        self.books.push((name_id.to_string(), text_id.to_string()));
        self.version += 1;
        Some(true)
    }

    pub fn book_exists(&self, name_id: &str) -> bool {
        !name_id.is_empty() && self.books.iter().any(|(n, _)| n == name_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_quest_infos() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let infos = QuestInfos::load(&root.join("data/if/diz/questinfoglobal.xml"));
        assert!(infos.map.len() > 200, "описаний {}", infos.map.len());
        let b = infos.get("Buyer_Quest1").expect("Buyer_Quest1");
        assert!(b.main);
        assert_eq!(b.level("r1m1").map(|l| l.target.clone()), Some(Target::Object("TheTown".into())));
    }

    struct NoLua;
    impl crate::quests::Env for NoLua {
        fn exec(&self, _: &str, _: &str) {}
        fn game_time(&self) -> i64 {
            0
        }
    }

    /// Метки по событиям квестов (`NavPointManager`): одна метка вида на карте, новая главная
    /// вытесняет старую, решённый квест отдаёт метку последнему взятому того же рода; вторую побочную
    /// ставит только игрок; цель-объект — живое место объекта, на другой карте — нуль.
    #[test]
    fn nav_points() {
        let quests = std::rc::Rc::new(crate::quests::Quests::from_xml(
            &xml::parse(
                r#"<quests><quest Name="A" /><quest Name="B" /><quest Name="C" /><quest Name="D" />
                <quest Name="P" SubQuestsCondition="and"><quest Name="P1" /></quest></quests>"#,
            )
            .unwrap(),
        ));
        let states = QuestStates::new(quests);
        states.load(&NoLua, None);
        let doc = xml::parse(
            r#"<QuestInfoResource>
            <QuestInfo questName="A" briefDiz="a" isMainQuest="1"><Map name="r1m1" coordinate="10 0 10" /></QuestInfo>
            <QuestInfo questName="B" briefDiz="b" isMainQuest="1"><Map name="r1m1" targetObjName="Town" /><Map name="r1m2" targetObjName="Town" /></QuestInfo>
            <QuestInfo questName="C" briefDiz="c"><Map name="r1m1" coordinate="1 0 1" /></QuestInfo>
            <QuestInfo questName="D" briefDiz="d"><Map name="r1m1" coordinate="2 0 2" /></QuestInfo>
            <QuestInfo questName="P1" briefDiz="p1"><Map name="r1m1" /></QuestInfo>
            </QuestInfoResource>"#,
        )
        .unwrap();
        let mut infos = QuestInfos::default();
        for n in doc.children_named("QuestInfo") {
            let i = QuestInfo::read(n).unwrap();
            infos.map.insert(i.name.clone(), i);
        }
        let mut world = World::default();
        let mut town = crate::world::Entity::new("Town".into(), "".into(), "Town".into(), Kind::Other, 1001, None);
        town.pos = Vec3::new(500.0, 20.0, 700.0);
        world.add(town);
        let mut j = Journal::new(infos);
        let id = |n: &str| states.quests.id(n);
        let mut pump = |j: &mut Journal| {
            let ctx = Ctx { quests: &states, world: &world, level: "r1m1" };
            for (q, taken) in std::mem::take(&mut *states.journal.borrow_mut()) {
                j.on_quest_event(&ctx, q, taken);
            }
            j.level_points("r1m1").map(|p| (p.kind, p.quest.unwrap_or(-1), j.point_coordinate(&ctx, p))).collect::<Vec<_>>()
        };
        states.take(&NoLua, "A");
        assert_eq!(pump(&mut j), [(NavKind::MainQuest, id("A"), Some(Vec3::new(10.0, 0.0, 10.0)))]);
        states.take(&NoLua, "B");
        // Главная метка одна: B вытеснил A; у B ещё метка на r1m2 (там — нуль).
        assert_eq!(pump(&mut j), [(NavKind::MainQuest, id("B"), Some(Vec3::new(500.0, 20.0, 700.0)))]);
        let other = j.points.values().find(|p| p.level == "r1m2").cloned().unwrap();
        assert_eq!(j.point_coordinate(&Ctx { quests: &states, world: &world, level: "r1m1" }, &other), Some(Vec3::ZERO));
        states.complete(&NoLua, "B", false);
        assert_eq!(pump(&mut j), [(NavKind::MainQuest, id("A"), Some(Vec3::new(10.0, 0.0, 10.0)))]);
        states.take(&NoLua, "C");
        states.take(&NoLua, "D");
        let got = pump(&mut j);
        assert!(got.contains(&(NavKind::UserQuest, id("C"), Some(Vec3::new(1.0, 0.0, 1.0)))), "{got:?}");
        assert!(!got.iter().any(|p| p.1 == id("D")));
        // Игрок ставит метку D кнопкой — она вытесняет C.
        let ctx = Ctx { quests: &states, world: &world, level: "r1m1" };
        assert!(j.add_for_quest(&ctx, "r1m1", NavKind::UserQuest, id("D"), true).is_some());
        assert!(j.quest_point("r1m1", id("C")).is_none() && j.quest_point("r1m1", id("D")).is_some());
        // Цели без точки — метки нет.
        states.take(&NoLua, "P1");
        assert!(!j.can_mark_quest(&ctx, id("P1")));
        assert_eq!(j.taken, [id("A"), id("B"), id("C"), id("D")]);
    }

    #[test]
    fn set_coordinate() {
        let mut infos = QuestInfos::default();
        let doc = xml::parse("<QuestInfoResource><QuestInfo questName=\"Q\" briefDiz=\"b\"><Map name=\"r2m1\"/><Map name=\"r1m1\" coordinate=\"1 2 3\"/><Map name=\"r2m1\" coordinate=\"9 9 9\"/></QuestInfo></QuestInfoResource>").unwrap();
        for n in doc.children_named("QuestInfo") {
            let i = QuestInfo::read(n).unwrap();
            infos.map.insert(i.name.clone(), i);
        }
        let q = infos.get("Q").unwrap();
        // Карты — по имени, на каждой первая запись.
        assert_eq!(q.levels.iter().map(|l| l.level.as_str()).collect::<Vec<_>>(), ["r1m1", "r2m1"]);
        assert_eq!(q.level("r2m1").unwrap().target, Target::None);
        infos.set_coordinate("Q", "r2m1", Vec3::new(5.0, 6.0, 7.0));
        infos.set_coordinate("Q", "r3m1", Vec3::ONE);
        let q = infos.get("Q").unwrap();
        assert!(q.modified);
        assert_eq!(q.level("r2m1").unwrap().target, Target::Point(Vec3::new(5.0, 6.0, 7.0)));
        assert!(q.level("r3m1").is_none());
    }
}

/// Темы энциклопедии (`EncyclopaediaWnd::Theme`, `kThemeNames`) — и строки их названий.
pub const THEMES: [&str; 8] = ["Vehicles", "VehicleParts", "Weapon", "Gadgets", "Affixes", "Goods", "Clans", "QuestItems"];
pub const THEME_VEHICLES: usize = 0;
pub const THEME_CB: usize = 1;
pub const THEME_WEAPON: usize = 2;
pub const THEME_GADGETS: usize = 3;
pub const THEME_AFFIXES: usize = 4;
pub const THEME_WARES: usize = 5;
pub const THEME_CLANS: usize = 6;
pub const THEME_QUEST_ITEMS: usize = 7;

/// Данные энциклопедии: прототипы по темам в порядке появления (`m_prototypesByTheme`), уже видимые
/// (`m_visiblePrototypeIds`), видимый родственник невидимой машины (`m_relatedPrototypeIds`), заведена ли
/// (`m_bInitedOnce`), прототипы из сейва, ждущие каталога.
#[derive(Clone, Debug, Default)]
pub struct Encyclopaedia {
    pub themes: std::collections::BTreeMap<usize, Vec<String>>,
    visible: std::collections::HashSet<String>,
    related: HashMap<String, String>,
    inited: bool,
    pending: Vec<String>,
}

impl Encyclopaedia {
    /// `GetThemeByResourceId`: машина, кабина или кузов, орудие, гаджет, товар, квестовый предмет.
    pub fn theme_of(cat: &crate::repository::Catalog, proto: &str) -> Option<usize> {
        let res = cat.resource_of(proto)?;
        let kind = |r: &str| cat.resources.kind_of(res, r);
        if kind("vehicle") {
            Some(THEME_VEHICLES)
        } else if kind("cabin") || kind("basket") {
            Some(THEME_CB)
        } else if kind("gun") {
            Some(THEME_WEAPON)
        } else if kind("gadget") {
            Some(THEME_GADGETS)
        } else if kind("goods") {
            Some(THEME_WARES)
        } else if kind("quest_item") {
            Some(THEME_QUEST_ITEMS)
        } else {
            None
        }
    }

    pub fn is_visible(&self, proto: &str) -> bool {
        self.visible.contains(&proto.to_ascii_lowercase())
    }

    /// `AddPrototype`: тема по типу ресурса; невидимая в энциклопедии машина показывается видимым
    /// родственником. Ответ — удалось ли (уже видимый — тоже удача).
    pub fn add(&mut self, cat: &crate::repository::Catalog, proto: &str) -> bool {
        let key = proto.to_ascii_lowercase();
        if self.visible.contains(&key) {
            return true;
        }
        let Some(&(vis, _, _)) = cat.enc.get(&key) else { return false };
        let Some(theme) = Self::theme_of(cat, proto) else { return false };
        let shown = if vis { Some(key.clone()) } else { self.related.get(&key).cloned() };
        let Some(shown) = shown else { return true };
        if self.visible.contains(&shown) {
            return true;
        }
        // Имя — как записано в данных.
        let name = cat.order.iter().find(|n| n.eq_ignore_ascii_case(&shown)).cloned().unwrap_or(shown.clone());
        self.themes.entry(theme).or_default().push(name);
        self.visible.insert(shown);
        true
    }

    /// `OnStartLevel` (раз за игру): видимые родственники невидимых машин (`CacheRelatedPrototypes`) и всегда
    /// видимые товары (`InitAlwaysVisiblePrototypes`); дальше — прототипы из сейва.
    pub fn init_once(&mut self, cat: &crate::repository::Catalog) {
        if !self.inited {
            self.inited = true;
            self.related.clear();
            let vehicles: Vec<&String> = cat.order.iter().filter(|n| cat.resource_of(n).is_some_and(|r| cat.resources.kind_of(r, "vehicle"))).collect();
            let mut by_parent: HashMap<String, String> = HashMap::new();
            for n in &vehicles {
                let Some((vis, abs, parent)) = cat.enc.get(&n.to_ascii_lowercase()) else { continue };
                if !abs && *vis {
                    by_parent.entry(parent.clone()).or_insert_with(|| n.to_ascii_lowercase());
                }
            }
            for n in &vehicles {
                let key = n.to_ascii_lowercase();
                let Some((vis, abs, parent)) = cat.enc.get(&key) else { continue };
                if *vis {
                    continue;
                }
                let k = if *abs { &key } else { parent };
                if let Some(v) = by_parent.get(k) {
                    self.related.insert(key.clone(), v.clone());
                }
            }
            let goods: Vec<String> = cat.order.iter().filter(|n| cat.resource_of(n).is_some_and(|r| cat.resources.kind_of(r, "goods"))).cloned().collect();
            for g in goods {
                self.add(cat, &g);
            }
        }
        for p in std::mem::take(&mut self.pending) {
            self.add(cat, &p);
        }
    }

    /// `ShowAll`: все прототипы.
    pub fn add_all(&mut self, cat: &crate::repository::Catalog) {
        let all = cat.order.clone();
        for p in all {
            self.add(cat, &p);
        }
    }

    /// `GameDataSave`: узел `Encyclopaedia` — темы по порядку и группировки.
    pub fn save_xml(&self, clans: &[i32]) -> xml::Element {
        let mut enc = xml::Element::new("Encyclopaedia");
        let ps = enc.add(xml::Element::new("Prototypes"));
        for (theme, names) in &self.themes {
            ps.add(xml::Element::new("Theme")).set("ThemeName", THEMES[*theme]).set("PrototypeNames", names.join(" "));
        }
        enc.add(xml::Element::new("Clans")).set("Belongs", clans.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(" "));
        enc
    }
}

impl Journal {
    /// `AddClan`: только именованные группировки, каждая раз.
    pub fn enc_add_clan(&mut self, cat: &crate::repository::Catalog, belong: i32) -> bool {
        if self.clans.contains(&belong) {
            return true;
        }
        if !cat.named_belongs.contains(&belong) {
            return false;
        }
        self.clans.push(belong);
        self.version += 1;
        true
    }

    /// `AddPrototype` с пересчётом окон.
    pub fn enc_add(&mut self, cat: &crate::repository::Catalog, proto: &str) -> bool {
        let before = self.enc.visible.len();
        let ok = self.enc.add(cat, proto);
        if self.enc.visible.len() != before {
            self.version += 1;
        }
        ok
    }

    /// `AddVehicle`: машина, её части кроме шасси, группировка.
    pub fn enc_add_vehicle(&mut self, cat: &crate::repository::Catalog, proto: &str, parts: &[(String, String)], belong: i32) {
        self.enc_add(cat, proto);
        for (slot, p) in parts {
            if !slot.eq_ignore_ascii_case("CHASSIS") {
                self.enc_add(cat, p);
            }
        }
        self.enc_add_clan(cat, belong);
    }
}
