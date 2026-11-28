//! Сохранение и загрузка игры в формате оригинала (`SavesManager`, `CMiracle3d::SaveGame`,
//! `LoadSavedGame`). Сейв — папка с восемью цифрами в имени: `saveinfo.xml` (имя, карта, игровое время),
//! `screenshot.tga` и папка `maps` (`m_mapsDirName`) с `currentmap.xml`:
//!
//! ```text
//! General MapName
//!   GUI          — LevelInfoManager (известные и посещённые карты, видимость, объекты карт), NavPointManager,
//!                  QuestInfoManager, History, BooksWnd, Encyclopaedia, Radar, Journal
//!   DynamicScene — relationship, корневые объекты сцены (дети — внутри, части машины — в Parts, предметы —
//!                  в Repository, ход — в Runtime), LastId
//!   QuestManager — quest Name CanBeGiven IsTaken TakeTime CompleteStatus
//!   Application  — CurGameMode, Paused, Camera, Player
//!   GameTime     — Seconds, Seconds0 (миллисекунды, как у оригинала)
//!   WeatherState — WeatherName, DayTime
//! ```
//!
//! Посещённые карты лежат рядом с ним в `maps` — `<карта>.xml` со своей `DynamicScene` (`SaveVisitedMap`). Объект пишется
//! так же, как его записал бы `Obj::SaveToXML`: исходный узел сцены карты (его движок хранит у объекта, со
//! всем, чего сам не моделирует) с тем, что изменилось: номер, имя, группировка, место, свойства, отличные от
//! прототипа, аффиксы, части, склад, переменные триггера. Сейвы оригинала движок читает в той мере, в какой
//! моделирует их состояние. Сейвы лежат, как у оригинала, в `data/profiles/<профиль>/saves/` (№321; до того свои —
//! в `exm_profile/`): свои и оригинала в одной папке, их движок и пишет, и удаляет.

use crate::formats::xml::{self, Element};
use crate::game::Game;
use crate::world::{Kind, World};
use glam::Vec3;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Сейв в списке окна (`SavesManager::SaveInfo`).
#[derive(Clone, Debug)]
pub struct SaveInfo {
    pub dir: PathBuf,
    pub folder: String,
    pub name: String,
    pub level: String,
    /// Игровое время, мс.
    pub time: i64,
    /// Когда записан (`m_saveModifyLocalTime`).
    pub modified: std::time::SystemTime,
    /// Его можно перезаписать и удалить (сейвы профиля, свои и оригинала, — да, как у оригинала).
    pub own: bool,
}

/// Папка сейвов профиля (`m_saveFolderName` в папке профиля); `net` — сохранения хоста в сетевой игре
/// (`exm_net/saves`, решение пользователя 27.10.2026: отдельный список, в одиночной игре их не видно, а в сетевой не
/// видно одиночных).
pub fn own_dir(root: &Path, profile: &str, net: bool) -> PathBuf {
    if net {
        return crate::netsave::saves_dir(root);
    }
    crate::settings::profile_dir(root, profile).join("saves")
}

/// Сведения о сейве из его `saveinfo.xml`.
fn read_info(dir: &Path, own: bool) -> Option<SaveInfo> {
    let file = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("saveinfo.xml")))?;
    let doc = xml::load(&file).ok()?;
    let si = if doc.name.eq_ignore_ascii_case("SaveInfo") { &doc } else { doc.child("SaveInfo")? };
    dir.join("maps").join("currentmap.xml").is_file().then_some(())?;
    Some(SaveInfo {
        dir: dir.to_path_buf(),
        folder: dir.file_name()?.to_string_lossy().to_string(),
        name: si.attr("Name").unwrap_or("").to_string(),
        level: si.attr("LevelName").unwrap_or("").to_string(),
        time: si.child("GameTime").and_then(|t| t.attr("Seconds")).and_then(|v| v.trim().parse().ok()).unwrap_or(0),
        modified: std::fs::metadata(&file).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH),
        own,
    })
}

/// Сейвы профиля (`LoadInfos`), новые сверху; `net` — только сетевые сохранения хоста.
pub fn list(_game: &Game, root: &Path, profile: &str, net: bool) -> Vec<SaveInfo> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(own_dir(root, profile, net)).into_iter().flatten().flatten() {
        if let Some(si) = read_info(&e.path(), true) {
            out.push(si);
        }
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out
}

/// Новая папка сейва (`GetNewSaveFolderName`): восемь цифр, первое свободное число.
pub fn new_folder(root: &Path, profile: &str, net: bool) -> String {
    let dir = own_dir(root, profile, net);
    (0u32..).map(|i| format!("{i:08}")).find(|n| !dir.join(n).exists()).unwrap()
}

/// Папка быстрого (`quick_`, до 5) или автосохранения (`auto_`, одно): первое свободное место, а нет —
/// самое старое (`GetNewQuickSaveFolderName`, `GetNewAutoSaveFolderName`).
pub fn slot_folder(root: &Path, profile: &str, prefix: &str, max: u32, net: bool) -> String {
    let dir = own_dir(root, profile, net);
    let names: Vec<String> = (0..max).map(|i| format!("{prefix}{i:08}")).collect();
    if let Some(free) = names.iter().find(|n| !dir.join(n).join("maps").join("currentmap.xml").is_file()) {
        return free.clone();
    }
    let age = |n: &String| std::fs::metadata(dir.join(n).join("saveinfo.xml")).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
    names.iter().min_by_key(|n| age(n)).cloned().unwrap_or_else(|| format!("{prefix}00000000"))
}

/// Номер слота в имени папки (`quick_00000003` → 3).
pub fn slot_number(folder: &str, prefix: &str) -> u32 {
    folder.strip_prefix(prefix).and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// Последний записанный сейв с приставкой папки (`""` — любой; `LastLoad`, `QuickLoad`).
pub fn last(saves: &[SaveInfo], prefix: &str) -> Option<SaveInfo> {
    saves.iter().filter(|s| s.folder.starts_with(prefix)).max_by_key(|s| s.modified).cloned()
}

/// Удалить сейв (`DeleteSaveGame`).
pub fn delete(si: &SaveInfo) -> std::io::Result<()> {
    if !si.own {
        return Err(std::io::Error::other("сейв оригинала"));
    }
    std::fs::remove_dir_all(&si.dir)
}

/// Значение переменной триггера (`AIParam`).
#[derive(Clone, Debug, PartialEq)]
pub enum Var {
    Float(f32),
    Str(String),
    Vector(Vec3),
    Quaternion(glam::Quat),
    IdList(Vec<i32>),
}

/// Ход триггера (`Trigger::_SaveTriggerRuntimesToXML`) и его переменные (`m_variables`).
#[derive(Clone, Debug, Default)]
pub struct TriggerState {
    /// Номер объекта триггера в сейве (`ObjectId`): на него ссылаются переменные Lua.
    pub id: Option<i32>,
    pub state: String,
    pub count: i32,
    pub vars: Vec<(String, Var)>,
    /// `ObjectIDs`.
    pub obj_ids: Vec<i32>,
}

/// Узел объекта без детей-объектов и хода — то, что движок хранит у объекта (`World::src`).
pub fn strip(obj: &Element) -> Element {
    let mut n = obj.clone();
    n.attrs.retain(|(k, _)| !k.eq_ignore_ascii_case("ObjectId") && !k.eq_ignore_ascii_case("present") && !k.eq_ignore_ascii_case("PosX") && !k.eq_ignore_ascii_case("PosY") && k != crate::netsave::FRESH_START);
    const DROP: [&str; 13] = ["Object", "Runtime", "Parts", "Repository", "Variable", "QuestItems", "Prefix", "Suffix", "Trailer", "AI", "Path", "Formation", "Wanderers"];
    n.children.retain(|c| !DROP.iter().any(|d| c.name.eq_ignore_ascii_case(d)));
    n
}

/// Ход и переменные триггера из сцены сейва (`Trigger::LoadFromXML`).
pub fn trigger_state(obj: &Element) -> TriggerState {
    let vars = obj
        .children_named("Variable")
        .filter_map(|v| {
            let name = v.attr("name")?.to_string();
            let value = v.attr("GAIParam_Value").unwrap_or("");
            let var = match v.attr("GAIParam_Type").unwrap_or("") {
                "AIPARAM_STRING" | "AIPARAM_STRING_LIST" => Var::Str(value.to_string()),
                "AIPARAM_VECTOR" => {
                    let f: Vec<f32> = value.split_whitespace().filter_map(|t| t.parse().ok()).collect();
                    Var::Vector(Vec3::new(f.first().copied().unwrap_or(0.0), f.get(1).copied().unwrap_or(0.0), f.get(2).copied().unwrap_or(0.0)))
                }
                "AIPARAM_QUATERNION" => {
                    let f: Vec<f32> = value.split_whitespace().filter_map(|v| v.parse().ok()).collect();
                    Var::Quaternion(glam::Quat::from_xyzw(f.first().copied().unwrap_or(0.0), f.get(1).copied().unwrap_or(0.0), f.get(2).copied().unwrap_or(0.0), f.get(3).copied().unwrap_or(0.0)))
                }
                "AIPARAM_ID_LIST" => Var::IdList(value.split_whitespace().filter_map(|v| v.parse().ok()).collect()),
                _ => Var::Float(value.trim().parse().unwrap_or(0.0)),
            };
            Some((name, var))
        })
        .collect();
    let obj_ids = obj.attr("ObjectIDs").unwrap_or("").split_whitespace().filter_map(|v| v.parse().ok()).collect();
    TriggerState { id: obj.attr("ObjectId").and_then(|v| v.trim().parse().ok()), state: obj.attr("State").unwrap_or("").to_string(), count: obj.attr("Count").and_then(|c| c.trim().parse().ok()).unwrap_or(0), vars, obj_ids }
}

/// Ход и переменные триггера в его узел (`Trigger::_SaveTriggerRuntimesToXML`) — обратное `trigger_state`.
pub fn write_trigger(t: &TriggerState, n: &mut Element) {
    n.set("State", &t.state).set("Count", t.count);
    if !t.obj_ids.is_empty() {
        n.set("ObjectIDs", t.obj_ids.iter().map(|o| o.to_string()).collect::<Vec<_>>().join(" "));
    }
    for (name, v) in &t.vars {
        let var = n.add(Element::new("Variable"));
        var.set("name", name);
        match v {
            Var::Float(f) => var.set("GAIParam_Type", "AIPARAM_FLOAT").set("GAIParam_Value", format!("{f:.3}")),
            Var::Str(t) => var.set("GAIParam_Type", "AIPARAM_STRING").set("GAIParam_Value", t),
            Var::Vector(p) => var.set("GAIParam_Type", "AIPARAM_VECTOR").set("GAIParam_Value", fmt_vec(*p)),
            Var::Quaternion(q) => var.set("GAIParam_Type", "AIPARAM_QUATERNION").set("GAIParam_Value", fmt_quat(*q)),
            Var::IdList(values) => var.set("GAIParam_Type", "AIPARAM_ID_LIST").set("GAIParam_Value", values.iter().map(ToString::to_string).collect::<Vec<_>>().join(" ")),
        };
    }
}

/// Состояния квестов (`QuestStateManager::SaveToXml`): узел `QuestManager` с `quest` по порядку `quests.xml`.
pub fn quests_node(quests: &[(String, crate::quests::State)]) -> Element {
    let mut qm = Element::new("QuestManager");
    for (qname, st) in quests {
        let q = qm.add(Element::new("quest"));
        q.set("Name", qname).set("CanBeGiven", st.can_be_given as i32).set("IsTaken", st.taken as i32);
        if st.taken {
            q.set("TakeTime", st.take_time);
        }
        q.set(
            "CompleteStatus",
            match st.status {
                crate::quests::Status::NotComplete => "not_complete",
                crate::quests::Status::Complete => "complete",
                crate::quests::Status::Failed => "failed",
            },
        );
    }
    qm
}

/// Части журнала в узле `GUI`, которые не зависят от игрока: изменённые цели квестов (`QuestInfoManager`), история
/// (`History`) и книги (`BooksWnd`) — в порядке `GUI_Save`, между ними у сейва стоит `TownDlg` (его вставляет `gui_node`).
pub fn journal_nodes(j: &crate::journal::Journal) -> (Element, Element, Element) {
    let mut qi = Element::new("QuestInfoManager");
    for info in j.infos.map.values().filter(|i| i.modified) {
        let q = qi.add(Element::new("QuestInfo"));
        q.set("questName", &info.name);
        for lt in &info.levels {
            let m = q.add(Element::new("Map"));
            m.set("name", &lt.level);
            match &lt.target {
                crate::journal::Target::Point(p) => {
                    m.set("coordinate", fmt_vec(*p));
                }
                crate::journal::Target::Object(o) => {
                    m.set("targetObjName", o);
                }
                crate::journal::Target::None => {}
            }
        }
    }
    let mut h = Element::new("History");
    h.set("VScrollPos", "0.000");
    let rs = h.add(Element::new("Records"));
    for (text, t) in &j.history {
        let r = rs.add(Element::new("Record"));
        r.set("TextId", text);
        let mut gt = crate::world::GameTime::default();
        if let [hh, mm, dd, mo, yy] = t.as_slice() {
            gt.set(*hh, *mm, *dd, *mo, *yy);
        }
        r.children.push(time_node("Time", gt.ms, 0));
    }
    let mut b = Element::new("BooksWnd");
    b.set("CurBook", "");
    let bs = b.add(Element::new("Books"));
    for (name, text) in &j.books {
        bs.add(Element::new("Book")).set("NameId", name).set("TextId", text);
    }
    (qi, h, b)
}

/// Машина ИИ в бою: её части (гнездо, прототип), здоровье, остов (с гибели прошло, вид урона, слетело
/// частей) и исчезла ли она совсем (взрыв разметал её — объекта больше нет).
pub struct UnitState {
    pub parts: Vec<(String, String)>,
    /// Прочность частей по гнёздам (заглавными): текущая и наибольшая; у составного орудия — сумма половинок.
    pub durability: HashMap<String, (f32, f32)>,
    /// Гнёзда, чьи части слетели (остов) — `present="0"`.
    pub absent: Vec<String>,
    /// Колёса по порядку: на месте ли (`Vehicle::SaveRuntimeValues` → `Wheels`).
    pub wheels: Vec<bool>,
    pub health: f32,
    pub wreck: Option<(f32, usize, usize)>,
    pub gone: bool,
    /// `AnimAction` и `EffectAction` частей по гнёздам (`PhysicBody::SaveRuntimeValues`, пишутся не нулевые): огонь
    /// и анимация гибели остова (№338, #124).
    pub actions: Vec<(String, (usize, usize))>,
    /// То же у колёс по порядку (`Wheel` в `WheelInfo`).
    pub wheel_actions: Vec<(usize, usize)>,
}

/// Босс в бою (`Boss03::SaveRuntimeValues`): его логика и части — гнездо, прототип, на месте ли, прочность.
pub struct BossSave {
    pub boss: crate::bosses::Boss03,
    pub parts: Vec<(String, String, bool, f32)>,
}

/// Что нужно записать: мир текущей карты, посещённые карты, скрипты и интерфейс.
pub struct Snapshot<'a> {
    pub game: &'a crate::game::Game,
    pub map: &'a str,
    pub world: &'a World,
    /// Посещённые карты: имя и сцена, записанная при отъезде (`SaveVisitedMap`).
    pub visited: Vec<(&'a str, &'a Element)>,
    /// Триггеры по номеру объекта (всех карт).
    pub triggers: HashMap<i32, TriggerState>,
    /// Состояния квестов по порядку `quests.xml`: имя и состояние.
    pub quests: Vec<(String, crate::quests::State)>,
    pub journal: &'a crate::journal::Journal,
    /// Города с условным выездом (`TownDlg::GameDataSave`): город и карта.
    pub conditional_closing: &'a [(String, String)],
    pub levels: &'a crate::levelinfo::LevelInfos,
    /// Радар: радиус и что показывает (точки, машины, турели, расстояния).
    pub radar: (f32, [bool; 4]),
    /// Босс в плашке (`MainGameInterfaceWnd::GameDataSave`, -1 — плашки нет).
    pub boss_indicator: i32,
    /// Камера: место, рыск и тангаж (радианы).
    pub camera: (Vec3, f32, f32),
    /// Дальность камеры следования, к которой она идёт (`CMiracle3d::Player::m_desiredDistance`).
    pub desired_distance: f32,
    /// Ломаемые объекты по имени (нижним регистром): состояние (0 стоит, 1 сорван, 2 убран) и поза сорванного.
    pub breakables: HashMap<String, (u8, Option<(Vec3, glam::Quat)>)>,
    /// Оборванные провода на ломаемом объекте (`m_connectedRopes`): имя нижним регистром -> номера кукол.
    pub rope_links: HashMap<String, Vec<i32>>,
    /// Следы машин (`VehicleRecollection`): номер машины, группировка, записи (сколько секунд назад, где).
    pub recollections: Vec<(i32, i32, Vec<(f64, Vec3)>)>,
    /// Игровое время с последней установки часов, с (`GetGameTimeDiff`) — время записей следов.
    pub time_diff: f64,
    /// ИИ объектов по номеру (`AI::SaveAIToXML`).
    pub ais: &'a HashMap<i32, crate::ai::Ai>,
    /// Машины ИИ (их частей нет в реестре): гнёзда с прототипами и здоровье — из боя.
    pub unit_parts: HashMap<i32, UnitState>,
    /// Машины ИИ на внешнем пути: точки, следующая точка (`PathNum`), номер пути (`PathIndex`).
    pub ext_paths: HashMap<i32, (Vec<glam::Vec2>, usize, i32)>,
    /// Боссы боя по номеру объекта.
    pub bosses: HashMap<i32, BossSave>,
    /// Краны (`BossMetalArm::SaveRuntimeValues`): груз в руке, стадия, бросок, сколько взорвано, взорван ли нынешний.
    pub arms: HashMap<i32, (i32, i32, i32, u32, bool, usize, i32)>,
    /// Грузы кранов (`BossMetalArmLoad::SaveRuntimeValues`): `CollisionMode` и здоровье.
    pub arm_loads: HashMap<i32, (i32, f32)>,
    /// Платформы-боссы (`Boss02`): погибла ли и узлы, которые у объекта пишет бой (`Runtime` — дописывается, прочие —
    /// заменяют одноимённые).
    pub boss_nodes: HashMap<i32, (bool, Vec<Element>)>,
    /// Ход машин боя (`PhysicObj`/`Vehicle::SaveRuntimeValues`): скорости, колёса, передача, обороты; прототипы колёс.
    pub motions: HashMap<i32, (crate::physics::SavedMotion, Vec<String>)>,
    /// Машины с включёнными фарами (`Headlights` в `Runtime`).
    pub headlights: std::collections::HashSet<i32>,
    /// Сколько секунд ещё лежат ящики с временем жизни (`Chest::SaveRuntimeValues`: `ChestLifeTime`).
    pub chest_life: HashMap<i32, f32>,
    /// Анимации орудий машин боя (`PhysicBody::SaveRuntimeValues`): номер машины → гнездо, действие, сколько сыграно.
    pub part_anims: &'a HashMap<i32, Vec<(String, usize, i32)>>,
    /// Обломки машин (оторванные части и колёса): корневые объекты `vehicleSplinter` (№338, #124).
    pub debris: Vec<crate::level::SavedDebris>,
    /// Повреждения мешей частей машин боя (`VehiclePart::SaveRuntimeValues`): гнездо, `MpHealth<i>`, `Cfg`.
    pub part_groups: HashMap<i32, Vec<(String, Vec<f32>, usize, crate::breakage::Jaded, crate::decals::Saved, crate::deform::Dents)>>,
    /// Номера видов декалей (`DynamicScene::m_decalsNames`) для `Id` в `<Decals>`.
    pub decal_ids: Vec<String>,
    /// Менеджеры странников, их команды в бою и состояния команд скриптов (путь, строй).
    pub wanderers: &'a [crate::wanderers::Manager],
    pub wander_teams: &'a HashMap<i32, crate::wanderers::Team>,
    pub teams: &'a HashMap<i32, crate::script::TeamState>,
    /// Зоны заражения: имя и ход (таймаут волны, сколько прошло, был ли игрок внутри).
    pub zones: Vec<(String, (f32, f32, bool))>,
    /// Погода и время суток.
    pub weather: Option<(String, usize)>,
    /// Мокрость земли (лужи, №319) — своим атрибутом `ExmWetness` узла `WeatherState`.
    pub wetness: Option<f32>,
    /// Кто внутри локаций (`Location::m_idsWasInside`): локация, объект.
    pub inside: std::collections::HashSet<(i32, i32)>,
}

fn fmt_vec(v: Vec3) -> String {
    format!("{:.3} {:.3} {:.3}", v.x, v.y, v.z)
}

fn fmt_quat(q: glam::Quat) -> String {
    format!("{:.3} {:.3} {:.3} {:.3}", q.x, q.y, q.z, q.w)
}

/// Анимация части (`PhysicBody::SaveRuntimeValues`): `AnimAction`, если не 0, и `CurAnimTime`, если больше 0.
fn write_anim(s: &Snapshot, vehicle: i32, slot: &str, rt: &mut Element) {
    // Повреждения мешей (`VehiclePart::SaveRuntimeValues`: `MpHealth<i>` каждой группы; `PhysicBody`: `Cfg`, если не 0).
    if let Some((_, health, cfg, jaded, decals, dents)) = s.part_groups.get(&vehicle).and_then(|g| g.iter().find(|(p, ..)| p.eq_ignore_ascii_case(slot))) {
        if *cfg != 0 {
            rt.set("Cfg", *cfg);
        }
        for (i, h) in health.iter().enumerate() {
            rt.set(&format!("MpHealth{i}"), format!("{h:.3}"));
        }
        // Дым разрушенной группы: `JadedEffect<i>` с `Name` и `Pos` (место в осях части).
        for (i, j) in jaded.iter().enumerate() {
            if let Some((name, p)) = j {
                rt.add(Element::new(&format!("JadedEffect{i}"))).set("Name", name).set("Pos", format!("{:.3} {:.3} {:.3}", p.x, p.y, p.z));
            }
        }
        // Декали (`SaveDecalsRuntime`): `<Decals Name Size Id>` на вид, у каждой — середина, нормаль, касательная, меш.
        for (name, items) in decals {
            let id = s.decal_ids.iter().position(|n| n.eq_ignore_ascii_case(name)).map_or(-1, |i| i as i32);
            let e = rt.add(Element::new("Decals"));
            e.set("Name", name).set("Size", items.len()).set("Id", id);
            for (i, (d, mesh)) in items.iter().enumerate() {
                e.set(&format!("Center{i}"), fmt_vec(d.center)).set(&format!("Normal{i}"), fmt_vec(d.normal)).set(&format!("Tangent{i}"), fmt_vec(d.tangent)).set(&format!("Mesh{i}"), *mesh);
            }
        }
        // Вмятины (`deform.rs`, своё — оригинал узел не читает).
        crate::deform::write(dents, rt);
    }
    // Действия тела (`m_animAction`, `m_effectAction`): у остова — гибель; у орудия анимацию пишет его узел ниже.
    let actions = s.unit_parts.get(&vehicle).and_then(|u| u.actions.iter().find(|(p, _)| p.eq_ignore_ascii_case(slot))).map(|&(_, a)| a);
    if let Some((anim, effect)) = actions {
        if anim != 0 {
            rt.set("AnimAction", anim);
        }
        if effect != 0 {
            rt.set("EffectAction", effect);
        }
    }
    let Some(&(_, action, ms)) = s.part_anims.get(&vehicle).and_then(|a| a.iter().find(|(p, _, _)| p.eq_ignore_ascii_case(slot))) else { return };
    if action != 0 {
        rt.set("AnimAction", action);
    }
    if ms > 0 {
        rt.set("CurAnimTime", ms);
    }
}

/// `GameTime::SaveToXML`.
fn time_node(name: &str, ms: i64, ms0: i64) -> Element {
    let mut e = Element::new(name);
    e.set("Seconds", ms).set("Seconds0", ms0);
    e
}

/// Ломаемый объект убран (`BreakableObject::REMOVED` → `Remove()`): в сейв он не идёт.
/// Так же не идёт машина, которую взрыв разметал на обломки (`Remove` оригинала).
fn removed(w: &World, id: i32, s: &Snapshot) -> bool {
    s.unit_parts.get(&id).is_some_and(|u| u.gone) || w.get(id).is_some_and(|e| !e.name.is_empty() && s.breakables.get(&e.name.to_ascii_lowercase()).is_some_and(|b| b.0 == 2))
}

fn stays_in_scene(w: &World, e: &crate::world::Entity) -> bool {
    e.alive || ((w.npcs.contains_key(&e.id) || e.class == "StaticAutoGun") && !w.removed.contains(&e.id))
}

/// Узел объекта (`Obj::SaveToXML` и классы): исходный узел сцены с тем, что изменилось.
fn object_node(w: &World, id: i32, s: &Snapshot) -> Element {
    let e = &w.entities[id as usize];
    let mut n = w.src.get(&id).cloned().unwrap_or_else(|| Element::new("Object"));
    n.name = "Object".into();
    let had = |n: &Element, a: &str| n.attr(a).is_some();
    if matches!(e.kind, Kind::Trigger(_)) {
        n.set("Prototype", "trigger");
    }
    // Номер — первым атрибутом после `Flags`, как пишет `Obj::SaveToXML`.
    n.attrs.retain(|(k, _)| k != "ObjectId");
    let at = n.attrs.iter().position(|(k, _)| k == "Flags").map_or(0, |i| i + 1);
    n.attrs.insert(at, ("ObjectId".into(), id.to_string()));
    if !e.name.is_empty() {
        n.set("Name", &e.name);
    }
    // У частей машины группировка пишется всегда.
    if e.belong != -1 || e.slot.is_some() || had(&n, "Belong") {
        // Часть машины — группировки машины (`Vehicle::SetBelong` раздаёт её частям).
        let owner = e.parent.and_then(|p| w.get(p)).map(|p| p.belong);
        n.set("Belong", if e.slot.is_some() && e.belong == -1 { owner.unwrap_or(-1) } else { e.belong });
    }
    if !e.prototype.is_empty() {
        n.set("Prototype", &e.prototype);
    }
    // Модель пустышки, отличная от прототипа (`DummyObject`, свойство `ModelName`): дома, что ставят скрипты.
    if let Some(m) = e.model.as_ref().filter(|_| e.class == "DummyObject") {
        if s.game.prototype_model(&e.prototype).is_none_or(|pm| !pm.eq_ignore_ascii_case(m)) {
            n.set("ModelName", m);
        }
    }
    // Узел `SgNodeObj` (свойство 44 `ModelFile`: имя эффекта или модели) — пожар Глухоя; без него загрузка ставила пустой
    // узел, и огонь пропадал.
    if let Some(m) = e.model.as_ref().filter(|_| e.class == "SgNodeObj") {
        n.set("ModelFile", m.to_ascii_uppercase());
    }
    let physical = matches!(e.kind, Kind::Vehicle(_) | Kind::Chest) || e.class == "StaticAutoGun" || e.model.is_some() || w.walkers.contains_key(&id);
    if had(&n, "Pos") || (physical && e.pos != Vec3::ZERO) || (!w.src.contains_key(&id) && e.pos != Vec3::ZERO) {
        n.set("Pos", fmt_vec(e.pos));
    }
    if had(&n, "Rot") || physical {
        n.set("Rot", fmt_quat(e.rot));
    }
    // Масштаб узла (свойство 7 `NodeScale`: `SgNodeObj`, `SimplePhysicObj`) — пишется, когда не 1, как у оригинала
    // (артефакты Оракула r3m2, деревья 0,81–1,15); без него загрузка возвращала масштаб 1.
    if (e.scale - 1.0).abs() > 1e-3 {
        n.set("NodeScale", format!("{:.3}", e.scale));
    } else {
        n.attrs.retain(|(k, _)| k != "NodeScale");
    }
    if e.radius > 0.0 && had(&n, "Radius") {
        n.set("Radius", format!("{:.3}", e.radius));
    }
    // Свойства, отличные от прототипа, и аффиксы.
    write_props(w, id, &mut n);
    // Гнездо гаджета (`Gadget::SlotNum`, свойство 41; −1 — по умолчанию — не пишется).
    if let Some(slot) = w.gadgets.values().find_map(|m| m.iter().find(|(_, &o)| o == id).map(|(&s, _)| s)) {
        n.set("SlotNum", slot);
        // Правки этого сейва — сложным процентом (№239); без метки загрузка проверяет, не сложены ли они суммой (№349).
        n.set(crate::gadgets::STACK_MARK, 1);
    }
    // Скин (`PhysicObj::SaveRuntimeValues`: `SkinNumber`, если не 0; `LoadRuntimeValues` читает его поверх
    // случайного скина `CreateObject`). Отклонение: у машины пишется и 0 — у оригинала машина со скином 0 после
    // загрузки брала случайный (`SetRandomSkin` без `SkinNumber` поверх); оригинал такой сейв читает так же.
    if (e.skin != 0 && physical) || matches!(e.kind, Kind::Vehicle(_)) {
        n.set("SkinNumber", e.skin);
    }
    match e.kind {
        Kind::Player => {
            if e.money != 0 || had(&n, "Money") {
                n.set("Money", e.money);
            }
            if !w.quest_items.is_empty() {
                n.add(Element::new("QuestItems")).set("PrototypeNames", w.quest_items.join(" "));
            }
            // `Player::SaveRuntimeValues`: счётчик имён безымянных машин игрока.
            n.child_or_add("Runtime").set("NumVehicleWithoutName", w.vehicles_without_name);
        }
        Kind::Location => {
            // Перезаписываем флаги исходного узла: Lua может и открыть, и закрыть локацию.
            for (key, active) in [
                ("Active", !w.inactive.contains(&id)),
                ("PassageActive", !w.passage_off.contains(&id)),
            ] {
                if had(&n, key) || !active {
                    n.set(key, u8::from(active));
                }
            }
            // `Location::SaveRuntimeValues`: кто внутри — `InsideId`. Без них после загрузки стоящие в локации машины
            // въезжали в неё заново (r3m2: Урал в гараже будил `trExcahgeVeh`, и игрока переносило к гаражу).
            let mut ids: Vec<i32> = s.inside.iter().filter(|&&(l, _)| l == id).map(|&(_, o)| o).collect();
            if !ids.is_empty() {
                ids.sort_unstable();
                let rt = n.child_or_add("Runtime");
                rt.children.retain(|c| c.name != "InsideId");
                for o in ids {
                    rt.add(Element::new("InsideId")).set("Id", o);
                }
            }
        }
        Kind::Trigger(_) => {
            if let Some(t) = s.triggers.get(&id) {
                write_trigger(t, &mut n);
            }
        }
        _ => {}
    }
    if w.ruined.contains(&id) {
        n.set("IsRuined", 1);
    }
    if let Some(npc) = w.npcs.get(&id) {
        n.set("SpokenCount", npc.spoken);
    }
    // Пешеход: пути (свойство `PathsNames`) и ход (`PhysicUnit::SaveRuntimeValues`).
    if let Some(wk) = w.walkers.get(&id) {
        let names = wk.paths_names();
        if !names.is_empty() || had(&n, "PathsNames") {
            n.set("PathsNames", names);
        }
        wk.save_runtime(n.child_or_add("Runtime"));
    }
    // Прилавки здания — их нынешние предметы (`Workshop::SaveToXML`): узел на вид, предметы — как на складе.
    for c in crate::world::Counter::ALL {
        let Some(&cid) = w.counters.get(&(id, c)) else { continue };
        let mut node = Element::new(c.node());
        if let Some(r) = w.repos.get(&cid) {
            node.children = repo_items(w, r, s);
        }
        n.children.retain(|ch| !ch.name.eq_ignore_ascii_case(c.node()));
        n.add(node);
    }
    // Товары здания (`Workshop::SaveRuntimeValues`) и торговля города (`Town::SaveRuntimeValues`).
    let shop = w.shops.get(&id);
    if shop.is_some() || e.class == "Workshop" {
        n.children.retain(|ch| !ch.name.eq_ignore_ascii_case("Article"));
        let rt = n.child_or_add("Runtime");
        let original = w.original_stock.get(&id).map(|l| l.iter().map(|o| o.to_string()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
        rt.set("OriginalObjectsInRepository", original);
        rt.children.extend(shop.into_iter().flat_map(|sh| sh.articles.values()).map(|a| a.save_xml(s.game)));
    }
    // ИИ объекта (`Obj::SaveToXML` → `SaveAIToXML`) — после `Runtime`, как у оригинала.
    if let Some(ai) = s.ais.get(&id) {
        n.children.retain(|c| c.name != "AI");
        n.child_or_add("Runtime");
        n.children.push(ai.save_xml());
    }
    // Менеджер странников (`WanderersManager`).
    if let Some(m) = s.wanderers.iter().find(|m| !e.name.is_empty() && m.name == e.name) {
        m.save_into(&mut n);
    }
    // Караван (`CaravanTeam::SaveToXML`, `SaveRuntimeValues`): ждёт ли игрока, охрана, обидчик.
    if let Some(t) = s.wander_teams.get(&id).filter(|t| t.kind == crate::wanderers::Kind::Caravan) {
        n.set("WaitingForPlayerToMoveout", t.waiting as i32);
        let guards = t.guards.iter().map(|g| g.to_string()).collect::<Vec<_>>().join(" ");
        n.child_or_add("Runtime").set("GuardTeamId", t.guard_team.unwrap_or(-1)).set("GuardVehicles", guards).set("CurAttackerId", t.attacker.unwrap_or(-1));
    }
    // Замершая команда (`Team::SaveRuntimeValues`: `Frozen`).
    if w.frozen_teams.contains(&id) {
        n.child_or_add("Runtime").set("Frozen", 1);
    }
    // Команда: путь (`Team::SaveRuntimeValues` — `Path`) и строй (`Formation`).
    if let Some(t) = s.teams.get(&id) {
        n.children.retain(|c| c.name != "Path" && c.name != "Formation");
        let points = t.formation.path.as_ref().or(t.path.as_ref().map(|p| &p.0));
        if let Some(points) = points {
            let text = points.iter().map(|p| format!("{:.3},{:.3}", p.x, p.y)).collect::<Vec<_>>().join(";");
            n.add(Element::new("Path")).set("Map", "GLOBAL").set("InSearching", 0).set("PathPoints", text);
        }
        let f = &t.formation;
        n.add(Element::new("Formation"))
            .set("Prototype", "caravanFormation")
            .set("DistBetweenVehicles", format!("{:.3}", f.dist))
            .set("Pos", fmt_vec(f.pos))
            .set("Direction", fmt_vec(f.dir))
            .set("LinearVelocity", format!("{:.3}", f.linear_velocity))
            .set("AngularVelocity", format!("{:.3}", f.angular_velocity))
            .set("NumPathPoint", f.point);
    }
    // Ход машины (`PhysicObj::SaveRuntimeValues`: скорости — только больше порога, квадрат 0,01; `Vehicle`:
    // `CurrentGear`, `EngineRPM` — всегда).
    let motion = s.motions.get(&id);
    let fast = |v: Vec3| v.length_squared() > 0.01;
    if let Some((m, _)) = motion {
        let rt = n.child_or_add("Runtime");
        if fast(m.lin) {
            rt.set("LinearVelocity", fmt_vec(m.lin));
        }
        if fast(m.ang) {
            rt.set("AngularVelocity", fmt_vec(m.ang));
        }
        if let Some(g) = m.gear {
            rt.set("CurrentGear", g);
        }
        if let Some(r) = m.rpm {
            rt.set("EngineRPM", format!("{r:.3}"));
        }
    }
    // Колёса (`Vehicle::SaveRuntimeValues` → `Wheels`): на месте ли каждое, у стоящего — узел `Wheel` (`SaveToXML`:
    // прототип, место, поворот, скорости в `Runtime`).
    let present = s.unit_parts.get(&id).filter(|u| !u.wheels.is_empty()).map(|u| u.wheels.clone()).or_else(|| motion.map(|(m, _)| m.wheels.iter().map(Option::is_some).collect()));
    if let Some(present) = present.filter(|p| !p.is_empty()) {
        let rt = n.child_or_add("Runtime");
        rt.children.retain(|c| c.name != "Wheels");
        let ws = rt.add(Element::new("Wheels"));
        for (i, &on) in present.iter().enumerate() {
            let info = ws.add(Element::new("WheelInfo"));
            info.set("Id", i).set("present", on as i32);
            let Some(((pos, rot, lin, ang), proto)) = motion.filter(|_| on).and_then(|(m, protos)| Some((m.wheels.get(i).copied().flatten()?, protos.get(i)))) else { continue };
            let wheel = info.add(Element::new("Wheel"));
            if let Some(p) = proto.filter(|p| !p.is_empty()) {
                wheel.set("Prototype", p);
            }
            wheel.set("Pos", fmt_vec(pos)).set("Rot", fmt_quat(rot));
            let wrt = wheel.add(Element::new("Runtime"));
            if fast(lin) {
                wrt.set("LinearVelocity", fmt_vec(lin));
            }
            if fast(ang) {
                wrt.set("AngularVelocity", fmt_vec(ang));
            }
            // Колесо — тело (`PhysicBody::SaveRuntimeValues`): действие гибели остова.
            if let Some(&(anim, effect)) = s.unit_parts.get(&id).and_then(|u| u.wheel_actions.get(i)) {
                if anim != 0 {
                    wrt.set("AnimAction", anim);
                }
                if effect != 0 {
                    wrt.set("EffectAction", effect);
                }
            }
        }
    }
    // Фары (`Vehicle::SaveRuntimeValues`: `Headlights`, только включённые).
    if s.headlights.contains(&id) {
        n.child_or_add("Runtime").set("Headlights", 1);
    }
    if let Some(life) = s.chest_life.get(&id) {
        n.child_or_add("Runtime").set("ChestLifeTime", format!("{life:.3}"));
    }
    // Остов (`Vehicle::SaveRuntimeValues`): сколько прошло с гибели, вид урона, сколько частей слетело.
    if let Some((since, damage, blown)) = s.unit_parts.get(&id).and_then(|u| u.wreck) {
        n.child_or_add("Runtime").set("TimeAfterDeath", format!("{since:.3}")).set("DeathDamage", damage).set("NumBlownParts", blown);
    }
    // Ломаемый объект (`BreakableObject::SaveRuntimeValues`): состояние, у сорванного — где он сейчас.
    if let Some(&(state, pose)) = s.breakables.get(&e.name.to_ascii_lowercase()).filter(|_| !e.name.is_empty()) {
        if let Some((pos, rot)) = pose {
            n.set("Pos", fmt_vec(pos)).set("Rot", format!("{:.3} {:.3} {:.3} {:.3}", rot.x, rot.y, rot.z, rot.w));
        }
        n.child_or_add("Runtime").set("State", state);
    }
    if let Some(ropes) = s.rope_links.get(&e.name.to_ascii_lowercase()).filter(|r| !r.is_empty() && !e.name.is_empty()) {
        let rt = n.child_or_add("Runtime");
        rt.set("ConnectedRopesNum", ropes.len());
        for (i, r) in ropes.iter().enumerate() {
            rt.set(&format!("ConnectedRope_{i}"), *r);
        }
    }
    // Ход зоны заражения (`InfectionZone::SaveRuntimeValues`).
    if let Some((_, (timeout, time, inside))) = s.zones.iter().find(|(n, _)| !e.name.is_empty() && n.eq_ignore_ascii_case(&e.name)) {
        n.child_or_add("Runtime").set("CurrentDropOutTimeOut", format!("{timeout:.3}")).set("DropOutTime", format!("{time:.3}")).set("HadPlayerInside", *inside as i32);
    }
    // Поручение города (`DynamicQuest*`).
    w.dynamic.save_node(id, &mut n);
    if e.class == "Town" {
        // Свойство `OpenGateToPlayer` пишется, только когда отличается от прототипа (открыто).
        n.attrs.retain(|(k, _)| k != "OpenGateToPlayer");
        if w.closed_gates.contains(&id) {
            n.set("OpenGateToPlayer", 0);
        }
        let coeffs = e.children.iter().find_map(|c| w.town_coeffs.get(c));
        let generated = w.dynamic.towns.get(&id).is_some_and(|t| t.generated);
        let rt = n.child_or_add("Runtime");
        let (gate_state, gate_time) = w.gates.get(&id).copied().unwrap_or((0, 0.0));
        rt.set("ShouldInitializeWorkshops", 0).set("QuestsGenerated", generated as i32).set("GateState", gate_state as i32).set("GateTime", format!("{gate_time:.3}"));
        for (res, k) in coeffs.into_iter().flatten() {
            rt.add(Element::new("ResourceCoeff")).set("Resource", res).set("Coeff", format!("{k:.3}"));
        }
    }
    // Спутник (`NPCMotionController::SaveRuntimeValues`) и машина под ним (`Vehicle`: `NpcMotionControllerId`, если есть).
    if let Some(c) = w.controllers.get(&id) {
        c.save(n.child_or_add("Runtime"));
    }
    if let Some(&(load, state, attack, exploded, cur, action, ms)) = s.arms.get(&id) {
        let rt = n.child_or_add("Runtime");
        if action != 0 {
            rt.set("AnimAction", action);
        }
        rt.set("CurAnimTime", ms);
        rt.set("LoadId", load).set("AttackState", state).set("CurAttackAction", attack).set("NumExplodedLoads", exploded).set("CurLoadExploded", cur as i32);
    }
    if let Some(&(mode, health)) = s.arm_loads.get(&id) {
        n.set("Rot", fmt_quat(e.rot));
        n.child_or_add("Runtime").set("CollisionMode", mode).set("Health", format!("{health:.3}"));
    }
    if e.class == "StaticAutoGun" {
        if let Some((health, _)) = e.health {
            n.child_or_add("Runtime").set("Health", format!("{health:.3}"));
            if !e.alive {
                let flags = n.attr("Flags").and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0);
                n.set("Flags", flags | 8);
            }
        }
    }
    // Босс (`Boss03::SaveRuntimeValues`): здоровье, скорости, стадии, таймеры, куда летит, путь облёта.
    if let Some(b) = s.bosses.get(&id) {
        let x = &b.boss;
        let rt = n.child_or_add("Runtime");
        rt.set("Health", format!("{:.3}", x.health))
            .set("CurLinearVelocity", fmt_vec(x.lin_vel))
            .set("CurRelAngularVelocity", fmt_vec(x.rel_ang_vel))
            .set("LiveStatus", x.live as i32)
            .set("DroneSpawningStatus", x.drone as i32)
            .set("DronePlacingTimeout", format!("{:.3}", x.drone_timeout))
            .set("ShootingTimeout", format!("{:.3}", x.shooting_timeout))
            .set("PathTrackingStatus", x.path as i32)
            .set("DesiredDestination", fmt_vec(x.destination))
            .set("DesiredDirection", fmt_vec(x.direction))
            .set("CurrentFlyTime", format!("{:.3}", x.fly_time))
            .set("KeyPartsMaxDurability", format!("{:.3}", x.key_max));
        rt.children.retain(|c| c.name != "CurrentFlyPath");
        if let Some(p) = &x.fly_path {
            p.save_xml(rt.add(Element::new("CurrentFlyPath")));
        }
    }
    // Платформа-босс: ход и части; погибшая — с признаком гибели во `Flags` (`_SetDeadStatus`: бит 8), она остаётся в
    // мире в позе гибели.
    if let Some((dead, nodes)) = s.boss_nodes.get(&id) {
        for c in nodes {
            if c.name == "Runtime" {
                let rt = n.child_or_add("Runtime");
                for (k, v) in &c.attrs {
                    rt.set(k, v);
                }
            } else {
                n.children.retain(|x| x.name != c.name);
                n.children.push(c.clone());
            }
        }
        if *dead {
            let f = n.attr("Flags").and_then(|f| f.trim().parse::<u32>().ok()).unwrap_or(0) | 8;
            n.set("Flags", f);
        }
    }
    if matches!(e.kind, Kind::Vehicle(_)) && !s.bosses.contains_key(&id) && !s.boss_nodes.contains_key(&id) {
        let rt = n.child_or_add("Runtime");
        if let Some(c) = w.controller_of(id) {
            rt.set("NpcMotionControllerId", c);
        }
        rt.set("ImmortalMode", w.immortal.contains(&id) as i32);
    }
    // Дети: части машины — в `Parts`, остальное — объектами.
    let parts: Vec<i32> = e.children.iter().copied().filter(|&c| w.get(c).is_some_and(|x| x.alive && x.slot.is_some())).collect();
    for &c in e.children.iter().filter(|c| !parts.contains(c)) {
        // Содержимое ящика — его дети-объекты (`Chest::AddChild` при загрузке кладёт их на склад).
        let chest_item = e.kind == Kind::Chest;
        // Люди бара (`Npc`) в оригинале бессмертны и пишутся всегда: погибнуть они могут только из-за
        // своей ошибки движка, и пропажа из сейва ломает скрипты, которые их ищут (#61).
        if w.get(c).is_some_and(|x| stays_in_scene(w, x) && (x.holder.is_none() || (chest_item && x.holder == Some(id)))) && !removed(w, c, s) {
            let mut child = object_node(w, c, s);
            // Прицеп (`Vehicle::SaveToXML`): объект в узле `Trailer`.
            if w.trailers.get(&id) == Some(&c) {
                child.name = "Trailer".into();
            }
            n.add(child);
        }
    }
    // Части босса (`ComplexPhysicObj::SaveToXML`, `Boss03Part::SaveRuntimeValues`): слетевшая — `present="0"`, у
    // уцелевшей — прочность и бьётся ли она.
    if let Some(b) = s.bosses.get(&id) {
        n.children.retain(|c| c.name != "Parts");
        let ps = n.add(Element::new("Parts"));
        for (slot, proto, present, durability) in &b.parts {
            let pn = ps.add(Element::new(slot));
            pn.set("present", *present as i32);
            if *present {
                pn.set("Belong", e.belong).set("Prototype", proto).set("Durability", format!("{durability:.3}"));
                pn.add(Element::new("Runtime")).set("IsDamageable", b.boss.is_damageable(slot) as i32);
            }
        }
    } else if matches!(e.kind, Kind::Vehicle(_)) && !s.boss_nodes.contains_key(&id) {
        let ps = n.add(Element::new("Parts"));
        // Машина ИИ: гнёзда частей из боя, здоровье — у шасси.
        if let (true, Some(u)) = (parts.is_empty(), s.unit_parts.get(&id)) {
            let health = u.health.max(0.0);
            for slot in &u.absent {
                ps.add(Element::new(slot)).set("present", 0);
            }
            for (slot, proto) in &u.parts {
                let pn = ps.add(Element::new(slot));
                pn.set("present", 1).set("Belong", e.belong).set("Prototype", proto);
                // Прочность — как свойства объекта (`write_props`): отличная от прототипа (урон, `SetProperty` скрипта).
                if let Some(&(cur, max)) = u.durability.get(&slot.to_ascii_uppercase()) {
                    let def = s.game.prototype_f32(proto, "Durability").unwrap_or(0.0);
                    if (cur - max).abs() > 0.001 || (max - def).abs() > 0.001 {
                        pn.set("Durability", format!("{cur:.3}"));
                    }
                    if (max - def).abs() > 0.001 {
                        pn.set("MaxDurability", format!("{max:.3}"));
                    }
                }
                if slot.eq_ignore_ascii_case("CABIN") {
                    cabin_speeds(w, id, pn);
                }
                let rt = pn.add(Element::new("Runtime"));
                if let Some(g) = w.gun_runtime.get(&(id, slot.clone())) {
                    rt.set("ShellsInCurrentCharge", g.charge).set("ShellsInPool", g.pool)
                        .set("ChargeState", g.state).set("CurrentReChargingTime", format!("{:.3}", g.elapsed));
                }
                if slot.eq_ignore_ascii_case("CHASSIS") {
                    rt.set("Health", format!("{health:.3}"));
                }
                write_anim(s, id, slot, rt);
            }
        }
        for &p in &parts {
            let part = &w.entities[p as usize];
            let mut pn = object_node(w, p, s);
            pn.name = part.slot.clone().unwrap_or_default();
            pn.attrs.insert(0, ("present".into(), "1".into()));
            // `MaxSpeed`/`MaxTorque` кабины здесь не штампуются: это свойства части-объекта, их пишет `object_node`
            // из `props` (как игра); канал `speeds` у машин игрока — только скриптовый (№65).
            // Ход части: здоровье и бак шасси, патроны орудия, анимация.
            let rt = pn.child_or_add("Runtime");
            write_anim(s, id, part.slot.as_deref().unwrap_or(""), rt);
            if part.class == "Chassis" {
                if let Some((h, _)) = e.health {
                    rt.set("Health", format!("{h:.3}"));
                }
                if let Some((f, _)) = w.fuel.get(&id) {
                    rt.set("Fuel", format!("{f:.3}"));
                }
            }
            if let Some((pool, charge)) = w.props.get(&p).and_then(|pr| pr.shells) {
                rt.set("ShellsInCurrentCharge", charge).set("ShellsInPool", pool);
            }
            // `Gun::SaveRuntimeValues`: `ChargeState` (1 — `csInCharging`) и `CurrentReChargingTime`.
            if let Some((state, t)) = w.props.get(&p).and_then(|pr| pr.gun_state.or_else(|| pr.charging.map(|t| (1, t)))) {
                rt.set("ChargeState", state).set("CurrentReChargingTime", format!("{t:.3}"));
            }
            compound_parts(w, p, &mut pn);
            ps.children.push(pn);
        }
    }
    if let Some(r) = w.repos.get(&id).filter(|_| matches!(e.kind, Kind::Vehicle(_))) {
        let items = repo_items(w, r, s);
        n.add(Element::new("Repository")).children = items;
    }
    if w.distractable.contains(&id) {
        n.child_or_add("Runtime").set("CanBeDistractedFromMoving", 1);
    }
    // Внешний путь (`Vehicle::SaveRuntimeValues`: `IsMovingAlongExternalPath`, `PathNum`, `PathIndex`, `<Path>` из
    // `Path::SaveToXML`): после загрузки машина едет дальше, а не встаёт.
    if let Some((points, next, index)) = s.ext_paths.get(&id) {
        let rt = n.child_or_add("Runtime");
        rt.set("IsMovingAlongExternalPath", 1).set("PathNum", next).set("PathIndex", index);
        rt.children.retain(|c| c.name != "Path");
        let text = points.iter().map(|p| format!("{:.3},{:.3}", p.x, p.y)).collect::<Vec<_>>().join(";");
        rt.add(Element::new("Path")).set("Map", "GLOBAL").set("InSearching", 0).set("PathPoints", text);
    }
    // Крейсерская скорость (`Vehicle::SaveRuntimeValues`: `CruisingSpeed`).
    if let Some(&(_, cruising, _)) = w.speed_now.get(&id).filter(|_| matches!(e.kind, Kind::Vehicle(_)) && !s.bosses.contains_key(&id)) {
        n.child_or_add("Runtime").set("CruisingSpeed", format!("{cruising:.3}"));
    }
    if let Some(mass) = w.body_masses.get(&id) { n.set("Mass", format!("{mass:.3}")); }
    if crate::script::is_kind_of(&e.class, "SimplePhysicObj") {
        let rt = n.child_or_add("Runtime");
        for (name, values) in [("LinearVelocity", &w.velocities), ("AngularVelocity", &w.angular_velocities)] {
            if let Some(v) = values.get(&id).filter(|v| v.length_squared() > 0.01) {
                rt.set(name, format!("{:.6} {:.6} {:.6}", v.x, v.y, v.z));
            } else { rt.attrs.retain(|(n, _)| n != name); }
        }
    }
    n.child_or_add("Runtime");
    n
}

/// Скорость и момент, заданные кабине скриптом (свойства `MaxSpeed`, `MaxTorque` кабины).
/// Половинки составного орудия (`CompoundVehiclePart::SaveToXML`): сейв игры полный (`SAVE_FULL`), и половинка без своего
/// узла при загрузке не заводится — без них игра загрузила бы пустую установку. Половинок в реестре нет (бой держит их
/// частями машины), поэтому номеров у них нет; прочность — поровну от установки (`SetDurability`), патроны — её же.
fn compound_parts(w: &World, part: i32, node: &mut Element) {
    let e = &w.entities[part as usize];
    let halves = w.items.compound_parts(&e.prototype);
    if halves.is_empty() {
        return;
    }
    let n = halves.len() as f32;
    let (now, max) = e.health.unwrap_or((0.0, 0.0));
    // Группировка — машины (`CompoundVehiclePart::SetBelong` раздаёт её половинкам).
    let belong = e.parent.and_then(|v| w.get(v)).map_or(e.belong, |v| v.belong);
    let rt = node.child("Runtime").cloned();
    let ps = node.add(Element::new("Parts"));
    for (i, (name, proto)) in halves.iter().enumerate() {
        let hn = ps.add(Element::new(name));
        hn.set("present", "yes").set("Belong", belong).set("Prototype", proto);
        if max > 0.0 {
            hn.set("Durability", format!("{:.3}", now / n)).set("MaxDurability", format!("{:.3}", max / n));
        }
        hn.set("CompoundVehiclePartIndex", i);
        if let Some(rt) = &rt {
            let mut r = Element::new("Runtime");
            r.attrs = rt.attrs.iter().filter(|(k, _)| matches!(k.as_str(), "ShellsInCurrentCharge" | "ShellsInPool" | "ChargeState" | "CurrentReChargingTime")).cloned().collect();
            if !r.attrs.is_empty() {
                hn.children.push(r);
            }
        }
    }
}

fn cabin_speeds(w: &World, vehicle: i32, node: &mut Element) {
    if let Some(sp) = w.speeds.get(&vehicle) {
        if let Some(v) = sp.cabin_speed {
            node.set("MaxSpeed", format!("{v:.3}"));
        }
        if let Some(v) = sp.cabin_torque {
            node.set("MaxTorque", format!("{v:.3}"));
        }
    }
}

/// Предметы склада (`GeomRepository::SaveToXML`): `Item` с клеткой (`PosX`, `PosY`) и узлом объекта.
fn repo_items(w: &World, r: &crate::repository::Repository, s: &Snapshot) -> Vec<Element> {
    let mut out = Vec::new();
    for it in &r.items {
        if w.get(it.obj).is_none() {
            continue;
        }
        let mut item = object_node(w, it.obj, s);
        item.name = "Item".into();
        let at = vec![("PosX".to_string(), it.origin.0.to_string()), ("PosY".to_string(), it.origin.1.to_string())];
        item.attrs.splice(0..0, at);
        out.push(item);
    }
    out
}

/// Свойства, отличные от прототипа (`GetPropertySaveStatus` / `GetPropertyDefaultById`), прочность части
/// и наложенные аффиксы (`AffixesWasApplied`, `Prefix`, `Suffix`).
pub fn write_props(w: &World, id: i32, n: &mut Element) {
    let e = &w.entities[id as usize];
    if let (Some((cur, max)), Some((def, _))) = (e.health, crate::affix::default(w, &e.prototype, crate::affix::DURABILITY)) {
        if !matches!(e.kind, Kind::Vehicle(_)) {
            if (cur - max).abs() > 0.001 || (max - def).abs() > 0.001 {
                n.set("Durability", format!("{cur:.3}"));
            } else {
                n.attrs.retain(|(k, _)| !k.eq_ignore_ascii_case("Durability"));
            }
            if (max - def).abs() > 0.001 {
                n.set("MaxDurability", format!("{max:.3}"));
            } else {
                n.attrs.retain(|(k, _)| !k.eq_ignore_ascii_case("MaxDurability"));
            }
        }
    }
    let Some(p) = w.props.get(&id) else { return };
    for (&pid, &v) in &p.values {
        let name = crate::affix::property_name(pid);
        if name.is_empty() {
            continue;
        }
        if let Some((def, _)) = crate::affix::default(w, &e.prototype, pid) {
            // Узел из предыдущего сейва может хранить значение до снятия гаджета.
            if (v - def).abs() > 0.0001 {
                n.set(name, format!("{v:.3}"));
            } else {
                n.attrs.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
            }
        }
    }
    if p.applied {
        n.set("AffixesWasApplied", 1);
    }
    for (list, tag) in [(&p.prefixes, "Prefix"), (&p.suffixes, "Suffix")] {
        for &a in list.iter() {
            let Some(affix) = w.affixes.affixes.get(a) else { continue };
            let group = &w.affixes.groups[affix.group];
            n.add(Element::new(tag)).set("name", &affix.name).set("targetResource", &group.resource);
        }
    }
}

/// Сцена мира (`DynamicScene::SaveSceneToXml`): отношения, корневые объекты, `LastId`.
/// Сцена покидаемой карты (`CServer::SaveVisitedMap`, `SAVE_LEVEL`); `last_id` — сколько номеров выдано на всех
/// картах. Ход объектов (`Runtime`) оригинал пишет только в полный сейв (`Obj::SaveToXML`), поэтому вернувшийся
/// игрок застаёт машины и турели целыми и с полным баком, сорванные ломаемые объекты — неподвижными там, где
/// они лежали, города — заново разложившими товар и поручения, зоны и странников — с начала хода. Что пишется
/// вне `Runtime`, остаётся: места, части (слетевшие так и нет), свойства, триггеры, ИИ и путь команд, склады.
/// Остов остаётся остовом (признак гибели — во `Flags`), его часы идут с нуля.
pub fn visited_scene(s: &Snapshot, last_id: usize) -> Element {
    fn strip(e: &mut Element) {
        let dead = e.name == "Object" && e.child("Runtime").is_some_and(|r| r.attr("TimeAfterDeath").is_some());
        e.children.retain(|c| c.name != "Runtime");
        if dead {
            e.add(Element::new("Runtime")).set("TimeAfterDeath", "0.000").set("DeathDamage", 0).set("NumBlownParts", 0);
        }
        for c in &mut e.children {
            strip(c);
        }
    }
    let mut d = scene_node(s.world, s, last_id);
    strip(&mut d);
    d
}

/// Сколько номеров объектов выдано к записи сцены (`LastId`).
pub fn last_id_of(scene: &Element) -> usize {
    scene.attr("LastId").and_then(|v| v.trim().parse().ok()).unwrap_or(0)
}

fn scene_node(w: &World, s: &Snapshot, last_id: usize) -> Element {
    let mut d = Element::new("DynamicScene");
    d.set("PhysicTimeAccumulator", "0.000");
    d.children.push(w.relations.borrow().save_xml());
    // Имена целей поручений «уничтожить» (`DynamicQuestDestroy::SaveNamesForTargetsToXml`): читались, но не писались.
    d.add(Element::new("TargetNamesForDestroy")).set("Names", w.dynamic.names.join(" "));
    // Поручения гостей (№220) — не хоста: в его сейв не идут.
    for e in w.entities.iter().filter(|e| stays_in_scene(w, e) && e.parent.is_none() && e.holder.is_none() && !w.remote.contains(&e.id) && !w.dynamic.is_foreign(e.id)) {
        // Прилавки — внутри зданий.
        if e.prototype.is_empty() && e.class == "GeomRepository" {
            continue;
        }
        if e.name.is_empty() && e.prototype.is_empty() && !matches!(e.kind, Kind::Trigger(_)) {
            continue;
        }
        if removed(w, e.id, s) {
            continue;
        }
        d.children.push(object_node(w, e.id, s));
    }
    // Следы машин текущей карты — объекты `someRecollection` (`VehicleRecollection::SaveRuntimeValues`) с
    // номерами после выданных.
    let mut last = last_id;
    if std::ptr::eq(w, s.world) {
        for (vehicle, belong, items) in &s.recollections {
            let o = d.add(Element::new("Object"));
            o.set("ObjectId", last).set("Belong", belong).set("Prototype", "someRecollection");
            last += 1;
            let rt = o.add(Element::new("Runtime"));
            rt.set("VehicleId", vehicle);
            let list = rt.add(Element::new("Items"));
            for (age, pos) in items {
                list.add(Element::new("Item")).set("Position", fmt_vec(*pos)).set("Time", format!("{:.3}", s.time_diff - age));
            }
        }
        // Обломки машин (`vehicleSplinter`: корневые объекты, `ObjContainer::SaveToXml`), №338.
        for debris in &s.debris {
            let mut o = debris.node();
            o.set("ObjectId", last);
            last += 1;
            d.children.push(o);
        }
    }
    d.set("LastId", last);
    d
}

/// Интерфейс (`GUI_Save`): то, что в нём держит движок.
/// Условные выезды городов (`TownDlg::GameDataSave`): город и карта.
pub fn town_dlg_node(closing: &[(String, String)]) -> Element {
    let mut td = Element::new("TownDlg");
    for (town, level) in closing {
        td.add(Element::new("ConditionalClosingInfo")).set("TownName", town).set("LevelName", level);
    }
    td
}

fn gui_node(s: &Snapshot) -> Element {
    let mut g = Element::new("GUI");
    g.set("isHidden", 0);
    let l = s.levels;
    let li = g.add(Element::new("LevelInfoManager"));
    let vis = li.add(Element::new("VisibilityMaps"));
    for (level, v) in &l.vis {
        let lv = vis.add(Element::new("Level"));
        let grid: Vec<&str> = v.grid.iter().map(|&b| if b { "1" } else { "0" }).collect();
        lv.set("LevelName", level).set("GridSize", format!("{:.3} {:.3}", v.grid_size as f32, v.grid_size as f32)).set("Grid", grid.join(" "));
    }
    li.set("KnownLevels", l.known.iter().cloned().collect::<Vec<_>>().join(" "));
    li.set("VisitedLevels", l.visited.iter().cloned().collect::<Vec<_>>().join(" "));
    let lo = li.add(Element::new("LevelObjects"));
    for (level, objects) in &l.objects {
        let lv = lo.add(Element::new("Level"));
        lv.set("LevelName", level);
        if objects.is_empty() {
            continue;
        }
        let os = lv.add(Element::new("Objects"));
        for o in objects.values() {
            let on = os.add(Element::new("Object"));
            on.set("Name", &o.name).set("FullName", &o.full_name).set("PrototypeName", &o.prototype).set("Position", fmt_vec(o.pos)).set("LevelName", &o.level).set("Belong", o.belong);
            if o.is_town() {
                if !o.prices.is_empty() {
                    let sp = on.add(Element::new("SavePrices"));
                    for (pid, (_, buy, sell)) in &o.prices {
                        sp.add(Element::new("Price")).set("PrototypeId", pid).set("Value", format!("{:.3} {:.3}", *buy as f32, *sell as f32));
                    }
                }
                on.set("IsRuined", o.ruined as i32).set("IsPricesPersistant", o.prices_persistent as i32);
            } else if o.is_location() {
                on.set("PassageAddress", &o.passage).set("IsActive", o.active as i32);
            }
        }
    }
    let j = s.journal;
    // Группы оружия (`WeaponGroupManager::SaveToXml`): после сведений о картах.
    g.children.push(s.world.weapon_groups.save_xml());
    // Гость сети: свои личные отклонения отношений (#115; у оригинала узла нет).
    if !s.world.net_relations.is_empty() {
        g.children.push(crate::world::net_relations_node(&s.world.net_relations));
    }
    let np = g.add(Element::new("NavPointManager"));
    for p in j.points.values() {
        np.add(Element::new("NavPoint")).set("NavPointType", p.kind.name()).set("ObjectType", "OT_POINT").set("ObjectId", p.quest.unwrap_or(-1)).set("LevelName", &p.level).set("Coordinate", fmt_vec(p.point));
    }
    let (qi, h, b) = journal_nodes(j);
    g.children.push(qi);
    // Условные выезды городов (`TownDlg::GameDataSave`): после описаний квестов, как у оригинала.
    g.children.push(town_dlg_node(s.conditional_closing));
    // Запомненные города карты (`SaveSellList::GameDataSave`): карта и имя по порядку кнопок.
    let ssl = g.add(Element::new("SaveSellList"));
    for (level, name) in &l.saved {
        ssl.add(Element::new("SaveButton")).set("LevelName", level).set("ObjName", name);
    }
    g.children.push(h);
    g.children.push(b);
    g.children.push(j.enc.save_xml(&j.clans));
    let (radius, allow) = s.radar;
    g.add(Element::new("Radar"))
        .set("ScanRadius", format!("{radius:.3}"))
        .set("NavPointsAllowed", allow[0] as i32)
        .set("VehiclesAllowed", allow[1] as i32)
        .set("TurretsAllowed", allow[2] as i32)
        .set("DistancesAllowed", allow[3] as i32);
    g.add(Element::new("Journal")).set("CurTab", 0);
    // `MainGameInterfaceWnd::GameDataSave`: выбор босса живёт в интерфейсе, отдельно от его Runtime.
    g.add(Element::new("MainGameInterface")).set("bossId", s.boss_indicator);
    g
}

/// Записать сейв в папку `dir` (`SavesManager::SaveGame`): `saveinfo.xml`, `currentmap.xml`, посещённые карты
/// и снимок (RGBA, ширина и высота), если он есть.
pub fn write(s: &Snapshot, dir: &Path, name: &str, screenshot: Option<(&[u8], u32, u32)>) -> anyhow::Result<()> {
    let maps = dir.join("maps");
    std::fs::create_dir_all(&maps)?;
    // Посещённые карты прошлого раза в этой папке больше не нужны.
    for e in std::fs::read_dir(&maps).into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xml")) {
            let _ = std::fs::remove_file(p);
        }
    }
    let last_id = s.visited.iter().map(|(_, v)| last_id_of(v)).chain([s.world.entities.len()]).max().unwrap_or(0);
    let mut info = Element::new("SaveInfo");
    info.set("Name", name).set("LevelName", s.map);
    info.children.push(time_node("GameTime", s.world.time.ms, s.world.time.ms0));
    xml::save(&info, &dir.join("saveinfo.xml"))?;

    let mut g = Element::new("General");
    g.set("MapName", s.map);
    g.children.push(gui_node(s));
    g.children.push(scene_node(s.world, s, last_id));
    g.children.push(quests_node(&s.quests));
    let app = g.add(Element::new("Application"));
    app.set("CurGameMode", 0).set("Paused", 0);
    // Рыск оригинала растёт против часовой (у движка — по часовой, 0 — на север): знак обратный.
    let (pos, yaw, pitch) = s.camera;
    let yaw = -yaw;
    app.add(Element::new("Camera")).set("WorldOrigin", fmt_vec(pos)).set("RotYaw", format!("{yaw:.3}")).set("RotPitch", format!("{pitch:.3}")).set("RotRoll", "0.000").set("FovX", "160.000").set("FovY", "90.000");
    app.add(Element::new("Cinematic"));
    app.add(Element::new("Player")).set("CameraMode", 2).set("DesiredDistance", format!("{:.3}", s.desired_distance));
    g.children.push(time_node("GameTime", s.world.time.ms, s.world.time.ms0));
    if let Some((w, dt)) = &s.weather {
        let node = g.add(Element::new("WeatherState")).set("WeatherName", w).set("DayTime", dt);
        // Лужи (№319, решение пользователя 19.11.2026): свой атрибут — оригинал читает узел по именам
        // (`LoadWeatherStateFromXMLNode`: только `WeatherName`, `DayTime`) и его не заметит.
        if let Some(wet) = s.wetness {
            node.set("ExmWetness", format!("{wet:.3}"));
        }
    }
    s.world.stats.save_xml(g.add(Element::new("Statistics")));
    xml::save(&g, &maps.join("currentmap.xml"))?;

    for (map, v) in &s.visited {
        let mut v = (*v).clone();
        v.set("MapName", map);
        xml::save(&v, &maps.join(format!("{map}.xml")))?;
    }
    if let Some((rgba, width, height)) = screenshot {
        image::save_buffer_with_format(dir.join("screenshot.tga"), rgba, width, height, image::ColorType::Rgba8, image::ImageFormat::Tga)?;
        crate::render::ui::forget_file_texture(&dir.join("screenshot.tga"));
    }
    Ok(())
}

/// Сейв, разобранный для загрузки (`LoadSavedGame`).
pub struct Loaded {
    pub map: String,
    pub scene: Element,
    pub gui: Option<Element>,
    pub quests: Option<Element>,
    pub time: (i64, i64),
    pub weather: Option<(String, usize)>,
    /// Мокрость земли (`ExmWetness`, №319); нет — сейв оригинала или до луж: по погоде сейва.
    pub wetness: Option<f32>,
    /// Посещённые карты (`<карта>.xml`): имя и сцена.
    pub visited: Vec<(String, Element)>,
    /// Камера (`Application/Camera`): рыск и тангаж движка, радианы.
    pub camera: Option<(f32, f32)>,
    /// Дальность камеры следования (`Application/Player`, `DesiredDistance`).
    pub desired_distance: Option<f32>,
    /// Статистика (`<Statistics>`).
    pub stats: crate::stats::Statistics,
}

/// Прочитать сейв из папки (`<папка>/maps/currentmap.xml`).
pub fn read(dir: &Path) -> anyhow::Result<Loaded> {
    let dir = &dir.join("maps");
    let doc = xml::load(&dir.join("currentmap.xml"))?;
    let g = if doc.name.eq_ignore_ascii_case("General") { doc } else { doc.child("General").cloned().ok_or_else(|| anyhow::anyhow!("в сейве нет General"))? };
    let map = g.attr("MapName").unwrap_or("").to_string();
    anyhow::ensure!(!map.is_empty(), "в сейве нет MapName");
    let scene = g.child("DynamicScene").cloned().ok_or_else(|| anyhow::anyhow!("в сейве нет DynamicScene"))?;
    let num = |e: Option<&Element>, a: &str| e.and_then(|e| e.attr(a)).and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(0);
    let gt = g.child("GameTime");
    let weather = g.child("WeatherState").map(|w| (w.attr("WeatherName").unwrap_or("").to_string(), num(Some(w), "DayTime") as usize));
    let wetness = g.child("WeatherState").and_then(|w| w.attr_f32("ExmWetness")).filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 1.0));
    let mut visited = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xml")) || ["currentmap", "saveinfo"].contains(&stem.to_ascii_lowercase().as_str()) {
            continue;
        }
        if let Ok(v) = xml::load(&p) {
            let scene = if v.name.eq_ignore_ascii_case("DynamicScene") { v } else { v.child("DynamicScene").cloned().unwrap_or(v) };
            visited.push((stem, scene));
        }
    }
    let camera = g.child("Application").and_then(|a| a.child("Camera")).and_then(|c| Some((-c.attr_f32("RotYaw")?, c.attr_f32("RotPitch").unwrap_or(0.0))));
    let desired_distance = g.child("Application").and_then(|a| a.child("Player")).and_then(|p| p.attr_f32("DesiredDistance"));
    Ok(Loaded { map, scene, gui: g.child("GUI").cloned(), quests: g.child("QuestManager").cloned(), time: (num(gt, "Seconds"), num(gt, "Seconds0")), weather, wetness, visited, camera, desired_distance, stats: g.child("Statistics").map(crate::stats::Statistics::load_xml).unwrap_or_default() })
}

#[cfg(test)]
mod tests {
    #[test]
    fn trigger_value_types_roundtrip() {
        let state = super::TriggerState { vars: vec![
            ("vector".into(), super::Var::Vector(glam::Vec3::new(1.0, 2.0, 3.0))),
            ("quaternion".into(), super::Var::Quaternion(glam::Quat::from_xyzw(0.0, 0.0, 0.0, 1.0))),
            ("ids".into(), super::Var::IdList(vec![0, -1, 123])),
        ], ..Default::default() };
        let mut node = crate::formats::xml::Element::new("Object");
        super::write_trigger(&state, &mut node);
        assert_eq!(super::trigger_state(&node).vars, state.vars);
    }

    use super::*;

    /// Сейв оригинала, если он есть у профиля игры: читается, карта и сцена на месте.
    #[test]
    fn reads_original_save() {
        let game = Game::open(Game::locate(None).expect("папка игры")).expect("игра");
        let Some(profile) = crate::settings::current_profile(&game) else { return };
        let Some(si) = list(&game, &game.root, &profile, false).into_iter().find(|s| !s.folder.starts_with("quick_") && !s.folder.starts_with("auto_")) else { return };
        let l = read(&si.dir).expect("сейв");
        assert_eq!(l.map, si.level);
        assert!(l.scene.children_named("Object").count() > 100);
        assert!(l.quests.as_ref().is_some_and(|q| q.children_named("quest").count() > 10));
        assert!(l.desired_distance.is_some_and(|d| d > 0.0), "дальность камеры (`DesiredDistance`)");
    }
}
