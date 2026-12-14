//! Объекты сцены как сущности (`ObjContainer` оригинала): у каждого номер, имя, прототип, класс,
//! группировка, место, родитель и дети. Через этот реестр к объектам обращаются скрипты; бой и
//! физика (`drive.rs`) отражают в нём положение и гибель машин, а просьбы скриптов к миру
//! (`commands`) забирают и исполняют.

use crate::formats::xml;
use crate::game::Game;
use glam::{Quat, Vec3};
use crate::repository::{Catalog, Repository};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

/// Чем объект является для движка.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// Игрок (`Player`): владелец машины игрока.
    Player,
    /// Машина: игрока или чужая (номер в `Drive::others`), пока не известно — `None`.
    Vehicle(Option<usize>),
    /// Локация (`Location`): шар, в который въезжают.
    Location,
    /// Триггер карты: номер в `Story::triggers`.
    Trigger(usize),
    /// Ящик (`Chest`): у него свой склад.
    Chest,
    Other,
}

pub struct Entity {
    pub id: i32,
    pub name: String,
    pub prototype: String,
    pub class: String,
    pub belong: i32,
    pub pos: Vec3,
    pub rot: Quat,
    pub radius: f32,
    pub parent: Option<i32>,
    pub children: Vec<i32>,
    pub kind: Kind,
    pub alive: bool,
    /// Здоровье, если объект его имеет (машины), и деньги игрока.
    pub health: Option<(f32, f32)>,
    pub money: i64,
    /// Габариты (у машин — корпуса), м.
    pub size: Vec3,
    /// Модель, которую объекту задал скрипт (`SetModelName`, `SetSgNode`), и масштаб.
    pub model: Option<String>,
    pub scale: f32,
    /// Куда ехать машине (`SetExternalDestination`): точка, направление строя и идёт ли строй.
    pub destination: Option<(Vec3, Vec3, bool)>,
    /// Машина едет (`GetMoveStatus`).
    pub moving: bool,
    /// Склад, в котором лежит предмет (`m_parentRepository`): владелец склада — машина или ящик.
    /// Лежащий на складе предмет в мире не виден.
    pub holder: Option<i32>,
    /// Гнездо машины, в котором стоит часть (`VehiclePart::m_partName`): тогда родитель — машина
    /// (`ComplexPhysicObj::m_vehicleParts`).
    pub slot: Option<String>,
    /// Номер скина (`PhysicObj::m_skinNumber`; свойство `Skin` сцены, `SetSkin`, `SetRandomSkin`; -1 — остов).
    pub skin: i32,
}

impl Entity {
    /// Новый объект без места и модели (место задаст тот, кто его создал).
    pub fn new(name: String, prototype: String, class: String, kind: Kind, belong: i32, parent: Option<i32>) -> Self {
        Entity {
            id: 0,
            name,
            prototype,
            class,
            belong,
            pos: Vec3::ZERO,
            rot: Quat::IDENTITY,
            radius: 0.0,
            parent,
            children: Vec::new(),
            kind,
            alive: true,
            health: None,
            money: 0,
            size: Vec3::new(2.5, 2.5, 6.0),
            model: None,
            scale: 1.0,
            destination: None,
            moving: false,
            holder: None,
            slot: None,
            skin: 0,
        }
    }
}

/// Просьба скрипта к миру, которую исполняет бой и физика.
#[derive(Debug, Clone)]
pub enum Command {
    /// Нативы Gun: патроны и состояние перезарядки живого орудия по гнезду.
    GunState(i32, String, GunProperty, i32),
    Body(i32, BodyProperty),
    Horn(i32, bool),
    Visible(i32, bool),
    SetPosition(i32, Vec3),
    /// `Vehicle::SetGamePositionOnGround`: на землю под точкой, на высоту колеса, по склону.
    SetPositionOnGround(i32, Vec3),
    SetRotation(i32, Quat),
    SetHealth(i32, f32),
    Kill(i32),
    /// Машина едет по внешнему пути (`Vehicle::SetExternalPath`): точки на земле.
    ExternalPath(i32, Vec<glam::Vec2>),
    /// `Vehicle::PlaceToEndOfPath`: на последнюю точку пути носом вдоль последнего отрезка.
    PlaceToEndOfPath(i32, u64),
    /// `Vehicle::SetThrottle`, `SetCustomLinearVelocity`, `SetCustomControlEnabled`.
    Throttle(i32, f32),
    HandBrake(i32),
    Property(i32, u8),
    LinearVelocity(i32, f32),
    CustomControl(i32, bool),
    /// `SimplePhysicObj::SetNodeAction(действие, restart)`: анимация действия модели объекта.
    NodeAction(i32, usize, bool),
    /// `SimplePhysicObj::SetNextForAnimation(действие, следующее)`: что играть после анимации действия
    /// (`None` — встать на последнем кадре). Меняет модель, а не узел: действует на все её экземпляры.
    NextForAnimation(i32, usize, Option<usize>),
    /// `Vehicle::HoldFire(мс)`: очередь прервана, следующая — не раньше чем через столько.
    HoldFire(i32, u32),
    /// `Vehicle::TakeOffAllGuns`: орудия сняты.
    TakeOffGuns(i32),
    /// `BreakableObject::SetEnabled` (`false`) и `SetDestroyed` (`true`).
    Break(i32, bool),
    /// `InfectionZone::ResetTimeOut`: волна — сразу.
    ResetZone(i32),
    /// Приказ боссу из скрипта (`Boss03::NoticePlayer`, `StartPlacingDrone`, `StartMoving`).
    Boss(i32, BossOrder),
    /// `MotherPanel:LeaveTown` из скрипта: выезд из города (`Town::SendVehicleOff`) в порядке команд — у оригинала он
    /// идёт сразу, и следующие строки триггера перекрывают путь выезда своим (Пешт ставит машину на другой берег).
    LeaveTown(bool),
    /// Модификатор свойства (`Obj::AddModifier` → `ApplyModifier` в `Update`): машине — `hp`, `maxhp`, `fuel`,
    /// `maxfuel`.
    Modify(i32, String, Modifier),
    /// Прочность части машины ИИ по гнезду (`VehiclePart::SetProperty`: `Durability`, `MaxDurability`; №162).
    PartDurability(i32, String, Option<f32>, Option<f32>),
    /// `PhysicObj::SetLinearVelocity`: скорость тела, м/с.
    Velocity(i32, Vec3),
    /// `Vehicle::SetSteer`: руль, −1…1.
    Steer(i32, f32),
}

/// Скорость и момент машины, заданные скриптом (`Vehicle`, `Cabin`): `None` — как у кабины и по умолчанию.
#[derive(Default, Clone, Copy, Debug)]
pub struct Speeds {
    /// `Cabin::SetMaxSpeed`, м/с.
    pub cabin_speed: Option<f32>,
    /// `Cabin::SetMaxTorque`.
    pub cabin_torque: Option<f32>,
    /// `LimitMaxSpeed` (`m_maxSpeedLimit`): предел не выше скорости кабины.
    pub limit: Option<f32>,
    /// `SetCruisingSpeed`; без неё — предел скорости, а у машины команды — не больше 50 км/ч (`Team::AddChild`).
    pub cruising: Option<f32>,
    /// `SetForcedMaxTorque`.
    pub forced_torque: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
pub enum GunProperty { Charge, Pool, State }

#[derive(Clone, Copy, Debug)]
pub enum BodyProperty { AngularVelocity(Vec3), Updating(bool), Mass(f32) }

#[derive(Clone, Copy, Debug, Default)]
pub struct GunRuntime {
    pub charge: u32,
    pub pool: u32,
    pub state: i32,
    pub elapsed: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct BodyDebug { pub mass: f32, pub enabled: bool, pub updating: bool }

/// Модификатор оригинала (`ai::Modifier`): действие и число.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Modifier {
    Set(f32),
    Add(f32),
    Sub(f32),
    /// `*` и `/` не умножают и не делят (`Modifier::Apply`): прибавляют и отнимают число, умноженное на основу.
    Mult(f32),
    Div(f32),
    /// `^` — вернуть основу.
    Back,
}

impl Modifier {
    /// `Modifier::ReadFromStr`: знак действия и пробел перед числом; без них вся строка — число, действие —
    /// прибавить (`"-10"` — это прибавить −10).
    pub fn parse(text: &str) -> Modifier {
        let p = text.trim_start_matches(' ');
        let b = p.as_bytes();
        let num = |s: &str| s.trim().parse::<f32>().unwrap_or(0.0);
        let separated = b.len() < 2 || b[1] == b' ';
        if !separated || b.is_empty() {
            return Modifier::Add(num(p));
        }
        let rest = if b.len() > 1 { &p[2..] } else { "" };
        match b[0] {
            b'*' => Modifier::Mult(num(rest)),
            b'+' => Modifier::Add(num(rest)),
            b'-' => Modifier::Sub(num(rest)),
            b'/' => Modifier::Div(num(rest)),
            b'=' => Modifier::Set(num(rest)),
            b'^' => Modifier::Back,
            _ => Modifier::Add(num(p)),
        }
    }

    /// `Modifier::Apply(float*, base)`.
    pub fn apply(self, value: f32, base: f32) -> f32 {
        match self {
            Modifier::Set(v) => v,
            Modifier::Back => base,
            Modifier::Add(v) => value + v,
            Modifier::Sub(v) => value - v,
            Modifier::Mult(v) => v * base + value,
            Modifier::Div(v) => value - v * base,
        }
    }
}

impl Command {
    /// Кому команда.
    pub fn target(&self) -> i32 {
        match *self {
            Command::SetPosition(id, _) | Command::SetPositionOnGround(id, _) | Command::SetRotation(id, _) | Command::SetHealth(id, _) | Command::Kill(id) | Command::PlaceToEndOfPath(id, _) | Command::HandBrake(id) | Command::Property(id, _) => id,
            Command::ExternalPath(id, _) | Command::Throttle(id, _) | Command::LinearVelocity(id, _) | Command::CustomControl(id, _) => id,
            Command::NodeAction(id, _, _) | Command::NextForAnimation(id, _, _) | Command::Modify(id, _, _) => id,
            Command::PartDurability(id, _, _, _) | Command::Velocity(id, _) | Command::Steer(id, _) | Command::GunState(id, _, _, _) | Command::Body(id, _) | Command::Horn(id, _) | Command::Visible(id, _) => id,
            Command::HoldFire(id, _) | Command::TakeOffGuns(id) | Command::Break(id, _) | Command::ResetZone(id) | Command::Boss(id, _) => id,
            Command::LeaveTown(_) => -1,
        }
    }
}

/// Игровое время оригинала (`GameTime`): миллисекунды; в году 12 месяцев по 31 дню (но
/// `SetGameTime` зажимает день в 1…30), год 372 дня.
#[derive(Clone, Copy, Debug)]
pub struct GameTime {
    pub ms: i64,
    /// Время последней установки часов (`m_milliSeconds0`, `Seconds0` сейва): от него считает `Diff`.
    pub ms0: i64,
}

/// Часы нового мира (`ObjContainer::ObjContainer`: `setExpanded(8, 0, 14, 9, 1211)`) — 8 утра. Их видит карта, которая
/// время не ставит (`mainmenu`): по ним погода выбирает восход, а не ночь.
impl Default for GameTime {
    fn default() -> Self {
        let mut t = GameTime { ms: 0, ms0: 0 };
        t.set(8, 0, 14, 9, 1211);
        t
    }
}

impl GameTime {
    const YEAR: i64 = 32_140_800_000;
    const MONTH: i64 = 2_678_400_000;
    const DAY: i64 = 86_400_000;
    const HOUR: i64 = 3_600_000;
    const MINUTE: i64 = 60_000;

    /// `setExpanded`: поля зажимаются в свои пределы, год — нет.
    pub fn set(&mut self, hour: i32, minute: i32, day: i32, month: i32, year: i32) {
        let (mth, d, h, min) = (month.clamp(1, 12) as i64, day.clamp(1, 30) as i64, hour.clamp(0, 23) as i64, minute.clamp(0, 59) as i64);
        self.ms = 60_000 * (min + 60 * (h + 24 * (d + 31 * (mth + 12 * year as i64) - 32)));
        self.ms0 = self.ms;
    }

    /// `asAIParam`: час, минута, день, месяц, год.
    pub fn list(&self) -> [i32; 5] {
        let year = self.ms / Self::YEAR;
        let r = self.ms % Self::YEAR;
        let month = r / Self::MONTH + 1;
        let r = r % Self::MONTH;
        let day = r / Self::DAY + 1;
        let r = r % Self::DAY;
        [(r / Self::HOUR) as i32, (r % Self::HOUR / Self::MINUTE) as i32, day as i32, month as i32, year as i32]
    }

    /// Секунды от начала суток с долями (плавная смена времени суток, №121).
    pub fn day_seconds(&self) -> f32 {
        (self.ms % Self::YEAR % Self::MONTH % Self::DAY) as f32 / 1000.0
    }

    /// `asAIParam24Hour`: час, минута, секунда.
    pub fn hms(&self) -> [i32; 3] {
        let r = self.ms % Self::YEAR % Self::MONTH % Self::DAY;
        [(r / Self::HOUR) as i32, (r % Self::HOUR / Self::MINUTE) as i32, (r % Self::HOUR % Self::MINUTE / 1000) as i32]
    }

    /// `operator+=`: игровые секунды.
    pub fn advance(&mut self, seconds: f32) {
        self.ms += (seconds * 1000.0) as i64;
    }
}

/// Ребёнок заготовки (`ObjInfo`): прототип, модель пустышки и её масштаб, место и поворот от заготовки.
#[derive(Clone, Debug)]
pub struct PrefabChild {
    pub prototype: String,
    pub model: Option<String>,
    pub scale: f32,
    pub rel_pos: Vec3,
    pub rel_rot: Quat,
}

#[derive(Default)]
pub struct World {
    /// Машины других игроков по сети (у хоста, `drive/ghosts.rs`): в сейв не пишутся.
    pub remote: Vec<i32>,
    /// Объекты, приехавшие с игроком с другой карты (`put_passed`): их не создают заново, и случайный скин
    /// (`CreateObject` → `SetRandomSkin`) им не выпадает.
    pub passed: std::collections::HashSet<i32>,
    pub entities: Vec<Entity>,
    towns: Vec<i32>,
    by_name: HashMap<String, i32>,
    /// Прототипы по номеру (`GetPrototypeId`).
    pub prototypes: Vec<String>,
    pub commands: Vec<Command>,
    /// Объекты, созданные скриптами (`CreateNewObject`): бою и физике их ещё предстоит поставить.
    pub created: Vec<i32>,
    /// Ящики «земли» (`FlushInReferenceChests`): бой ставит их на свободное место радиуса 1 м у точки
    /// (`GetValidPosition`), а не в саму машину.
    pub place_free: std::collections::HashSet<i32>,
    /// Игрок для скриптов (`g_Player`): в сетевой игре — хост.
    pub player: Option<i32>,
    /// Объекты всех игроков: первый — хост (он же `player`), остальные — подключённые (`add_player`).
    pub players: Vec<i32>,
    pub level_name: String,
    /// Сторона карты, м.
    pub level_size: f32,
    /// Игровое время (`ObjContainer::m_GameTime`) и стоит ли оно (`PauseGameTime`).
    pub time: GameTime,
    pub time_paused: bool,
    /// Секунд с начала карты.
    pub clock: f64,
    /// События, поднятые объектами (`CauseEvent`): имя, объект и номер подъёма (`raise`) — по нему триггер, включённый
    /// позже, событие не слышит (`Trigger::since`).
    pub events: Vec<(String, i32, u64)>,
    next_event: u64,
    /// Класс каждого прототипа (с наследованием), по имени в нижнем регистре.
    pub classes: HashMap<String, String>,
    /// Сферы машин для локаций (`PhysicObj` → `Obstacle(this)`), радиус из прототипа.
    pub intersection_radii: HashMap<String, f32>,
    /// Матрица решений прототипа (`DecisionMatrix`), если она есть.
    pub matrices: HashMap<String, String>,
    /// Ломаная строя команды по умолчанию (`caravanFormation`) и строи, которые назначают прототипы
    /// команд (`<Formation Prototype="…">`), по имени прототипа команды в нижнем регистре.
    pub formation: Vec<glam::Vec2>,
    pub team_formations: HashMap<String, Vec<glam::Vec2>>,
    /// Ячейка карты проходимости, м (`PASSMAPCELLSIZE`).
    pub pass_cell: f32,
    /// Отношения группировок (`relationship.xml`): общая таблица с боем, её меняют и скрипты.
    pub relations: crate::game::SharedRelations,
    /// Гость сети: свои личные отклонения отношений к себе (#115) — их ведёт хост (итог сюжета, `NetRelations`), гость
    /// кладёт их поверх таблицы хоста и хранит в своём сейве.
    pub net_relations: HashMap<i32, f32>,
    /// Гость: свои отклонения из сейва отправлены хосту (раз за мир).
    pub net_relations_sent: bool,
    /// Предметы и склады (`repository.rs`): размеры по типам ресурсов, кузова; склады машин и
    /// ящиков по номеру владельца.
    pub items: Rc<Catalog>,
    pub repos: HashMap<i32, Repository>,
    /// «Земля» открытого окна снаряжения (`Vehicle::m_groundRepository`; склад — `repos[GROUND]`):
    /// ящики, из которых она собрана, и из какого ящика каждый предмет.
    pub ground_chests: Vec<i32>,
    pub ground_origin: HashMap<i32, i32>,
    /// Квестовые предметы игрока (`Player::m_questItemPrototypeNames`).
    pub quest_items: Vec<String>,
    /// Сколько безымянных машин игрок получил (`Player::m_curNumForVehicleWithoutName`, `NumVehicleWithoutName` сейва).
    pub vehicles_without_name: i32,
    /// Остаток жизни ящиков из сейва (`ChestLifeTime`): бой берёт его, ставя ящик в мир.
    pub chest_life: HashMap<i32, f32>,
    /// Машин, уничтоженных игроком на этой карте (статистика `VehiclesKilled<карта>`): от неё зависит,
    /// выпадает ли груз из остова.
    /// Товары зданий города (`Workshop::m_articles`) по номеру здания и товары прототипов городов
    /// (`TownPrototypeInfo::m_Articles`, случайный множитель цены у них общий).
    pub shops: HashMap<i32, crate::shop::Shop>,
    pub town_articles: HashMap<String, Vec<crate::shop::Article>>,
    /// Прилавки зданий (`Workshop::m_repositories`): по зданию и виду прилавка — объект-склад,
    /// чей склад лежит в `repos`. Множители цены города по типам ресурсов (`m_resourceIdToCoeff`)
    /// — у каждого его здания.
    pub counters: HashMap<(i32, Counter), i32>,
    /// Предметы прилавков, с которыми здание загрузилось со сцены карты (`m_originalObjectsInRepository`):
    /// остальное при отъезде с карты выбрасывается (`ClearRepositoriesFromNonOriginalObjects`).
    pub original_stock: HashMap<i32, Vec<i32>>,
    /// Прицепы (`Vehicle::m_trailerObjId`): тягач → прицеп, ребёнок тягача (`LinkToParent`), и прицепы, только что
    /// заведённые скриптом (`AttachTrailer`: встают в точку сцепки), а не прочитанные из сцены (стоят, где стояли).
    pub trailers: HashMap<i32, i32>,
    /// Замершие команды (`Team::SetTeamFrozen`): не живут, их машины спрятаны (`ShowHostileVehicles`).
    pub frozen_teams: std::collections::HashSet<i32>,
    /// Скорость и момент машин по просьбам скриптов (`SetMaxSpeed`, `LimitMaxSpeed`, `SetCruisingSpeed`, `SetMaxTorque`,
    /// `SetForcedMaxTorque`); бой накладывает их на машину каждый шаг.
    pub speeds: HashMap<i32, Speeds>,
    /// Что из этого вышло у машины боя (для `Get…`): предел скорости (`GetMaxSpeed`), крейсерская, момент
    /// (`GetMaxTorque`), м/с и Н·м.
    pub speed_now: HashMap<i32, (f32, f32, f32)>,
    /// Части прототипа машины по гнёздам (`<Parts>` с наследованием, `generator::default_parts`), имя прототипа
    /// строчными: у машины ИИ частей в реестре нет, а скрипт просит её кабину (`Vehicle::GetCabin`, №162).
    pub default_parts: Rc<HashMap<String, Vec<(String, String)>>>,
    /// Деревья гнёзд прототипов машин (`MainPartDescription`, `generator::slots`) и точки крепления прототипов частей
    /// (`LoadPoints`), имена строчными: `CanPartBeAttached`/`SetNewPart` скриптов (№162).
    pub slot_trees: Rc<HashMap<String, Vec<crate::generator::Slot>>>,
    pub load_points: Rc<HashMap<String, Vec<String>>>,
    /// Прочность частей машин ИИ, заданная скриптом (`VehiclePart::SetProperty("Durability"/"MaxDurability")` через
    /// `GetCabin`/`GetBasket`/`GetChassis`): машина, гнездо (заглавными) → текущая и наибольшая. Бой получает её
    /// командой `PartDurability`; здесь — чтобы `GetProperty` скрипта видел заданное.
    pub ai_part_durability: HashMap<(i32, String), (Option<f32>, Option<f32>)>,
    pub live_parts: HashMap<i32, Vec<(String, String)>>,
    /// Скорость машин боя, м/с (`PhysicObj::GetLinearVelocity`): пишет бой вместе с местом.
    pub velocities: HashMap<i32, Vec3>,
    /// Живые патроны и состояние Gun для частей машин ИИ (у игрока также отражаются в Props).
    pub gun_runtime: HashMap<(i32, String), GunRuntime>,
    pub angular_velocities: HashMap<i32, Vec3>,
    /// Последние команды управления (газ, желаемый руль в радианах, гудок).
    pub vehicle_controls: HashMap<i32, (f32, f32, bool)>,
    pub invisible: std::collections::HashSet<i32>,
    pub fire_points: HashMap<i32, (bool, Vec3)>,
    pub body_masses: HashMap<i32, f32>,
    pub mass_defaults: Rc<HashMap<String, f32>>,
    pub ode_disabled: std::collections::HashSet<i32>,
    pub initial_bindings: crate::input::Bindings,
    pub body_debug: HashMap<i32, BodyDebug>,
    pub node_actions: HashMap<i32, Option<usize>>,
    pub node_action_seq: HashMap<i32, u64>,
    pub property_defaults: HashMap<(String, u8), String>,
    pub model_changes: std::collections::BTreeSet<i32>,
    pub(crate) submarine_prototypes: HashMap<String, crate::script::submarine_api::Props>,
    /// Машины, которых роль отвлекает и на внешнем пути (`SetCanBeDistractedFromMoving`): там они и стреляют.
    pub distractable: std::collections::HashSet<i32>,
    /// Зоны заражения, где сейчас игрок (`InfectionZone::IsPlayerInside`): ведёт бой.
    pub zones_inside: std::collections::HashSet<i32>,
    /// Орудия под рукой скрипта (`SetCustomControlWeapons`: 1 — на точку, 2 — на объект; `SetCustomControlWeaponsTarget…`):
    /// вид, точка, объект.
    pub custom_weapons: HashMap<i32, (i32, Vec3, i32)>,
    /// Огонь орудий по команде скрипта (`FireFromWeaponCustom2(вкл, цель)` → `Gun::Fire`): держится, пока не выключат.
    pub custom_fire: HashMap<i32, (bool, i32)>,
    /// Сколько дронов держит босс (`Boss03PrototypeInfo::m_maxDrones`) — для `StartPlacingDrone`.
    pub boss_max_drones: HashMap<i32, usize>,
    /// Пешеходы (`PhysicUnit`) по номеру и числа их прототипов (нижним регистром).
    pub walkers: std::collections::BTreeMap<i32, crate::walkers::Walker>,
    pub walker_props: HashMap<String, crate::walkers::Props>,
    /// Дети заготовок `ObjPrefab` (`ObjInfos`) по имени прототипа в нижнем регистре: их заводит `CreateNewObject` скрипта
    /// (`ObjPrefab::CreateChildren`); заготовки сцены разбирает загрузка карты.
    pub prefab_children: HashMap<String, Vec<PrefabChild>>,
    pub new_trailers: std::collections::HashSet<i32>,
    /// Узлы прицепов из сейва целиком (`Trailer` тягача: `Runtime`, `Parts`): бой ставит по ним здоровье, гибель и
    /// повреждения (№341, #123); `src` их не хранит.
    pub saved_trailers: HashMap<i32, xml::Element>,
    pub town_coeffs: HashMap<i32, Vec<(String, f32)>>,
    /// Аффиксы игры и изменённые свойства объектов (`affix.rs`).
    pub affixes: Rc<crate::affix::Affixes>,
    /// Описания гаджетов, типы стрельбы орудий, гнёзда гаджетов кабин.
    pub gadget_db: Rc<crate::gadgets::Db>,
    /// Гаджеты машин: машина → номер гнезда → гаджет (`Vehicle::m_gadgets`).
    pub gadgets: HashMap<i32, std::collections::BTreeMap<i32, i32>>,
    pub props: HashMap<i32, crate::affix::Props>,
    /// Машины, у которых сменились части или их прочность (`SetPartByName`, ремонт): бой
    /// пересоберёт их по реестру (`Drive::sync`).
    pub parts_changed: std::collections::BTreeSet<i32>,
    /// Оставленные машины игрока из сейва: части в реестре, а машина боя собрана по `<Parts>` сцены (без аффиксов и
    /// прочности) — пересев в неё, игрок получает её пересобранной по реестру (`Drive::swap_player`, №63).
    pub left_vehicles: std::collections::HashSet<i32>,
    /// Топливо машин, которое видят окна (сейчас и бак): бой пишет его каждый шаг, мастерская
    /// доливает.
    pub fuel: HashMap<i32, (f32, f32)>,
    /// Люди (`Npc`) по номеру объекта: бармен или посетитель, приветствия, счётчик разговоров.
    pub npcs: HashMap<i32, Npc>,
    /// Динамические квесты (`dynquests.rs`): поручения городов, их цели и состояния.
    pub dynamic: crate::dynquests::Manager,
    /// Сила машин в бою (`Vehicle::GetSchwarz`, целая): её пишет бой, по ней считаются награды.
    pub schwarz: HashMap<i32, u32>,
    /// Сила игрока включает его деньги (`cp_schwarzIncludesMoney`, по умолчанию да).
    pub schwarz_money: bool,
    /// Внешние пути карты (`ExternalPaths`, `external_paths.xml`): точки на земле по имени.
    pub external_paths: HashMap<String, Vec<glam::Vec2>>,
    /// Счётчик путей машин (`Vehicle::m_pathIndex`).
    pub path_index: i32,
    /// Игрок получил `GE_GAME_START` этой загрузки карты (`Server::Load` шлёт его при каждой
    /// загрузке, и новой, и посещённой).
    pub started: bool,
    /// Парная локация выезда (`ExitLocation`, `Location::GetCorrespondingPassageLocation`) по номеру
    /// локации: от неё машина, приехавшая с другой карты, смотрит прочь.
    pub exit_locations: HashMap<i32, String>,
    /// Локации (`Location`): адрес перехода на другую карту (`PassageAddress`, «карта локация»;
    /// неверный — пусто, как `SetPropertyById(54)`) и неактивные (`Active` = 0, свойство 53).
    pub passages: HashMap<i32, String>,
    /// Локации перехода, которые сами игрока не переносят (`PassageActive` = 0, свойство 56): на картах
    /// переезд спрашивает триггер.
    pub passage_off: std::collections::HashSet<i32>,
    pub inactive: std::collections::HashSet<i32>,
    /// Разрушенные города (`IsRuined`).
    pub ruined: std::collections::HashSet<i32>,
    /// Уничтоженные объекты (`Obj::Remove` → `AddObjIdToRemove`: убран из контейнера, имя стёрто) — в отличие
    /// от погибших (`alive` = false), которых контейнер оригинала по-прежнему находит по имени и номеру.
    pub removed: std::collections::HashSet<i32>,
    /// Оборванные провода, висящие на ломаемом объекте как на мире (`BreakableObject::m_connectedRopes` сейва): имя
    /// объекта нижним регистром -> номера кукол. Бой забирает при загрузке.
    pub rope_links: HashMap<String, Vec<i32>>,
    /// Города, закрывшие ворота игроку (`m_bOpenGateToPlayer` = 0, свойство `OpenGateToPlayer`).
    pub closed_gates: std::collections::HashSet<i32>,
    /// Исходный узел объекта в сцене карты или сейва — без детей-объектов и хода (`Runtime`, `Parts`,
    /// `Repository`, переменные): из него сейв пишет объект со всем, чего движок сам не моделирует.
    pub src: HashMap<i32, xml::Element>,
    /// Триггеры из сцены сейва по имени (`Trigger::LoadFromXML`): ход и переменные; их берут триггеры
    /// карты, когда скрипты загружены.
    pub saved_triggers: HashMap<String, crate::save::TriggerState>,
    /// Кто внутри локаций по сцене сейва (`InsideId`): локация, объект. Забирает бой (`Drive::inside`).
    pub saved_inside: Vec<(i32, i32)>,
    /// Номер, который получит следующий `add` (`ObjectId` сейва, `AddWithOwnObjId`), если место свободно.
    want_id: Option<i32>,
    /// ИИ объектов из сейва (`<AI>`): кладётся поверх, когда скрипты заведут ИИ (`Script::apply_save`).
    pub saved_ais: HashMap<i32, xml::Element>,
    /// Узлы команд из сейва (без детей-объектов): путь, строй, ход каравана.
    pub saved_teams: HashMap<i32, xml::Element>,
    /// Узлы боссов из сейва: ход (`Runtime`) и части (`Parts`) — их ставит бой (`Drive::spawn_boss03`).
    pub saved_bosses: HashMap<i32, xml::Element>,
    /// Ход пешеходов из сейва (`Runtime`): встаёт поверх путей `PathsNames`, когда загружены пути карты.
    saved_walkers: HashMap<i32, xml::Element>,
    /// Мир собран из сцены сейва (у объектов есть `ObjectId`): их ход — из сейва, а не по прототипу.
    pub from_save: bool,
    /// Гаджеты из сейва без метки сложного процента (`gadgets::STACK_MARK`): сейв оригинала или движка до 0.0.15.23 —
    /// их множители могли быть сложены суммой, пересчёт — `gadgets::convert_summed` после загрузки сцены (№349).
    unmarked_gadgets: std::collections::BTreeSet<i32>,
    /// Статистика игрока (`StatisticManager`): общая на всю игру — при переезде переходит в новый мир.
    pub stats: crate::stats::Statistics,
    /// Следы машин из сейва (`someRecollection`): номер машины и записи (время `GetGameTimeDiff`, где).
    pub saved_recollections: Vec<(i32, Vec<(f64, Vec3)>)>,
    /// Спутники игрока (`NPCMotionController`) по номеру объекта контроллера — по порядку номеров, как
    /// оригинал обходит контейнер объектов.
    pub controllers: std::collections::BTreeMap<i32, crate::companions::Controller>,
    /// Машины скриптов без урона (`Vehicle::setGodMode`: `InflictDamage` ничего не делает; в сейв не идёт) и
    /// бессмертные (`setImmortalMode`: здоровье доходит до нуля, а машина не гибнет и каждый шаг шлёт
    /// `GE_VEHICLE_WITHOUT_HEALTH`; в сейве — `ImmortalMode`).
    pub god: std::collections::HashSet<i32>,
    pub immortal: std::collections::HashSet<i32>,
    /// Что игрок встретил за шаг — энциклопедии (`SM_PROTOTYPE_MET`, `SM_OBJ_MET`, `UM_BELONG_MET`): прототипы
    /// и группировки; журнал разбирает очередь в шаге скриптов.
    pub met_protos: Vec<String>,
    pub met_clans: Vec<i32>,
    /// Встреченные объекты (`SM_OBJ_MET` → `AddObj`): машина — с частями и группировкой, прочее — прототипом.
    pub met_objs: Vec<i32>,
    /// Ворота городов (`GateState`, `GateTime`): их ведёт бой, сейв пишет отсюда.
    pub gates: HashMap<i32, (u8, f32)>,
    /// Скины, которые карта грузит моделям (`servers.xml`, `params="skins: …;"`); нет модели — все.
    pub skins_to_load: HashMap<String, Vec<usize>>,
    /// Машины, которым скрипт просит случайный скин (`SetRandomSkin`, `CreateNewObject` машины): выбирает бой,
    /// ему нужны модели частей.
    pub random_skins: Vec<i32>,
    /// `GetSkin` машины из `random_skins`: её номер и отданный скин. У оригинала случайный скин выбран уже при создании
    /// (`CreateObject` → `SetRandomSkin`), у нас — в шаге боя; `SetSkin` тем же числом (`trailer:SetSkin(veh:GetSkin())`,
    /// нефтевоз Кефа r4m1, #78) ставит в `skin_follow`: объекту — скин, который бой выберет машине.
    pub skin_peek: Option<(i32, i32)>,
    /// Кто какой машине повторяет скин, когда бой его выберет (объект, машина).
    pub skin_follow: Vec<(i32, i32)>,
    /// Скины моделей частей машин, которые знает бой (`skins::SkinCache`).
    pub skin_cache: crate::skins::SkinCache,
    /// Группы оружия машины игрока (`WeaponGroupManager`).
    pub weapon_groups: crate::weapongroups::WeaponGroups,
    /// Номера частей машины из сейва по гнёздам (верхним регистром) для `create_vehicle`.
    pub part_ids: HashMap<String, i32>,
}

/// Что переезжает с игроком на другую карту (`PassageData::m_passingObjects` и то, что сервер при
/// переезде не перечитывает: игровое время, отношения, квестовые предметы игрока).
#[derive(Default)]
pub struct Passed {
    pub player: i32,
    pub entities: Vec<Entity>,
    pub repos: Vec<(i32, Repository)>,
    pub props: Vec<(i32, crate::affix::Props)>,
    pub gun_runtime: Vec<((i32, String), GunRuntime)>,
    pub body_masses: Vec<(i32, f32)>,
    pub fuel: Vec<(i32, (f32, f32))>,
    /// Гаджеты машин по гнёздам (`Vehicle::m_gadgets`): объекты едут детьми машины, а их места — здесь; без этого на
    /// новой карте гаджеты оказывались ни в одном гнезде и пропадали.
    pub gadgets: Vec<(i32, std::collections::BTreeMap<i32, i32>)>,
    /// Скорость и момент от скриптов (`Cabin::SetMaxSpeed`…: у оригинала — свойства самой кабины) и исходные узлы объектов
    /// (по ним сейв решает, какие поля писать).
    pub speeds: Vec<(i32, Speeds)>,
    pub src: Vec<(i32, xml::Element)>,
    /// Сцепки тягач — прицеп (`Vehicle::m_trailerObjId`: прицеп едет с тягачом, `SetPassedToAnotherMapStatus`).
    pub trailers: Vec<(i32, i32)>,
    /// Своё управление орудиями машины и «отвлекается ли» она (у оригинала — поля самой машины, `SetCustomControlEnabled`,
    /// `SetCanBeDistractedFromMoving`): спутник везёт их с собой.
    pub custom_weapons: Vec<(i32, (i32, Vec3, i32))>,
    pub custom_fire: Vec<(i32, (bool, i32))>,
    pub distractable: Vec<i32>,
    pub schwarz: Vec<(i32, u32)>,
    pub controllers: Vec<(i32, crate::companions::Controller)>,
    pub god: Vec<i32>,
    pub immortal: Vec<i32>,
    pub quest_items: Vec<String>,
    pub vehicles_without_name: i32,
    pub time: GameTime,
    pub relations: crate::game::SharedRelations,
}

/// Человек (`ai::Npc`): свойства из сцены (`SetPropertyById`: `ModelName`, `skin`, `cfg`,
/// `helloReplyNames`, `NpcType`) и счётчик разговоров `SpokenCount`, который ведут скрипты реплик.
#[derive(Clone, Debug, Default)]
pub struct Npc {
    /// `NpcType="BARMAN"`; любое другое значение — посетитель (`Str2NpcType`).
    pub barman: bool,
    /// Имена первых реплик (`m_helloReplyNames`): из них разговор выбирает начало.
    pub hello: Vec<String>,
    pub spoken: i32,
    pub model: String,
    pub skin: u32,
    pub cfg: u32,
}

/// Прилавок здания (`WorkshopRepositoryType`) и имя его узла в сцене карты.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Counter {
    Goods,
    CabinsAndBaskets,
    Vehicles,
    GunsAndGadgets,
}

impl Counter {
    pub const ALL: [Counter; 4] = [Counter::Goods, Counter::CabinsAndBaskets, Counter::Vehicles, Counter::GunsAndGadgets];

    pub fn node(self) -> &'static str {
        match self {
            Counter::Goods => "Goods",
            Counter::CabinsAndBaskets => "CabinsAndBaskets",
            Counter::Vehicles => "Vehicles",
            Counter::GunsAndGadgets => "GunsAndGadgets",
        }
    }
}

impl World {
    /// Реестр из `dynamicscene.xml` карты.
    pub fn load(game: &Game, map_dir: &Path, level_name: &str, level_size: f32) -> Self {
        Self::load_after(game, map_dir, level_name, level_size, 0)
    }

    /// Карта, номера объектов которой начинаются с `first_id`: номера `0..first_id` пусты (там
    /// встанут объекты, переехавшие с прежней карты со своими номерами, — `AddWithOwnObjId`), а
    /// счётчик номеров идёт дальше, как `m_lastId` сервера, не сбрасываемый переездом.
    pub fn load_after(game: &Game, map_dir: &Path, level_name: &str, level_size: f32, first_id: usize) -> Self {
        let mut w = World { level_name: level_name.to_string(), level_size, pass_cell: 16.0, relations: std::rc::Rc::new(std::cell::RefCell::new(game.relations().clone())), items: Rc::new(Catalog::load(game)), ..Default::default() };
        w.affixes = Rc::new(crate::affix::Affixes::load(game, &w.items.resources));
        w.gadget_db = Rc::new(crate::gadgets::Db::load(game, &w.items.resources));
        w.matrices = game.prototype_names().filter_map(|n| Some((n.to_ascii_lowercase(), game.prototype_attr(n, "DecisionMatrix")?.to_string()))).collect();
        let polyline = |name: &str| -> Option<Vec<glam::Vec2>> {
            game.prototype(name)
                .and_then(|p| p.child("Polyline"))
                .map(|pl| pl.children_named("Point").filter_map(|pt| pt.attr_floats("Coord").filter(|c| c.len() >= 2).map(|c| glam::Vec2::new(c[0], c[1]))).collect())
        };
        w.formation = polyline("caravanFormation").unwrap_or_else(|| vec![glam::Vec2::ZERO, glam::Vec2::new(0.0, -4.0)]);
        w.team_formations = game
            .prototype_names()
            .filter_map(|n| {
                let formation = game.prototype_chain(n).iter().find_map(|p| p.child("Formation"))?.attr("Prototype")?.to_string();
                Some((n.to_ascii_lowercase(), polyline(&formation)?))
            })
            .collect();
        w.classes = game.prototype_names().map(|n| (n.to_ascii_lowercase(), game.prototype_attr(n, "Class").unwrap_or("").to_string())).collect();
        w.default_parts = Rc::new(
            game.prototype_names()
                .filter_map(|n| {
                    let mut parts: Vec<(String, String)> = crate::generator::default_parts(game, n).into_iter().filter(|(_, p)| !p.is_empty()).collect();
                    parts.sort();
                    (!parts.is_empty()).then(|| (n.to_ascii_lowercase(), parts))
                })
                .collect(),
        );
        w.slot_trees = Rc::new(game.prototype_names().map(|n| (n.to_ascii_lowercase(), crate::generator::slots(game, n))).filter(|(_, s)| !s.is_empty()).collect());
        w.load_points = Rc::new(game.prototype_names().map(|n| (n.to_ascii_lowercase(), crate::generator::load_points(game, n))).filter(|(_, l)| !l.is_empty()).collect());
        w.mass_defaults = Rc::new(game.prototype_names().map(|n| (n.to_ascii_lowercase(), game.prototype_f32(n, "Mass").unwrap_or(1.0))).collect());
        w.initial_bindings = crate::input::Bindings::load(game);
        for proto in game.prototype_names() {
            let class = game.prototype_attr(proto, "Class").unwrap_or("");
            for (id, name) in crate::script::api::property_entries(class) {
                if let Some(value) = game.prototype_attr(proto, name) { w.property_defaults.insert((proto.to_ascii_lowercase(), id), value.into()); }
            }
        }
        w.submarine_prototypes = game.prototype_names().filter(|n| game.prototype_attr(n, "Class") == Some("Submarine"))
            .map(|n| (n.to_ascii_lowercase(), crate::script::submarine_api::Props::load(game, n))).collect();
        w.intersection_radii = game.prototype_names().filter_map(|n| game.prototype_f32(n, "IntersectionRadius").map(|r| (n.to_ascii_lowercase(), r))).collect();
        w.prefab_children = game
            .prototype_names()
            .filter(|n| game.prototype_attr(n, "Class") == Some("ObjPrefab"))
            .filter_map(|n| {
                let infos = game.prototype_chain(n).iter().find_map(|p| p.child("ObjInfos"))?;
                let children = infos
                    .children_named("ObjInfo")
                    .filter_map(|i| {
                        let v3 = |k: &str| i.attr_floats(k).filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2])).unwrap_or(Vec3::ZERO);
                        Some(PrefabChild {
                            prototype: i.attr("Prototype")?.to_string(),
                            model: i.attr("ModelName").map(str::trim).filter(|m| !m.is_empty()).map(str::to_ascii_lowercase),
                            scale: i.attr_f32("Scale").unwrap_or(1.0),
                            rel_pos: v3("RelPos"),
                            rel_rot: crate::level::parse_rot(i.attr_floats("RelRot")),
                        })
                    })
                    .collect();
                Some((n.to_ascii_lowercase(), children))
            })
            .collect();
        // Пешеходы (`PhysicUnitPrototypeInfo::LoadFromXML`): `TurnSpeed` — в градусах.
        let d = crate::walkers::Props::default();
        w.walker_props = game
            .prototype_names()
            .filter(|n| game.prototype_attr(n, "Class") == Some("PhysicUnit"))
            .map(|n| {
                let f = |k: &str, v: f32| game.prototype_f32(n, k).unwrap_or(v);
                (n.to_ascii_lowercase(), crate::walkers::Props { walk_speed: f("WalkSpeed", d.walk_speed), turn_speed: f("TurnSpeed", 1.0).to_radians(), max_stand: f("MaxStandTime", d.max_stand) })
            })
            .collect();
        let scene = crate::level::read_scene(game, &crate::level::map_file(map_dir, "dynamicscene.xml")).ok();
        w.dynamic = crate::dynquests::Manager::load(game, map_dir, scene.as_ref());
        w.schwarz_money = game.config_str("cp_schwarzIncludesMoney").is_none_or(|v| !matches!(v.trim(), "no" | "0" | "false"));
        w.pad_ids(first_id);
        // Сцена сейва несёт номера объектов (`ObjectId`, `LastId`): места под них — заранее, объекты
        // встают на свои номера, новые идут после.
        if let Some(doc) = scene.as_ref() {
            fn max_id(e: &xml::Element) -> i64 {
                let own = e.attr("ObjectId").and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(-1);
                e.children.iter().map(max_id).fold(own, i64::max)
            }
            // `LastId` бывает и в сцене самой карты (r1m1) — сейв узнаётся по номерам объектов.
            let last = doc.attr("LastId").and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(-1);
            let own = max_id(doc);
            let top = own.max(last);
            if top >= 0 {
                w.pad_ids(first_id.max(top as usize + 1));
            }
            w.from_save = own >= 0;
        }
        if let Some(doc) = scene.as_ref() {
            w.collect(game, doc, None);
        }
        let unmarked = std::mem::take(&mut w.unmarked_gadgets);
        crate::gadgets::convert_summed(&mut w, &unmarked);
        // Люди (`Npc`) в оригинале бессмертны и неубираемы: пропавший из сейва человек — след своей
        // ошибки, и его возвращает сцена карты (#61: без `Set_Bar_Customer1` триггер выезда к Оракулу
        // умирал ошибкой скрипта, и окно переезда больше не появлялось).
        if w.from_save {
            if let Ok(doc) = xml::load(&crate::level::map_file(map_dir, "dynamicscene.xml")) {
                fn npcs<'a>(e: &'a xml::Element, parent: Option<&'a str>, game: &Game, out: &mut Vec<(&'a str, Option<&'a str>, &'a xml::Element)>) {
                    for o in e.children_named("Object") {
                        let name = o.attr("Name").unwrap_or("");
                        if !name.is_empty() && game.prototype_attr(o.attr("Prototype").unwrap_or(""), "Class") == Some("Npc") {
                            out.push((name, parent, o));
                        }
                        npcs(o, Some(name), game, out);
                    }
                }
                let mut all = Vec::new();
                npcs(&doc, None, game, &mut all);
                for (name, parent, node) in all {
                    if w.find_present(name).is_some() {
                        continue;
                    }
                    let Some(p) = parent.and_then(|n| w.find_present(n)) else { continue };
                    let mut wrap = xml::Element::new("Objects");
                    wrap.children.push(node.clone());
                    w.collect(game, &wrap, Some(p));
                    println!("человек '{name}' возвращён на карту: в сейве его не было");
                }
            }
        }
        w.hire_barmen(game);
        // `ExternalPaths::Load`: путь без имени и повтор имени пропускаются.
        if let Ok(doc) = xml::load(&crate::level::map_file(map_dir, "external_paths.xml")) {
            for p in doc.children_named("Path") {
                let Some(name) = p.attr("Name").map(str::trim).filter(|n| !n.is_empty()) else { continue };
                let points = p.children_named("Point").filter_map(|pt| pt.attr_floats("coord").filter(|c| c.len() >= 2).map(|c| glam::Vec2::new(c[0], c[1]))).collect();
                w.external_paths.entry(name.to_string()).or_insert(points);
            }
        }
        // Пути пешеходов сцены (`PhysicUnit::SetPropertyById(77)`, `PathsNames`): слова через `(), ;\t` — пути карты;
        // нынешний из них выбирается в первом шаге (`Walker::update`), ход из сейва (`Runtime`) — поверх.
        let walkers: Vec<i32> = w.walkers.keys().copied().collect();
        for id in walkers {
            let names = w.src.get(&id).and_then(|n| n.attr("PathsNames")).unwrap_or("").to_string();
            for name in names.split(|c: char| "(), ;\t".contains(c)).filter(|t| !t.is_empty()) {
                let path = w.external_paths.get(name).cloned().unwrap_or_default();
                let added = w.walkers.get_mut(&id).is_some_and(|wk| wk.add_path(name, &path));
                if !added {
                    println!("Error: path '{name}' не добавлен пешеходу {}", w.entities[id as usize].name);
                }
            }
            if let (Some(rt), Some(wk)) = (w.saved_walkers.remove(&id), w.walkers.get_mut(&id)) {
                // Как SetWalkPathByName при загрузке оригинала: путь мог быть назначен скриптом.
                if let Some(name) = rt.attr("CurPathName").map(str::trim) {
                    if let Some(path) = w.external_paths.get(name) {
                        wk.add_path(name, path);
                    }
                }
                wk.load_runtime(&rt);
            }
        }
        for (&id, node) in &w.src {
            if !w.get(id).is_some_and(|e| crate::script::is_kind_of(&e.class, "SimplePhysicObj")) { continue }
            if let Some(mass) = node.attr_f32("Mass") {
                w.body_masses.insert(id, mass);
                w.commands.push(Command::Body(id, BodyProperty::Mass(mass)));
            }
            if let Some(rt) = node.child("Runtime") {
                for (name, angular) in [("LinearVelocity", false), ("AngularVelocity", true)] {
                    if let Some(v) = rt.attr_floats(name).filter(|v| v.len() >= 3) {
                        let v = Vec3::new(v[0], v[1], v[2]);
                        w.commands.push(if angular { Command::Body(id, BodyProperty::AngularVelocity(v)) } else { Command::Velocity(id, v) });
                    }
                }
            }
        }
        // Ящик сцены берёт своих детей на склад (`Chest::AddChild`).
        let chests: Vec<i32> = w.entities.iter().filter(|e| e.kind == Kind::Chest).map(|e| e.id).collect();
        for chest in chests {
            for child in w.entities[chest as usize].children.clone() {
                // Предметы из склада сейва уже лежат на своих клетках.
                if w.entities[child as usize].holder == Some(chest) {
                    continue;
                }
                w.repo_add_object(chest, child);
            }
        }
        w
    }

    fn collect(&mut self, game: &Game, node: &xml::Element, parent: Option<i32>) {
        for obj in node.children_named("Object") {
            let prototype = obj.attr("Prototype").unwrap_or("").to_string();
            // Триггер в сцене бывает только в сейве (`Trigger::SaveToXML`): сам триггер — из
            // `triggers.xml` карты, из сейва — его ход и переменные.
            // Следы машины — не объект реестра у движка: записи уходят бою (`Drive` кладёт их машине).
            if prototype.eq_ignore_ascii_case("someRecollection") {
                let rt = obj.child("Runtime");
                let vehicle = rt.and_then(|r| r.attr("VehicleId")).and_then(|v| v.trim().parse().ok()).unwrap_or(-1);
                let items = rt
                    .and_then(|r| r.child("Items"))
                    .map_or(Vec::new(), |l| {
                        l.children_named("Item")
                            .filter_map(|i| {
                                let p = i.attr_floats("Position").filter(|p| p.len() >= 3)?;
                                Some((i.attr_f32("Time")? as f64, Vec3::new(p[0], p[1], p[2])))
                            })
                            .collect()
                    });
                self.saved_recollections.push((vehicle, items));
                continue;
            }
            if prototype.eq_ignore_ascii_case("trigger") {
                self.saved_triggers.insert(obj.attr("Name").unwrap_or("").to_string(), crate::save::trigger_state(obj));
                continue;
            }
            let class = game.prototype_attr(&prototype, "Class").unwrap_or("").to_string();
            let pos = obj.attr_floats("Pos").filter(|v| v.len() >= 3).map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], v[2]));
            let rot = obj.attr_floats("Rot").filter(|v| v.len() >= 4).map_or(Quat::IDENTITY, |v| Quat::from_xyzw(v[0], v[1], v[2], v[3]).normalize());
            let kind = kind_of_class(&class);
            // Модель пустышки (`DummyObject::_GetPropertyInternal`, свойство 44 `ModelName`).
            let model = obj.attr("ModelName").filter(|m| !m.is_empty() && class == "DummyObject").map(str::to_ascii_lowercase);
            // Узел `SgNodeObj` (`SetPropertyById` 44 `ModelFile` → `SetSgNode`).
            let model = model.or_else(|| obj.attr("ModelFile").map(str::trim).filter(|m| !m.is_empty() && class == "SgNodeObj").map(str::to_ascii_lowercase));
            self.own_id(obj);
            let dq = class.starts_with("DynamicQuest");
            let id = self.add(Entity {
                id: 0,
                name: obj.attr("Name").unwrap_or("").to_string(),
                radius: obj.attr_f32("Radius").or_else(|| game.prototype_f32(&prototype, "Radius")).unwrap_or(0.0),
                prototype,
                class,
                belong: obj.attr("Belong").and_then(|b| b.trim().parse().ok()).unwrap_or(-1),
                pos,
                rot,
                parent,
                children: Vec::new(),
                kind,
                alive: true,
                health: None,
                money: obj.attr("Money").and_then(|m| m.trim().parse().ok()).unwrap_or(0),
                size: Vec3::splat(2.0),
                model,
                // Свойство 7 `NodeScale` (`SgNodeObj::SetScale`, `SimplePhysicObj::m_scale`): артефакт Оракула 0,35.
                scale: obj.attr_f32("NodeScale").unwrap_or(1.0),
                destination: None,
                moving: false,
                holder: None,
                slot: None,
                // Свойство `Skin` узла, поверх — `SkinNumber` сейва (`PhysicObj::LoadRuntimeValues`).
                skin: obj.attr("SkinNumber").or_else(|| obj.attr("Skin")).and_then(|s| s.trim().parse().ok()).unwrap_or(0),
            });
            if let Some(exit) = obj.attr("ExitLocation").map(str::trim).filter(|x| !x.is_empty()) {
                self.exit_locations.insert(id, exit.to_string());
            }
            if let Some(a) = obj.attr("PassageAddress").map(str::trim).filter(|a| !a.is_empty()) {
                // `Tokenize(…, "(), ;	")`: ровно два слова, иначе адрес сбрасывается.
                if a.split(|c: char| "(), ;	".contains(c)).filter(|t| !t.is_empty()).count() == 2 {
                    self.passages.insert(id, a.to_string());
                }
            }
            let flag = |a: &str| obj.attr(a).map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true"));
            if flag("PassageActive") == Some(false) {
                self.passage_off.insert(id);
            }
            if flag("Active") == Some(false) {
                self.inactive.insert(id);
            }
            if flag("IsRuined") == Some(true) {
                self.ruined.insert(id);
            }
            if let Some(rt) = obj.child("Runtime").filter(|_| !self.entities[id as usize].name.is_empty()) {
                let n = rt.attr("ConnectedRopesNum").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                let ropes: Vec<i32> = (0..n).filter_map(|i| rt.attr(&format!("ConnectedRope_{i}")).and_then(|v| v.trim().parse().ok())).collect();
                if !ropes.is_empty() {
                    let name = self.entities[id as usize].name.to_ascii_lowercase();
                    self.rope_links.insert(name, ropes);
                }
            }
            // `Location::LoadRuntimeValues`: кто был внутри (`InsideId`) — им заново не въезжать.
            if kind == Kind::Location {
                if let Some(rt) = obj.child("Runtime") {
                    self.saved_inside.extend(rt.children_named("InsideId").filter_map(|i| i.attr("Id")?.trim().parse().ok()).map(|o| (id, o)));
                }
            }
            if kind == Kind::Chest {
                if let Some(l) = obj.child("Runtime").and_then(|r| r.attr_f32("ChestLifeTime")) {
                    self.chest_life.insert(id, l);
                }
            }
            if kind == Kind::Player && self.player.is_none() {
                self.player = Some(id);
                self.players.insert(0, id);
                if let Some(n) = obj.child("Runtime").and_then(|r| r.attr("NumVehicleWithoutName")).and_then(|v| v.trim().parse().ok()) {
                    self.vehicles_without_name = n;
                }
            }
            if self.entities[id as usize].class == "Town" {
                let vehicles = game.prototype_attr(&self.entities[id as usize].prototype, "Vehicles").unwrap_or("").to_string();
                self.dynamic.add_town(id, obj, &vehicles);
            }
            if self.entities[id as usize].class == "Workshop" {
                self.load_counters(game, obj, id);
            }
            if self.entities[id as usize].class == "NPCMotionController" {
                self.controllers.insert(id, crate::companions::Controller::from_runtime(obj.child("Runtime")));
            }
            // Крейсерская скорость (`CruisingSpeed` хода). `MaxSpeed`/`MaxTorque` узла `CABIN` читает `load_saved`:
            // там известно, чьи части — объекты реестра (у них эти атрибуты — обычные свойства части, `load_props`).
            if matches!(self.entities[id as usize].kind, Kind::Vehicle(_)) {
                if let Some(cruising) = obj.child("Runtime").and_then(|r| r.attr_f32("CruisingSpeed")) {
                    self.speeds.entry(id).or_default().cruising = Some(cruising);
                }
            }
            if obj.child("Runtime").and_then(|r| r.attr("CanBeDistractedFromMoving")).is_some_and(|v| matches!(v.trim(), "1" | "true")) {
                self.distractable.insert(id);
            }
            if obj.child("Runtime").and_then(|r| r.attr("ImmortalMode")).is_some_and(|v| matches!(v.trim(), "1" | "true")) {
                self.immortal.insert(id);
            }
            self.src.insert(id, crate::save::strip(obj));
            if let Some(rt) = obj.child("Runtime").filter(|_| self.walkers.contains_key(&id)) {
                self.saved_walkers.insert(id, rt.clone());
            }
            if let Some(ai) = obj.child("AI") {
                self.saved_ais.insert(id, ai.clone());
            }
            if crate::script::is_team(&self.entities[id as usize].class) && obj.child("Runtime").and_then(|r| r.attr("Frozen")).is_some_and(|v| matches!(v.trim(), "1" | "true")) {
                self.frozen_teams.insert(id);
            }
            if crate::script::is_team(&self.entities[id as usize].class) && (obj.child("Runtime").is_some() || obj.child("Path").is_some()) {
                let mut t = obj.clone();
                t.children.retain(|c| c.name != "Object");
                self.saved_teams.insert(id, t);
            }
            let class = self.entities[id as usize].class.as_str();
            if class == "StaticAutoGun" {
                let e = &mut self.entities[id as usize];
                let max = game.prototype_f32(&e.prototype, "MaxHealth").unwrap_or(100.0).max(0.0);
                let dead = obj.attr("Flags").and_then(|f| f.trim().parse::<u32>().ok()).is_some_and(|f| f & 8 != 0);
                let health = if dead { 0.0 } else { obj.child("Runtime").and_then(|r| r.attr_f32("Health")).unwrap_or(max).clamp(0.0, max) };
                e.health = Some((health, max));
                e.alive = health > 0.0;
            }
            let class = self.entities[id as usize].class.as_str();
            // Ход боссов и их подчинённых (груз крана, станции и дроны тарелки) и кукол.
            if (crate::script::is_boss(class) || matches!(class, "BossMetalArmLoad" | "Boss04Station" | "Boss04Drone" | "JointedObj" | "CompositeObj")) && (obj.child("Runtime").is_some() || obj.child("Parts").is_some_and(|p| !p.children.is_empty())) {
                let mut b = obj.clone();
                b.children.retain(|c| c.name == "Runtime" || c.name == "Parts");
                self.saved_bosses.insert(id, b);
            }
            self.load_saved(game, obj, id);
            if obj.attr("OpenGateToPlayer").is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false")) {
                self.closed_gates.insert(id);
            }
            if dq {
                let proto = self.entities[id as usize].prototype.clone();
                self.dynamic.load_saved(id, &proto, obj);
            }
            // Гаджет машины (`Vehicle::AddChild`: в `m_gadgets` по `SlotNum`). В сейве правки уже в свойствах частей; в
            // сцене новой игры их накладывает постановка частей (`gadgets::apply_loaded`, №325).
            if self.entities[id as usize].class == "Gadget" {
                if let (Some(p), Some(slot)) = (parent, obj.attr("SlotNum").and_then(|v| v.trim().parse::<i32>().ok()).filter(|&s| s >= 0)) {
                    if matches!(self.entities.get(p as usize).map(|e| &e.kind), Some(Kind::Vehicle(_))) {
                        self.gadgets.entry(p).or_default().insert(slot, id);
                        if !self.from_save || obj.attr(crate::netsave::FRESH_START).is_some() {
                            crate::gadgets::apply_loaded(self, p, id);
                        } else if obj.attr(crate::gadgets::STACK_MARK).is_none() {
                            self.unmarked_gadgets.insert(id);
                        }
                    }
                }
            }
            if self.entities[id as usize].class == "Npc" {
                let num = |a: &str| obj.attr(a).and_then(|v| v.trim().parse::<i64>().ok());
                let npc = Npc {
                    barman: obj.attr("NpcType").is_some_and(|t| t == "BARMAN"),
                    hello: obj.attr("helloReplyNames").map_or(Vec::new(), |s| s.split_whitespace().map(str::to_string).collect()),
                    spoken: num("SpokenCount").unwrap_or(0) as i32,
                    model: obj.attr("ModelName").unwrap_or("").to_string(),
                    skin: num("skin").unwrap_or(0) as u32,
                    cfg: num("cfg").unwrap_or(0) as u32,
                };
                self.npcs.insert(id, npc);
            }
            let fill_start_tank = obj.attr(crate::netsave::FRESH_START).is_some() && !self.fuel.contains_key(&id);
            self.collect(game, obj, Some(id));
            // Гость пропускает вступление, которое в nektomod заправляет машину. Ёмкость уже учитывает гаджет бака.
            if fill_start_tank {
                if let Some(chassis) = self.part_in(id, "CHASSIS") {
                    let max = crate::affix::get(self, chassis, crate::affix::MAX_FUEL).max(0.0);
                    self.fuel.insert(id, (max, max));
                }
            }
            // Машина игрока из сцены или сейва входит через `Player::AddChild`: безымянная получает имя
            // `PlayerVehicle_<игрок>_<n>` по счётчику, уже прочитанному из `Runtime`. Без имени скрипты её не находят
            // (r3m2: `GetName` прежней машины → `GarVehName`, обратно со Scout'а не пересесть).
            if kind == Kind::Player {
                if let Some(v) = self.player_vehicle_of(id) {
                    self.name_player_vehicle_of(id, v);
                }
            }
            self.collect_trailer(game, obj, id);
        }
    }

    /// То, что сейв пишет у объекта поверх сцены карты (`Obj::LoadFromXML` полного сейва): свойства,
    /// отличные от прототипа, аффиксы, квестовые предметы игрока, части машины (`Parts`: гнездо, прототип,
    /// прочность; у шасси — здоровье и бак, у орудия — патроны) и склад (`Repository`: предметы на своих
    /// клетках).
    fn load_saved(&mut self, game: &Game, obj: &xml::Element, id: i32) {
        // src хранит strip(obj) БЕЗ Parts. Патроны надо брать из исходного узла до strip,
        // включая машины ИИ, у которых части пока не материализованы в реестре.
        if let Some(parts) = obj.child("Parts") {
            for part in &parts.children {
                let rt = part.child("Runtime").or_else(|| part.child("Parts")?.children.first()?.child("Runtime"));
                let Some(rt) = rt else { continue };
                let (Some(charge), Some(pool)) = (rt.attr("ShellsInCurrentCharge"), rt.attr("ShellsInPool")) else { continue };
                let (Ok(charge), Ok(pool)) = (charge.trim().parse::<u32>(), pool.trim().parse::<u32>()) else { continue };
                let state = rt.attr("ChargeState").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
                let elapsed = rt.attr_f32("CurrentReChargingTime").unwrap_or(0.0);
                self.gun_runtime.insert((id, part.name.clone()), GunRuntime { charge, pool, state, elapsed });
                for (property,value) in [(GunProperty::Charge,charge as i32),(GunProperty::Pool,pool as i32),(GunProperty::State,state)] {
                    self.commands.push(Command::GunState(id,part.name.clone(),property,value));
                }
            }
        }
        self.load_props(obj, id);
        if let Some(q) = obj.child("QuestItems").and_then(|q| q.attr("PrototypeNames")) {
            self.quest_items = q.split_whitespace().map(str::to_string).collect();
        }
        // Части в реестре — только у машины игрока (у чужих машин их там нет: бой собирает их по
        // `<Parts>` сцены — `level::scene_parts`) и у оставленной им машины: части объектами (`ObjectId`), группировка
        // игрока (Scout на r3m2, `g_Player:AddChild`). Без этого после загрузки её части собирались по прототипам — без
        // аффиксов и прочности, а склад раскладывался по чужому кузову (№63). Машины ИИ из сейва оригинала (там
        // `ObjectId` у всех частей) — другой группировки.
        let e = &self.entities[id as usize];
        let left = obj.child("Parts").is_some_and(|p| p.children.iter().any(|c| c.attr("ObjectId").is_some()));
        let mine = e.parent.and_then(|p| self.get(p)).is_some_and(|p| p.prototype.eq_ignore_ascii_case("player"));
        // У оригинала части любой машины — объекты (`ComplexPhysicObj::LoadFromXML`): свойства из атрибутов узла
        // части, аффиксы, правки гаджетов. У нас части машины ИИ — по прототипам в бою, пока её не отличить от
        // прототипа; отличимая (свойства или аффиксы частей в сцене, гаджеты-дети сцены новой игры) — с частями в
        // реестре, как оставленная (№327: сцены модов и сейвы оригинала с изменёнными машинами ИИ).
        let tuned = obj.child("Parts").is_some_and(|p| p.children.iter().any(|c| self.part_node_tuned(c)));
        let gadgeted = !self.from_save && obj.children_named("Object").any(|c| c.attr("SlotNum").is_some() && c.attr("Prototype").and_then(|p| self.classes.get(&p.to_ascii_lowercase())).is_some_and(|k| k == "Gadget"));
        let vehicle = matches!(e.kind, Kind::Vehicle(_)) && (left || mine || tuned || gadgeted);
        if vehicle && !mine {
            self.left_vehicles.insert(id);
        }
        // Скорость кабины (`MaxSpeed`/`MaxTorque` узла `CABIN`) — в `speeds` только у чужих машин: их части собираются
        // по прототипам (`level::scene_parts`), иначе заданная скриптом скорость (`Vehicle::SetMaxSpeed`) потеряется.
        // У машин игрока это обычные свойства части-объекта: их уже прочитал `load_props`, а дубль в `speeds`
        // перекрывал бы бой (№65: гаджет/новая кабина меняли свойства, а ехала машина по старому числу).
        if matches!(self.entities[id as usize].kind, Kind::Vehicle(_)) && !vehicle {
            if let Some(cabin) = obj.child("Parts").and_then(|p| p.child("CABIN")) {
                let sp = self.speeds.entry(id).or_default();
                sp.cabin_speed = cabin.attr_f32("MaxSpeed");
                sp.cabin_torque = cabin.attr_f32("MaxTorque");
            }
        }
        // Нет узла `Parts` — все гнёзда по прототипу (`ComplexPhysicObj::LoadFromXML` перебирает гнёзда прототипа).
        let no_parts = xml::Element::new("Parts");
        if let (true, Some(parts)) = (vehicle, obj.child("Parts").or(Some(&no_parts))) {
            let mut basket = None;
            for p in &parts.children {
                let present = p.attr("present").is_some_and(|v| matches!(v.trim(), "1" | "yes" | "true"));
                let Some(proto) = p.attr("Prototype").filter(|_| present) else { continue };
                self.own_id(p);
                let part = self.create(proto);
                self.adopt(id, part);
                self.entities[part as usize].slot = Some(p.name.clone());
                self.entities[part as usize].belong = self.entities[id as usize].belong;
                self.load_props(p, part);
                self.src.insert(part, crate::save::strip(p));
                if p.name.eq_ignore_ascii_case("BASKET") {
                    basket = Some(proto.to_string());
                }
                let rt = p.child("Runtime");
                // Составное орудие: патроны — у первой половинки (`CompoundGun::_GetFirstGun`), прочность — сумма их
                // (`GetDurability`); сейв игры пишет их только в половинках (`CompoundVehiclePart::SaveToXML`).
                let halves: Vec<&xml::Element> = p.child("Parts").map_or(Vec::new(), |ps| ps.children.iter().filter(|h| h.attr("present").is_none_or(|v| matches!(v.trim(), "1" | "yes" | "true"))).collect());
                let first_rt = halves.first().and_then(|h| h.child("Runtime"));
                let num = |k: &str| rt.and_then(|r| r.attr_f32(k)).or_else(|| p.attr_f32(k)).or_else(|| first_rt.and_then(|r| r.attr_f32(k)));
                if !halves.is_empty() && p.attr("Durability").is_none() {
                    let sum = |k: &str| halves.iter().filter_map(|h| h.attr_f32(k)).sum::<f32>();
                    let (now, max) = (sum("Durability"), sum("MaxDurability"));
                    if max > 0.0 {
                        self.entities[part as usize].health = Some((now, max));
                    }
                }
                if self.entities[part as usize].class == "Chassis" {
                    let max = p.attr_f32("MaxHealth").or_else(|| game.prototype_f32(proto, "MaxHealth")).unwrap_or(1.0);
                    if let Some(h) = num("Health") {
                        self.entities[id as usize].health = Some((h, max));
                    }
                    if let Some(f) = num("Fuel") {
                        let max = p.attr_f32("MaxFuel").or_else(|| game.prototype_f32(proto, "MaxFuel")).unwrap_or(f);
                        self.fuel.insert(id, (f, max));
                    }
                }
                if let (Some(charge), Some(pool)) = (num("ShellsInCurrentCharge"), num("ShellsInPool")) {
                    self.props.entry(part).or_default().shells = Some((pool as u32, charge as u32));
                }
                if num("ChargeState") == Some(1.0) {
                    self.props.entry(part).or_default().charging = Some(num("CurrentReChargingTime").unwrap_or(0.0));
                }
                if let Some(state) = num("ChargeState") {
                    self.props.entry(part).or_default().gun_state = Some((state as i32, num("CurrentReChargingTime").unwrap_or(0.0)));
                }
            }
            // Гнездо, которого в `Parts` нет вовсе, — часть прототипа (`ComplexPhysicObj::LoadFromXML`); с
            // `present="0"` — пусто. Полный сейв пишет все гнёзда, по нему недостающее не заводится.
            if !self.from_save {
                let proto = self.entities[id as usize].prototype.clone();
                let mut defaults: Vec<(String, String)> = crate::generator::default_parts(game, &proto).into_iter().collect();
                defaults.sort();
                for (slot, part_proto) in defaults {
                    if parts.children.iter().any(|c| c.name.eq_ignore_ascii_case(&slot)) || part_proto.is_empty() {
                        continue;
                    }
                    let part = self.create(&part_proto);
                    self.adopt(id, part);
                    self.entities[part as usize].slot = Some(slot.clone());
                    self.entities[part as usize].belong = self.entities[id as usize].belong;
                    if slot.eq_ignore_ascii_case("BASKET") {
                        basket = Some(part_proto.clone());
                    }
                }
            }
            if basket.is_some() {
                self.set_basket(id, basket.as_deref());
            }
        }
        if let Some(repo) = obj.child("Repository") {
            for it in repo.children_named("Item") {
                let Some(proto) = it.attr("Prototype").filter(|p| self.classes.contains_key(&p.to_ascii_lowercase())) else { continue };
                self.own_id(it);
                let item = self.create(proto);
                if let Some(b) = it.attr("Belong").and_then(|b| b.trim().parse().ok()) {
                    self.entities[item as usize].belong = b;
                }
                if !it.attr("Name").unwrap_or("").is_empty() {
                    self.entities[item as usize].name = it.attr("Name").unwrap().to_string();
                }
                self.load_props(it, item);
                self.src.insert(item, crate::save::strip(it));
                let Some(ri) = self.repo_item(item) else { continue };
                let at = (it.attr_f32("PosX").map_or(-1, |v| v as i32), it.attr_f32("PosY").map_or(-1, |v| v as i32));
                let Some(r) = self.repos.get_mut(&id) else { continue };
                let placed = (at.0 >= 0 && at.1 >= 0 && r.put_at(crate::repository::Item { origin: at, ..ri })) || r.put(ri, 0);
                if placed {
                    self.entities[item as usize].holder = Some(id);
                    if self.entities[id as usize].kind == Kind::Chest {
                        self.adopt(id, item);
                    }
                } else {
                    self.remove(item);
                }
            }
        }
    }

    /// Узел части в `<Parts>` несёт то, чего у прототипа нет: свойство (кроме прочности — её бой берёт и так) или аффикс
    /// (№327). Те же правила, что у `load_props`.
    fn part_node_tuned(&self, part: &xml::Element) -> bool {
        use crate::affix::{DURABILITY, FUEL, HEALTH, MAX_DURABILITY};
        if part.attr("present").is_some_and(|v| !matches!(v.trim(), "1" | "yes" | "true")) {
            return false;
        }
        let Some(proto) = part.attr("Prototype") else { return false };
        let class = |p: &str| self.classes.get(&p.to_ascii_lowercase()).cloned().unwrap_or_default();
        let (own, first) = (class(proto), self.items.compound_parts(proto).first().map(|(_, p)| class(p)));
        let property = part.attrs.iter().any(|(k, v)| {
            let id = crate::affix::property_id(&own, k).or_else(|| crate::affix::property_id(first.as_deref()?, k));
            id.is_some_and(|id| !matches!(id, DURABILITY | MAX_DURABILITY | HEALTH | FUEL)) && v.trim().parse::<f32>().is_ok()
        });
        property || part.child("Prefix").is_some() || part.child("Suffix").is_some()
    }

    /// Свойства частей машины в реестре отличны от прототипов (свойства, аффиксы, гаджеты): бою, собравшему её по
    /// прототипам, — пересобрать по реестру (№327).
    pub fn parts_tuned(&self, vehicle: i32) -> bool {
        self.parts_of(vehicle).values().any(|p| self.props.get(p).is_some_and(|pr| !pr.values.is_empty()))
    }

    /// Свойства объекта из его узла (имена свойств класса, `Durability` — прочность) и аффиксы
    /// (`AffixesWasApplied`, `Prefix`, `Suffix`) — как записаны, без случайностей.
    pub(crate) fn load_props(&mut self, obj: &xml::Element, id: i32) {
        let class = self.entities[id as usize].class.clone();
        let proto = self.entities[id as usize].prototype.clone();
        let (mut cur, mut max) = (None, None);
        for (k, v) in &obj.attrs {
            // Runtime составной установки хранит общие значения её половинок, как и бой.
            let pid = crate::affix::property_id(&class, k).or_else(|| {
                let (_, first) = self.items.compound_parts(&proto).first()?;
                crate::affix::property_id(self.classes.get(&first.to_ascii_lowercase())?, k)
            });
            let Some(pid) = pid else { continue };
            let Ok(v) = v.trim().parse::<f32>() else { continue };
            match pid {
                crate::affix::DURABILITY => cur = Some(v),
                crate::affix::MAX_DURABILITY => max = Some(v),
                // Здоровье и бак шасси — у машины (`load_saved`).
                crate::affix::HEALTH | crate::affix::FUEL => {}
                _ => {
                    self.props.entry(id).or_default().values.insert(pid, v);
                }
            }
        }
        if cur.is_some() || max.is_some() {
            let (c0, m0) = self.entities[id as usize].health.unwrap_or((0.0, 0.0));
            let m = max.unwrap_or(m0);
            self.entities[id as usize].health = Some((cur.unwrap_or(c0).min(m.max(0.0)), m));
        }
        if obj.attr("AffixesWasApplied").is_some_and(|v| v.trim() == "1") {
            self.props.entry(id).or_default().applied = true;
        }
        for (tag, prefix) in [("Prefix", true), ("Suffix", false)] {
            for a in obj.children_named(tag) {
                let name = a.attr("name").unwrap_or("");
                let resource = a.attr("targetResource").map(str::to_string).or_else(|| self.items.resource_of(&proto).map(str::to_string)).unwrap_or_default();
                if let Some(aid) = self.affixes.find(&self.items.resources, name, &resource) {
                    let p = self.props.entry(id).or_default();
                    if prefix { p.prefixes.push(aid) } else { p.suffixes.push(aid) }
                }
            }
        }
    }

    /// Прилавки здания из сцены (`Workshop::LoadFromXML`): узел на каждый вид, предметы — на свои
    /// клетки, а если место занято — на первое свободное (сцена карты это разрешает); не влезший
    /// пропадает. Прилавок орудий сортируется по типу ресурса, и у магазина он есть всегда.
    /// Машина на продажу (`Vehicles`) — объект машины с частями прототипа, поверх — части из её
    /// `<Parts>` в сцене (`Vehicle::LoadFromXML`), с полным здоровьем и баком; в мир она не ставится.
    fn load_counters(&mut self, game: &Game, node: &xml::Element, building: i32) {
        for counter in Counter::ALL {
            let Some(n) = node.child(counter.node()) else { continue };
            let id = self.new_counter(building, counter);
            for item in n.children_named("Item") {
                self.load_counter_item(game, counter, id, item);
            }
            if counter == Counter::GunsAndGadgets {
                self.repos.get_mut(&id).unwrap().set_sorted(true);
            }
        }
        // Сейв (`Workshop::LoadRuntimeValues`): исходные предметы — списком номеров.
        if let Some(list) = node.child("Runtime").and_then(|r| r.attr("OriginalObjectsInRepository")) {
            self.original_stock.insert(building, list.split_whitespace().filter_map(|v| v.parse().ok()).collect());
        }
        let proto = &self.entities[building as usize].prototype;
        let shop = node.attr("BuildingType").or_else(|| game.prototype_attr(proto, "BuildingType")).is_some_and(|t| t.trim().eq_ignore_ascii_case("shop"));
        if shop && !self.counters.contains_key(&(building, Counter::GunsAndGadgets)) {
            let id = self.new_counter(building, Counter::GunsAndGadgets);
            self.repos.get_mut(&id).unwrap().set_sorted(true);
        }
    }

    /// Предмет прилавка из узла `Item` (сцена карты, сейв, прилавки хоста по сети — `netshop`): объект с частями или
    /// свойствами — на свою клетку, а занята — на первую свободную; не влез — пропадает.
    fn load_counter_item(&mut self, game: &Game, counter: Counter, id: i32, item: &xml::Element) {
        let Some(proto) = item.attr("Prototype").filter(|p| self.classes.contains_key(&p.to_ascii_lowercase())) else { return };
        let obj = if counter == Counter::Vehicles {
            // Части — `<Part id Prototype>` сцены карты или узлы-гнёзда сейва (`<CABIN present Prototype>`).
            let over: Vec<(String, String)> = item.child("Parts").map_or(Vec::new(), |ps| {
                ps.children
                    .iter()
                    .filter_map(|p| {
                        let slot = if p.name.eq_ignore_ascii_case("Part") { p.attr("id")? } else { p.name.as_str() };
                        Some((slot.to_string(), p.attr("Prototype")?.to_string()))
                    })
                    .collect()
            });
            self.own_id(item);
            self.part_ids = item
                .child("Parts")
                .map_or(HashMap::new(), |ps| ps.children.iter().filter_map(|p| Some((p.name.to_ascii_uppercase(), p.attr("ObjectId")?.trim().parse().ok()?))).collect());
            let v = crate::garage::create_vehicle(game, self, proto, &over);
            self.part_ids.clear();
            // Машина игрока, проданная мастерской со своим прицепом (№333): прицеп лежит в её узле и ждёт её выкупа.
            if v >= 0 {
                self.collect_trailer(game, item, v);
            }
            v
        } else {
            self.own_id(item);
            let obj = self.create(proto);
            // Предмет из сейва: прочность и аффиксы (`Obj::LoadFromXML`).
            if obj >= 0 {
                self.load_props(item, obj);
            }
            obj
        };
        let Some(it) = self.repo_item(obj) else { return };
        let at = (item.attr_f32("PosX").map_or(-1, |v| v as i32), item.attr_f32("PosY").map_or(-1, |v| v as i32));
        let repo = self.repos.get_mut(&id).unwrap();
        let placed = (at.0 != -1 && at.1 != -1 && repo.put_at(crate::repository::Item { origin: at, ..it })) || repo.put(it, 0);
        if placed {
            self.claim(id, obj);
        } else {
            eprintln!("прилавок {}: {proto} не влез", counter.node());
            self.remove(obj);
        }
    }

    /// Прицеп машины `id` (`Vehicle::LoadFromXML`: узел `Trailer` — объект целиком).
    fn collect_trailer(&mut self, game: &Game, obj: &xml::Element, id: i32) {
        let Some(t) = obj.child("Trailer") else { return };
        let mut wrap = xml::Element::new("Trailer");
        let mut o = t.clone();
        o.name = "Object".into();
        wrap.children.push(o);
        let before = self.entities.len();
        self.collect(game, &wrap, Some(id));
        let trailer = t.attr("Name").and_then(|n| self.find(n)).or_else(|| (before < self.entities.len()).then_some(before as i32));
        if let Some(trailer) = trailer.filter(|&t| matches!(self.entities[t as usize].kind, Kind::Vehicle(_))) {
            self.trailers.insert(id, trailer);
            self.saved_trailers.insert(trailer, t.clone());
            // `_AttachExistingTrailer` → `LinkToParent`: и при загрузке старого сейва.
            self.set_belong(trailer, self.entities[id as usize].belong);
        }
    }

    /// Сеть, гость (`netshop`): прилавки здания — как у хоста: прежние предметы уходят, узлы хоста встают на их места.
    pub fn replace_counters(&mut self, game: &Game, building: i32, node: &xml::Element) {
        for counter in Counter::ALL {
            let Some(n) = node.child(counter.node()) else { continue };
            let id = match self.counters.get(&(building, counter)) {
                Some(&id) => id,
                None => {
                    let id = self.new_counter(building, counter);
                    if counter == Counter::GunsAndGadgets {
                        self.repos.get_mut(&id).unwrap().set_sorted(true);
                    }
                    id
                }
            };
            let old: Vec<i32> = self.repos.get(&id).map(|r| r.items.iter().map(|it| it.obj).collect()).unwrap_or_default();
            for o in old {
                self.remove(o);
            }
            for item in n.children_named("Item") {
                self.load_counter_item(game, counter, id, item);
            }
        }
    }

    /// Сеть, хост (`netshop::apply_trade`): предметы узла — на прилавки здания поверх того, что там лежит (гость продал).
    pub fn add_counter_items(&mut self, game: &Game, building: i32, node: &xml::Element) {
        for counter in Counter::ALL {
            let Some(n) = node.child(counter.node()) else { continue };
            let Some(&id) = self.counters.get(&(building, counter)) else { continue };
            for item in n.children_named("Item") {
                self.load_counter_item(game, counter, id, item);
            }
        }
    }

    /// Запомнить нынешние предметы прилавков как исходные (`Workshop::LoadFromXML` в `SAVE_LEVEL`): карта
    /// загружена из своей сцены или посещённой, до того как города разложат по прилавкам товар.
    pub fn record_original_stock(&mut self) {
        self.original_stock.clear();
        for (&(building, _), cid) in &self.counters {
            let items = self.repos.get(cid).map(|r| r.items.iter().map(|it| it.obj)).into_iter().flatten();
            self.original_stock.entry(building).or_default().extend(items);
        }
        for list in self.original_stock.values_mut() {
            list.sort_unstable();
        }
    }

    /// Выбросить с прилавков всё, чего на них не было при загрузке карты (`Workshop::OnSaveVisitedMap`).
    pub fn clear_non_original_stock(&mut self) {
        let mut gone = Vec::new();
        for (&(building, _), cid) in &self.counters {
            let original = self.original_stock.get(&building);
            let items = self.repos.get(cid).map(|r| r.items.iter().map(|it| it.obj)).into_iter().flatten();
            gone.extend(items.filter(|o| original.is_none_or(|l| l.binary_search(o).is_err())));
        }
        for o in gone {
            self.remove(o);
        }
        self.original_stock.clear();
    }

    /// Новый прилавок: объект-склад размером с «землю» (`m_groundRepositorySize`).
    fn new_counter(&mut self, building: i32, counter: Counter) -> i32 {
        let id = self.add(Entity::new(String::new(), String::new(), "GeomRepository".into(), Kind::Other, -1, None));
        self.repos.insert(id, Repository::plain(self.items.ground_size));
        self.counters.insert((building, counter), id);
        id
    }

    /// Бармены баров (`Bar::AddChild`, `Bar::CreateBarman` на первом шаге): второй бармен из сцены
    /// удаляется, бар с барменом по прототипу (`WithBarman`, по умолчанию да) и без него нанимает
    /// `<бар>_Barman`.
    fn hire_barmen(&mut self, game: &Game) {
        let bars: Vec<i32> = self.entities.iter().filter(|e| e.alive && e.class == "Bar").map(|e| e.id).collect();
        for bar in bars {
            let mut barman = None;
            for c in self.entities[bar as usize].children.clone() {
                if !self.npcs.get(&c).is_some_and(|n| n.barman) {
                    continue;
                }
                if barman.is_none() {
                    barman = Some(c);
                } else {
                    eprintln!("бар {}: второй бармен {} удалён", self.entities[bar as usize].name, self.entities[c as usize].name);
                    self.remove(c);
                    self.entities[bar as usize].children.retain(|&x| x != c);
                }
            }
            let with_barman = game.prototype_attr(&self.entities[bar as usize].prototype, "WithBarman").is_none_or(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1"));
            if barman.is_none() && with_barman {
                let name = format!("{}_Barman", self.entities[bar as usize].name);
                // `CreateNewObject(…, -1, -1)`: без группировки.
                let id = self.add(Entity::new(name, "NPC".into(), "Npc".into(), Kind::Other, -1, Some(bar)));
                self.npcs.insert(id, Npc { barman: true, ..Default::default() });
            }
        }
    }

    /// Люди бара (`Building::GetNpcs`): дети-люди по порядку.
    pub fn bar_npcs(&self, bar: i32) -> Vec<i32> {
        self.get(bar).map_or(Vec::new(), |b| b.children.iter().copied().filter(|c| self.npcs.contains_key(c) && self.entities[*c as usize].alive).collect())
    }

    /// Прилавок здания.
    pub fn counter(&self, building: i32, counter: Counter) -> Option<i32> {
        self.counters.get(&(building, counter)).copied()
    }

    /// Довести счётчик номеров до `len` пустыми номерами (мёртвые безымянные объекты).
    pub fn pad_ids(&mut self, len: usize) {
        while self.entities.len() < len {
            let mut e = Entity::new(String::new(), String::new(), String::new(), Kind::Other, -1, None);
            (e.id, e.alive) = (self.entities.len() as i32, false);
            self.entities.push(e);
        }
    }

    /// Вынуть из мира всё, что едет с игроком на другую карту (`TakeNeededObjectsFromObjContainer`):
    /// сам игрок (`Player::SetPassedToAnotherMapStatus`), его машина, её части и колёса, всё, что
    /// лежит в её кузове (`Vehicle::SetPassedToAnotherMapStatus`), — со своими номерами, складами и
    /// свойствами. На их местах в этом мире остаются пустые номера: мир карты сохраняется, как
    /// `SaveVisitedMap`, уже без игрока.
    pub fn take_passed(&mut self) -> Option<Passed> {
        let player = self.player.take()?;
        self.players.retain(|&p| p != player);
        let mut ids = Vec::new();
        let mut stack = vec![player];
        // Спутники (`NPCMotionController::SetPassedToAnotherMapStatus`): контроллер с машиной, а машина в
        // команде — вся команда. Контроллер без машины остаётся.
        for (&c, ctrl) in &self.controllers {
            let Some(v) = self.get(ctrl.vehicle).filter(|e| e.alive) else { continue };
            if self.get(c).is_none_or(|e| !e.alive) {
                continue;
            }
            let team = v.parent.filter(|&p| self.get(p).is_some_and(|e| crate::script::is_team(&e.class)));
            stack.push(c);
            stack.push(team.unwrap_or(ctrl.vehicle));
        }
        while let Some(id) = stack.pop() {
            if ids.contains(&id) || self.get(id).is_none_or(|e| !e.alive) {
                continue;
            }
            ids.push(id);
            stack.extend(self.entities[id as usize].children.iter().copied());
            if let Some(r) = self.repos.get(&id) {
                stack.extend(r.items.iter().map(|it| it.obj));
            }
        }
        ids.sort_unstable();
        let mut p = Passed { player, quest_items: std::mem::take(&mut self.quest_items), vehicles_without_name: self.vehicles_without_name, time: self.time, relations: self.relations.clone(), ..Default::default() };
        for &id in &ids {
            let mut hole = Entity::new(String::new(), String::new(), String::new(), Kind::Other, -1, None);
            (hole.id, hole.alive) = (id, false);
            let e = std::mem::replace(&mut self.entities[id as usize], hole);
            if self.by_name.get(&e.name) == Some(&id) {
                self.by_name.remove(&e.name);
            }
            if let Some(r) = self.repos.remove(&id) {
                p.repos.push((id, r));
            }
            if let Some(v) = self.props.remove(&id) {
                p.props.push((id, v));
            }
            let guns: Vec<_> = self.gun_runtime.keys().filter(|(v, _)| *v == id).cloned().collect();
            for key in guns { if let Some(state) = self.gun_runtime.remove(&key) { p.gun_runtime.push((key, state)); } }
            if let Some(v) = self.fuel.remove(&id) {
                p.fuel.push((id, v));
            }
            if let Some(mass) = self.body_masses.remove(&id) { p.body_masses.push((id, mass)); }
            if let Some(v) = self.gadgets.remove(&id) {
                p.gadgets.push((id, v));
            }
            if let Some(v) = self.speeds.remove(&id) {
                p.speeds.push((id, v));
            }
            if let Some(v) = self.src.remove(&id) {
                p.src.push((id, v));
            }
            if let Some(t) = self.trailers.remove(&id) {
                p.trailers.push((id, t));
            }
            if let Some(v) = self.custom_weapons.remove(&id) {
                p.custom_weapons.push((id, v));
            }
            if let Some(v) = self.custom_fire.remove(&id) {
                p.custom_fire.push((id, v));
            }
            if self.distractable.remove(&id) {
                p.distractable.push(id);
            }
            if let Some(v) = self.schwarz.remove(&id) {
                p.schwarz.push((id, v));
            }
            if let Some(c) = self.controllers.remove(&id) {
                p.controllers.push((id, c));
            }
            if self.god.remove(&id) {
                p.god.push(id);
            }
            if self.immortal.remove(&id) {
                p.immortal.push(id);
            }
            p.entities.push(e);
        }
        // Родитель игрока (если он был чьим-то ребёнком) его больше не держит.
        for e in self.entities.iter_mut() {
            e.children.retain(|c| ids.binary_search(c).is_err());
        }
        Some(p)
    }

    /// Поставить переехавшие объекты в мир новой карты (`PutPassedObjectsToObjContainer`) с их
    /// номерами. Игрок из сцены карты при этом уходит (`ReadNewObjectFromXml`: второй `Player`
    /// убирается), его машина — с ним. Машина игрока ждёт пересборки боем (`parts_changed`).
    pub fn put_passed(&mut self, p: Passed) {
        if let Some(old) = self.player.take() {
            self.players.retain(|&p| p != old);
            self.remove(old);
        }
        let top = p.entities.iter().map(|e| e.id as usize + 1).max().unwrap_or(0);
        self.pad_ids(top);
        for e in p.entities {
            let id = e.id;
            self.passed.insert(id);
            debug_assert!(!self.entities[id as usize].alive, "номер {id} занят на новой карте");
            if !e.name.is_empty() {
                self.by_name.insert(e.name.clone(), id);
            }
            self.entities[id as usize] = e;
        }
        self.repos.extend(p.repos);
        self.props.extend(p.props);
        self.fuel.extend(p.fuel);
        self.gadgets.extend(p.gadgets);
        self.speeds.extend(p.speeds);
        self.src.extend(p.src);
        // Прицеп встаёт к тягачу заново (`_AttachExistingTrailer` с постановкой на сцепку): его место — со старой карты.
        for &(_, t) in &p.trailers {
            self.new_trailers.insert(t);
        }
        self.trailers.extend(p.trailers);
        self.custom_weapons.extend(p.custom_weapons);
        self.custom_fire.extend(p.custom_fire);
        for (id, mass) in p.body_masses {
            self.body_masses.insert(id, mass);
            self.commands.push(Command::Body(id, BodyProperty::Mass(mass)));
        }
        for ((id, slot), state) in p.gun_runtime {
            for (prop, value) in [(GunProperty::Charge, state.charge as i32), (GunProperty::Pool, state.pool as i32), (GunProperty::State, state.state)] {
                self.commands.push(Command::GunState(id, slot.clone(), prop, value));
            }
            self.gun_runtime.insert((id, slot), state);
        }
        self.distractable.extend(p.distractable);
        self.schwarz.extend(p.schwarz);
        self.controllers.extend(p.controllers);
        self.god.extend(p.god);
        self.immortal.extend(p.immortal);
        self.quest_items = p.quest_items;
        self.vehicles_without_name = p.vehicles_without_name;
        self.time = p.time;
        self.relations = p.relations;
        self.player = Some(p.player);
        self.players.insert(0, p.player);
        if let Some(v) = self.player_vehicle() {
            self.parts_changed.insert(v);
        }
    }

    /// Контроллер спутника, который ведёт машину (`Vehicle::GetNpcMotionControllerId`).
    pub fn controller_of(&self, vehicle: i32) -> Option<i32> {
        self.controllers.iter().find(|(&c, ctrl)| ctrl.vehicle == vehicle && self.get(c).is_some_and(|e| e.alive)).map(|(&c, _)| c)
    }

    /// Погибшие машины (`GE_OBJECT_DIE`): их контроллеры убираются (`NPCMotionController::OnEvent` → `Remove`).
    pub fn on_vehicles_died(&mut self, dead: &[i32]) {
        let gone: Vec<i32> = self.controllers.iter().filter(|(_, c)| dead.contains(&c.vehicle)).map(|(&id, _)| id).collect();
        for id in gone {
            self.controllers.remove(&id);
            self.remove(id);
        }
    }

    pub fn add(&mut self, mut e: Entity) -> i32 {
        // Свой номер из сейва — на зарезервированное пустое место, иначе следующий.
        let loading = self.want_id.is_some();
        let own = self.want_id.take().filter(|&i| self.entities.get(i as usize).is_some_and(|x| !x.alive && x.name.is_empty() && x.prototype.is_empty() && x.children.is_empty()));
        let id = own.unwrap_or(self.entities.len() as i32);
        e.id = id;
        // Предмет получает прочность прототипа; машина — склад своего кузова, ящик — свой склад.
        if e.health.is_none() {
            if let Some(d) = self.items.durability_of(&e.prototype) {
                e.health = Some((d, d));
            }
        }
        match e.kind {
            Kind::Vehicle(_) => {
                let basket = self.items.vehicle_basket(&e.prototype).map(str::to_string);
                if let Some(repo) = self.items.basket_repository(basket.as_deref(), None) {
                    self.repos.insert(id, repo);
                }
            }
            Kind::Chest => {
                self.repos.insert(id, Repository::plain(crate::repository::CHEST_SIZE));
            }
            _ => {}
        }
        // Имя убранного объекта свободно (`ObjContainer::RemoveObj`): `CamTochka` катсцен r2m1 заводится заново. Созданный на
        // ходу объект забирает имя и у живого (`ObjContainer::_Add`: `m_nameToIdMap[name] = objId`): на r1m4 катсцена дважды
        // заводит субмарину `Subm`, и `SetNodeAction(AT_STAND2)` открывает отсек у второй — по ней едет игрок; раньше
        // открывалась первая, и игрок бился о закрытую вторую.
        if !e.name.is_empty() {
            let key = e.name.clone();
            if !loading || self.by_name.get(&key).is_none_or(|&old| !self.entities.get(old as usize).is_some_and(|x| x.alive)) {
                self.by_name.insert(key, id);
            }
        }
        if let Some(p) = e.parent {
            self.entities[p as usize].children.push(id);
        }
        // Пешеход (`PhysicUnit`): ходит, если дадут путь, и гибнет под колёсами в любом случае.
        if e.class == "PhysicUnit" {
            let props = self.walker_props.get(&e.prototype.to_ascii_lowercase()).copied().unwrap_or_default();
            self.walkers.entry(id).or_insert_with(|| crate::walkers::Walker::new(props));
        }
        if e.class == "Town" {
            self.towns.push(id);
        }
        if own.is_some() {
            self.entities[id as usize] = e;
        } else {
            self.entities.push(e);
        }
        id
    }

    pub fn town_entities(&self) -> impl Iterator<Item = &Entity> {
        self.towns.iter().filter_map(|&id| self.get(id)).filter(|town| town.alive)
    }

    /// Дети заготовки, только что созданной скриптом (`ObjPrefab::CreateChildren`): `<имя>_Child<N>` на своих местах от
    /// заготовки; у пустышки с моделью — модель и масштаб из `ObjInfo` (масштаб — только при модели, как у оригинала).
    pub fn create_prefab_children(&mut self, prefab: i32) {
        let Some((name, proto, pos, rot, belong)) = self.get(prefab).map(|e| (e.name.clone(), e.prototype.to_ascii_lowercase(), e.pos, e.rot, e.belong)) else { return };
        let Some(children) = self.prefab_children.get(&proto).cloned() else { return };
        for (n, c) in children.iter().enumerate() {
            let (class, kind) = self.class_of(&c.prototype);
            let mut e = Entity::new(format!("{name}_Child{}", n + 1), c.prototype.clone(), class, kind, belong, Some(prefab));
            (e.pos, e.rot) = (pos + rot * c.rel_pos, rot * c.rel_rot);
            if let Some(m) = c.model.as_ref().filter(|_| e.class == "DummyObject") {
                e.model = Some(m.clone());
            }
            if c.model.is_some() {
                e.scale = c.scale;
            }
            let id = self.add(e);
            self.created.push(id);
        }
    }

    /// Живые дети заготовки `ObjPrefab` (её `m_physicObjs` и прочие), если `id` — заготовка.
    pub fn prefab_parts(&self, id: i32) -> Vec<i32> {
        match self.get(id).filter(|e| e.class == "ObjPrefab") {
            Some(e) => e.children.iter().copied().filter(|&c| self.get(c).is_some_and(|x| x.alive)).collect(),
            None => Vec::new(),
        }
    }

    /// Номер следующего поднятого события (подписка триггера, `Trigger::since`).
    pub fn event_seq(&self) -> u64 {
        self.next_event
    }

    /// Поднять событие объекта (`Obj::CauseEvent`).
    pub fn raise(&mut self, event: &str, id: i32) {
        let seq = self.reserve_event();
        self.events.push((event.to_string(), id, seq));
    }

    /// Номер события, которое поднимет отложенная команда скрипта (`PlaceToEndOfPath`): у оригинала оно рассылается
    /// сразу, в миг вызова, а у нас — когда бой выполнит команду.
    pub fn reserve_event(&mut self) -> u64 {
        self.next_event += 1;
        self.next_event - 1
    }

    /// Поднять событие с номером, взятым раньше (`reserve_event`).
    pub fn raise_at(&mut self, event: &str, id: i32, seq: u64) {
        self.events.push((event.to_string(), id, seq));
    }

    /// Следующий `add` возьмёт номер `id`, если место свободно.
    pub fn want(&mut self, id: i32) {
        self.want_id = Some(id);
    }

    /// Следующий `add` возьмёт номер `ObjectId` узла сейва (если он есть и место свободно).
    fn own_id(&mut self, obj: &xml::Element) {
        self.want_id = obj.attr("ObjectId").and_then(|v| v.trim().parse().ok());
    }

    /// Новое имя объекта (`ObjContainer::SetObjName`): прежнее больше не находит его.
    /// `Player::AddMoney`: трата не уводит ниже нуля, доход идёт в статистику «ВВП» (`GDP`).
    pub fn add_money(&mut self, id: i32, amount: i64) {
        let level = self.level_name.clone();
        let Some(e) = self.get_mut(id) else { return };
        if amount < 0 {
            e.money -= (-amount).min(e.money.max(0));
        } else {
            e.money += amount;
            self.stats.add_int(crate::stats::GDP, &level, amount as i32);
        }
    }

    pub fn rename(&mut self, id: i32, name: &str) {
        let Some(e) = self.entities.get_mut(id as usize) else { return };
        let old = std::mem::replace(&mut e.name, name.to_string());
        if self.by_name.get(&old) == Some(&id) {
            self.by_name.remove(&old);
        }
        if !name.is_empty() {
            self.by_name.insert(name.to_string(), id);
        }
    }

    /// Объект по имени (`ObjContainer::GetObjIdByObjName`) — с учётом регистра, как `std::map<CStr>` оригинала:
    /// на r1m2 триггер `ANTICWAR` и человек `Anticwar` (археолог Жонс) — разные объекты.
    pub fn find(&self, name: &str) -> Option<i32> {
        self.by_name.get(name).copied().filter(|&id| self.entities[id as usize].alive)
    }

    /// Объект по имени, живой или погибший (`GetObjIdByObjName` оригинала живость не проверяет):
    /// не находятся только убранные (`Remove` стирает имя) и уехавшие на другую карту.
    pub fn find_present(&self, name: &str) -> Option<i32> {
        self.by_name.get(name).copied()
    }

    pub fn get(&self, id: i32) -> Option<&Entity> {
        self.entities.get(usize::try_from(id).ok()?)
    }

    pub fn get_mut(&mut self, id: i32) -> Option<&mut Entity> {
        self.entities.get_mut(usize::try_from(id).ok()?)
    }

    /// Гнёзда с орудиями машины игрока (`help::GetGunsForVehicle`: орудия и составные орудия).
    pub fn player_gun_slots(&self) -> Vec<String> {
        let Some(v) = self.player_vehicle() else { return Vec::new() };
        self.parts_of(v)
            .into_iter()
            .filter(|(_, o)| self.get(*o).is_some_and(|e| crate::affix::GUN_CLASSES.contains(&e.class.as_str()) || e.class == "CompoundGun"))
            .map(|(s, _)| s)
            .collect()
    }

    /// Машина игрока — первая машина среди детей игрока.
    pub fn player_vehicle(&self) -> Option<i32> {
        self.player_vehicle_of(self.player?)
    }

    /// Группировка игрока: его машины, нет машины — его самого.
    pub fn player_belong(&self) -> Option<i32> {
        self.player_vehicle().or(self.player).and_then(|id| self.get(id)).map(|e| e.belong)
    }

    /// Гость (#115): свои личные отклонения отношений — поверх таблицы хоста (после её загрузки или итога сюжета).
    pub fn overlay_net_relations(&mut self) {
        if let (false, Some(base)) = (self.net_relations.is_empty(), self.player_belong()) {
            self.relations.borrow_mut().overlay(base, &self.net_relations);
        }
    }
}

/// Личные отклонения отношений игрока сети (#115) узлом `NetRelations`: `<Belong id tolerance/>` по группировкам.
pub fn net_relations_node(values: &HashMap<i32, f32>) -> crate::formats::xml::Element {
    let mut n = crate::formats::xml::Element::new("NetRelations");
    let mut ids: Vec<&i32> = values.keys().collect();
    ids.sort();
    for b in ids {
        n.add(crate::formats::xml::Element::new("Belong")).set("id", *b).set("tolerance", format!("{:.3}", values[b]));
    }
    n
}

pub fn parse_net_relations(e: &crate::formats::xml::Element) -> HashMap<i32, f32> {
    e.children_named("Belong").filter_map(|b| Some((b.attr("id")?.trim().parse().ok()?, b.attr_f32("tolerance")?))).filter(|(_, v): &(i32, f32)| v.is_finite()).map(|(b, v)| (b, v.clamp(0.0, 3.0))).collect()
}

impl World {

    /// Машина игрока `who` (объект `Player`) — первая машина среди его детей.
    pub fn player_vehicle_of(&self, who: i32) -> Option<i32> {
        let player = self.get(who)?;
        player.children.iter().copied().find(|&c| matches!(self.entities[c as usize].kind, Kind::Vehicle(_)))
    }

    /// Завести ещё одного игрока (сетевая игра): объект `Player` с деньгами. Хост остаётся первым и `World::player`.
    #[allow(dead_code)] // зовёт сетевой слой (следующий этап), пока — тесты
    pub fn add_player(&mut self, id: i32) {
        if !self.players.contains(&id) {
            self.players.push(id);
        }
    }

    /// Второй игрок для проверок: объект `Player` того же прототипа, что у хоста, с деньгами `money` и своей машиной
    /// (того же прототипа, что у машины хоста).
    #[cfg(test)]
    pub fn add_test_player(&mut self, money: i64) -> i32 {
        let host = self.player.expect("хост");
        let proto = self.get(host).unwrap().prototype.clone();
        let vehicle_proto = self.player_vehicle().and_then(|v| self.get(v)).unwrap().prototype.clone();
        let id = self.create(&proto);
        assert_eq!(self.get(id).unwrap().kind, Kind::Player);
        self.get_mut(id).unwrap().money = money;
        let v = self.create(&vehicle_proto);
        self.get_mut(v).unwrap().kind = Kind::Vehicle(None);
        self.adopt(id, v);
        self.add_player(id);
        id
    }

    /// Хост для вызовов «кто» из окон и скриптов одиночной игры: `World::player` или −1, если игрока нет (`get(-1)` пуст).
    pub fn host(&self) -> i32 {
        self.player.unwrap_or(-1)
    }

    /// Деньги игрока `who` (0, если такого объекта нет).
    pub fn money_of(&self, who: i32) -> i64 {
        self.get(who).map_or(0, |e| e.money)
    }

    /// Списать у игрока `who` (без нижней границы, как делали торговля и мастерская: цену проверяют до списания).
    pub fn spend(&mut self, who: i32, amount: i64) {
        if let Some(e) = self.get_mut(who) {
            e.money -= amount;
        }
    }

    /// Класс прототипа и что он значит для движка.
    pub fn class_of(&self, prototype: &str) -> (String, Kind) {
        let class = self.classes.get(&prototype.to_ascii_lowercase()).cloned().unwrap_or_default();
        let kind = kind_of_class(&class);
        (class, kind)
    }

    /// Имя прототипа, как оно записано в данных (`GetPrototypeId` без учёта регистра).
    pub fn prototype_name(&self, name: &str) -> Option<String> {
        self.classes.contains_key(&name.to_ascii_lowercase()).then(|| name.to_string())
    }

    /// Новый объект прототипа без места (`CreateNewObject` для предметов).
    pub fn create(&mut self, prototype: &str) -> i32 {
        let (class, kind) = self.class_of(prototype);
        self.add(Entity::new(String::new(), prototype.to_string(), class, kind, -1, None))
    }

    /// Убрать объект из контейнера насовсем (`Obj::Remove` → уничтожение): имя стёрто, номер помечен —
    /// в отличие от гибели (`alive` = false) объект больше не находится ни по имени, ни по номеру.
    pub fn erase(&mut self, id: i32) {
        if let Some(e) = self.entities.get(id as usize) {
            if !e.name.is_empty() && self.by_name.get(&e.name) == Some(&id) {
                let name = e.name.clone();
                self.by_name.remove(&name);
            }
        }
        self.removed.insert(id);
    }

    /// Снять прицеп и убрать его из мира (`Vehicle::DetachTrailer`).
    pub fn detach_trailer(&mut self, vehicle: i32) {
        if let Some(trailer) = self.trailers.remove(&vehicle) {
            self.remove(trailer);
            self.commands.push(Command::Kill(trailer));
        }
    }

    /// Убрать объект из мира вместе с детьми (`Obj::Remove`); предмет уходит и со склада.
    pub fn remove(&mut self, id: i32) {
        // Ушедший игрок (отключился гость) не остаётся в списке висячим номером.
        self.players.retain(|&p| p != id);
        if self.get(id).is_some_and(|e| e.alive) {
            self.detach_removed(id);
        }
        self.erase(id);
        let Some(e) = self.get_mut(id) else { return };
        if !e.alive {
            return;
        }
        e.alive = false;
        let (holder, children) = (e.holder.take(), e.children.clone());
        if let Some(h) = holder {
            if let Some(r) = self.repos.get_mut(&h) {
                r.give_up(id);
            }
        }
        for c in children {
            self.remove(c);
        }
        if let Some(r) = self.repos.remove(&id) {
            for it in r.items {
                self.remove(it.obj);
            }
        }
    }

    /// Положить объект на склад владельца (`GeomRepository::AddThing` с объектом).
    pub fn repo_add_object(&mut self, owner: i32, obj: i32) -> bool {
        let Some(item) = self.repo_item(obj) else { return false };
        let Some(repo) = self.repos.get_mut(&owner) else { return false };
        if !repo.put(item, 0) {
            return false;
        }
        if let Some(old) = self.get(obj).and_then(|e| e.holder).filter(|&h| h != owner) {
            if let Some(r) = self.repos.get_mut(&old) {
                r.give_up(obj);
            }
        }
        if let Some(e) = self.get_mut(obj) {
            e.holder = Some(owner);
        }
        // Ящик держит свои предметы и детьми (`Chest::AddChild`).
        if self.get(owner).is_some_and(|e| e.kind == Kind::Chest) && self.get(obj).and_then(|e| e.parent) != Some(owner) {
            self.adopt(owner, obj);
        }
        true
    }

    /// Живой объект как предмет склада (`GeomRepositoryItem(objId)`): размер и номер типа ресурса
    /// его прототипа, место ещё не задано.
    pub fn repo_item(&self, obj: i32) -> Option<crate::repository::Item> {
        let e = self.get(obj).filter(|e| e.alive)?;
        let res = self.items.resource_of(&e.prototype).map_or(-1, |r| self.items.resources.id(r));
        Some(crate::repository::Item { obj, size: self.items.size_of(&e.prototype), origin: (0, 0), res })
    }

    /// Вынуть предмет со склада: он остаётся объектом без склада (`GiveUpThingByObjId`).
    pub fn repo_take(&mut self, owner: i32, obj: i32) -> bool {
        let taken = self.repos.get_mut(&owner).is_some_and(|r| r.give_up(obj));
        if taken {
            if let Some(e) = self.get_mut(obj) {
                e.holder = None;
            }
            if let Some(p) = self.get(obj).and_then(|e| e.parent).filter(|&p| p == owner) {
                self.entities[p as usize].children.retain(|&c| c != obj);
                self.entities[obj as usize].parent = None;
            }
        }
        taken
    }

    /// Сколько на складе предметов прототипа (`GetAmountByPrototypeId`).
    pub fn repo_amount(&self, owner: i32, prototype: &str) -> i32 {
        self.repos.get(&owner).map_or(0, |r| r.items.iter().filter(|it| self.get(it.obj).is_some_and(|e| e.prototype.eq_ignore_ascii_case(prototype))).count() as i32)
    }

    /// Поместятся ли `count` предметов прототипа (`CanPlaceItems`); неизвестный прототип — нет.
    pub fn repo_can_place(&self, owner: i32, prototype: &str, count: i32) -> bool {
        if !self.classes.contains_key(&prototype.to_ascii_lowercase()) {
            return false;
        }
        let size = self.items.size_of(prototype);
        self.repos.get(&owner).is_some_and(|r| r.can_place(size, count))
    }

    /// Положить `count` новых предметов прототипа (`GeomRepository::AddItems`): все или ни одного.
    pub fn repo_add_items(&mut self, owner: i32, prototype: &str, count: i32) -> bool {
        if !self.repo_can_place(owner, prototype, count) {
            return false;
        }
        for _ in 0..count {
            let obj = self.create(prototype);
            if !self.repo_add_object(owner, obj) {
                return false;
            }
        }
        true
    }

    /// Убрать `count` предметов прототипа (`RemoveItems`): только если их столько есть. В оригинале
    /// вынутые объекты остаются в мире ничьими — здесь они убираются.
    pub fn repo_remove_items(&mut self, owner: i32, prototype: &str, count: i32) -> bool {
        if self.repo_amount(owner, prototype) < count {
            return false;
        }
        let objs: Vec<i32> = self.repos[&owner].items.iter().map(|it| it.obj).filter(|&o| self.get(o).is_some_and(|e| e.prototype.eq_ignore_ascii_case(prototype))).take(count.max(0) as usize).collect();
        for o in objs {
            self.repo_take(owner, o);
            self.remove(o);
        }
        true
    }

    /// Масса предметов на складе (`GeomRepository::GetMass`): товары физики не имеют, части машин — да.
    pub fn repo_mass(&self, owner: i32) -> f32 {
        self.repos.get(&owner).map_or(0.0, |r| r.items.iter().filter_map(|it| self.get(it.obj)).map(|e| self.items.mass_of(&e.prototype)).sum())
    }

    /// Машине — новый кузов (`_UpdateRepositoryOnChangeBasket`): склад меняет поле; без кузова
    /// склада нет, а его предметы уходят на землю.
    pub fn set_basket(&mut self, vehicle: i32, basket: Option<&str>) {
        let old = self.repos.remove(&vehicle);
        match self.items.basket_repository(basket, old.clone()) {
            Some(repo) => {
                self.repos.insert(vehicle, repo);
            }
            None => {
                if let Some(old) = old {
                    let objs: Vec<i32> = old.items.iter().map(|it| it.obj).collect();
                    self.to_ground(vehicle, objs);
                }
            }
        }
    }

    /// Положить предметы в машину (`Vehicle::AddItemsToRepository`): в кузов, а если не влезли —
    /// на землю рядом, в новый ящик.
    pub fn vehicle_add_items(&mut self, vehicle: i32, prototype: &str, count: i32) -> bool {
        if self.repo_add_items(vehicle, prototype, count) {
            return true;
        }
        let mut ground = Repository::plain(self.items.ground_size);
        let size = self.items.size_of(prototype);
        if !self.classes.contains_key(&prototype.to_ascii_lowercase()) || !ground.can_place(size, count) {
            return false;
        }
        let objs: Vec<i32> = (0..count).map(|_| self.create(prototype)).collect();
        for &o in &objs {
            ground.add(o, size, 0);
        }
        self.to_ground(vehicle, objs);
        true
    }

    /// Положить объект в машину (`Vehicle::AddObjectToRepository`): в кузов или на землю рядом.
    pub fn vehicle_add_object(&mut self, vehicle: i32, obj: i32) -> bool {
        if self.repo_add_object(vehicle, obj) {
            return true;
        }
        let size = self.get(obj).map_or((0, 0), |e| self.items.size_of(&e.prototype));
        if !Repository::plain(self.items.ground_size).can_place(size, 1) {
            return false;
        }
        self.to_ground(vehicle, vec![obj]);
        true
    }

    /// Подобрать из ящиков в машину (`Vehicle::PickUpNearbyObjects` со сбором «земли»): предметы
    /// всех ящиков по очереди ложатся в кузов, если влезают; не влезшее остаётся в своём ящике
    /// (`FillFromGroundRepository`), опустевший ящик исчезает. Возвращает, сколько предметов было на
    /// «земле», и подобранные. Часть машины сначала ищет пустое гнездо, куда встанет (по порядку гнёзд прототипа),
    /// гаджет — свободное гнездо кабины (`AddGadget`); не встали — в кузов, как всё остальное.
    pub fn pick_up(&mut self, game: &Game, vehicle: i32, chests: &[i32]) -> (usize, Vec<i32>) {
        let mut ground = Repository::plain(self.items.ground_size);
        let mut items: Vec<(i32, i32)> = Vec::new();
        for &chest in chests {
            for it in self.repos.get(&chest).map_or(Vec::new(), |r| r.items.clone()) {
                if ground.add(it.obj, it.size, 0) {
                    items.push((chest, it.obj));
                }
            }
        }
        let mut added = Vec::new();
        let mut rest = Vec::new();
        for &(chest, obj) in &items {
            let Some(e) = self.get(obj) else { continue };
            let (class, proto) = (e.class.clone(), e.prototype.clone());
            if class == "Gadget" {
                if let Some(slot) = crate::gadgets::valid_slot(self, vehicle, obj, None) {
                    self.repo_take(chest, obj);
                    if crate::gadgets::add(self, vehicle, obj, slot) {
                        added.push(obj);
                        continue;
                    }
                    self.repo_add_object(chest, obj);
                }
            } else if crate::affix::property_id(&class, "MaxDurability").is_some() {
                // Часть машины (`IsKindOf(VehiclePart)`): пустое гнездо, которое можно занять, с подходящим типом.
                let vproto = self.get(vehicle).map(|v| v.prototype.clone()).unwrap_or_default();
                let tree = crate::generator::slots(game, &vproto);
                let protos = crate::garage::part_protos(self, vehicle);
                let res = self.items.resource_of(&proto).map(str::to_string);
                let slot = tree.iter().find(|s| self.part_in(vehicle, &s.id).is_none() && crate::generator::can_attach(game, &tree, &protos, &s.id) && res.as_deref().is_some_and(|r| self.items.resources.kind_of(r, &s.resource))).map(|s| s.id.clone());
                if let Some(slot) = slot {
                    self.repo_take(chest, obj);
                    self.set_part(vehicle, &slot, Some(obj));
                    added.push(obj);
                    continue;
                }
            }
            rest.push((chest, obj));
        }
        let items_count = items.len();
        let items = rest;
        if self.repos.contains_key(&vehicle) {
            for &(chest, obj) in &items {
                let size = self.get(obj).map_or((0, 0), |e| self.items.size_of(&e.prototype));
                if !self.repos[&vehicle].can_place(size, 1) {
                    continue;
                }
                self.repo_take(chest, obj);
                if self.repo_add_object(vehicle, obj) {
                    added.push(obj);
                } else {
                    self.repo_add_object(chest, obj);
                }
            }
        }
        for &chest in chests {
            if self.repos.get(&chest).is_some_and(|r| r.items.is_empty()) {
                self.remove(chest);
            }
        }
        (items_count, added)
    }

    /// Собрать «землю» из ящиков рядом (`CollectNearbyObjectsToGroundRepository`): предметы ящиков
    /// по очереди переезжают на «землю», ящик помнит, что было его.
    pub fn open_ground(&mut self, chests: &[i32]) {
        self.close_ground_silently();
        self.repos.insert(GROUND, Repository::plain(self.items.ground_size));
        self.ground_chests = chests.to_vec();
        for &chest in chests {
            for it in self.repos.get(&chest).map_or(Vec::new(), |r| r.items.clone()) {
                if self.repos[&GROUND].can_place(it.size, 1) {
                    self.repo_take(chest, it.obj);
                    self.repo_add_object(GROUND, it.obj);
                    self.ground_origin.insert(it.obj, chest);
                }
            }
        }
    }

    fn close_ground_silently(&mut self) {
        self.repos.remove(&GROUND);
        self.ground_chests.clear();
        self.ground_origin.clear();
    }

    /// Разобрать «землю» (`FlushInReferenceChests` при закрытии окна): каждый предмет — в свой
    /// ящик, ничейный (выложенный из кузова) — в первый из ящиков (`FillFromGroundRepository` с
    /// `takeDroppedObjects`), остальное — в новый ящик у машины; опустевшие ящики исчезают.
    pub fn close_ground(&mut self, vehicle: i32) {
        let Some(ground) = self.repos.get(&GROUND).cloned() else { return };
        let mut chests = self.ground_chests.clone();
        chests.sort_unstable();
        let first = chests.iter().copied().find(|&c| self.get(c).is_some_and(|e| e.alive));
        let mut left = Vec::new();
        for it in ground.items {
            self.repo_take(GROUND, it.obj);
            let to = self.ground_origin.get(&it.obj).copied().filter(|&c| self.get(c).is_some_and(|e| e.alive)).or(first);
            if !to.is_some_and(|c| self.repo_add_object(c, it.obj)) {
                left.push(it.obj);
            }
        }
        for c in chests {
            if self.repos.get(&c).is_some_and(|r| r.items.is_empty()) {
                self.remove(c);
            }
        }
        self.close_ground_silently();
        self.to_ground(vehicle, left);
    }

    /// Сеть (№286): выложенное из кузова на «землю» сразу получает ящик — первый из ящиков «земли» или новый у машины,
    /// как при закрытии окна (`close_ground`). У оригинала ящик заводится только при закрытии, а окно держит мир; в сети
    /// мир идёт, и пока окно открыто, выложенного не видел никто. Предмет остаётся на «земле», ящик лишь помнит его
    /// (`ground_origin`) — общие ящики (`netchest::contents`) несут его другим сразу. Ответ — завёлся ли новый ящик.
    pub fn ground_bind_dropped(&mut self, vehicle: i32) -> bool {
        let Some(ground) = self.repos.get(&GROUND) else { return false };
        let alive = |w: &Self, c: i32| w.get(c).is_some_and(|e| e.alive);
        let loose: Vec<i32> = ground.items.iter().map(|it| it.obj).filter(|o| self.ground_origin.get(o).is_none_or(|&c| !alive(self, c))).collect();
        if loose.is_empty() {
            return false;
        }
        let mut chests = self.ground_chests.clone();
        chests.sort_unstable();
        let (chest, new) = match chests.into_iter().find(|&c| alive(self, c)) {
            Some(c) => (c, false),
            None => {
                let c = self.create(GROUND_CHEST);
                let pos = self.get(vehicle).map_or(Vec3::ZERO, |e| e.pos);
                if let Some(e) = self.get_mut(c) {
                    e.pos = pos;
                }
                self.place_free.insert(c);
                self.created.push(c);
                self.ground_chests.push(c);
                (c, true)
            }
        };
        for o in loose {
            self.ground_origin.insert(o, chest);
        }
        new
    }

    /// «Взять всё» (`GroundWnd::PickUpAll` → `PickUpNearbyObjects` без пересбора «земли»): всё, что
    /// влезает, — с «земли» в кузов, кроме предметов ящиков вне досягаемости (`far`, сеть). Возвращает, сколько было и
    /// сколько взято.
    pub fn ground_pick_all(&mut self, vehicle: i32, far: &std::collections::HashSet<i32>) -> (usize, usize) {
        let items: Vec<_> = self.repos.get(&GROUND).map_or(Vec::new(), |r| r.items.iter().filter(|it| !far.contains(&it.obj)).copied().collect());
        let mut added = 0;
        if self.repos.contains_key(&vehicle) {
            for it in &items {
                if !self.repos[&vehicle].can_place(it.size, 1) {
                    continue;
                }
                self.repo_take(GROUND, it.obj);
                if self.repo_add_object(vehicle, it.obj) {
                    added += 1;
                } else {
                    self.repo_add_object(GROUND, it.obj);
                }
            }
        }
        (items.len(), added)
    }

    /// Переложить предмет на клетку `origin` склада `to` (перетаскивание в окне: `GiveUpItem` у
    /// источника, `AddThingToPlace` у цели). Не встал — остаётся, где был.
    pub fn move_item(&mut self, from: i32, obj: i32, to: i32, origin: (i32, i32)) -> bool {
        let Some(old) = self.repos.get(&from).and_then(|r| r.items.iter().find(|it| it.obj == obj)).copied() else { return false };
        self.repo_take(from, obj);
        let placed = self.repos.get_mut(&to).is_some_and(|r| r.put_at(crate::repository::Item { origin, ..old }));
        if placed {
            // Ящик помнит свой предмет, даже если тот побывал в кузове (`RemoveChildUnsafe`
            // оставляет предмету родителя-ящик).
            self.claim(to, obj);
            return true;
        }
        if self.repos.get_mut(&from).is_some_and(|r| r.put_at(old)) {
            self.claim(from, obj);
        }
        false
    }

    /// Предмет теперь лежит на складе `owner` (уже положен туда).
    pub(crate) fn claim(&mut self, owner: i32, obj: i32) {
        if let Some(e) = self.get_mut(obj) {
            e.holder = Some(owner);
        }
        if self.get(owner).is_some_and(|e| e.kind == Kind::Chest) && self.get(obj).and_then(|e| e.parent) != Some(owner) {
            self.adopt(owner, obj);
        }
    }

    /// Предметы — на «землю» у машины (`FlushInReferenceChests`): новый ящик `someChest` на месте
    /// машины забирает их всех (`FillFromGroundRepository`).
    pub(crate) fn to_ground(&mut self, vehicle: i32, objs: Vec<i32>) {
        if objs.is_empty() {
            return;
        }
        let pos = self.get(vehicle).map_or(Vec3::ZERO, |e| e.pos);
        let chest = self.create(GROUND_CHEST);
        if let Some(e) = self.get_mut(chest) {
            e.pos = pos;
        }
        self.place_free.insert(chest);
        for o in objs {
            if let Some(h) = self.get(o).and_then(|e| e.holder) {
                self.repo_take(h, o);
            }
            self.repo_add_object(chest, o);
        }
        self.created.push(chest);
    }

    /// Отцепить объект от родителя (`SetParentInvalid`).
    pub fn orphan(&mut self, child: i32) {
        if let Some(old) = self.get(child).and_then(|c| c.parent) {
            self.entities[old as usize].children.retain(|&c| c != child);
        }
        if let Some(c) = self.get_mut(child) {
            c.parent = None;
        }
    }

    /// Сделать `child` ребёнком `parent` (`AddChild`).
    pub fn adopt(&mut self, parent: i32, child: i32) {
        if let Some(old) = self.get(child).and_then(|c| c.parent) {
            self.entities[old as usize].children.retain(|&c| c != child);
        }
        if let Some(c) = self.get_mut(child) {
            c.parent = Some(parent);
        }
        if let Some(p) = self.get_mut(parent) {
            p.children.push(child);
            let belong = p.belong;
            // `Obj::LinkToParent`: белонг наследуется вместе с иерархией.
            self.set_belong(child, belong);
        }
    }

    /// `Obj::SetBelong`, `Vehicle::SetBelong`: принадлежность меняется у детей и прицепа.
    pub fn set_belong(&mut self, id: i32, belong: i32) {
        let mut pending = vec![id];
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) { continue; }
            if let Some(e) = self.get_mut(id) {
                e.belong = belong;
                pending.extend(e.children.iter().copied());
            }
            if let Some(&trailer) = self.trailers.get(&id) { pending.push(trailer); }
        }
    }

    /// Части машины по гнёздам (`m_vehicleParts`): живые дети машины, стоящие в гнезде.
    pub fn parts_of(&self, vehicle: i32) -> std::collections::BTreeMap<String, i32> {
        let Some(v) = self.get(vehicle) else { return Default::default() };
        v.children.iter().filter_map(|&c| self.get(c)).filter(|e| e.alive).filter_map(|e| Some((e.slot.clone()?, e.id))).collect()
    }

    /// Часть в гнезде (`GetPartByName`).
    pub fn part_in(&self, vehicle: i32, slot: &str) -> Option<i32> {
        let v = self.get(vehicle)?;
        v.children.iter().copied().find(|&c| self.get(c).is_some_and(|e| e.alive && e.slot.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(slot))))
    }

    /// Поставить часть в гнездо или снять (`Vehicle::SetPartByName`): новая уходит со склада, где
    /// лежала, и становится ребёнком машины; прежняя часть гнезда остаётся ничьей — её номер
    /// возвращается, а куда её деть, решает тот, кто менял (`AddThing`, продажа). Смена кузова меняет
    /// поле склада машины (`_UpdateRepositoryOnChangeBasket`).
    pub fn set_part(&mut self, vehicle: i32, slot: &str, obj: Option<i32>) -> Option<i32> {
        let chassis = slot.eq_ignore_ascii_case("CHASSIS");
        let chassis_values = |w: &Self, part: i32| [crate::affix::HEALTH,crate::affix::MAX_HEALTH,crate::affix::FUEL,crate::affix::MAX_FUEL].map(|p| crate::affix::get(w,part,p));
        let incoming = chassis.then(|| obj.map(|p| chassis_values(self,p))).flatten();
        // `Vehicle::SetPartByName` у машины игрока: часть — в энциклопедию.
        if let (Some(n), true) = (obj, self.player_vehicle() == Some(vehicle)) {
            if let Some(p) = self.get(n).map(|e| e.prototype.clone()) {
                self.met_protos.push(p);
            }
        }
        let old = self.part_in(vehicle, slot);
        let outgoing = chassis.then(|| old.map(|p| chassis_values(self,p))).flatten();
        if let Some(o) = old {
            self.entities[vehicle as usize].children.retain(|&c| c != o);
            let e = &mut self.entities[o as usize];
            e.parent = None;
            e.slot = None;
        }
        if let (Some(old),Some(values)) = (old,outgoing) {
            for (property,value) in [crate::affix::HEALTH,crate::affix::MAX_HEALTH,crate::affix::FUEL,crate::affix::MAX_FUEL].into_iter().zip(values) {
                crate::affix::set(self,old,property,value);
            }
        }
        if let Some(n) = obj {
            if let Some(h) = self.get(n).and_then(|e| e.holder) {
                self.repo_take(h, n);
            }
            self.adopt(vehicle, n);
            if let Some(e) = self.get_mut(n) {
                e.slot = Some(slot.to_string());
                e.holder = None;
            }
        }
        if slot.eq_ignore_ascii_case("BASKET") {
            let basket = obj.and_then(|o| self.get(o)).map(|e| e.prototype.clone());
            self.set_basket(vehicle, basket.as_deref());
        }
        if chassis {
            let [health,max_health,fuel,max_fuel] = incoming.unwrap_or([0.0;4]);
            if let Some(v) = self.get_mut(vehicle) { v.health = Some((health,max_health)); }
            self.fuel.insert(vehicle,(fuel,max_fuel));
        }
        // Правки гаджетов: со снятой части — долой, на новую — наложить.
        if old != obj {
            crate::gadgets::part_changed(self, vehicle, old, obj);
        }
        self.parts_changed.insert(vehicle);
        old
    }

    /// Убираемый объект уходит от живой машины (`Vehicle::RemoveChild`): гаджет — из гнезда с правками
    /// (`ApplyToVehicle(false)`), часть — из гнезда с правками гаджетов машины, машина пересоберётся. Без этого правки
    /// убранного гаджета оставались на частях навсегда (№350). Убирается сама машина — её дети уходят каскадом, их не
    /// трогаем.
    fn detach_removed(&mut self, id: i32) {
        if let Some((v, slot)) = self.gadgets.iter().find_map(|(&v, m)| m.iter().find(|(_, &o)| o == id).map(|(&s, _)| (v, s))) {
            if self.get(v).is_some_and(|e| e.alive) {
                crate::gadgets::remove(self, v, slot);
            }
            return;
        }
        let Some((parent, slot)) = self.get(id).and_then(|e| Some((e.parent?, e.slot.clone()?))) else { return };
        if self.get(parent).is_some_and(|e| e.alive && matches!(e.kind, Kind::Vehicle(_))) && self.part_in(parent, &slot) == Some(id) {
            self.take_dead_part(parent, &slot);
            self.parts_changed.insert(parent);
        }
    }

    /// Снять часть с остова (`SetPartByName(имя, nullptr, false)` в `Vehicle::_DropChests`): объект остаётся тем же — с
    /// аффиксами и свойствами, машина к пересборке не помечается (она мертва). Правки гаджетов остова с части снимаются,
    /// как в `SetPartByName` (`ApplyToVp(oldPart, false)`): без этого орудие из ящика навсегда оставалось улучшенным
    /// гаджетами погибшей машины (№348).
    pub fn take_dead_part(&mut self, vehicle: i32, slot: &str) -> Option<i32> {
        let o = self.part_in(vehicle, slot)?;
        self.entities[vehicle as usize].children.retain(|&c| c != o);
        let e = &mut self.entities[o as usize];
        e.parent = None;
        e.slot = None;
        crate::gadgets::part_changed(self, vehicle, Some(o), None);
        Some(o)
    }

    /// `Player::AddChild` машины: безымянная получает имя `PlayerVehicle_<игрок>_<n>` — по нему её находят триггеры и сейв.
    pub fn name_player_vehicle(&mut self, vehicle: i32) {
        let Some(player) = self.player else { return };
        self.name_player_vehicle_of(player, vehicle);
    }

    /// То же для игрока `player` (машина гостя именуется по его номеру).
    pub fn name_player_vehicle_of(&mut self, player: i32, vehicle: i32) {
        if self.get(vehicle).is_some_and(|e| e.name.is_empty() && matches!(e.kind, Kind::Vehicle(_))) {
            let name = format!("PlayerVehicle_{player}_{}", self.vehicles_without_name);
            self.vehicles_without_name += 1;
            self.rename(vehicle, &name);
        }
    }

    /// Пересадить игрока на другую машину (`Player::ChangeVehicleByExisting` без удаления прежней):
    /// прежняя перестаёт быть ребёнком игрока, новая встаёт на её место с её поворотом и
    /// группировкой. Бой пересоберёт машину игрока по новой (`Drive::rebuild_player`). Возвращает
    /// прежнюю машину.
    #[allow(dead_code)] // зовут тесты; окна передают «кто» явно
    pub fn change_player_vehicle(&mut self, new: i32) -> Option<i32> {
        let player = self.player?;
        self.change_player_vehicle_of(player, new)
    }

    /// Части прототипа машине, у которой их в реестре нет (`ComplexPhysicObj` оригинала заводит их при создании объекта;
    /// у нас — машине сцены при загрузке, `load_scene`). Машина, ставшая машиной игрока из скрипта (`Player::AddChild`
    /// после `CreateNewObject`), получает их сразу: скрипт того же шага берёт её кабину и меняет части (главное меню мода
    /// Revision: `GetCabin`, `SetNewPart`, №162). Без этого их заводил только бой при пересборке (`register_player_parts`).
    pub fn ensure_default_parts(&mut self, vehicle: i32) {
        let Some(e) = self.get(vehicle) else { return };
        if !crate::script::is_kind_of(&e.class, "ComplexPhysicObj") || self.left_vehicles.contains(&vehicle) || e.children.iter().any(|&c| self.get(c).is_some_and(|p| p.slot.is_some())) {
            return;
        }
        let (proto, belong) = (e.prototype.to_ascii_lowercase(), e.belong);
        let defaults = self.live_parts.get(&vehicle).cloned().or_else(|| self.default_parts.get(&proto).cloned()).unwrap_or_default();
        for (slot, part_proto) in defaults {
            let part = self.create(&part_proto);
            self.adopt(vehicle, part);
            self.entities[part as usize].slot = Some(slot.clone());
            self.entities[part as usize].belong = belong;
            if let Some((now, max)) = self.ai_part_durability.get(&(vehicle, slot.clone())).copied() {
                let base = self.entities[part as usize].health.unwrap_or((0.0, 0.0));
                self.entities[part as usize].health = Some((now.unwrap_or(base.0), max.unwrap_or(base.1)));
            }
            if let Some(gun) = self.gun_runtime.get(&(vehicle, slot.clone())).copied() {
                let p = self.props.entry(part).or_default();
                p.shells = Some((gun.pool, gun.charge));
                p.gun_state = Some((gun.state, gun.elapsed));
            }
            if slot.eq_ignore_ascii_case("BASKET") {
                self.set_basket(vehicle, Some(&part_proto));
            }
            // У оригинала части у машины с рождения, и гаджеты на них наложены постановкой части (`SetPartByName`);
            // у нас они заводятся только сейчас (№325: машина гаража мода nekto с двигателем и КПП в сцене).
            crate::gadgets::part_changed(self, vehicle, None, Some(part));
        }
        // Бой собрал машину без правок гаджетов — пусть пересоберёт по реестру.
        if self.gadgets.get(&vehicle).is_some_and(|g| !g.is_empty()) {
            self.parts_changed.insert(vehicle);
        }
        if self.player_vehicle() != Some(vehicle) { self.left_vehicles.insert(vehicle); }
    }

    /// То же для игрока `player`: пересаживается он, а не хост, и прежнюю машину теряет он.
    pub fn change_player_vehicle_of(&mut self, player: i32, new: i32) -> Option<i32> {
        self.get(player)?;
        self.get(new)?;
        // `SM_PLAYER_VEHICLE_CHANGED` → энциклопедия: новая машина с частями.
        self.met_objs.push(new);
        let old = self.player_vehicle_of(player);
        if let Some(o) = old {
            self.entities[player as usize].children.retain(|&c| c != o);
            let e = &mut self.entities[o as usize];
            e.parent = None;
            e.kind = Kind::Vehicle(None);
        }
        self.adopt(player, new);
        self.name_player_vehicle_of(player, new);
        let place = old.and_then(|o| self.get(o)).map(|e| (e.pos, e.rot, e.belong));
        let e = &mut self.entities[new as usize];
        if let Some((pos, rot, belong)) = place {
            (e.pos, e.rot, e.belong) = (pos, rot, belong);
        }
        e.kind = Kind::Vehicle(Some(0));
        e.holder = None;
        self.parts_changed.insert(new);
        old
    }

    /// Положить предмет в машину (`Vehicle::AddThing`): в кузов, а не влез — на «землю»: при открытой
    /// «земле» — на её склад, иначе в новый ящик у машины (`FlushInReferenceChests`).
    pub fn add_thing(&mut self, vehicle: i32, obj: i32) -> bool {
        if self.repo_add_object(vehicle, obj) {
            return true;
        }
        if self.repos.contains_key(&GROUND) {
            return self.repo_add_object(GROUND, obj);
        }
        let size = self.get(obj).map_or((0, 0), |e| self.items.size_of(&e.prototype));
        if !Repository::plain(self.items.ground_size).can_place(size, 1) {
            return false;
        }
        self.to_ground(vehicle, vec![obj]);
        true
    }

    /// `a` враждует с `b` (`Obj::bIsEnemyWith`): оба живы и `a` считает `b` врагом.
    pub fn enemies(&self, a: i32, b: i32) -> bool {
        match (self.get(a), self.get(b)) {
            (Some(x), Some(y)) => x.alive && y.alive && self.relations.borrow().tolerance(x.belong, y.belong) <= crate::game::ENEMY,
            _ => false,
        }
    }

    /// Номер прототипа по имени (`GetPrototypeId`); неизвестный заводится.
    pub fn prototype_id(&mut self, name: &str) -> i32 {
        // С учётом регистра, как `m_prototypeNamesToIds` (`Tank01` — машина, `tank01` — пушка); без регистра — запасной путь.
        match self.prototypes.iter().position(|p| p == name).or_else(|| self.prototypes.iter().position(|p| p.eq_ignore_ascii_case(name))) {
            Some(i) => i as i32,
            None => {
                self.prototypes.push(name.to_string());
                self.prototypes.len() as i32 - 1
            }
        }
    }
}

/// Склад «земли» открытого окна снаряжения в `World::repos`.
pub const GROUND: i32 = -100;

/// Ящик, который ставится на землю для того, что не влезло в машину.
pub const GROUND_CHEST: &str = "someChest";

/// Приказ боссу из скрипта.
#[derive(Clone, Debug)]
pub enum BossOrder {
    NoticePlayer,
    StartPlacingDrone,
    StartMoving(Vec3, Vec3),
    /// `BossMetalArm::Die`.
    Die,
    /// `Boss02::NextState`, `SetJustMovedContainerToBlock`.
    NextState,
    JustMovedToBlock,
    /// `Boss04Drone::SetCustomControl`.
    CustomControl(bool),
}

/// Что класс объекта значит для движка.
pub fn kind_of_class(class: &str) -> Kind {
    if crate::script::is_kind_of(class, "Vehicle") { return Kind::Vehicle(None) }
    match class {
        "Player" => Kind::Player,
        "Vehicle" => Kind::Vehicle(None),
        "Chest" => Kind::Chest,
        c if c.contains("Location") => Kind::Location,
        _ => Kind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::Modifier;

    #[test]
    fn saved_gun_runtime_survives_source_stripping() {
        let game = crate::game::Game::open(crate::game::Game::locate(None).unwrap()).unwrap();
        let mut world = super::World::default();
        let mut scene = crate::formats::xml::Element::new("Objects");
        let vehicle = scene.add(crate::formats::xml::Element::new("Object"));
        vehicle.set("Name", "SavedAmmo").set("Prototype", "Sml301");
        let gun = vehicle.add(crate::formats::xml::Element::new("Parts")).add(crate::formats::xml::Element::new("CABIN_SMALL_GUN"));
        gun.set("Prototype", "maxim01");
        gun.add(crate::formats::xml::Element::new("Runtime")).set("ShellsInPool", 17).set("ShellsInCurrentCharge", 0).set("ChargeState", 7).set("CurrentReChargingTime", 0.25);
        world.collect(&game, &scene, None);
        let id = world.find("SavedAmmo").unwrap();
        assert!(world.src[&id].child("Parts").is_none());
        let gun = &world.gun_runtime[&(id, "CABIN_SMALL_GUN".into())];
        assert_eq!((gun.pool, gun.charge, gun.state), (17, 0, 7));
        assert_eq!(gun.elapsed, 0.25);
    }

    /// №325 (мод nekto): гаджеты-дети машины в сцене новой игры накладываются на её части, как `SetPartByName` при
    /// загрузке не полного сейва; у машины без частей в реестре — когда они заводятся (`ensure_default_parts`); в сейве
    /// правки уже в свойствах и второй раз не накладываются. Снятие возвращает значение прототипа.
    #[test]
    fn scene_gadgets_apply_to_parts() {
        use crate::affix::{get, MAX_HEALTH, MAX_TORQUE};
        use crate::formats::xml::Element;
        let game = crate::game::Game::open(crate::game::Game::locate(None).unwrap()).unwrap();
        let scene = |player: bool| {
            let mut scene = Element::new("Objects");
            let mut car = Element::new("Object");
            car.set("Name", "GadgetCar").set("Prototype", "Bug01").set("Belong", 1100);
            for (slot, proto) in [(0, "additional_stability"), (1, "additional_torque")] {
                car.add(Element::new("Object")).set("Prototype", proto).set("SlotNum", slot);
            }
            car.add(Element::new("Parts"));
            if player {
                let mut p = Element::new("Object");
                p.set("Name", "GadgetPlayer").set("Prototype", "player");
                p.children.push(car);
                scene.children.push(p);
            } else {
                scene.children.push(car);
            }
            scene
        };
        let proto = |w: &super::World, car: i32, slot: &str| w.get(w.part_in(car, slot).unwrap()).unwrap().prototype.clone();
        let base = |w: &super::World, car: i32| {
            let (ch, cab) = (proto(w, car, "CHASSIS"), proto(w, car, "CABIN"));
            (crate::affix::default(w, &ch, MAX_HEALTH).unwrap().0, crate::affix::default(w, &cab, MAX_TORQUE).unwrap().0)
        };
        let now = |w: &super::World, car: i32| (get(w, w.part_in(car, "CHASSIS").unwrap(), MAX_HEALTH), get(w, w.part_in(car, "CABIN").unwrap(), MAX_TORQUE));
        let close = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3;
        let map = game.root.join("data/maps/r1m1");

        // Машина игрока: части заведены до детей — правки ложатся при чтении гаджета.
        let mut w = super::World::load(&game, &map, "r1m1", 4096.0);
        w.from_save = false;
        w.collect(&game, &scene(true), None);
        let car = w.find("GadgetCar").unwrap();
        let (hp, torque) = base(&w, car);
        assert!(close(now(&w, car), (hp + 50.0, torque * 1.1)), "{:?} при прототипе {:?}", now(&w, car), (hp, torque));
        crate::gadgets::remove(&mut w, car, 0);
        crate::gadgets::remove(&mut w, car, 1);
        assert!(close(now(&w, car), (hp, torque)), "снятие не уводит ниже прототипа: {:?}", now(&w, car));

        // Машина вне игрока с гаджетами: части в реестре с загрузки (№327), правки на них; пересадка их не повторяет.
        let mut w = super::World::load(&game, &map, "r1m1", 4096.0);
        w.from_save = false;
        w.collect(&game, &scene(false), None);
        let car = w.find("GadgetCar").unwrap();
        assert!(w.part_in(car, "CABIN").is_some());
        w.ensure_default_parts(car);
        let (hp, torque) = base(&w, car);
        assert!(close(now(&w, car), (hp + 50.0, torque * 1.1)), "{:?}", now(&w, car));

        // Сейв: правки уже в свойствах частей — второй раз не накладываются.
        let mut w = super::World::load(&game, &map, "r1m1", 4096.0);
        w.from_save = true;
        let mut saved = scene(true);
        let parts = saved.children[0].children[0].children.iter_mut().find(|c| c.name == "Parts").unwrap();
        for (slot, p) in crate::generator::default_parts(&game, "Bug01").into_iter().filter(|(_, p)| !p.is_empty()) {
            parts.add(Element::new(&slot)).set("Prototype", p).set("present", "yes");
        }
        w.collect(&game, &saved, None);
        let car = w.find("GadgetCar").unwrap();
        assert!(close(now(&w, car), base(&w, car)), "{:?}", now(&w, car));
    }

    #[test]
    fn guest_start_tank_uses_installed_capacity() {
        use crate::affix::MAX_FUEL;
        let game = crate::game::Game::open(crate::game::Game::locate(None).unwrap()).unwrap();
        let map = game.root.join("data/maps/r1m1");
        let chassis = crate::generator::default_parts(&game, "Bug01")["CHASSIS"].clone();
        for starting_fuel in ["", r#"<Runtime Fuel="0"/>"#] {
            let scene = crate::formats::xml::parse(&format!(r#"<DynamicScene>
                <Object Prototype="player"><Object Name="GuestCar" Prototype="Bug01" ExmFresh="1">
                    <Parts><CHASSIS present="yes" Prototype="{chassis}">{starting_fuel}</CHASSIS></Parts>
                    <Object Prototype="additional_fuel_tank" SlotNum="0" ExmFresh="1"/>
                </Object></Object>
            </DynamicScene>"#)).unwrap();
            let mut world = super::World::load(&game, &map, "r1m1", 4096.0);
            world.from_save = true;
            world.collect(&game, &scene, None);
            let car = world.find("GuestCar").unwrap();
            let base = crate::affix::default(&world, &chassis, MAX_FUEL).unwrap().0;
            let max = base * 1.5;
            assert_eq!(world.fuel[&car], (if starting_fuel.is_empty() { max } else { 0.0 }, max));
        }
    }

    #[test]
    fn saved_trailer_inherits_tractor_belong() {
        let game = crate::game::Game::open(crate::game::Game::locate(None).unwrap()).unwrap();
        let mut world = super::World::default();
        let mut scene = crate::formats::xml::Element::new("Objects");
        let mut tractor = crate::formats::xml::Element::new("Object");
        tractor.set("Name", "SavedOil").set("Prototype", "Molokovoz01").set("Belong", 1001);
        let mut trailer = crate::formats::xml::Element::new("Trailer");
        trailer.set("Name", "SavedOil_Trailer").set("Prototype", "MolokovozTrailer").set("Belong", -1);
        tractor.children.push(trailer);
        scene.children.push(tractor);
        world.collect(&game, &scene, None);
        let tractor = world.find("SavedOil").unwrap();
        let trailer = world.trailers[&tractor];
        assert_eq!(world.get(trailer).unwrap().belong, 1001);
        world.set_belong(tractor, 1025);
        assert_eq!(world.get(trailer).unwrap().belong, 1025);
    }

    /// Игроки: хост (`World::player`) первый в `players`, у второго своя машина и свои деньги.
    #[test]
    fn players_list() {
        let root = crate::game::Game::locate(None).expect("папка игры");
        let game = crate::game::Game::open(root).expect("игра");
        let mut world = super::World::load(&game, &game.root.join("data/maps/r1m1"), "r1m1", 4096.0);
        let host = world.player.expect("хост");
        assert_eq!(world.players, [host]);
        assert_eq!(world.host(), host);
        let guest = world.add_test_player(500);
        assert_eq!(world.players, [host, guest]);
        assert_eq!(world.player, Some(host));
        assert_eq!(world.money_of(guest), 500);
        let (hv, gv) = (world.player_vehicle().unwrap(), world.player_vehicle_of(guest).unwrap());
        assert_eq!(world.player_vehicle_of(host), Some(hv));
        assert_ne!(hv, gv);
        // Передача на другую карту уносит хоста; гость остаётся в списке.
        let passed = world.take_passed().expect("переезд");
        assert_eq!(world.players, [guest]);
        world.put_passed(passed);
        assert_eq!(world.players, [host, guest]);
    }

    /// Безымянная машина игрока из сейва получает имя при загрузке (`Player::AddChild` после `LoadRuntimeValues`):
    /// `PlayerVehicle_<игрок>_<счётчик сейва>`, счётчик +1; названная остаётся при своём. Сейвы до 0.0.0.47 с купленной
    /// машиной без имени ломали обратную пересадку со Scout'а на r3m2 (№35).
    #[test]
    fn unnamed_player_vehicle_named_on_load() {
        let root = crate::game::Game::locate(None).expect("папка игры");
        let game = crate::game::Game::open(root).expect("игра");
        let dir = std::env::temp_dir().join(format!("exm_test_unnamed_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let scene = |name: &str| {
            format!(
                r#"<?xml version="1.0" encoding="windows-1251"?><DynamicScene><Object ObjectId="7" Name="Player1" Belong="1100" Prototype="player"><Runtime NumVehicleWithoutName="3" /><Object ObjectId="8" {name} Belong="1100" Prototype="UralForSale" Pos="0 0 0" /></Object></DynamicScene>"#
            )
        };
        std::fs::write(dir.join("dynamicscene.xml"), scene("")).unwrap();
        let world = super::World::load(&game, &dir, "test", 4096.0);
        let v = world.player_vehicle().expect("машина игрока");
        let player = world.player.unwrap();
        assert_eq!(world.get(v).unwrap().name, format!("PlayerVehicle_{player}_3"));
        assert_eq!(world.vehicles_without_name, 4);
        std::fs::write(dir.join("dynamicscene.xml"), scene(r#"Name="MyCar""#)).unwrap();
        let world = super::World::load(&game, &dir, "test", 4096.0);
        assert_eq!(world.get(world.player_vehicle().unwrap()).unwrap().name, "MyCar");
        assert_eq!(world.vehicles_without_name, 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Масштаб узла (`NodeScale`, свойство 7) из сейва: артефакты Оракула r3m2 (0,35) после загрузки не
    /// распухают до 1 (#59); без атрибута — 1.
    #[test]
    fn node_scale_loaded() {
        let root = crate::game::Game::locate(None).expect("папка игры");
        let game = crate::game::Game::open(root).expect("игра");
        let dir = std::env::temp_dir().join(format!("exm_test_scale_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let scene = r#"<?xml version="1.0" encoding="windows-1251"?><DynamicScene><Object ObjectId="5" Name="art1" Prototype="SgNodeObject" ModelFile="ARTEFACT1" Pos="0 0 0" NodeScale="0.350" /><Object ObjectId="6" Name="art2" Prototype="SgNodeObject" ModelFile="ARTEFACT2" Pos="1 0 0" /></DynamicScene>"#;
        std::fs::write(dir.join("dynamicscene.xml"), scene).unwrap();
        let world = super::World::load(&game, &dir, "test", 4096.0);
        assert_eq!(world.get(world.find("art1").unwrap()).unwrap().scale, 0.35);
        assert_eq!(world.get(world.find("art2").unwrap()).unwrap().scale, 1.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Кто внутри локации — из `InsideId` сейва (`Location::LoadRuntimeValues`): бою, чтобы стоящие внутри не въезжали
    /// заново (r3m2, №35).
    #[test]
    fn location_inside_ids_loaded() {
        let root = crate::game::Game::locate(None).expect("папка игры");
        let game = crate::game::Game::open(root).expect("игра");
        let dir = std::env::temp_dir().join(format!("exm_test_inside_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let scene = r#"<?xml version="1.0" encoding="windows-1251"?><DynamicScene><Object ObjectId="5" Name="Garage_loc" Belong="1100" Prototype="genericLocation" Pos="0 0 0" Radius="20"><Runtime><InsideId Id="9" /><InsideId Id="12" /></Runtime></Object></DynamicScene>"#;
        std::fs::write(dir.join("dynamicscene.xml"), scene).unwrap();
        let world = super::World::load(&game, &dir, "test", 4096.0);
        let loc = world.find("Garage_loc").expect("локация");
        assert_eq!(world.saved_inside, [(loc, 9), (loc, 12)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Оставленная машина игрока в сейве (Урал у гаража r3m2, пока игрок на Scout'е): части объектами — в реестре, с
    /// аффиксами и прочностью, склад — по своему кузову. С №179 части ИИ с номерами также доступны полному Lua API.
    #[test]
    fn left_player_vehicle_keeps_parts() {
        let root = crate::game::Game::locate(None).expect("папка игры");
        let game = crate::game::Game::open(root).expect("игра");
        let dir = std::env::temp_dir().join(format!("exm_test_left_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let scene = r#"<?xml version="1.0" encoding="windows-1251"?><DynamicScene>
            <Object ObjectId="7" Name="Player1" Belong="1100" Prototype="player"><Object ObjectId="8" Name="PlayerScout" Belong="1100" Prototype="ArcadeScout01" Pos="0 0 0" /></Object>
            <Object ObjectId="20" Name="PlayerVehicle_7_0" Belong="1100" Prototype="UralForSale" Pos="50 0 0"><Parts>
                <BASKET present="1" ObjectId="21" Belong="1100" Prototype="uralCargo03" />
                <BASKET_GIANT_GUN present="1" ObjectId="22" Belong="1100" Prototype="hammer01" Durability="439.527" MaxDurability="443.789" Damage="1885.746"><Prefix name="destructive_gun" targetResource="gun" /></BASKET_GIANT_GUN>
            </Parts><Repository><Item PosX="0" PosY="0" ObjectId="23" Prototype="bottle" /></Repository></Object>
            <Object ObjectId="30" Name="Bandit" Belong="1002" Prototype="UralForSale" Pos="90 0 0"><Parts><CABIN present="1" ObjectId="31" Belong="1002" Prototype="uralCab02" /></Parts></Object>
        </DynamicScene>"#;
        std::fs::write(dir.join("dynamicscene.xml"), scene).unwrap();
        let world = super::World::load(&game, &dir, "test", 4096.0);
        let ural = world.find("PlayerVehicle_7_0").expect("Урал");
        let gun = world.part_in(ural, "BASKET_GIANT_GUN").expect("молот в реестре");
        assert_eq!(gun, 22);
        assert_eq!(crate::affix::names(&world, gun), ["destructive_gun"]);
        assert_eq!(world.get(gun).unwrap().health, Some((439.527, 443.789)));
        assert!(world.left_vehicles.contains(&ural));
        assert_eq!(world.repo_amount(ural, "bottle"), 1);
        let bandit = world.find("Bandit").expect("бандит");
        assert_eq!(world.part_in(bandit, "CABIN"), Some(31));
        assert_eq!(world.get(31).unwrap().prototype, "uralCab02");
        assert!(world.left_vehicles.contains(&bandit));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// №327: машина ИИ, чьи части в сцене отличаются от прототипа (свойство, гаджет), получает части в реестре со
    /// свойствами — бой пересоберёт её по ним; обычная машина ИИ — как была, без частей в реестре.
    #[test]
    fn tuned_ai_vehicles_keep_part_properties() {
        let game = crate::game::Game::open(crate::game::Game::locate(None).unwrap()).unwrap();
        let dir = std::env::temp_dir().join(format!("exm_test_tuned_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let scene = r#"<?xml version="1.0" encoding="windows-1251"?><DynamicScene>
            <Object Name="Armed" Belong="1002" Prototype="Bug01" Pos="0 0 0"><Parts>
                <CABIN_SMALL_GUN present="yes" Belong="1002" Prototype="maxim01" Damage="500" /></Parts></Object>
            <Object Name="Tank" Belong="1002" Prototype="Bug01" Pos="50 0 0">
                <Object Prototype="additional_stability" SlotNum="0" /></Object>
            <Object Name="Plain" Belong="1002" Prototype="Bug01" Pos="90 0 0"><Parts>
                <CABIN_SMALL_GUN present="yes" Belong="1002" Prototype="maxim01" /></Parts></Object>
        </DynamicScene>"#;
        std::fs::write(dir.join("dynamicscene.xml"), scene).unwrap();
        let w = super::World::load(&game, &dir, "test", 4096.0);
        let _ = std::fs::remove_dir_all(&dir);
        let armed = w.find("Armed").unwrap();
        let gun = w.part_in(armed, "CABIN_SMALL_GUN").expect("орудие в реестре");
        assert_eq!(crate::affix::get(&w, gun, crate::affix::DAMAGE), 500.0);
        assert!(w.parts_tuned(armed));
        let tank = w.find("Tank").unwrap();
        let chassis = w.part_in(tank, "CHASSIS").expect("шасси в реестре");
        let base = crate::affix::default(&w, &w.get(chassis).unwrap().prototype, crate::affix::MAX_HEALTH).unwrap().0;
        assert_eq!(crate::affix::get(&w, chassis, crate::affix::MAX_HEALTH), base + 50.0);
        assert!(w.parts_tuned(tank));
        let plain = w.find("Plain").unwrap();
        assert!(w.parts_of(plain).is_empty(), "обычная машина ИИ — по прототипам в бою");
    }

    /// Строки модификаторов из скриптов игры (`Modifier::ReadFromStr`, `Apply`).
    #[test]
    fn modifier_strings() {
        assert_eq!(Modifier::parse("= 0"), Modifier::Set(0.0));
        assert_eq!(Modifier::parse("= -1000"), Modifier::Set(-1000.0));
        assert_eq!(Modifier::parse("+ 300"), Modifier::Add(300.0));
        assert_eq!(Modifier::parse("- 1000"), Modifier::Sub(1000.0));
        assert_eq!(Modifier::parse("-10"), Modifier::Add(-10.0));
        assert_eq!(Modifier::parse("^"), Modifier::Back);
        assert_eq!(Modifier::parse("* 0.1").apply(50.0, 200.0), 70.0);
        assert_eq!(Modifier::parse("/ 0.1").apply(50.0, 200.0), 30.0);
    }
}
