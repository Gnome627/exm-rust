//! Динамические квесты по `server/dynamicquestmanager.cpp` и `server/objects/dynamicquest*.cpp`:
//! поручения, которые город раздаёт через бармена. Пять видов: уничтожить названную машину банды
//! (`Destroy`), доехать до другого города (`Reach`), проводить караван (`Convoy`), помириться с
//! группировкой (`Peace`) и сезон охоты на врагов (`Hunt`).
//!
//! Город (`Town::_GenerateDynamicQuest` из `Town::Update`) делает поручение, когда своих
//! незавершённых у него нет (`m_QuestsGenerated`): с вероятностью
//! `ProbabilityToGenerateDynamicQuestInTown` до трёх попыток случайного вида. Квест — объект
//! реестра (`dynamicQuest<Вид>`), у него наниматель, цель, награда и состояние: не взят, идёт,
//! выполнен, провален, забыт. Состояние меняется только в одну сторону (`_SetStatus`); после
//! каждой смены город нанимателя смотрит, не пора ли дать новое поручение, а интерфейс — журнал,
//! метки, таймер охоты (`66547`, здесь — `Manager::changed`).
//!
//! Награда считается по силе (`GetSchwarz`): машины-цели, машины игрока на километр пути или
//! самого игрока; меньше `MinReward` прототипа не бывает. Мир (бой) пишет силы машин в
//! `World::schwarz`, караван ставит в мир `Drive` по просьбе `Manager::caravans`.

use crate::formats::xml;
use crate::game::Game;
use crate::script::{Message, MsgParam, Shared};
use crate::world::{Entity, Kind, World};
use glam::Vec3;
use std::collections::{BTreeMap, HashMap};

/// Вид динамического квеста (`DynamicQuestManager::QuestType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Type {
    Destroy = 0,
    Reach = 1,
    Convoy = 2,
    Peace = 3,
    Hunt = 4,
}

impl Type {
    pub const ALL: [Type; 5] = [Type::Destroy, Type::Reach, Type::Convoy, Type::Peace, Type::Hunt];

    /// Суффикс прототипа (`dynamicQuest<…>`), реплик (`DQuestType2Str`) и описаний.
    pub fn suffix(self) -> &'static str {
        match self {
            Type::Destroy => "Destroy",
            Type::Reach => "Reach",
            Type::Convoy => "Convoy",
            Type::Peace => "Peace",
            Type::Hunt => "Hunt",
        }
    }
}

/// Состояние квеста (`DynamicQuest::QuestStatus`): дальше «идёт» назад пути нет.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    NotTaken,
    Processing,
    Complete,
    Failed,
    Forgotten,
}

impl Status {
    /// Число свойства `status` сейва (и зеркала сети).
    pub fn from_i32(v: i32) -> Status {
        match v {
            1 => Status::Processing,
            2 => Status::Complete,
            3 => Status::Failed,
            4 => Status::Forgotten,
            _ => Status::NotTaken,
        }
    }
}

/// Числа прототипа квеста (`DynamicQuest*PrototypeInfo`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Proto {
    pub min_reward: i32,
    /// `TargetSchwarzPart` (уничтожение), `PlayerSchwarzPart` (доставка, караван, охота),
    /// `PlayerMoneyPart` (мир).
    pub part: f32,
    /// Караван: дальше `CriticalDistFromPlayer` дольше `CriticalTime` секунд — квест забыт.
    pub critical_dist: f32,
    pub critical_time: f32,
    /// Охота: длина сезона, с (`HuntSeasonLength`).
    pub season: f32,
}

/// Динамический квест (`DynamicQuest` и наследники).
#[derive(Clone, Debug)]
pub struct Quest {
    pub id: i32,
    pub kind: Type,
    pub status: Status,
    /// Наниматель — город; цель — машина, город, локация, игрок; у мира — группировка.
    pub hirer: i32,
    pub target: i32,
    pub hirer_name: String,
    pub target_name: String,
    pub reward: i32,
    /// Когда взят (`m_takeGameTime`, мс игрового времени).
    pub take_time: i64,
    /// Сказать игроку о деньгах при выполнении (`m_bShowMessageForAddMoney`) и каким сообщением
    /// отметить выполнение (`m_fadingMsgIdOnComplete`).
    show_money: bool,
    complete_msg: &'static str,
    /// Уничтожение: квест ждёт гибели цели (подписка на `GE_OBJECT_DIE`).
    watching: bool,
    /// Доставка: машина игрока уже в локации въезда цели.
    inside: bool,
    /// Караван: команда, локация, куда ей надо, сколько игрок уже далеко от неё; были ли у команды
    /// машины (опустевшая команда исчезает — `GE_OBJECT_DIE`); какие её машины уже в локации.
    pub caravan: i32,
    pub location: i32,
    too_far: f32,
    had_vehicles: bool,
    /// Кто взял квест (объект игрока): деньги и награда — ему. `None` — не взят или загружен из сейва (тогда — хост); не сохраняется.
    pub taker: Option<i32>,
    arrived: Vec<i32>,
    /// Охота: убитые враги и сколько сезона прошло (`-1` — не начат).
    pub frags: i32,
    pub time_passed: f32,
    /// Сеть, у хоста (№220): чьё поручение — гостя с таким NetId; `None` — своё. Чужое хост ведёт (цель, караван,
    /// сроки, мир), а деньги, сообщения и журнал — у владельца по зеркалу (`apply_mirror`).
    pub owner: Option<String>,
    /// Чужое: каким сообщением хост отметил бы провал — владельцу (`fm_convoy_failed` и т. п.).
    pub fail_msg: Option<&'static str>,
}

impl Quest {
    /// Параметры строк квеста (`FormatStringForDynamicQuest`): `%1` наниматель, `%2` цель,
    /// `%3` награда.
    pub fn params(&self) -> Vec<MsgParam> {
        vec![MsgParam::Str(self.hirer_name.clone()), MsgParam::Str(self.target_name.clone()), MsgParam::Num(self.reward as i64)]
    }

    /// Охота: сколько сезона осталось (`GetTimeBeforeHuntEnd`).
    pub fn time_before_hunt_end(&self, protos: &[Proto; 5]) -> f32 {
        if self.time_passed < -0.5 {
            0.0
        } else {
            protos[Type::Hunt as usize].season - self.time_passed
        }
    }
}

/// Город — раздатчик поручений: дал ли он уже своё (`m_QuestsGenerated`), куда ходят его караваны
/// (`CaravansDest`), на чём (`Vehicles` прототипа) и сколько караванов он уже отправил.
#[derive(Clone, Debug, Default)]
pub struct TownState {
    pub generated: bool,
    pub caravan_dest: String,
    pub vehicles: String,
    pub caravans: usize,
    /// Сеть, у хоста: гости, у которых в этом городе своё нерешённое поручение (`generated` — у хоста).
    pub guests: std::collections::BTreeSet<String>,
}

/// Поручения в сети (№220, решение пользователя 10.11.2026): у каждого игрока в каждом баре свои. Ведёт их хост — у
/// него машины ИИ, караваны и отношения; гость держит зеркало своих (`apply_mirror`), просит взять (`takes`) и сам
/// платит и показывает сообщения по сменам состояния. Цель «уничтожить» у разных игроков разная.
#[derive(Default)]
pub struct NetQuests {
    /// Хост: гости на связи (NetId) и их машины в реестре (призраки).
    pub host: bool,
    pub guests: BTreeMap<String, Option<i32>>,
    /// Гость: свой NetId; поручения — только зеркало хоста.
    pub mirror: bool,
    pub me: String,
    /// Гость: свой номер квеста по номеру хоста и что о нём последним сказал хост.
    pub ids: BTreeMap<i32, i32>,
    pub host_status: BTreeMap<i32, Status>,
    /// Гость: взятые, о которых хост ещё не знает (номер хоста → когда просили, наши часы).
    pub takes: BTreeMap<i32, f64>,
}

/// Просьба к миру поставить машину каравана (`Settlement::_SpawnVehicle`): у точки `deploy`
/// на свободном месте, со случайными частями, группировки города, в команду `team`, и отправить
/// команду к `dest` (`Team::SetDestination`).
#[derive(Clone, Debug)]
pub struct CaravanAsk {
    pub team: i32,
    pub belong: i32,
    pub vehicle: String,
    pub deploy: Vec3,
    pub dest: Vec3,
}

/// Менеджер динамических квестов: квесты по номеру объекта, города, общий список имён для целей
/// уничтожения (`TargetNamesForDestroy` сцены) и то, что надо передать миру и интерфейсу.
#[derive(Default)]
pub struct Manager {
    pub quests: BTreeMap<i32, Quest>,
    pub towns: BTreeMap<i32, TownState>,
    pub names: Vec<String>,
    pub protos: [Proto; 5],
    probability: f32,
    /// Игрок взял охоту (`Player::m_huntQuestIsTaken`): других охот ему не предлагают.
    pub hunt_taken: bool,
    /// Квесты, у которых сменилось состояние (`66547`): журнал и метки разбирают их.
    pub changed: Vec<i32>,
    /// Машины караванов, которые надо поставить в мир.
    pub caravans: Vec<CaravanAsk>,
    /// Новые команды караванов: им нужен ИИ.
    pub new_teams: Vec<i32>,
    /// Что пришло из боя: группировки убитых игроком машин (`ConsiderPlayerKill`), группировки,
    /// ставшие врагами игроку (`GE_RELATION_CHANGED`) — у второго ещё и квест на мир.
    pub kills: Vec<i32>,
    /// Группировка и чей разрыв: `None` — хоста (одиночной игры), `Some` — гостя (#115: отношения личные, проваливаются
    /// только его поручения).
    pub relation_changes: Vec<(i32, Option<String>)>,
    /// Полные имена объектов карты (`object_names.xml`): цель уничтожения должна его иметь.
    full_names: HashMap<String, String>,
    /// Цена мира от силы игрока, а не от денег (`cp_peacePriceBase = schwarz`).
    peace_from_schwarz: bool,
    /// Сеть (№220).
    pub net: NetQuests,
}

impl Manager {
    /// Прототипы квестов (`miscellaneous.xml`), вероятность из `globalproperties.xml`, имена
    /// целей из сцены, полные имена объектов карты.
    pub fn load(game: &Game, map_dir: &std::path::Path, scene: Option<&xml::Element>) -> Manager {
        let mut m = Manager { probability: 1.0, ..Default::default() };
        for t in Type::ALL {
            let name = format!("dynamicQuest{}", t.suffix());
            let f = |a: &str| game.prototype_f32(&name, a);
            m.protos[t as usize] = Proto {
                min_reward: f("MinReward").unwrap_or(0.0) as i32,
                part: match t {
                    Type::Destroy => f("TargetSchwarzPart"),
                    Type::Peace => f("PlayerMoneyPart"),
                    _ => f("PlayerSchwarzPart"),
                }
                .unwrap_or(0.0),
                critical_dist: f("CriticalDistFromPlayer").unwrap_or(100.0),
                critical_time: f("CriticalTime").unwrap_or(20.0),
                season: f("HuntSeasonLength").unwrap_or(0.0),
            };
        }
        if let Some(p) = xml::load(&game.root.join("data/gamedata/globalproperties.xml"))
            .ok()
            .and_then(|d| d.child("DynamicQuest").and_then(|n| n.attr_f32("ProbabilityToGenerateDynamicQuestInTown")))
        {
            m.probability = p;
        }
        // `LoadNamesForTargetsFromXml`: имена через пробел.
        if let Some(n) = scene.and_then(|s| s.child("TargetNamesForDestroy")).and_then(|n| n.attr("Names")) {
            m.names = n.split_whitespace().map(str::to_string).collect();
        }
        if let Ok(doc) = xml::load(&crate::level::map_file(map_dir, "object_names.xml")) {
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
            walk(&doc, &mut m.full_names);
        }
        m.peace_from_schwarz = game.config_str("cp_peacePriceBase").is_some_and(|v| v.trim().eq_ignore_ascii_case("schwarz"));
        m
    }

    /// Город из сцены (`Town::LoadFromXML`: `QuestsGenerated`, `CaravansDest`; в сейве `QuestsGenerated` —
    /// в `Runtime`, `Town::LoadRuntimeValues`).
    pub fn add_town(&mut self, id: i32, node: &xml::Element, vehicles: &str) {
        let flag = |n: &xml::Element| n.attr("QuestsGenerated").map(|v| matches!(v.trim(), "1" | "true"));
        let generated = node.child("Runtime").and_then(flag).or_else(|| flag(node)).unwrap_or(false);
        self.towns.insert(id, TownState { generated, caravan_dest: node.attr("CaravansDest").unwrap_or("").trim().to_string(), vehicles: vehicles.trim().to_string(), caravans: 0, guests: Default::default() });
    }

    /// Квест из сейва (`DynamicQuest`: свойства `targetName`, `hirerName`, `status`, `reward` и
    /// `LoadRuntimeValues` классов). Числа — как записаны, награда не пересчитывается.
    pub fn load_saved(&mut self, id: i32, proto: &str, obj: &xml::Element) {
        let Some(kind) = Type::ALL.into_iter().find(|t| proto.eq_ignore_ascii_case(&format!("dynamicQuest{}", t.suffix()))) else { return };
        let rt = obj.child("Runtime");
        let int = |k: &str| rt.and_then(|r| r.attr(k)).and_then(|v| v.trim().parse::<i32>().ok());
        let float = |k: &str| rt.and_then(|r| r.attr_f32(k));
        let status = Status::from_i32(obj.attr("status").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0));
        let hunt = kind == Type::Hunt;
        let target = int("TargetObjId").unwrap_or(-1);
        let q = Quest {
            id,
            kind,
            status,
            hirer: int("HirerObjId").unwrap_or(-1),
            target,
            hirer_name: obj.attr("hirerName").unwrap_or("").to_string(),
            target_name: obj.attr("targetName").unwrap_or("").to_string(),
            reward: obj.attr("reward").and_then(|v| v.trim().parse().ok()).unwrap_or(0),
            take_time: rt.and_then(|r| r.child("TakeGameTime")).and_then(|t| t.attr("Seconds")).and_then(|v| v.trim().parse().ok()).unwrap_or(0),
            show_money: !hunt,
            complete_msg: if hunt { "fm_hunt_completed" } else { "fm_dynamic_quest_completed" },
            // `_OnCreate` уничтожения: квест ждёт гибели цели, пока он не кончился.
            watching: kind == Type::Destroy && target != -1 && status <= Status::Processing,
            inside: false,
            caravan: int("CaravanId").unwrap_or(-1),
            location: int("LocationId").unwrap_or(-1),
            too_far: float("TimePlayerIsTooFar").unwrap_or(0.0),
            had_vehicles: int("CaravanId").is_some_and(|c| c != -1),
            taker: None,
            arrived: Vec::new(),
            // Убитые за охоту: `m_fragsAtStart` оригинала — сам счётчик (растёт с каждым убийством).
            frags: int("FragsAtStart").unwrap_or(0),
            time_passed: float("TimePassed").unwrap_or(-1.0),
            owner: None,
            fail_msg: None,
        };
        if hunt && status == Status::Processing {
            self.hunt_taken = true;
        }
        self.quests.insert(id, q);
    }

    /// Узел квеста в сейве: свойства (`status` — если не «не взят») и `Runtime` его класса.
    pub fn save_node(&self, id: i32, n: &mut xml::Element) {
        let Some(q) = self.quests.get(&id) else { return };
        n.set("targetName", &q.target_name).set("hirerName", &q.hirer_name);
        if q.status != Status::NotTaken {
            n.set("status", q.status as i32);
        }
        n.set("reward", q.reward);
        let rt = n.child_or_add("Runtime");
        rt.set("HirerObjId", q.hirer).set("TargetObjId", q.target);
        match q.kind {
            Type::Convoy => {
                rt.set("CaravanId", q.caravan).set("LocationId", q.location).set("TimePlayerIsTooFar", format!("{:.3}", q.too_far));
            }
            Type::Hunt => {
                rt.set("TimePassed", format!("{:.3}", q.time_passed)).set("FragsAtStart", q.frags);
            }
            _ => {}
        }
        rt.children.retain(|c| c.name != "TakeGameTime");
        rt.add(xml::Element::new("TakeGameTime")).set("Seconds", q.take_time).set("Seconds0", q.take_time);
    }

    /// Квест, если он ещё есть (забытый удалён из мира — `Remove`).
    pub fn get(&self, id: i32) -> Option<&Quest> {
        self.quests.get(&id).filter(|q| q.status != Status::Forgotten)
    }

    /// `Town::GetDynamicQuestIds`: квесты города по номерам, без охоты, если игрок её уже взял.
    pub fn town_quests(&self, town: i32) -> Vec<i32> {
        self.quests.values().filter(|q| q.owner.is_none() && q.status != Status::Forgotten && q.hirer == town && !(q.kind == Type::Hunt && self.hunt_taken)).map(|q| q.id).collect()
    }

    /// Взятая охота (`CounterWnd::OnStartLevel`): из идущих — взятая последней.
    pub fn active_hunt(&self) -> Option<&Quest> {
        self.quests.values().filter(|q| q.owner.is_none() && q.kind == Type::Hunt && q.status == Status::Processing).max_by_key(|q| q.take_time)
    }

    /// Сеть, у хоста: поручение гостя (в сейв и журнал хоста не идёт).
    pub fn is_foreign(&self, id: i32) -> bool {
        self.quests.get(&id).is_some_and(|q| q.owner.is_some())
    }

    /// Машина того, чьё поручение: гостя — его призрак в реестре хоста, своё — взявшего (хоста).
    fn owner_vehicle(&self, w: &World, q: &Quest) -> Option<i32> {
        match &q.owner {
            Some(o) => self.net.guests.get(o).copied().flatten(),
            None => q.taker.or(w.player).and_then(|p| w.player_vehicle_of(p)),
        }
    }

    /// Группировка того, чьё поручение (свой — объект игрока, гость — его машина).
    fn owner_belong(&self, w: &World, q: &Quest) -> Option<i32> {
        match &q.owner {
            Some(_) => self.owner_vehicle(w, q).and_then(|v| w.get(v)).map(|e| e.belong),
            None => q.taker.or(w.player).and_then(|p| w.get(p)).map(|e| e.belong),
        }
    }

    /// `IntRandom(n)` города: `n * rand() / 0x8000`.
    fn int_random(n: usize, sh: &mut Shared) -> usize {
        n * sh.rand.next() as usize / 0x8000
    }
}

/// Тип локации по имени (`Location::_InternalPostLoad`): первое найденное из `_enter`, `_defend`,
/// `_attack`, `_deploy`, `_caravan`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocationType {
    Generic,
    Enter,
    Defend,
    Attack,
    Deploy,
    CaravanArrive,
}

pub fn location_type(name: &str) -> LocationType {
    for (k, t) in [("_enter", LocationType::Enter), ("_defend", LocationType::Defend), ("_attack", LocationType::Attack), ("_deploy", LocationType::Deploy), ("_caravan", LocationType::CaravanArrive)] {
        if name.contains(k) {
            return t;
        }
    }
    LocationType::Generic
}

/// `Settlement::GetLocation`: первая дочерняя локация поселения такого типа.
pub fn settlement_location(world: &World, settlement: i32, t: LocationType) -> Option<i32> {
    let s = world.get(settlement)?;
    s.children.iter().copied().find(|&c| world.get(c).is_some_and(|e| e.alive && e.kind == Kind::Location && location_type(&e.name) == t))
}

fn is_town(world: &World, id: i32) -> bool {
    world.get(id).is_some_and(|e| e.class == "Town")
}

/// Сила игрока `who` (`Player::GetSchwarz`): деньги (если `cp_schwarzIncludesMoney`) плюс сила машины.
fn player_schwarz(world: &World, who: i32) -> u32 {
    let money = if world.schwarz_money { world.money_of(who) as u32 } else { 0 };
    money.wrapping_add(world.player_vehicle_of(who).and_then(|v| world.schwarz.get(&v).copied()).unwrap_or(0))
}

/// Сообщения поручений, которые оригинал шлёт в список важных (`SM_IMPORTANT_FADING_MESSAGE`, 66564): смена
/// отношений (`DynamicQuestManager`), итог поручения и охоты, провал из-за вражды нанимателя, провал каравана.
/// Деньги (`fm_player_add_money`/`give_money`) — обычные (`SM_FADING_MESSAGE`).
const IMPORTANT_MESSAGES: [&str; 5] = ["fm_relation_changed", "fm_dynamic_quest_completed", "fm_hunt_completed", "fm_dynamic_quest_failed_because_hirer_becames_enemy", "fm_convoy_failed"];

fn message(sh: &mut Shared, text: &str, params: Vec<MsgParam>) {
    sh.messages.push(Message { important: IMPORTANT_MESSAGES.contains(&text), by_id: true, text: text.into(), params });
}

/// Сообщение с кратким описанием квеста (`GetParamsForEnumeredMsg` для 2 и 17): описание из журнала
/// (если его ещё нет — заводится, `GetQuestInfoForDynamicQuest`).
fn quest_message(sh: &mut Shared, text: &str, q: &Quest) {
    let brief = {
        let sh = &mut *sh;
        sh.journal.dynamic_info(q, &sh.world, &mut sh.rand).map(|i| MsgParam::Dyn(i.info.brief.clone(), i.params.clone()))
    };
    message(sh, text, vec![brief.unwrap_or(MsgParam::Str(String::new()))]);
}

/// Работа с менеджером, вынутым из реестра на время (он лежит в `World`, а квестам нужен весь
/// `Shared`: случайности, сообщения, журнал).
fn with<R>(sh: &mut Shared, f: impl FnOnce(&mut Manager, &mut Shared) -> R) -> R {
    let mut m = std::mem::take(&mut sh.world.dynamic);
    let r = f(&mut m, sh);
    // Пока менеджер был вынут, бой и скрипты в него не писали — но на всякий случай не теряем.
    let mut put = std::mem::replace(&mut sh.world.dynamic, m);
    let m = &mut sh.world.dynamic;
    m.kills.append(&mut put.kills);
    m.relation_changes.append(&mut put.relation_changes);
    r
}

impl Manager {
    /// `DynamicQuestManager::CreateQuest`: объект квеста, его цель и наниматель, награда.
    pub fn create(&mut self, sh: &mut Shared, kind: Type, target: i32, hirer: i32) -> Option<i32> {
        self.create_for(sh, kind, target, hirer, None)
    }

    /// `CreateQuest` для игрока `owner` (сеть, у хоста: `Some` — гостя). Награду чужого, кроме «уничтожить» (она по
    /// цели), считает сам гость — по своим деньгам и машине (`apply_mirror`).
    fn create_for(&mut self, sh: &mut Shared, kind: Type, target: i32, hirer: i32, owner: Option<String>) -> Option<i32> {
        let (Some(t), Some(h)) = (sh.world.get(target), sh.world.get(hirer)) else {
            println!("Error: couldn't create dynamic quest");
            return None;
        };
        let (mut target_name, hirer_name, target_belong) = (t.name.clone(), h.name.clone(), t.belong);
        let proto = format!("dynamicQuest{}", kind.suffix());
        let (class, _) = sh.world.class_of(&proto);
        if class.is_empty() {
            println!("Error: couldn't create dynamic quest");
            return None;
        }
        let id = sh.world.add(Entity::new(String::new(), proto, class, Kind::Other, -1, None));
        let mut target = target;
        if kind == Type::Peace {
            target = target_belong;
            target_name = format!("Belong_{target_belong}");
        }
        let hunt = kind == Type::Hunt;
        let q = Quest {
            id,
            kind,
            status: Status::NotTaken,
            hirer,
            target,
            hirer_name,
            target_name,
            reward: 0,
            take_time: 0,
            show_money: !hunt,
            complete_msg: if hunt { "fm_hunt_completed" } else { "fm_dynamic_quest_completed" },
            watching: false,
            inside: false,
            caravan: -1,
            location: -1,
            too_far: 0.0,
            had_vehicles: false,
            taker: None,
            arrived: Vec::new(),
            frags: 0,
            time_passed: -1.0,
            owner: owner.clone(),
            fail_msg: None,
        };
        self.quests.insert(id, q);
        let p = self.protos[kind as usize];
        let reward = match (&owner, kind) {
            (None, _) => self.calc_reward(sh, id, sh.world.player),
            (Some(_), Type::Destroy) => self.destroy_reward(sh, id),
            (Some(_), _) => p.min_reward,
        };
        let q = self.quests.get_mut(&id).unwrap();
        q.reward = reward;
        // `_OnCreate`: уничтожение ждёт гибели цели; мир показывает до взятия «процент» цены.
        match kind {
            Type::Destroy => q.watching = q.target != -1,
            Type::Peace => q.reward = (p.part * 100.0) as i32,
            _ => {}
        }
        println!("динамический квест {id} ({}) создан: цель '{}', наниматель '{}', награда {}{}", kind.suffix(), q.target_name, q.hirer_name, q.reward, owner.as_ref().map_or(String::new(), |o| format!(", игроку {o}")));
        if kind == Type::Peace && owner.is_none() {
            message(sh, "fm_relation_changed", Vec::new());
        }
        Some(id)
    }

    /// Награда «уничтожить» — доля силы цели (`_CalcReward`), не меньше наименьшей.
    fn destroy_reward(&self, sh: &Shared, id: i32) -> i32 {
        let p = self.protos[Type::Destroy as usize];
        let r = (sh.world.schwarz.get(&self.quests[&id].target).copied().unwrap_or(0) as f32 * p.part) as i32;
        if r > p.min_reward { r } else { p.min_reward }
    }

    /// `_CalcReward` по виду квеста для игрока `who` (нет игрока — наименьшая награда).
    fn calc_reward(&self, sh: &Shared, id: i32, who: Option<i32>) -> i32 {
        let q = &self.quests[&id];
        let p = self.protos[q.kind as usize];
        let w = &sh.world;
        let Some(who) = who else { return p.min_reward };
        let Some(vehicle) = w.player_vehicle_of(who) else { return p.min_reward };
        let at_least = |r: i32| if r > p.min_reward { r } else { p.min_reward };
        match q.kind {
            // Чем сильнее цель, тем больше плата.
            Type::Destroy => at_least((w.schwarz.get(&q.target).copied().unwrap_or(0) as f32 * p.part) as i32),
            // Сила машины игрока × километры от нанимателя до цели × доля.
            Type::Reach | Type::Convoy => {
                let pos = |i: i32| w.get(i).map_or(Vec3::ZERO, |e| e.pos);
                let km = (pos(q.target) - pos(q.hirer)).length() as f64 * 0.001;
                at_least((w.schwarz.get(&vehicle).copied().unwrap_or(0) as f64 * km * p.part as f64) as i32)
            }
            // Мир стоит доли денег игрока (или его силы) — награда отрицательная.
            Type::Peace => {
                let Some(player) = w.get(who) else { return 0 };
                let base = if self.peace_from_schwarz { player_schwarz(w, who) as f32 } else { player.money as f32 };
                let price = (base * p.part) as i32;
                -at_least(price)
            }
            Type::Hunt => {
                at_least((player_schwarz(w, who) as f32 * p.part) as i32)
            }
        }
    }

    /// `DynamicQuest::_SetStatus`: состояние меняется только у нерешённого квеста; деньги,
    /// сообщения, охота у игрока, новый квест города.
    fn set_status(&mut self, sh: &mut Shared, id: i32, new: Status) {
        let Some(q) = self.quests.get_mut(&id) else { return };
        let old = q.status;
        if old == new || old > Status::Processing {
            return;
        }
        q.status = new;
        let (kind, reward, hirer, show_money, complete_msg, taker) = (q.kind, q.reward, q.hirer, q.show_money, q.complete_msg, q.taker);
        // Поручение гостя у хоста: деньги, сообщения и его охота — у гостя по зеркалу (№220).
        let foreign = q.owner.is_some();
        println!("Dynamic quest id {id} status changed to {new:?}");
        // Кому идут деньги и охота: взявший квест игрок, а у не взятого — хост.
        let who = taker.or(sh.world.player);
        let player = who.is_some() && !foreign;
        match new {
            Status::Processing => {
                self.on_take(sh, id);
                if player && kind == Type::Hunt {
                    self.hunt_taken = true;
                }
            }
            Status::Complete => {
                if !player {
                    return self.after_status(sh, id, hirer);
                }
                if let Some(p) = who {
                    sh.world.add_money(p, reward as i64);
                }
                if kind == Type::Hunt {
                    self.hunt_taken = false;
                }
                if show_money {
                    if reward > 0 {
                        message(sh, "fm_player_add_money", vec![MsgParam::Num(reward as i64)]);
                    } else if reward < 0 {
                        message(sh, "fm_player_give_money", vec![MsgParam::Num(-reward as i64)]);
                    }
                }
                if complete_msg == "fm_dynamic_quest_completed" {
                    let q = self.quests[&id].clone();
                    quest_message(sh, complete_msg, &q);
                } else {
                    message(sh, complete_msg, Vec::new());
                }
            }
            Status::Failed => {
                if player && old == Status::Processing && kind == Type::Hunt {
                    self.hunt_taken = false;
                }
            }
            Status::Forgotten => {
                // `Remove`: объект квеста уходит из мира.
                sh.world.remove(id);
                if player && old == Status::Processing && kind == Type::Hunt {
                    self.hunt_taken = false;
                }
                println!("Dynamic quest id {id} removed");
            }
            Status::NotTaken => {}
        }
        self.after_status(sh, id, hirer);
    }

    /// Конец `_SetStatus`: город нанимателя пересматривает, есть ли у него идущее поручение
    /// (`GenerateNewDynamicQuestIfNeeded`), интерфейс узнаёт о смене (`66547`).
    fn after_status(&mut self, _sh: &mut Shared, id: i32, hirer: i32) {
        // В сети город занят для каждого игрока отдельно: своё нерешённое поручение есть только у него.
        let owner = self.quests.get(&id).and_then(|q| q.owner.clone());
        if self.towns.contains_key(&hirer) {
            let busy = self.quests.values().any(|q| q.hirer == hirer && q.owner == owner && q.status < Status::Complete);
            let t = self.towns.get_mut(&hirer).unwrap();
            match owner.clone() {
                None => t.generated = busy,
                Some(o) if busy => _ = t.guests.insert(o),
                Some(o) => _ = t.guests.remove(&o),
            }
        }
        // Журнал хоста чужих поручений не знает.
        if owner.is_none() {
            self.changed.push(id);
        }
    }

    /// `DynamicQuest::Take` хостом.
    pub fn take(&mut self, sh: &mut Shared, id: i32) {
        let who = sh.world.host();
        self.take_by(sh, id, who);
    }

    /// `DynamicQuest::Take` игроком `who`: награда и деньги за квест достанутся ему.
    pub fn take_by(&mut self, sh: &mut Shared, id: i32, who: i32) {
        let vehicle = sh.world.player_vehicle_of(who);
        if let Some(q) = self.quests.get_mut(&id) {
            if q.status == Status::NotTaken && who >= 0 {
                q.taker = Some(who);
                // Охота второго игрока идёт за его машиной; у хоста цель остаётся привязанной при создании (как в одиночной игре).
                if let (Type::Hunt, Some(v), true) = (q.kind, vehicle, Some(who) != sh.world.player) {
                    q.target = v;
                }
            }
        }
        self.set_status(sh, id, Status::Processing);
    }

    /// Сеть, у хоста: гость `guest` берёт своё поручение (номер хоста). Повторы просьбы и чужое — мимо.
    pub fn take_foreign(&mut self, sh: &mut Shared, guest: &str, id: i32) -> bool {
        if !self.quests.get(&id).is_some_and(|q| q.owner.as_deref() == Some(guest) && q.status == Status::NotTaken) {
            return false;
        }
        self.set_status(sh, id, Status::Processing);
        true
    }

    /// `_OnTake` по виду: время взятия; мир решается сразу; охота начинает сезон; караван выходит.
    fn on_take(&mut self, sh: &mut Shared, id: i32) {
        let time = sh.world.time.ms;
        let q = self.quests.get_mut(&id).unwrap();
        q.take_time = time;
        match q.kind {
            Type::Peace => {
                let target = q.target;
                let q = self.quests[&id].clone();
                // Цену мира гостя считает и платит он сам (по своим деньгам); отношения общие — у хоста.
                if q.owner.is_none() {
                    let reward = self.calc_reward(sh, id, q.taker.or(sh.world.player));
                    self.quests.get_mut(&id).unwrap().reward = reward;
                }
                self.set_status(sh, id, Status::Complete);
                if let Some(me) = self.owner_belong(&sh.world, &q) {
                    sh.world.relations.borrow_mut().set(me, target, 2.0);
                }
            }
            Type::Hunt => q.time_passed = 0.0,
            Type::Convoy => self.convoy_take(sh, id),
            _ => {}
        }
    }

    /// `DynamicQuestConvoy::_OnTake`: город нанимателя отправляет караван к локации цели
    /// (`Town::SpawnCaravanToLocation`).
    fn convoy_take(&mut self, sh: &mut Shared, id: i32) {
        // Гость каравана не ставит: его выводит хост, гостю он виден призраками.
        if self.net.mirror {
            return;
        }
        let (town, target) = (self.quests[&id].hirer, self.quests[&id].target);
        if !is_town(&sh.world, town) {
            println!("Error: NULL town in OnTake for dynamic quest {id}");
            return;
        }
        let location = match sh.world.get(target) {
            Some(t) if t.kind == Kind::Location => Some(target),
            Some(t) if t.class == "Town" => settlement_location(&sh.world, target, LocationType::CaravanArrive),
            _ => {
                println!("Error: invalid target for dynamic quest {id}");
                return;
            }
        };
        let Some(location) = location else {
            println!("Error: targetLocation is NULL for dynamic quest {id}");
            return;
        };
        let Some(team) = self.spawn_caravan(sh, town, location) else { return };
        let q = self.quests.get_mut(&id).unwrap();
        q.caravan = team;
        q.location = location;
        println!("динамический квест {id}: караван {team} к локации {location}");
    }

    /// Общий путь Lua и поручений: `Town::SpawnCaravanToLocation`.
    fn spawn_caravan(&mut self, sh: &mut Shared, town: i32, location: i32) -> Option<i32> {
        if !is_town(&sh.world, town) || !sh.world.get(location).is_some_and(|e| e.kind == Kind::Location) { return None }
        let state = self.towns.entry(town).or_default();
        let (town_name, belong, town_pos) = sh.world.get(town).map(|e| (e.name.clone(), e.belong, e.pos)).unwrap();
        let name = format!("{town_name}_Caravan{}", state.caravans);
        state.caravans += 1;
        let (class, _) = sh.world.class_of("caravanTeam");
        let team = sh.world.add(Entity::new(name, "caravanTeam".into(), class, Kind::Other, belong, Some(town)));
        // `GetDeployPos`: локация развёртывания, без неё — сам город.
        let deploy = settlement_location(&sh.world, town, LocationType::Deploy).and_then(|l| sh.world.get(l)).map_or(town_pos, |e| e.pos);
        let dest = sh.world.get(location).map_or(Vec3::ZERO, |e| e.pos);
        if state.vehicles.is_empty() {
            println!("Error: settlement '{town_name}' could not spawn vehicle: wrong prototype");
        } else {
            self.caravans.push(CaravanAsk { team, belong, vehicle: state.vehicles.clone(), deploy, dest });
        }
        self.new_teams.push(team);
        Some(team)
    }

    /// `DynamicQuestConvoy::_Unsubscribe`.
    fn convoy_unsubscribe(&mut self, id: i32) {
        if let Some(q) = self.quests.get_mut(&id) {
            q.caravan = -1;
            q.location = -1;
        }
    }

    /// `_OnHirerBecamesEnemyWithPlayer` (из `_OnRelationChanged`, когда врагом стала группировка
    /// нанимателя): идущий квест провален; мир от этого не отказывается.
    fn hirer_became_enemy(&mut self, sh: &mut Shared, id: i32) {
        let q = &self.quests[&id];
        if q.kind == Type::Peace || q.status != Status::Processing {
            return;
        }
        let q = q.clone();
        self.fail_message(sh, id, "fm_dynamic_quest_failed_because_hirer_becames_enemy", &q);
        self.set_status(sh, id, Status::Failed);
    }

    /// Сообщение о провале: своё — сразу, чужое — владельцу с зеркалом (`fail_msg`).
    fn fail_message(&mut self, sh: &mut Shared, id: i32, text: &'static str, q: &Quest) {
        if q.owner.is_some() {
            self.quests.get_mut(&id).unwrap().fail_msg = Some(text);
        } else if text == "fm_convoy_failed" {
            message(sh, text, Vec::new());
        } else {
            quest_message(sh, text, q);
        }
    }

    /// `DynamicQuestHunt::ConsiderPlayerKill`: враг игроку не из группировки нанимателя — в счёт.
    /// Охоту гостя считает гость (`Op::Credit`), у хоста — только свои.
    fn consider_kill(&mut self, sh: &Shared, victim_belong: i32) {
        let w = &sh.world;
        for q in self.quests.values_mut().filter(|q| q.owner.is_none() && q.kind == Type::Hunt && q.status == Status::Processing) {
            // Враг игрока, взявшего охоту (хоста, если взял он).
            let Some(me) = q.taker.or(w.player).and_then(|p| w.get(p)).map(|e| e.belong) else { continue };
            let Some(hirer) = w.get(q.hirer) else { continue };
            if w.relations.borrow().tolerance(victim_belong, me) <= crate::game::ENEMY && victim_belong != hirer.belong {
                q.frags += 1;
            }
        }
    }

    /// `DynamicQuestHunt::ProcessHuntCompletion`: за первую машину платит сам квест, за остальные —
    /// здесь, сообщение — о всей сумме.
    fn hunt_completion(&mut self, sh: &mut Shared, id: i32) {
        let st = self.quests[&id].status;
        if st == Status::NotTaken || st == Status::Forgotten {
            return self.set_status(sh, id, Status::Forgotten);
        }
        self.set_status(sh, id, Status::Complete);
        // Охоту гостя оплатит он сам по своему счёту.
        if self.is_foreign(id) {
            return;
        }
        let Some(who) = self.quests[&id].taker.or(sh.world.player) else { return };
        let (reward, frags) = (self.quests[&id].reward, self.quests[&id].frags);
        sh.world.add_money(who, (reward * (frags - 1)) as i64);
        let total = reward * frags;
        if total > 0 {
            message(sh, "fm_player_add_money", vec![MsgParam::Num(total as i64)]);
        } else if total < 0 {
            message(sh, "fm_player_give_money", vec![MsgParam::Num(-total as i64)]);
        }
    }

    /// `Town::_GenerateDynamicQuest`: до трёх попыток квеста случайного вида.
    /// В сети хост даёт поручения и каждому гостю с машиной — отдельно (№220).
    fn generate(&mut self, sh: &mut Shared, town: i32) {
        self.generate_for(sh, town, None);
        let guests: Vec<String> = self.net.guests.iter().filter(|(_, v)| v.is_some()).map(|(g, _)| g.clone()).collect();
        for g in guests {
            self.generate_for(sh, town, Some(g));
        }
    }

    fn generate_for(&mut self, sh: &mut Shared, town: i32, owner: Option<String>) {
        let Some(state) = self.towns.get_mut(&town) else { return };
        match &owner {
            None if state.generated => return,
            None => state.generated = true,
            Some(o) if state.guests.contains(o) => return,
            Some(o) => _ = state.guests.insert(o.clone()),
        }
        if sh.rand.unit() > self.probability {
            return;
        }
        // Цели «уничтожить» других игроков — не наши: у каждого свой бандит.
        let taken: Vec<i32> = self.quests.values().filter(|q| q.kind == Type::Destroy && q.owner != owner && q.status <= Status::Processing).map(|q| q.target).collect();
        let mut made = None;
        for _ in 0..3 {
            if made.is_some() {
                break;
            }
            match Self::int_random(4, sh) {
                // Уничтожить названную машину банды.
                0 => {
                    if self.names.is_empty() {
                        continue;
                    }
                    let w = &sh.world;
                    let candidates: Vec<i32> = w
                        .entities
                        .iter()
                        .filter(|e| e.class == "Vehicle" && e.alive && e.holder.is_none() && matches!(e.kind, Kind::Vehicle(Some(_))))
                        .filter(|e| e.belong == 1002 || e.belong == 1005)
                        // hta.exe 0x6f095d/0x6f099d: принимается пустое имя ИЛИ пустой FullName.
                        // В восстановленном Town::_GenerateDynamicQuest это условие перевёрнуто.
                        .filter(|e| e.name.is_empty() || self.full_names.get(&e.name.to_ascii_lowercase()).is_none_or(|f| f.is_empty()))
                        .filter(|e| !taken.contains(&e.id))
                        .map(|e| e.id)
                        .collect();
                    if candidates.is_empty() {
                        continue;
                    }
                    let target = candidates[Self::int_random(candidates.len(), sh)];
                    let name = self.random_target_name(sh);
                    sh.world.rename(target, &name);
                    made = self.create_for(sh, Type::Destroy, target, town, owner.clone());
                }
                // Доехать до другого города.
                1 => {
                    let towns: Vec<i32> = sh.world.entities.iter().filter(|e| e.class == "Town" && e.id != town && e.alive && !e.name.is_empty()).map(|e| e.id).collect();
                    if !towns.is_empty() {
                        let t = towns[Self::int_random(towns.len(), sh)];
                        made = self.create_for(sh, Type::Reach, t, town, owner.clone());
                    }
                }
                // Проводить караван туда, куда ходят караваны города.
                2 => {
                    let dest_name = self.towns[&town].caravan_dest.clone();
                    if dest_name.is_empty() || settlement_location(&sh.world, town, LocationType::Deploy).is_none() {
                        continue;
                    }
                    let dest = sh.world.find(&dest_name).filter(|&d| sh.world.get(d).is_some_and(|e| e.kind == Kind::Location || e.class == "Town"));
                    let Some(dest) = dest else {
                        println!("Error: invalid location name for caravan: '{dest_name}'");
                        continue;
                    };
                    if !is_town(&sh.world, dest) {
                        made = self.create_for(sh, Type::Convoy, dest, town, owner.clone());
                        continue;
                    }
                    if !sh.world.get(dest).is_some_and(|e| e.alive) {
                        continue;
                    }
                    if settlement_location(&sh.world, dest, LocationType::CaravanArrive).is_none() {
                        println!("Error: town for dynamic quest hasn't caravan location: '{dest_name}'");
                        continue;
                    }
                    made = self.create_for(sh, Type::Convoy, dest, town, owner.clone());
                }
                // Охота на врагов: цель — сам игрок (в сети — машина того, чьё поручение).
                _ => {
                    let v = match &owner {
                        None => sh.world.player_vehicle(),
                        Some(o) => self.net.guests.get(o).copied().flatten(),
                    };
                    if let Some(v) = v {
                        made = self.create_for(sh, Type::Hunt, v, town, owner.clone());
                    }
                }
            }
        }
    }

    /// `GetRandomNameForTarget`: имя вынимается из общего списка; кончились — некрасивое.
    fn random_target_name(&mut self, sh: &mut Shared) -> String {
        if self.names.is_empty() {
            return format!("DynamicQuestDestroyTarget{}", sh.rand.next());
        }
        let i = self.names.len() * sh.rand.next() as usize / 0x8000;
        self.names.remove(i)
    }

    /// Шаг квестов (`Update` объектов): проверки целей, въезд в локации, караван, сезон охоты.
    fn step(&mut self, sh: &mut Shared, dt: f32, deaths: &[String], events: &[(String, i32)]) {
        // Гость: решает хост (зеркало); сам он ведёт только таймер своей охоты — для окна счёта.
        if self.net.mirror {
            for q in self.quests.values_mut().filter(|q| q.kind == Type::Hunt && q.status == Status::Processing) {
                q.time_passed = (q.time_passed + dt).min(self.protos[Type::Hunt as usize].season);
            }
            return;
        }
        let ids: Vec<i32> = self.quests.keys().copied().collect();
        for id in ids {
            let Some(q) = self.quests.get(&id).cloned() else { continue };
            if q.status == Status::Forgotten {
                continue;
            }
            match q.kind {
                Type::Destroy => {
                    // `_OnObjectDie`: цель погибла — выполнено, если квест взят, иначе забыт.
                    if q.watching && deaths.iter().any(|d| d.eq_ignore_ascii_case(&q.target_name)) {
                        let st = if q.status == Status::NotTaken { Status::Forgotten } else { Status::Complete };
                        self.set_status(sh, id, st);
                        if let Some(q) = self.quests.get_mut(&id) {
                            q.watching = false;
                        }
                        continue;
                    }
                    // `Update`: нанимателя или цели больше нет — забыт.
                    let w = &sh.world;
                    let hirer_ok = w.get(q.hirer).is_some_and(|e| e.alive && e.holder.is_none());
                    if !hirer_ok || !w.get(q.target).is_some_and(|e| e.alive) {
                        self.set_status(sh, id, Status::Forgotten);
                    }
                }
                Type::Reach => {
                    if !sh.world.get(q.target).is_some_and(|e| e.alive) {
                        self.set_status(sh, id, Status::Forgotten);
                        continue;
                    }
                    // Город поднимает `GE_OBJECT_ENTERS_LOCATION`, когда машина въезжает в его
                    // локацию въезда; квест выполнен, если это машина игрока (в сети — того, чьё поручение).
                    let w = &sh.world;
                    let now = match (self.owner_vehicle(w, &q).and_then(|v| w.get(v)), settlement_location(w, q.target, LocationType::Enter).and_then(|l| w.get(l))) {
                        (Some(v), Some(l)) => v.pos.distance(l.pos) <= l.radius,
                        _ => false,
                    };
                    let entered = now && !q.inside;
                    self.quests.get_mut(&id).unwrap().inside = now;
                    if entered && q.status == Status::Processing {
                        self.set_status(sh, id, Status::Complete);
                    }
                }
                Type::Convoy => self.convoy_step(sh, id, dt, events),
                Type::Hunt => {
                    if q.status != Status::Processing {
                        continue;
                    }
                    let tp = q.time_passed + dt;
                    self.quests.get_mut(&id).unwrap().time_passed = tp;
                    if tp >= self.protos[Type::Hunt as usize].season {
                        self.hunt_completion(sh, id);
                    }
                }
                Type::Peace => {}
            }
        }
    }

    /// Караван: дошла команда (`GE_TARGET_REACHED`), погибла (`GE_OBJECT_DIE`), въехала её машина
    /// в локацию цели — тогда команда останавливается; игрок слишком долго далеко — квест забыт.
    fn convoy_step(&mut self, sh: &mut Shared, id: i32, dt: f32, events: &[(String, i32)]) {
        let q = self.quests[&id].clone();
        if q.caravan == -1 {
            return;
        }
        if events.iter().any(|(e, o)| e == "GE_TARGET_REACHED" && *o == q.caravan) {
            self.set_status(sh, id, Status::Complete);
            self.convoy_unsubscribe(id);
            return;
        }
        let members: Vec<i32> = sh.world.get(q.caravan).map_or(Vec::new(), |t| t.children.iter().copied().filter(|&c| sh.world.get(c).is_some_and(|e| e.alive && matches!(e.kind, Kind::Vehicle(_)))).collect());
        if !members.is_empty() {
            self.quests.get_mut(&id).unwrap().had_vehicles = true;
        } else if q.had_vehicles {
            // Опустевшая команда исчезает (`RemoveWhenChildrenDead`) — `GE_OBJECT_DIE`.
            if q.status == Status::Processing {
                self.fail_message(sh, id, "fm_convoy_failed", &q);
            }
            self.set_status(sh, id, Status::Forgotten);
            self.convoy_unsubscribe(id);
            return;
        }
        // `_OnObjectEntersLocation`: в локацию въехала машина каравана.
        if let Some(l) = sh.world.get(q.location).map(|l| (l.pos, l.radius)) {
            let inside: Vec<i32> = members.iter().copied().filter(|&v| sh.world.get(v).is_some_and(|e| e.pos.distance(l.0) <= l.1)).collect();
            let entered = inside.iter().any(|v| !q.arrived.contains(v));
            self.quests.get_mut(&id).unwrap().arrived = inside;
            if entered {
                stop_team(sh, q.caravan);
                sh.world.raise("GE_TARGET_REACHED", q.caravan);
                self.set_status(sh, id, Status::Complete);
                self.convoy_unsubscribe(id);
                return;
            }
        }
        // `Update`: расстояние от ближайшей машины каравана до машины игрока (в сети — того, чьё поручение).
        let Some(player) = self.owner_vehicle(&sh.world, &q).and_then(|v| sh.world.get(v)).map(|e| e.pos) else { return };
        let dist = members.iter().filter_map(|&v| sh.world.get(v)).map(|e| e.pos.distance(player)).fold(1.0e10_f32, f32::min);
        let p = self.protos[Type::Convoy as usize];
        let qm = self.quests.get_mut(&id).unwrap();
        if dist <= p.critical_dist {
            qm.too_far = 0.0;
            return;
        }
        qm.too_far += dt;
        if qm.too_far >= p.critical_time {
            // Чужому — до смены состояния: зеркало несёт сообщение вместе с ней.
            if q.owner.is_some() {
                self.fail_message(sh, id, "fm_convoy_failed", &q);
            }
            self.set_status(sh, id, Status::Forgotten);
            self.convoy_unsubscribe(id);
            if q.owner.is_none() {
                message(sh, "fm_convoy_failed", Vec::new());
            }
        }
    }
}

/// Сеть (№220): хост ведёт поручения гостей, гость держит зеркало своих.
impl Manager {
    /// Хост: поручения гостей, которых больше нет на связи, — прочь (без сообщений: показать их уже некому).
    fn drop_departed(&mut self, sh: &mut Shared) {
        let gone: Vec<i32> = self.quests.values().filter(|q| q.owner.as_ref().is_some_and(|o| !self.net.guests.contains_key(o))).map(|q| q.id).collect();
        for id in gone {
            let q = self.quests.remove(&id).unwrap();
            if q.status != Status::Forgotten {
                sh.world.remove(id);
            }
            let owner = q.owner.unwrap_or_default();
            if let Some(t) = self.towns.get_mut(&q.hirer) {
                t.guests.remove(&owner);
            }
            println!("динамический квест {id}: игрок {owner} ушёл — поручение снято");
        }
    }

    /// Хост: поручения гостей в итог сюжета (`worldsync`), у каждого — `Owner`. Узел есть и пустым: пустой — у гостя
    /// поручений нет вовсе.
    pub fn mirror_node(&self) -> xml::Element {
        let mut n = xml::Element::new("DynQuests");
        for q in self.quests.values() {
            let Some(owner) = q.owner.as_deref() else { continue };
            let e = n.add(xml::Element::new("Q"));
            e.set("Owner", owner).set("Id", q.id).set("Kind", q.kind.suffix()).set("Status", q.status as i32).set("Hirer", q.hirer).set("Target", q.target);
            e.set("HirerName", &q.hirer_name).set("TargetName", &q.target_name).set("Reward", q.reward);
            if let Some(m) = q.fail_msg {
                e.set("Fail", m);
            }
        }
        n
    }

    /// Гость: зеркало своих поручений хоста (`DynQuests` итога сюжета). Новое — свой объект-квест (номер свой, связь —
    /// `NetQuests::ids`) с наградой по себе (кроме «уничтожить»: она по цели); смена состояния — через `set_status`, как
    /// в одиночной игре: деньги, сообщения, журнал и охота — у себя; провал — с сообщением хоста. Чего у хоста больше
    /// нет — забыто. Поручения не из зеркала (хоста из снимка) — забыты сразу.
    fn apply_mirror(&mut self, sh: &mut Shared, node: &xml::Element) -> String {
        let me = self.net.me.clone();
        let mut log = Vec::new();
        let mirrored: std::collections::BTreeSet<i32> = self.net.ids.values().copied().collect();
        let stray: Vec<i32> = self.quests.keys().copied().filter(|id| !mirrored.contains(id)).collect();
        for id in stray {
            self.set_status(sh, id, Status::Forgotten);
        }
        let mut seen = std::collections::BTreeSet::new();
        for e in node.children_named("Q").filter(|e| e.attr("Owner") == Some(me.as_str())) {
            let int = |k: &str| e.attr(k).and_then(|v| v.trim().parse::<i32>().ok());
            let (Some(hid), Some(kind)) = (int("Id"), Type::ALL.into_iter().find(|t| e.attr("Kind") == Some(t.suffix()))) else { continue };
            let status = Status::from_i32(int("Status").unwrap_or(0));
            seen.insert(hid);
            let id = match self.net.ids.get(&hid) {
                Some(&l) => l,
                // Решённое до нас (у хоста ещё не убрано) — не заводить.
                None if status > Status::Processing => continue,
                None => {
                    let Some(l) = self.mirror_create(sh, kind, e) else { continue };
                    self.net.ids.insert(hid, l);
                    log.push(format!("новое {} {hid}→{l}", kind.suffix()));
                    l
                }
            };
            self.net.host_status.insert(id, status);
            if status != Status::NotTaken {
                self.net.takes.remove(&hid);
            }
            let Some(local) = self.quests.get(&id).map(|q| q.status) else { continue };
            if local > Status::Processing || status == local || status == Status::NotTaken {
                continue;
            }
            if local == Status::NotTaken {
                self.set_status(sh, id, Status::Processing);
            }
            if status > Status::Processing {
                if let Some(text) = e.attr("Fail").and_then(|t| IMPORTANT_MESSAGES.into_iter().find(|m| *m == t)) {
                    let q = self.quests[&id].clone();
                    if text == "fm_convoy_failed" {
                        message(sh, text, Vec::new());
                    } else {
                        quest_message(sh, text, &q);
                    }
                }
                if kind == Type::Hunt && status == Status::Complete {
                    self.hunt_completion(sh, id);
                } else {
                    self.set_status(sh, id, status);
                }
            }
            log.push(format!("{} {hid}: {status:?}", kind.suffix()));
        }
        let gone: Vec<(i32, i32)> = self.net.ids.iter().filter(|(h, _)| !seen.contains(h)).map(|(&h, &l)| (h, l)).collect();
        for (h, l) in gone {
            self.net.ids.remove(&h);
            self.net.takes.remove(&h);
            self.net.host_status.remove(&l);
            self.set_status(sh, l, Status::Forgotten);
            log.push(format!("{h}: снято"));
        }
        if log.is_empty() { String::new() } else { format!("поручения: {}", log.join(", ")) }
    }

    /// Гость: свой объект-квест по узлу зеркала. Охота — за своей машиной.
    fn mirror_create(&mut self, sh: &mut Shared, kind: Type, e: &xml::Element) -> Option<i32> {
        let proto = format!("dynamicQuest{}", kind.suffix());
        let (class, _) = sh.world.class_of(&proto);
        if class.is_empty() {
            return None;
        }
        let id = sh.world.add(Entity::new(String::new(), proto, class, Kind::Other, -1, None));
        let int = |k: &str| e.attr(k).and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(-1);
        let hunt = kind == Type::Hunt;
        let target = if hunt { sh.world.player_vehicle().unwrap_or(-1) } else { int("Target") };
        self.quests.insert(id, Quest {
            id,
            kind,
            status: Status::NotTaken,
            hirer: int("Hirer"),
            target,
            hirer_name: e.attr("HirerName").unwrap_or("").to_string(),
            target_name: e.attr("TargetName").unwrap_or("").to_string(),
            reward: int("Reward"),
            take_time: 0,
            show_money: !hunt,
            complete_msg: if hunt { "fm_hunt_completed" } else { "fm_dynamic_quest_completed" },
            watching: false,
            inside: false,
            caravan: -1,
            location: -1,
            too_far: 0.0,
            had_vehicles: false,
            taker: None,
            arrived: Vec::new(),
            frags: 0,
            time_passed: -1.0,
            owner: None,
            fail_msg: None,
        });
        match kind {
            Type::Reach | Type::Convoy | Type::Hunt => {
                let r = self.calc_reward(sh, id, sh.world.player);
                self.quests.get_mut(&id).unwrap().reward = r;
            }
            // Мир до взятия показывает «процент» цены (`_OnCreate`).
            Type::Peace => {
                self.quests.get_mut(&id).unwrap().reward = (self.protos[Type::Peace as usize].part * 100.0) as i32;
                message(sh, "fm_relation_changed", Vec::new());
            }
            Type::Destroy => {}
        }
        Some(id)
    }
}

/// Сеть, гость: зеркало своих поручений из итога сюжета хоста.
pub fn apply_mirror(sh: &mut Shared, node: &xml::Element) -> String {
    with(sh, |m, sh| m.apply_mirror(sh, node))
}

/// `Team::Stop`: машины встают, путь бросается, ИИ — в ожидание (команда 3).
fn stop_team(sh: &mut Shared, team: i32) {
    for v in sh.team_vehicles(team) {
        if let Some(e) = sh.world.get_mut(v) {
            e.destination = None;
            e.moving = false;
        }
    }
    if let Some(t) = sh.teams.get_mut(&team) {
        t.formation.set_path(None);
        t.path = None;
    }
    if let Some(ai) = sh.ais.get_mut(&team) {
        ai.put_command(3, Vec::new());
    }
}

/// Шаг динамических квестов за кадр (из `Script::update`): что пришло из боя, города (`Town::Update`
/// с ненулевым шагом даёт поручение), сами квесты. `events` — события объектов этого кадра.
pub fn update(sh: &mut Shared, dt: f32, deaths: &[String], events: &[(String, i32)]) {
    with(sh, |m, sh| {
        // Забытые квесты, о которых интерфейс уже знает, уходят из списка. Забытые поручения гостей хост держит, пока
        // гость на связи: зеркало несёт ему смену (и сообщение о провале).
        let changed = m.changed.clone();
        m.quests.retain(|id, q| q.status != Status::Forgotten || changed.contains(id) || q.owner.is_some());
        if m.net.host {
            m.drop_departed(sh);
        }
        // Гость: смены отношений и провалы из-за них решает хост.
        if m.net.mirror {
            m.relation_changes.clear();
        }
        for (belong, owner) in std::mem::take(&mut m.relation_changes) {
            let ids: Vec<i32> = m.quests.values().filter(|q| q.status == Status::Processing && q.owner == owner && sh.world.get(q.hirer).is_some_and(|h| h.belong == belong)).map(|q| q.id).collect();
            for id in ids {
                m.hirer_became_enemy(sh, id);
            }
        }
        for belong in std::mem::take(&mut m.kills) {
            m.consider_kill(sh, belong);
        }
        if dt != 0.0 && !m.net.mirror {
            let towns: Vec<i32> = m.towns.keys().copied().filter(|&t| sh.world.get(t).is_some_and(|e| e.alive)).collect();
            for t in towns {
                m.generate(sh, t);
            }
        }
        m.step(sh, dt, deaths, events);
    });
}

/// `DynamicQuestManager::CreateQuest` снаружи (проверки).
#[allow(dead_code)]
pub fn create(sh: &mut Shared, kind: Type, target: i32, hirer: i32) -> Option<i32> {
    with(sh, |m, sh| m.create(sh, kind, target, hirer))
}

/// Игрок уезжает на другую карту (`DynamicQuest::PassToAnotherMap` у каждого квеста): идущие
/// поручения забыты — объект квеста уходит, журнал узнаёт о смене.
pub fn pass_to_another_map(sh: &mut Shared) {
    with(sh, |m, sh| {
        let mut ids: Vec<i32> = m.quests.values().filter(|q| q.status == Status::Processing).map(|q| q.id).collect();
        ids.sort_unstable();
        for id in ids {
            m.set_status(sh, id, Status::Forgotten);
        }
    });
}

/// `DynamicQuest::Take` из скрипта реплики.
pub fn spawn_caravan(sh: &mut Shared, town: i32, location: i32) -> Option<i32> {
    with(sh, |m, sh| m.spawn_caravan(sh, town, location))
}

/// `DynamicQuest::Take` из скрипта реплики. Гость берёт у себя сразу (журнал, мир, охота) и просит хоста
/// (`NetQuests::takes`, шлёт `sim`): решает хост, его зеркало придёт следом.
pub fn take(sh: &mut Shared, id: i32) {
    with(sh, |m, sh| {
        if m.net.mirror {
            if let Some((&host, _)) = m.net.ids.iter().find(|(_, &l)| l == id) {
                m.net.takes.insert(host, f64::MIN);
            }
        }
        m.take(sh, id)
    });
}

/// Сеть, у хоста: просьба гостя взять поручение.
pub fn take_foreign(sh: &mut Shared, guest: &str, id: i32) -> bool {
    with(sh, |m, sh| m.take_foreign(sh, guest, id))
}

/// `UpdateBeforeShowInConversation`: охота пересчитывает награду под нынешнюю силу игрока (хоста).
pub fn before_show(sh: &mut Shared, id: i32) {
    let who = sh.world.player;
    before_show_for(sh, id, who);
}

/// То же для игрока `who`, который говорит с городом.
pub fn before_show_for(sh: &mut Shared, id: i32, who: Option<i32>) {
    with(sh, |m, sh| {
        // Охота пересчитывается всегда (оригинал); гостю показывают и прочие виды: награда `create` считана по хосту.
        let guest = who != sh.world.player;
        if m.quests.get(&id).is_some_and(|q| q.kind == Type::Hunt || guest) {
            let r = m.calc_reward(sh, id, who);
            m.quests.get_mut(&id).unwrap().reward = r;
        }
    });
}

/// Игрок нанёс урон и группировка стала ему врагом (`DecToleranceWhenDamageFromPlayerInflicted`):
/// квесты её городов провалены, а первый город, где игрока ещё терпят, даёт квест на мир.
pub fn relation_turned(sh: &mut Shared, victim: i32, who: i32) {
    // Гость: отношения и поручения на мир — у хоста.
    if sh.world.dynamic.net.mirror {
        return;
    }
    let Some(belong) = sh.world.get(victim).map(|e| e.belong) else { return };
    sh.world.dynamic.relation_changes.push((belong, None));
    let Some(me) = sh.world.player_vehicle_of(who).and_then(|v| sh.world.get(v)).map(|e| e.belong) else { return };
    let town = sh.world.entities.iter().find(|e| e.class == "Town" && sh.world.relations.borrow().tolerance(e.belong, me) > crate::game::ENEMY).map(|e| e.id);
    if let Some(town) = town {
        with(sh, |m, sh| m.create(sh, Type::Peace, victim, town));
    }
}

/// Хост: группировка стала врагом гостю `owner` от его урона (#115, отношения личные) — проваливаются его поручения её
/// городов, а первый город, где его терпят, даёт ему поручение на мир (как `relation_turned` хосту).
pub fn relation_turned_guest(sh: &mut Shared, victim_belong: i32, victim: Option<i32>, owner: &str) {
    sh.world.dynamic.relation_changes.push((victim_belong, Some(owner.to_string())));
    let Some(victim) = victim.filter(|&v| sh.world.get(v).is_some()) else { return };
    let Some(me) = sh.world.dynamic.net.guests.get(owner).copied().flatten().and_then(|v| sh.world.get(v)).map(|e| e.belong) else { return };
    let town = sh.world.entities.iter().find(|e| e.class == "Town" && sh.world.relations.borrow().tolerance(e.belong, me) > crate::game::ENEMY).map(|e| e.id);
    if let Some(town) = town {
        with(sh, |m, sh| m.create_for(sh, Type::Peace, victim, town, Some(owner.to_string())));
    }
}

/// Человек — бармен, у города которого (первого вверх по родителям) есть поручения
/// (`Npc::HasDynamicQuests`).
pub fn npc_has_quests(world: &World, npc: i32) -> bool {
    if !world.npcs.get(&npc).is_some_and(|n| n.barman) {
        return false;
    }
    let mut cur = world.get(npc).and_then(|e| e.parent);
    while let Some(c) = cur {
        if is_town(world, c) {
            return !world.dynamic.town_quests(c).is_empty();
        }
        cur = world.get(c).and_then(|e| e.parent);
    }
    false
}

/// `Npc::HasNotTakenDynamicQuests`: не взятое поручение у любого города вверх по родителям.
pub fn npc_has_not_taken(world: &World, npc: i32) -> bool {
    if !world.npcs.get(&npc).is_some_and(|n| n.barman) {
        return false;
    }
    let mut cur = world.get(npc).and_then(|e| e.parent);
    while let Some(c) = cur {
        if is_town(world, c) && world.dynamic.town_quests(c).iter().any(|q| world.dynamic.get(*q).is_some_and(|q| q.status == Status::NotTaken)) {
            return true;
        }
        cur = world.get(c).and_then(|e| e.parent);
    }
    false
}

/// Город бармена для тем разговора (`SetUpForDynamicQuestThemes`): первый вверх по родителям.
pub fn npc_town(world: &World, npc: i32) -> Option<i32> {
    let mut cur = world.get(npc).and_then(|e| e.parent);
    while let Some(c) = cur {
        if is_town(world, c) {
            return Some(c);
        }
        cur = world.get(c).and_then(|e| e.parent);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::Script;

    fn south() -> Script {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let dir = game.root.join("data/maps/r1m1");
        let world = World::load(&game, &dir, "r1m1", 4096.0);
        Script::new(&game.root, world, &dir).expect("скрипты")
    }

    #[test]
    fn destroy_quest_names_unnamed_bandits() {
        let s = south();
        let mut sh = s.shared.borrow_mut();
        let sh = &mut *sh;
        let town = sh.world.find("TheTown").unwrap();
        let bandits: Vec<_> = sh.world.entities.iter().filter(|e| e.class == "Vehicle" && matches!(e.belong, 1002 | 1005)).map(|e| e.id).collect();
        assert!(bandits.len() >= 2);
        for &id in &bandits {
            sh.world.get_mut(id).unwrap().kind = Kind::Vehicle(None);
        }
        let target = bandits[0];
        let story = bandits[1];
        sh.world.rename(target, "UnnamedBandit");
        sh.world.rename(story, "StoryBandit");
        for id in [target, story] {
            sh.world.get_mut(id).unwrap().kind = Kind::Vehicle(Some(0));
        }
        // Первая попытка после проверки вероятности должна выбрать уничтожение.
        let seed = (0..1000).find(|&seed| {
            let mut rand = crate::combat::Rand::new(seed);
            rand.unit();
            4 * rand.next() / 0x8000 == 0
        }).unwrap();
        with(sh, |m, sh| {
            m.probability = 1.0;
            m.names = vec!["u1".into()];
            m.full_names.insert("storybandit".into(), "Сюжетный персонаж".into());
            m.towns.get_mut(&town).unwrap().generated = false;
            sh.rand = crate::combat::Rand::new(seed);
            m.generate(sh, town);
            let q = m.quests.values().find(|q| q.kind == Type::Destroy).expect("поручение на безымянного бандита");
            assert_eq!(q.target, target);
            assert_eq!(q.target_name, "u1");
            assert_eq!(sh.world.get(target).unwrap().name, "u1");
            assert_eq!(sh.world.get(story).unwrap().name, "StoryBandit");
            assert!(m.names.is_empty(), "имя использовано один раз");
        });
    }

    #[test]
    fn protos_and_towns() {
        let s = south();
        let sh = s.shared.borrow();
        let m = &sh.world.dynamic;
        assert_eq!(m.protos[Type::Destroy as usize].min_reward, 350);
        assert_eq!(m.protos[Type::Hunt as usize].season, 180.0);
        assert_eq!(m.protos[Type::Convoy as usize].critical_dist, 250.0);
        assert!((m.probability - 0.8).abs() < 1e-6);
        assert_eq!(m.names.len(), 9);
        let oil = sh.world.find("TheOilVillage").unwrap();
        assert_eq!(m.towns[&oil].caravan_dest, "TheFreedom_enter");
        assert_eq!(location_type("TheTown_deploy"), LocationType::Deploy);
        assert!(settlement_location(&sh.world, oil, LocationType::Deploy).is_some());
    }

    /// Поручения: доставка выполняется въездом машины игрока в локацию въезда цели, деньги и
    /// сообщение приходят, город снова может дать поручение; уничтожение — гибелью цели; охота —
    /// концом сезона с платой за каждого врага; мир сразу берёт деньги и мирит.
    #[test]
    fn quests_live() {
        let s = south();
        let mut sh = s.shared.borrow_mut();
        let sh = &mut *sh;
        let town = sh.world.find("TheTown").unwrap();
        let oil = sh.world.find("TheOilVillage").unwrap();
        let player = sh.world.player.unwrap();
        let vehicle = sh.world.player_vehicle().unwrap();
        sh.world.get_mut(vehicle).unwrap().kind = Kind::Vehicle(Some(0));
        sh.world.schwarz.insert(vehicle, 10_000);
        sh.world.get_mut(player).unwrap().money = 1000;
        // Доставка в Нефтяное.
        let id = with(sh, |m, sh| m.create(sh, Type::Reach, oil, town)).unwrap();
        let q = sh.world.dynamic.get(id).unwrap().clone();
        let km = (sh.world.get(oil).unwrap().pos - sh.world.get(town).unwrap().pos).length() as f64 * 0.001;
        assert_eq!(q.reward, (10_000.0 * km * 0.03_f32 as f64) as i32);
        assert_eq!(sh.world.dynamic.town_quests(town), [id]);
        take(sh, id);
        assert_eq!(sh.world.dynamic.get(id).unwrap().status, Status::Processing);
        let enter = settlement_location(&sh.world, oil, LocationType::Enter).unwrap();
        let at = sh.world.get(enter).unwrap().pos;
        sh.world.get_mut(vehicle).unwrap().pos = at;
        update(sh, 0.0, &[], &[]);
        assert_eq!(sh.world.dynamic.get(id).unwrap().status, Status::Complete);
        assert_eq!(sh.world.get(player).unwrap().money, 1000 + q.reward as i64);
        assert!(sh.messages.iter().any(|m| m.text == "fm_dynamic_quest_completed"));
        assert!(!sh.world.dynamic.towns[&town].generated);
        // Охота: два врага, сезон кончился.
        let hunt = with(sh, |m, sh| m.create(sh, Type::Hunt, vehicle, town)).unwrap();
        take(sh, hunt);
        assert!(sh.world.dynamic.hunt_taken);
        assert!(sh.world.dynamic.town_quests(town).iter().all(|&q| q != hunt), "взятую охоту больше не предлагают");
        sh.world.dynamic.kills.extend([1002, 1002]);
        update(sh, 0.0, &[], &[]);
        assert_eq!(sh.world.dynamic.get(hunt).unwrap().frags, 2);
        let reward = sh.world.dynamic.get(hunt).unwrap().reward;
        let before = sh.world.get(player).unwrap().money;
        update(sh, 181.0, &[], &[]);
        assert_eq!(sh.world.dynamic.get(hunt).unwrap().status, Status::Complete);
        assert_eq!(sh.world.get(player).unwrap().money, before + 2 * reward as i64);
        assert!(!sh.world.dynamic.hunt_taken);
        // Мир с группировкой 1002 стоит 15% денег.
        let bandit = sh.world.entities.iter().find(|e| e.belong == 1002).unwrap().id;
        let peace = with(sh, |m, sh| m.create(sh, Type::Peace, bandit, town)).unwrap();
        assert_eq!(sh.world.dynamic.get(peace).unwrap().reward, 15);
        let money = sh.world.get(player).unwrap().money;
        take(sh, peace);
        assert_eq!(sh.world.dynamic.get(peace).unwrap().status, Status::Complete);
        let price = (money as f32 * 0.15) as i64;
        assert_eq!(sh.world.get(player).unwrap().money, money - price);
        let me = sh.world.get(player).unwrap().belong;
        assert!((sh.world.relations.borrow().value(me, 1002) - 2.0).abs() < 1e-6);
    }

    /// Поручение, взятое вторым игроком, платит и берёт деньги с него: мир с группировкой стоит долю его денег.
    #[test]
    fn second_player_takes_quest() {
        let s = south();
        let mut sh = s.shared.borrow_mut();
        let sh = &mut *sh;
        let town = sh.world.find("TheTown").unwrap();
        let host = sh.world.player.unwrap();
        sh.world.get_mut(host).unwrap().money = 1000;
        let guest = sh.world.add_test_player(10_000);
        let bandit = sh.world.entities.iter().find(|e| e.belong == 1002).unwrap().id;
        let peace = with(sh, |m, sh| m.create(sh, Type::Peace, bandit, town)).unwrap();
        with(sh, |m, sh| m.take_by(sh, peace, guest));
        assert_eq!(sh.world.dynamic.get(peace).unwrap().status, Status::Complete);
        assert_eq!(sh.world.dynamic.get(peace).unwrap().taker, Some(guest));
        assert_eq!(sh.world.get(guest).unwrap().money, 10_000 - (10_000_f32 * 0.15) as i64);
        assert_eq!(sh.world.get(host).unwrap().money, 1000);
    }

    /// Охота, взятая гостем, идёт за его машиной, а деньги и бой считаются по нему, не по хосту.
    #[test]
    fn second_player_hunt_and_reach() {
        let s = south();
        let mut sh = s.shared.borrow_mut();
        let sh = &mut *sh;
        let town = sh.world.find("TheTown").unwrap();
        let host = sh.world.player.unwrap();
        let hv = sh.world.player_vehicle().unwrap();
        let guest = sh.world.add_test_player(10_000);
        let gv = sh.world.player_vehicle_of(guest).unwrap();
        sh.world.get_mut(gv).unwrap().belong = 1002;
        let hunt = with(sh, |m, sh| m.create(sh, Type::Hunt, hv, town)).unwrap();
        assert_eq!(sh.world.dynamic.get(hunt).unwrap().target, hv);
        with(sh, |m, sh| m.take_by(sh, hunt, guest));
        let q = sh.world.dynamic.get(hunt).unwrap();
        assert_eq!((q.taker, q.target), (Some(guest), gv));
        // Награда для гостя при показе — по его силе, а не по хосту.
        let peace_target = sh.world.entities.iter().find(|e| e.belong == 1002 && e.id != gv).unwrap().id;
        let peace = with(sh, |m, sh| m.create(sh, Type::Peace, peace_target, town)).unwrap();
        before_show_for(sh, peace, Some(guest));
        assert_eq!(sh.world.dynamic.get(peace).unwrap().reward, -((10_000_f32 * 0.15) as i32));
        // Поручение, взятое гостем, не закрывается, пока в город въехал хост.
        let oil = sh.world.find("TheOilVillage").unwrap();
        let reach = with(sh, |m, sh| m.create(sh, Type::Reach, oil, town)).unwrap();
        with(sh, |m, sh| m.take_by(sh, reach, guest));
        let enter = settlement_location(&sh.world, oil, LocationType::Enter).and_then(|l| sh.world.get(l)).map(|l| l.pos).unwrap();
        sh.world.get_mut(hv).unwrap().pos = enter;
        with(sh, |m, sh| m.step(sh, 0.1, &[], &[]));
        assert_eq!(sh.world.dynamic.get(reach).unwrap().status, Status::Processing);
        sh.world.get_mut(gv).unwrap().pos = enter;
        with(sh, |m, sh| m.step(sh, 0.1, &[], &[]));
        assert_eq!(sh.world.dynamic.get(reach).unwrap().status, Status::Complete);
        let _ = host;
    }

    /// Машина гостя в реестре хоста (как объект призрака): прототип и группировка — как у машины хоста.
    fn guest_car(sh: &mut Shared) -> i32 {
        let hv = sh.world.player_vehicle().and_then(|v| sh.world.get(v)).unwrap();
        let (proto, belong) = (hv.prototype.clone(), hv.belong);
        let v = sh.world.create(&proto);
        let e = sh.world.get_mut(v).unwrap();
        e.kind = Kind::Vehicle(Some(9));
        e.belong = belong;
        v
    }

    /// №220: у гостя своё поручение «уничтожить», и не на бандита, которого уже дали хосту; бар хоста его не видит.
    #[test]
    fn net_guest_gets_own_destroy_target() {
        let s = south();
        let mut sh = s.shared.borrow_mut();
        let sh = &mut *sh;
        let town = sh.world.find("TheTown").unwrap();
        let bandits: Vec<_> = sh.world.entities.iter().filter(|e| e.class == "Vehicle" && matches!(e.belong, 1002 | 1005)).map(|e| e.id).collect();
        for &id in &bandits {
            sh.world.get_mut(id).unwrap().kind = Kind::Vehicle(None);
        }
        // Годятся только двое.
        let (b1, b2) = (bandits[0], bandits[1]);
        for (id, name) in [(b1, "B1"), (b2, "B2")] {
            sh.world.rename(id, name);
            sh.world.get_mut(id).unwrap().kind = Kind::Vehicle(Some(0));
        }
        let car = guest_car(sh);
        let seed = (0..1000).find(|&seed| {
            let mut rand = crate::combat::Rand::new(seed);
            rand.unit();
            4 * rand.next() / 0x8000 == 0
        }).unwrap();
        with(sh, |m, sh| {
            m.probability = 1.0;
            m.names = vec!["u1".into(), "u2".into()];
            m.net.host = true;
            m.net.guests.insert("GST1".into(), Some(car));
            let mine = m.create(sh, Type::Destroy, b1, town).unwrap();
            sh.rand = crate::combat::Rand::new(seed);
            m.generate_for(sh, town, Some("GST1".into()));
            let q = m.quests.values().find(|q| q.owner.as_deref() == Some("GST1")).expect("поручение гостя");
            assert_eq!((q.kind, q.target), (Type::Destroy, b2), "цель хоста гостю не дают");
            assert_eq!(m.town_quests(town), [mine], "бар хоста показывает только его поручения");
            assert!(m.towns[&town].guests.contains("GST1"));
            assert!(!m.changed.contains(&q.id), "журнал хоста о чужом не знает");
        });
    }

    /// №220: поручение гостя ведёт хост, гость держит зеркало: берёт у себя и просит хоста, выполненное хостом платит
    /// гостю (не хосту); ушёл гость — поручение у хоста снято.
    #[test]
    fn net_guest_mirror_take_and_complete() {
        let (hs, gs) = (south(), south());
        let mut hs = hs.shared.borrow_mut();
        let hs = &mut *hs;
        let mut gs = gs.shared.borrow_mut();
        let gs = &mut *gs;
        let town = hs.world.find("TheTown").unwrap();
        let oil = hs.world.find("TheOilVillage").unwrap();
        let car = guest_car(hs);
        hs.world.dynamic.net.host = true;
        hs.world.dynamic.net.guests.insert("GST1".into(), Some(car));
        let host_player = hs.world.player.unwrap();
        let host_money = hs.world.get(host_player).unwrap().money;
        let reach = with(hs, |m, sh| m.create_for(sh, Type::Reach, oil, town, Some("GST1".into()))).unwrap();
        assert!(!hs.world.dynamic.town_quests(town).contains(&reach));
        gs.world.dynamic.net.mirror = true;
        gs.world.dynamic.net.me = "GST1".into();
        // Чужое (другого гостя) гость не берёт.
        let other = with(hs, |m, sh| m.create_for(sh, Type::Reach, oil, town, Some("GST2".into()))).unwrap();
        hs.world.dynamic.net.guests.insert("GST2".into(), None);
        apply_mirror(gs, &hs.world.dynamic.mirror_node());
        let local = gs.world.dynamic.town_quests(town);
        assert_eq!(local.len(), 1, "у гостя только своё");
        let lq = local[0];
        assert_eq!(gs.world.dynamic.get(lq).unwrap().kind, Type::Reach);
        take(gs, lq);
        assert_eq!(gs.world.dynamic.get(lq).unwrap().status, Status::Processing);
        assert_eq!(gs.world.dynamic.net.takes.keys().copied().collect::<Vec<_>>(), [reach]);
        assert!(take_foreign(hs, "GST1", reach));
        assert!(!take_foreign(hs, "GST1", reach), "повтор просьбы — мимо");
        assert!(!take_foreign(hs, "GST1", other), "чужое не взять");
        apply_mirror(gs, &hs.world.dynamic.mirror_node());
        assert!(gs.world.dynamic.net.takes.is_empty(), "хост ответил — просьба снята");
        // Гость въехал в город цели (у хоста — его машина), хост засчитывает.
        let enter = settlement_location(&hs.world, oil, LocationType::Enter).and_then(|l| hs.world.get(l)).map(|l| l.pos).unwrap();
        hs.world.get_mut(car).unwrap().pos = enter;
        with(hs, |m, sh| m.step(sh, 0.1, &[], &[]));
        assert_eq!(hs.world.dynamic.quests[&reach].status, Status::Complete);
        assert_eq!(hs.world.get(host_player).unwrap().money, host_money, "хосту за чужое не платят");
        let gp = gs.world.player.unwrap();
        let (before, reward) = (gs.world.get(gp).unwrap().money, gs.world.dynamic.get(lq).unwrap().reward);
        assert!(reward > 0);
        apply_mirror(gs, &hs.world.dynamic.mirror_node());
        assert_eq!(gs.world.dynamic.get(lq).unwrap().status, Status::Complete);
        assert_eq!(gs.world.get(gp).unwrap().money, before + reward as i64);
        assert!(gs.messages.iter().any(|m| m.text == "fm_dynamic_quest_completed"));
        // Гость ушёл.
        hs.world.dynamic.net.guests.clear();
        update(hs, 0.0, &[], &[]);
        assert!(!hs.world.dynamic.quests.contains_key(&reach) && !hs.world.dynamic.quests.contains_key(&other));
    }

    /// №220: провал поручения гостя у хоста (наниматель стал врагом) — сообщение показывает гость, не хост.
    #[test]
    fn net_guest_fail_message_goes_to_owner() {
        let (hs, gs) = (south(), south());
        let mut hs = hs.shared.borrow_mut();
        let hs = &mut *hs;
        let mut gs = gs.shared.borrow_mut();
        let gs = &mut *gs;
        let town = hs.world.find("TheTown").unwrap();
        let oil = hs.world.find("TheOilVillage").unwrap();
        let car = guest_car(hs);
        hs.world.dynamic.net.host = true;
        hs.world.dynamic.net.guests.insert("GST1".into(), Some(car));
        (gs.world.dynamic.net.mirror, gs.world.dynamic.net.me) = (true, "GST1".into());
        let reach = with(hs, |m, sh| m.create_for(sh, Type::Reach, oil, town, Some("GST1".into()))).unwrap();
        apply_mirror(gs, &hs.world.dynamic.mirror_node());
        let lq = gs.world.dynamic.town_quests(town)[0];
        take(gs, lq);
        assert!(take_foreign(hs, "GST1", reach));
        hs.messages.clear();
        let belong = hs.world.get(town).unwrap().belong;
        // Разрыв хоста чужое не трогает (#115).
        hs.world.dynamic.relation_changes.push((belong, None));
        update(hs, 0.0, &[], &[]);
        assert_eq!(hs.world.dynamic.quests[&reach].status, Status::Processing);
        hs.world.dynamic.relation_changes.push((belong, Some("GST1".into())));
        update(hs, 0.0, &[], &[]);
        assert_eq!(hs.world.dynamic.quests[&reach].status, Status::Failed);
        assert!(hs.messages.is_empty(), "хосту о чужом провале не пишут");
        apply_mirror(gs, &hs.world.dynamic.mirror_node());
        assert_eq!(gs.world.dynamic.get(lq).unwrap().status, Status::Failed);
        assert!(gs.messages.iter().any(|m| m.text == "fm_dynamic_quest_failed_because_hirer_becames_enemy"));
    }
}
