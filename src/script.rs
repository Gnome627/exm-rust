//! Скрипты игры: Lua из `data/scripts` и триггеры карты.
//!
//! Оригинал исполняет Lua 5.0; здесь — Lua 5.1 из `mlua`, а разницу закрывает `compat.lua` самой
//! игры (`getn`, `tinsert`, `strfind`…) и совместимость 5.1 (`arg` у функций с `...`). Порядок
//! загрузки — как в оригинале: при запуске `core.lua`, при создании сервера — `server.lua`
//! (`CServer::Init`), затем триггеры карты, каждый — функцией `trigger<Имя>(trigger)`
//! (`Trigger::_LoadScriptFromMapXML`). Триггеры исполняются по `trigger.cpp`: включённый ждёт
//! своих событий, событие переводит его в «действие», и на ближайшем шаге вызывается его функция.
//!
//! Файлы в cp1251; строки в Lua — байты, поэтому текст скриптов не перекодируется, а в лог
//! выводится через cp1251.

use crate::ai::{self, Actions, Ai, Matrix, Param};
use crate::combat;
use crate::formats::xml;
use crate::world::{Command, Entity, Kind, World};
use anyhow::Result;
use glam::{Quat, Vec3};
use mlua::{AnyUserData, Function, Lua, MetaMethod, Table, UserData, UserDataMethods, Value, Variadic};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Байты cp1251 в строку для лога.
pub fn text(bytes: &[u8]) -> String {
    encoding_rs::WINDOWS_1251.decode(bytes).0.into_owned()
}

/// Что накопилось при исполнении: ошибки и функции, которых скриптам не хватило.
#[derive(Default)]
pub struct Report {
    pub files: Vec<String>,
    pub errors: Vec<String>,
    /// Имя глобальной функции, которой нет, и сколько раз её звали.
    pub missing: BTreeMap<String, u32>,
    /// Метод объекта, которого нет («Класс:Метод»), и сколько раз его звали.
    pub missing_methods: BTreeMap<String, u32>,
    /// Сколько раз сработал каждый триггер.
    pub fired: BTreeMap<String, u32>,
}

impl Report {
    fn error(&mut self, place: &str, e: &mlua::Error) {
        let message = e.to_string();
        // «attempt to call global 'X' (a nil value)» — функции X нет в движке.
        if let Some(name) = message.split("attempt to call global '").nth(1).and_then(|r| r.split('\'').next()) {
            *self.missing.entry(name.to_string()).or_default() += 1;
        }
        let first = message.lines().next().unwrap_or("").to_string();
        self.errors.push(format!("{place}: {first}"));
    }
}

/// Состояние триггера (`Trigger::m_state`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Off,
    Wait,
    Action,
}

/// Личное гостя сети, снятое до итога хоста (`Script::personal_keep`, №282): ход личных триггеров (имя, состояние,
/// счётчик, от чьего лица) и значения личных переменных (номер триггера, имя, значение Lua).
#[derive(Default)]
pub struct PersonalKept {
    triggers: Vec<(String, State, i32, Option<i32>)>,
    vars: Vec<(i32, String, Value)>,
}

/// Триггер карты: события, при которых он срабатывает, и его функция.
pub struct Trigger {
    pub name: String,
    pub entity: i32,
    pub state: State,
    /// Период для `GE_TIME_PERIOD`, секунды, и когда он истечёт.
    pub period: Option<f32>,
    pub due: f64,
    /// События с объектом: `GE_OBJECT_ENTERS_LOCATION` и прочие.
    pub events: Vec<(String, String)>,
    pub has_script: bool,
    /// Путь ролика для `GE_START_CINEMATIC_FLY` (`flypath`) и сообщение для
    /// `GE_START_CINEMATIC_MSG` (`msgid`).
    pub fly_path: String,
    pub msg_id: i32,
    /// Чем вызван (`GetCallObjName`) и счётчик (`IncCount`).
    pub call_obj: String,
    pub call_event: String,
    pub call_obj_id: i32,
    pub count: i32,
    /// Номера объектов, которые скрипт отметил (`AddTriggeredObjectID`, `ObjectIDs` в сейве).
    pub obj_ids: Vec<i32>,
    /// Номер первого поднятого события (`World::event_seq`), которое триггер ещё слышит: включённый триггер подписан на
    /// события с этой минуты (`m_eventRecipients`), а поднятые раньше — уже разосланы (`CauseEvent` → `PostMessage`).
    pub since: u64,
    /// От чьего лица выполнить скрипт (`Shared::acting`): машина другого игрока сети, вызвавшая событие локации.
    pub acting: Option<i32>,
    /// Включён (`Activate`) из скрипта от лица другого игрока: и сам выполнится от его лица (ролик выезда
    /// `RolikExitToMap12` разворачивает машину того, кто въехал в `ToR1M2`).
    pub inherit: Option<i32>,
    /// Скрипт пересаживает игрока (`g_Player:AddChild`, `AddPlayerNewVehicle`, `CapturePlayerVehicle`): в сети от лица
    /// гостя его выполняет гость у себя (`Shared::forward`, решение пользователя 23.11.2026, №346).
    pub swaps_player: bool,
}

// Booster Mod r1m1 обращается к машине через необъявленную переменную с именем команды.
// Узнаём исходные тела четырёх триггеров, чтобы не менять правки других версий мода.
fn booster_companion_spawn(name: &str, script: &str) -> Option<String> {
    let (team, prototype, marker, skin) = match name {
        "FATERSTRUCKTEST" => ("FATER", "Faterstruck", "jhlight1", 3),
        "TIMTEST" => ("TIM", "Timsveh", "jhlight2", 2),
        "HAROLDSPAWN" => ("HAROLD", "Haroldsveh", "jhlight3", 4),
        "GEORGSPAWN" => ("GEORG", "Georgsveh", "jhlight4", 3),
        _ => return None,
    };
    let lines: Vec<_> = script.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    let [spawn, light, set_skin, tail @ ..] = lines.as_slice() else { return None };
    if !spawn.starts_with(&format!(r#"TeamCreate("{team}", "#))
        || !spawn.ends_with(&format!(r#"{{"{prototype}"}}, nil, 1)"#))
        || !light.starts_with(&format!(r#"CreateNewSgNodeObject("ET_PS_HLIGHT", "{marker}", "#))
        || *set_skin != format!("{team}:SetSkin({skin})")
    {
        return None;
    }
    let trailer = match (team, tail) {
        ("FATER", [r#"FATER:AttachTrailer("BugTrailer")"#, "trigger:Deactivate()"]) => {
            r#"if not vehicle:GetTrailer() then vehicle:AttachTrailer("BugTrailer") end"#
        }
        ("TIM" | "HAROLD" | "GEORG", ["trigger:Deactivate()"]) => "",
        _ => return None,
    };
    // Старый сейв уже мог сохранить машину и указатель, но оставить триггер активным.
    Some(format!(r#"
local vehicle = GetEntityByName("{team}_vehicle_0")
if not vehicle then
    {spawn}
    {light}
    vehicle = GetEntityByName("{team}_vehicle_0")
end
if vehicle then
    vehicle:SetSkin({skin})
    {trailer}
end
trigger:Deactivate()
"#))
}

/// Исходные опечатки стройки Booster Mod на r1m2: пропущенные запятые и номера квестов r1m1.
fn booster_construction_script(name: &str, script: &str) -> Option<String> {
    let (old, new) = match name {
        "SinPlace" | "Trigged_ConstructionPlace01" => (
            "Quaternion(0.0000 -0.6868 0.0000 0.7269)",
            "Quaternion(0.0000, -0.6868, 0.0000, 0.7269)",
        ),
        "Trigged_ConstructionPlace06" | "Trigged_ConstructionPlace07" => (
            "CVector(2321.413 0.000 1989.853)", "CVector(2321.413, 0.000, 1989.853)",
        ),
        "Trigged_ConstructionPlace11" => (
            "CompleteQuest( \"r1m1_Construct_Quest1\" )", "CompleteQuest( \"r1m2_Construct_Quest1\" )",
        ),
        _ => return None,
    };
    script.contains(old).then(|| {
        let fixed = script.replace(old, new);
        if name == "Trigged_ConstructionPlace11" {
            fixed.replace("TakeQuest( \"r1m1_Construct_Quest2\" )", "TakeQuest( \"r1m2_Construct_Quest2\" )")
        } else {
            fixed
        }
    })
}

/// Скрипт триггера пересаживает игрока (без закомментированного `--`).
fn swaps_player(script: &str) -> bool {
    script.lines().map(|l| l.split("--").next().unwrap_or("")).any(|l| l.contains("g_Player:AddChild") || l.contains("AddPlayerNewVehicle") || l.contains("CapturePlayerVehicle"))
}

/// Общие данные скриптов и движка: реестр объектов, триггеры, сводка.
pub struct Shared {
    pub world: World,
    pub triggers: Vec<Trigger>,
    pub report: Report,
    /// Катсцена (`cinematic.rs`): пути камеры, очередь роликов, ход, панель катсцены. События
    /// катсцены последнего шага скриптов (их же разбирают триггеры) — для боя: въезд в город.
    pub cine: crate::cinematic::Cinematic,
    pub cine_events: Vec<crate::cinematic::Event>,
    /// Места машин-целей катсцены такими, как их рисует кадр (между двумя шагами мира): реестр знает место после
    /// последнего шага, и камера, наведённая по нему на машину, нарисованную между шагами, дрожала.
    pub cine_poses: HashMap<i32, (Vec3, Quat)>,
    /// Консоль (`g_Console`): вывод скриптов (`PrintF`, `println`) и их просьбы — к консоли игры.
    pub console: ConsoleIo,
    /// Просьбы скриптов к камере игры: развернуть за машину игрока
    /// (`SetCameraBehindPlayerVehicle`), повернуть к объекту (`SetCameraDirectionToObj`).
    pub camera_behind: bool,
    pub camera_to: Option<i32>,
    /// `SetCameraAngle`: рыск камеры (в градусах вида оригинала).
    pub camera_angle: Option<f32>,
    /// Корень игры: катсцена ищет файлы путей и от него.
    pub cine_root: PathBuf,
    /// Матрицы решений ИИ, их имена, реестр функций ИИ по именам и ИИ объектов.
    pub matrices: Vec<Matrix>,
    pub matrix_names: HashMap<String, usize>,
    pub funcs: Vec<String>,
    pub ais: HashMap<i32, Ai>,
    /// Команды машин: строй, путь и отсчёт до следующего шага их ИИ (раз в 0,3 с).
    pub teams: HashMap<i32, TeamState>,
    pub passmap: Option<crate::squad::PassMap>,
    /// Бой ИИ (`combat.rs`): прототипы тактик и ролей, числа боя, роли машин, что известно о
    /// машинах для боя, события «заметил врага» и «по мне стреляют», `rand()` оригинала.
    pub tactics: combat::Tactics,
    pub combat: combat::Props,
    pub roles: HashMap<i32, combat::Role>,
    pub fighters: HashMap<i32, combat::Fighter>,
    /// Машины на внешнем пути (`bIsMovingAlongExternalPath`) — бой отражает их сюда каждый шаг.
    pub on_paths: std::collections::HashSet<i32>,
    pub notices: Vec<Notice>,
    pub rand: combat::Rand,
    /// Для караванов и бродяг (`wanderers.rs`): команды, дошедшие до цели (`GE_TARGET_REACHED`), и
    /// закончившие бой (`GE_ENEMY_DESTROYED`); подбитые караваны и обидчики (`GE_UNDER_ATTACK`
    /// каравана); машины, которые стреляют по цели без роли (`FireFromWeaponAI` каравана).
    pub reached: Vec<i32>,
    pub enemy_destroyed: Vec<i32>,
    pub caravan_hits: Vec<(i32, i32)>,
    pub forced_fire: HashMap<i32, i32>,
    /// Просьбы скриптов к погоде (`UpdateWeather`, `SetWeather`): `None` — пересчитать время суток,
    /// номер — сменить погоду и пересчитать.
    pub weather: Vec<Option<usize>>,
    /// Сеть, гость: погода хоста из итога сюжета (`worldsync`) — номер, как у `SetWeather`.
    pub net_weather: Option<usize>,
    /// Просьбы скриптов к музыке: `Some(имя)` — `PlayCustomMusic`, `None` — `StopPlayingCustomMusic`.
    pub music: Vec<Option<String>>,
    /// Хост сетевой игры: действия скриптов, которых не видно в командах боя (музыка, пути пешеходов), — гостям
    /// (`drive/netops.rs`).
    pub net_ops: Vec<crate::net::Op>,
    /// `PauseRadio` / `ResumeRadio`: радио молчит.
    pub radio_paused: bool,
    /// `ShowDeathMenu`: меню гибели (`UM_SHOWGAMEMENU` с `DEATH_LEVEL_NAME`), окна сообщений — закрыть отменой.
    pub death_menu: bool,
    /// Босс в окне здоровья (`MainGameInterface:SetupForBoss`, `m_bossId`); -1 — окна нет.
    pub boss_indicator: i32,
    /// Объекты на пути камеры (`CinematicMover`): движок по номеру — что ведёт, путь, сколько прошло.
    pub movers: HashMap<i32, (i32, crate::cinematic::CameraPath, f32)>,
    /// Рельеф карты (`ObjContainer::GetHeight`).
    pub terrain: Option<Rc<crate::level::Terrain>>,
    /// Города с условным выездом (`TownDlg::m_conditionalClosingInfoList`): имя города и карта, как их дал скрипт.
    /// Переезд их не стирает (`GameDataClear(true)`), сейв пишет узлом `<TownDlg>`.
    pub conditional_closing: Vec<(String, String)>,
    /// `Location::m_timeOut`: сколько ещё до следующего `GE_OBJECT_IN_LOCATION` локации (по номеру объекта), с.
    pub location_timeouts: HashMap<i32, f32>,
    /// `Location::m_timeForNextCheck` и `m_numFramesPassed`: сколько ещё до проверки въезда и выезда (с) и сколько
    /// кадров локация проверялась.
    pub location_checks: HashMap<i32, (f32, u32)>,
    /// Штатный триггер стройки Booster Mod ждёт молоковоз союзной группировки в STRCKcoord.
    booster_escort: bool,
    /// Шагов скриптов со временем (`dt > 0`) с начала карты: главное меню держит экран чёрным, пока скрипт не успел
    /// начать облёт (`Drive::menu_intro_pending`).
    pub world_steps: u32,
    /// `SetGameSpeed` (`Timer::SetTimeScale`): во сколько раз быстрее идёт время игры.
    pub time_scale: f32,
    pub time_scales: [f32; 3],
    pub bindings: crate::input::Bindings,
    pub bindings_changed: bool,
    pub binding_resets: Vec<Option<String>>,
    pub dump_scene: Vec<PathBuf>,
    pub dump_sound: bool,
    pub(crate) graph: node_api::Graph,
    pub(crate) submarines: BTreeMap<i32, submarine_api::Submarine>,
    /// `PlayVideo(файл)`: ролик окну.
    pub video: Option<String>,
    /// Эффекты от скриптов (`CreateEffectTTLed`, `CreateEffectInsertedInRemove`): заготовка, место, время жизни, с.
    pub effects: Vec<(String, glam::Vec3, Option<f32>)>,
    /// Радар (`Radar:Allow…`, `SetScanRadius`).
    pub radar: RadarSettings,
    /// Скрипт попросил автосохранение (`SavesManager:AutoSave(имя)`): имя сейва (пусто — имя карты).
    pub autosave: Option<String>,
    /// Ожидающие сбора личных данных сетевые сохранения хоста.
    pub net_save_paths: Vec<crate::sim::SaveRequest>,
    pub net_save_busy: bool,
    /// Можно ли сохраняться (`ObjContainer::m_bSaveAllowed`, `AllowSave` скриптов; каждая загрузка карты —
    /// снова можно, `CServer::Init`).
    pub save_allowed: bool,
    /// Всплывающие сообщения для интерфейса (`AddFadingMsg…Formatted`).
    pub messages: Vec<Message>,
    /// Разговор с человеком: что скрипты реплик велели окну разговора.
    pub talk: Talk,
    /// Журнал: описания квестов, взятые квесты, точки маршрута, история, книги (`journal.rs`).
    pub journal: crate::journal::Journal,
    /// Сведения о картах (`LevelInfoManager`, `levelinfo.rs`): описания, известные и посещённые
    /// карты, объекты карт, видимость.
    pub levels: crate::levelinfo::LevelInfos,
    /// Окно сообщения, которого ждёт триггер (`MsgManager:ShowMsgBox`): его покажет интерфейс.
    pub ask: Option<Ask>,
    /// Сеть, у хоста: триггер выполняется от лица другого игрока — машина его в реестре (`World::remote`).
    /// `g_Player:GetVehicle()` отдаёт её, окно сообщения уходит ему, `PassToMap` — с ним инициатором (решение
    /// пользователя 27.10.2026, issue #34: выезд гостя с карты).
    pub acting: Option<i32>,
    /// Сеть: с прошлого раза выполнялся личный триггер (`netpersonal`, №282) — скачок своей машины от него (переезд
    /// Пешта) не сюжетный, хост не собирает к себе гостей (`Drive::net_place_host` забирает флажок).
    pub personal_ran: bool,
    /// Хост сети: триггеры, пересаживающие игрока, дошедшие до выполнения от лица гостя, — машина гостя и имя; их
    /// выполняет он сам (`net::Op::RunTrigger`, №346).
    pub forward: Vec<(i32, String)>,
    /// Гость сети: триггеры, которые он выполняет у себя (присланные хостом и включённые ими), — как личные: итог хоста
    /// их ход не затирает (№346). Карта и имя.
    pub local_triggers: HashSet<(String, String)>,
    /// Выполняется местный триггер гостя: что он включит — тоже местное.
    pub local_run: bool,
    /// Гость: машины мира хоста, в которые он пересел местным триггером (`net::Message::Took`).
    pub took: Vec<i32>,
    /// Сеть, хост: замечают ли локации машины других игроков («Активация триггеров гостями», пожелание #34).
    pub remote_triggers: bool,
    /// Переезд на другую карту, начатый `PassToMap` (`thePassageData`).
    pub passage: Option<Passage>,
    /// Справка (`HelpManager`): автосправка и показанные экраны профиля, просьбы скриптов показать справку.
    pub help: HelpState,
    /// Сеть в торговле (`netshop`): замки кабин, кузовов и машин мастерской и вид прилавков хоста.
    pub net_shop: crate::netshop::State,
    /// Примерка скина в мастерской (№215): машина и купленный скин, пока окно скинов открыто. Другим игрокам сети
    /// уходит купленный — примерка видна только своему экрану (решение пользователя 10.11.2026).
    pub skin_preview: Option<(i32, i32)>,
    /// Сеть в ящиках (`netchest`): ящики хоста у гостя и вклады гостей у хоста.
    pub net_chest: crate::netchest::State,
}

/// Справка профиля (`PP_AUTOHELP_ENABLED`, `PP_HELP_ID_*`) и просьбы `HelpManager:ShowHelp` (строка справки, можно ли
/// отключить автосправку). `inited` — уже взято из настроек профиля, `dirty` — изменилось, профиль надо записать.
#[derive(Clone, Debug, Default)]
pub struct HelpState {
    pub autohelp: bool,
    pub shown: std::collections::BTreeSet<String>,
    /// Режим списка товаров магазина (`PP_WARELIST_MODE`): все товары — `true`. Живёт в профиле, как у оригинала,
    /// поэтому раскрытый список не сворачивается до конца прохождения.
    pub ware_full: bool,
    pub requests: Vec<(String, bool)>,
    pub inited: bool,
    pub dirty: bool,
}

/// Просьба окна сообщения: текст строки, кнопки (`numButtons`), ставить ли игру на паузу.
#[derive(Clone, Debug)]
pub struct Ask {
    /// Номер строки (`MsgInfo`).
    pub id: i32,
    pub text: String,
    pub buttons: u32,
    pub pause: bool,
    /// Триггер выполняется от лица другого игрока сети (`Shared::acting`): спросить его машину, а не показывать здесь.
    pub remote: Option<i32>,
}

/// Переезд (`PassageData`): куда, в какую локацию, курс (-1 — от парной локации) и сколько секунд
/// уже темнеет экран (`m_fadingStartTime`).
#[derive(Clone, Debug)]
pub struct Passage {
    pub map: String,
    pub location: String,
    pub angle: i32,
    pub immediate: bool,
    pub fading: f32,
    /// Переезд начат триггером от лица другого игрока сети (машина в реестре хоста): сбор у него, отменяет он.
    pub initiator: Option<i32>,
}

/// Скрипты и консоль игры (`g_Console`): текст в вывод (`PrintF`), строки как набранные (`InputLine`), команды
/// (`executeCommand` — то, что не разобрано здесь), открыть или закрыть (`Toggle`), очистить, доля экрана.
#[derive(Default)]
pub struct ConsoleIo {
    pub out: Vec<String>,
    pub input: Vec<String>,
    pub commands: Vec<String>,
    pub toggle: Option<bool>,
    pub clear: bool,
    pub screen: Option<f32>,
}

/// Флаги скрипта реплики (`ConversationWnd::m_scriptFlags`): конец разговора, начало нового,
/// меню динамических квестов, выезд из города; конец, начало и выезд — разговор уходит.
pub const TALK_END: u32 = 1;
pub const TALK_START: u32 = 2;
pub const TALK_QUESTS: u32 = 4;
pub const TALK_LEAVE_TOWN: u32 = 8;
pub const TALK_EXIT: u32 = TALK_END | TALK_START | TALK_LEAVE_TOWN;

/// Разговор для скриптов реплик.
#[derive(Default, Debug)]
pub struct Talk {
    /// Человек на время скрипта реплики (`Npc::SetCurrentNpc`, `g_CurrentNpc`).
    pub npc: Option<i32>,
    /// Итог условия (`RepliesManager:SetConditionValue`).
    pub cond: i32,
    pub flags: u32,
    /// `TalkWithNpcDlg:Show(id)` — разговор с этим человеком; `Hide(выезд)`.
    pub show: Option<i32>,
    pub hide: Option<bool>,
    /// `MotherPanel:LeaveTown(быстро)`.
    pub leave_town: Option<bool>,
    /// Выбранная тема поручения бармена (`ConversationWnd::m_curDynamicQuest`).
    pub dyn_quest: Option<i32>,
    /// Машина игрока въехала в локацию с людьми (`Location::_CheckIncomingOutgoingObjects` → сообщение 66554,
    /// `TalkWithNpcDlg::OnLocationNpc`): номер локации.
    pub location: Option<i32>,
}

/// Что показывает радар (`RadarWnd`): точки маршрута, машины, турели, расстояния и радиус обзора
/// (`None` — `defaultRadarScanRadius`, 500 м). Сразу — только точки маршрута; остальное
/// разрешают скрипты (`SetRadarUpgrade`).
#[derive(Clone, Debug)]
pub struct RadarSettings {
    pub test: i32,
    pub nav_points: bool,
    pub vehicles: bool,
    pub turrets: bool,
    pub distances: bool,
    pub scan_radius: Option<f32>,
}

impl Default for RadarSettings {
    fn default() -> Self {
        RadarSettings { test: 0, nav_points: true, vehicles: false, turrets: false, distances: false, scan_radius: None }
    }
}

/// Параметр сообщения (`AIParam` → `FormatParam`): число или строка.
#[derive(Clone, Debug)]
pub enum MsgParam {
    Num(i64),
    Str(String),
    /// Предмет для `%s`: полное имя прототипа (`GetFullDescriptionWithAffixes`).
    Proto(String),
    /// Предмет-объект для `%s`: полное имя с аффиксами (`Obj::GetFullDescriptionWithAffixes`); интерфейс заменяет его
    /// строкой (`Hud`: `iteminfo::full_name`), пока объект жив.
    Obj(i32),
    /// Строка для `%s`, в которой ещё свои параметры: описание динамического квеста
    /// (`FormatStringForDynamicQuest`).
    Dyn(String, Vec<MsgParam>),
}

/// Всплывающее сообщение: важное ли, текст или `id` строки, параметры.
#[derive(Clone, Debug)]
pub struct Message {
    pub important: bool,
    pub by_id: bool,
    pub text: String,
    pub params: Vec<MsgParam>,
}

/// Событие боя для команды машины.
#[derive(Clone, Copy, Debug)]
pub enum Notice {
    /// Машина команды заметила врага (`GE_NOTICE_ENEMY`).
    Seen { team: i32, enemy: i32 },
    /// По машине команды попали (`GE_UNDER_ATTACK`).
    Hit { team: i32, attacker: i32 },
}

pub struct TeamState {
    pub formation: crate::squad::Formation,
    pub path: Option<(Vec<glam::Vec2>, bool)>,
    pub timer: f32,
    /// Тактика боя (номер в `Tactics::tactics`), названная скриптом тактика
    /// (`TeamTacticPrototype`), можно ли её назначать (`TeamTacticShouldBeAssigned`).
    pub tactic: Option<usize>,
    pub tactic_name: String,
    pub assign_tactic: bool,
    /// Пересмотреть бой на ближайшем шаге (`m_needAdjustBehaviour`); догнать цели (`m_bMustMoveToTarget`).
    pub need_adjust: bool,
    pub must_move: bool,
    /// Силы ухода с линии огня своих по машинам (`m_steeringForceMap`).
    pub steering: HashMap<i32, Vec3>,
    /// Команда уже вступала в бой (для лога).
    pub fought: bool,
    /// Когда обидчик последний раз попал по машине команды (`World::clock`) — кого держать целью (№167).
    pub hits: HashMap<i32, f64>,
}

impl TeamState {
    pub fn new(polyline: Vec<glam::Vec2>) -> Self {
        TeamState {
            formation: crate::squad::Formation::new(polyline),
            path: None,
            timer: 0.0,
            tactic: None,
            tactic_name: String::new(),
            assign_tactic: true,
            need_adjust: true,
            must_move: false,
            steering: HashMap::new(),
            fought: false,
            hits: HashMap::new(),
        }
    }
}

/// Шаг ИИ команды — раз в столько секунд (`TIMEOUT_FOR_ADJUSTING_VEHICLES`).
const TEAM_TIMEOUT: f32 = 0.3;
/// Машины команды идут не быстрее 50 км/ч (`Team::m_maxTeamSpeed`).
const TEAM_SPEED: f32 = 13.888_889;

impl Shared {
    /// Машины команды по порядку: дети команды, которые стоят в мире и живы.
    pub fn team_vehicles(&self, team: i32) -> Vec<i32> {
        let Some(t) = self.world.get(team) else { return Vec::new() };
        t.children.iter().copied().filter(|&c| self.world.get(c).is_some_and(|e| e.alive && matches!(e.kind, Kind::Vehicle(Some(_))))).collect()
    }

    /// Состав команды для скриптов (`Team::m_vehicles`): живые машины-дети, и те, что созданы на этом шаге и ещё не
    /// встали в бой, — `TeamCreate` и сразу `GetVehicle(i)` в одном скрипте.
    pub fn team_members(&self, team: i32) -> Vec<i32> {
        let Some(t) = self.world.get(team) else { return Vec::new() };
        t.children.iter().copied().filter(|&c| self.world.get(c).is_some_and(|e| e.alive && matches!(e.kind, Kind::Vehicle(_)))).collect()
    }

    /// Команда машины: родитель, если он команда.
    pub fn team_of(&self, vehicle: i32) -> Option<i32> {
        self.world.get(vehicle)?.parent.filter(|&p| self.world.get(p).is_some_and(|e| is_team(&e.class)))
    }

    /// Состояние команды, заведённое при первой надобности. Строй — из `<Formation Prototype>`
    /// прототипа команды, без него — `caravanFormation` (`TEAM_DEFAULT_FORMATION_PROTOTYPE`).
    pub fn team_state(&mut self, team: i32) -> &mut TeamState {
        let proto = self.world.get(team).map(|e| e.prototype.to_ascii_lowercase()).unwrap_or_default();
        let polyline = self.world.team_formations.get(&proto).cloned().unwrap_or_else(|| self.world.formation.clone());
        self.teams.entry(team).or_insert_with(|| TeamState::new(polyline))
    }
}

impl Shared {
    /// Номер функции ИИ по имени (`AIManager::GetFuncNum`); реестр пополняется по мере надобности.
    pub fn func_num(&mut self, name: &str) -> usize {
        if name.is_empty() {
            return ai::NONE;
        }
        match self.funcs.iter().position(|f| f == name) {
            Some(i) => i,
            None => {
                self.funcs.push(name.to_string());
                self.funcs.len() - 1
            }
        }
    }
}

/// Матрица решений в Lua (объект, который строит `aireader.lua`).
#[derive(Clone, Copy)]
struct MatrixHandle(usize);

impl UserData for MatrixHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("GetName", |lua, this, ()| Ok(shared(lua).borrow().matrices[this.0].name.clone()));
        methods.add_method("GetClassName", |_, _, ()| Ok("DecisionMatrix"));
        methods.add_method("GetRefCount", |_, _, ()| Ok(0));
        methods.add_method("IsKindOf", |_, _, name: String| Ok(flag(api::is_kind_of("DecisionMatrix", &name))));
        fn with(lua: &Lua, this: &MatrixHandle, f: impl FnOnce(&mut Matrix, &mut Shared)) {
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let mut m = std::mem::take(&mut sh.matrices[this.0]);
            f(&mut m, &mut sh);
            sh.matrices[this.0] = m;
        }
        let name = |v: &Value| match v {
            Value::String(s) => text(&s.as_bytes()),
            _ => String::new(),
        };
        methods.add_method("AddSignal", move |lua, this, (signal, ext, func): (Value, Value, Value)| {
            let (signal, ext, func) = (name(&signal), name(&ext), name(&func));
            with(lua, this, |m, sh| {
                let scheme = (!ext.is_empty()).then(|| ext.trim_start_matches('S').parse::<usize>().ok()).flatten();
                let f = sh.func_num(&func);
                m.add_signal(&signal, scheme, f);
            });
            Ok(())
        });
        methods.add_method("AddState", move |lua, this, (state, func): (Value, Value)| {
            let (state, func) = (name(&state), name(&func));
            with(lua, this, |m, sh| {
                let f = sh.func_num(&func);
                m.add_state(&state, f);
            });
            Ok(())
        });
        methods.add_method("SetRetValueInterpretation", move |lua, this, (state, scheme, signal): (Value, Value, Value)| {
            let (state, scheme, signal) = (name(&state), name(&scheme), name(&signal));
            if let Ok(n) = scheme.trim_start_matches('S').parse::<usize>() {
                with(lua, this, |m, _| m.set_ret_value(&state, n, &signal));
            }
            Ok(())
        });
        methods.add_method("SetDefaultState", move |lua, this, state: Value| {
            let state = name(&state);
            with(lua, this, |m, _| m.set_default(&state));
            Ok(())
        });
        methods.add_method("AddDefaultStateParam", move |lua, this, func: Value| {
            let func = name(&func);
            with(lua, this, |m, sh| {
                let f = sh.func_num(&func);
                m.add_default_param(f);
            });
            Ok(())
        });
        methods.add_method("SetExitState", move |lua, this, state: Value| {
            let state = name(&state);
            with(lua, this, |m, _| m.set_exit(&state));
            Ok(())
        });
        methods.add_method("FitMatrix", |lua, this, ()| {
            with(lua, this, |m, _| m.fit());
            Ok(())
        });
        methods.add_method("SetSaveStackFlag", move |lua, this, (state, signal): (Value, Value)| {
            let (state, signal) = (name(&state), name(&signal));
            with(lua, this, |m, _| m.save_stack(&state, &signal));
            Ok(())
        });
        methods.add_method("ClearTemporaryParams", |lua, this, ()| {
            with(lua, this, |m, _| m.clear_tmp());
            Ok(())
        });
        methods.add_method("AddTemporaryParam", move |lua, this, func: Value| {
            let func = name(&func);
            with(lua, this, |m, sh| {
                let f = sh.func_num(&func);
                m.add_tmp(f);
            });
            Ok(())
        });
        methods.add_method("AddCommand", move |lua, this, (state, signal, new_state): (Value, Value, Value)| {
            let (state, signal, new_state) = (name(&state), name(&signal), name(&new_state));
            with(lua, this, |m, _| m.add_command(&state, &signal, &new_state));
            Ok(())
        });
        methods.add_method("AddSublevel", move |lua, this, (state, child): (Value, Value)| {
            let state = name(&state);
            if let Value::UserData(u) = child {
                if let Ok(c) = u.borrow::<MatrixHandle>() {
                    let c = c.0;
                    with(lua, this, |m, _| m.add_sublevel(&state, c));
                }
            }
            Ok(())
        });
    }
}

/// Матрица по имени файла (`AIManager::LoadMatrix`): уже прочитанная — из реестра, иначе её
/// строит `ReadMatrix` из `aireader.lua`.
fn load_matrix(lua: &Lua, file: &str) -> Option<usize> {
    let key = file.to_ascii_lowercase();
    if let Some(&i) = shared(lua).borrow().matrix_names.get(&key) {
        return Some(i);
    }
    let read: Function = lua.globals().get("ReadMatrix").ok()?;
    match read.call::<Value>(file) {
        Ok(Value::UserData(u)) => {
            let i = u.borrow::<MatrixHandle>().ok()?.0;
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            sh.matrices[i].name = file.to_string();
            sh.matrix_names.insert(key, i);
            Some(i)
        }
        Ok(_) => None,
        Err(e) => {
            shared(lua).borrow_mut().report.error(&format!("матрица {file}"), &e);
            None
        }
    }
}

/// ИИ объекта по матрице его прототипа (`DecisionMatrix`), если она есть.
/// Класс команды: `Team` и его наследники (`CaravanTeam`, `VagabondTeam`, `InfectionTeam`).
pub fn is_team(class: &str) -> bool {
    class.ends_with("Team")
}

/// Босс (`help::IsBoss`: ресурс прототипа — из `BOSS`, `BOSS01`…`BOSS04`): у игры так описаны ровно эти классы.
pub fn is_boss(class: &str) -> bool {
    matches!(class, "Boss02" | "Boss03" | "Boss04" | "BossMetalArm")
}

fn attach_ai(lua: &Lua, id: i32) {
    let file = {
        let sh = shared(lua);
        let sh = sh.borrow();
        let Some(e) = sh.world.get(id) else { return };
        if sh.ais.contains_key(&id) {
            return;
        }
        sh.world.matrices.get(&e.prototype.to_ascii_lowercase()).cloned()
    };
    if let Some(m) = file.and_then(|f| load_matrix(lua, &f)) {
        shared(lua).borrow_mut().ais.insert(id, Ai::new(m));
    }
}

/// Поведение объектов для исполнителя матриц: функции состояний и параметров ИИ по именам.
/// Не перенесённая функция отмечается в сводке и отвечает «продолжаю» (0).
struct WorldActions<'a> {
    sh: &'a mut Shared,
    id: i32,
    matrices: &'a [Matrix],
}

impl WorldActions<'_> {
    /// Функции команды (`Team::TeamAIOn…`), движение — по `team.cpp`.
    fn team_action(&mut self, name: &str, ai: &Ai) -> Param {
        let id = self.id;
        let vehicles = self.sh.team_vehicles(id);
        let sh = &mut *self.sh;
        sh.team_state(id);
        let first = vehicles.first().and_then(|&v| sh.world.get(v)).map(|e| (e.pos, e.rot));
        match name {
            "TeamAIGetCurPos" => Param::Vec(first.map_or(Vec3::ZERO, |f| f.0)),
            "TeamAIGetCurAngle" => {
                let d = first.map_or(Vec3::Z, |f| f.1 * Vec3::Z);
                Param::Float(d.z.atan2(d.x))
            }
            // Движение отменяет тактику боя.
            "TeamAIOnMove" => {
                if sh.teams.get(&id).is_some_and(|t| t.tactic.is_some()) {
                    combat::set_tactic(sh, id, None);
                    for v in &vehicles {
                        combat::set_attacking(sh, *v, false);
                    }
                }
                Param::Id(0)
            }
            "TeamAIOnDefend" => {
                let team = sh.team_state(id);
                if team.tactic.is_some() {
                    team.need_adjust = true;
                }
                Param::Id(0)
            }
            "TeamAIOnMoveFinished" | "TeamAIOnIdle" | "TeamAIOnAttack" | "TeamAIOnEnemyDestroyed" => Param::Id(0),
            "TeamAIOnStartDefend" => {
                sh.world.raise("GE_ENEMY_DESTROYED", id);
                sh.enemy_destroyed.push(id);
                Param::Id(1)
            }
            // Бой (`team.cpp`): движение бросается, роли раздаются заново.
            "TeamAIOnStartAttack" => {
                let team = sh.team_state(id);
                team.formation.set_path(None);
                team.path = None;
                combat::adjust_behaviour(sh, self.matrices, id, ai);
                Param::Id(1)
            }
            "TeamAIOnAttackOrder" => combat::attack_order(sh, id),
            // Поиск пути от средней машины строя к цели (`TeamAIOnStartSearch`).
            "TeamAIOnStartSearch" => {
                if vehicles.is_empty() {
                    return Param::Id(2);
                }
                let Param::Vec(to) = ai.sub_state_param(0) else { return Param::Id(2) };
                let middle = sh.world.get(vehicles[(vehicles.len() - 1) / 2]).map_or(Vec3::ZERO, |e| e.pos);
                let arrival = sh.world.get(id).filter(|e| e.prototype.eq_ignore_ascii_case("caravanTeam")).and_then(|_| {
                    sh.world.dynamic.quests.values().find(|q| {
                        q.kind == crate::dynquests::Type::Convoy && q.status == crate::dynquests::Status::Processing && q.caravan == id
                    }).and_then(|q| sh.world.get(q.location)).filter(|l| l.pos == to && l.radius > 0.0)
                });
                let in_arrival_area = |p: glam::Vec2| arrival.is_some_and(|l| {
                    if p.distance_squared(glam::Vec2::new(to.x, to.z)) >= l.radius * l.radius {
                        return false;
                    }
                    let y = sh.terrain.as_ref().map_or(to.y, |t| t.height(p.x, p.y));
                    l.pos.distance_squared(Vec3::new(p.x, y, p.y)) < l.radius * l.radius
                });
                let area = arrival.map(|_| &in_arrival_area as &dyn Fn(glam::Vec2) -> bool);
                let found = sh.passmap.as_ref().map(|m| m.find_path(
                    glam::Vec2::new(middle.x, middle.z), glam::Vec2::new(to.x, to.z), 10.0, 0xFA, area,
                ));
                let team = sh.teams.get_mut(&id).expect("команда");
                team.formation.pos = Vec3::new(middle.x, 0.0, middle.z);
                team.formation.set_path(None);
                team.path = found;
                Param::Id(1)
            }
            "TeamAIOnPathFind" => {
                let team = sh.teams.get_mut(&id).expect("команда");
                match team.path.take() {
                    Some((path, true)) => {
                        team.formation.set_path(Some(path));
                        Param::Id(1)
                    }
                    _ => Param::Id(3),
                }
            }
            // Машины держат места в строю; когда никто не едет и строй стоит — цель достигнута.
            "TeamAIOnMoveAlongPath" => {
                let any_moving = vehicles.iter().any(|&v| sh.world.get(v).is_some_and(|e| e.moving));
                let team = sh.teams.get_mut(&id).expect("команда");
                if !any_moving && !team.formation.moving() {
                    return Param::Id(1);
                }
                let (moving, dir) = (team.formation.moving(), team.formation.dir);
                let total = vehicles.len();
                let slots: Vec<Vec3> = (0..total).map(|i| team.formation.slot(i, total)).collect();
                for (&v, slot) in vehicles.iter().zip(slots) {
                    if let Some(e) = sh.world.get_mut(v) {
                        e.destination = Some((Vec3::new(slot.x, 0.0, slot.z), dir, moving));
                        e.moving = true;
                    }
                }
                Param::Id(0)
            }
            "TeamAIOnTargetReached" => {
                if let Some(team) = sh.teams.get_mut(&id) {
                    team.formation.set_path(None);
                }
                sh.world.raise("GE_TARGET_REACHED", id);
                sh.reached.push(id);
                Param::Id(1)
            }
            "TeamAIOnTargetUnreachable" => {
                sh.world.raise("GE_TARGET_UNREACHED", id);
                Param::Id(1)
            }
            _ => {
                *sh.report.missing_methods.entry(format!("ИИ:{name}")).or_default() += 1;
                Param::Id(0)
            }
        }
    }
}

impl Actions for WorldActions<'_> {
    fn action(&mut self, func: usize, ai: &Ai) -> Param {
        let Some(name) = self.sh.funcs.get(func).cloned() else { return Param::Undefined };
        match name.as_str() {
            "AIGetCmdParam1" => ai.cmd_param(0),
            "AIGetCmdParam2" => ai.cmd_param(1),
            "AIGetCmdParam3" => ai.cmd_param(2),
            // Параметры текущего состояния: внешнего уровня (`State2`) и подматрицы (`State1`).
            n if n.starts_with("AIGetState2Param") => ai.state_param(n[16..].parse::<usize>().unwrap_or(1).saturating_sub(1)),
            n if n.starts_with("AIGetState1Param") => ai.sub_state_param(n[16..].parse::<usize>().unwrap_or(1).saturating_sub(1)),
            n if n.starts_with("TeamAI") => self.team_action(n, ai),
            // ИИ машины (`vehiclemain.lua`): в оригинале все четыре функции пустые — машина вне
            // команды сама ничего не делает.
            "VehicleAIOnDefend" | "VehicleAIOnMove" | "VehicleAIOnAttack" | "VehicleAIOnDead" => Param::Id(0),
            "AIGetCurPos" => Param::Vec(self.sh.world.get(self.id).map_or(Vec3::ZERO, |e| e.pos)),
            _ => {
                let _ = self.id;
                *self.sh.report.missing_methods.entry(format!("ИИ:{name}")).or_default() += 1;
                Param::Id(0)
            }
        }
    }
}

type Rcs = Rc<RefCell<Shared>>;

/// Объект движка в Lua: объект сцены или глобальный объект (`GET_GLOBAL_OBJECT`).
#[derive(Clone)]
enum Handle {
    Entity(i32),
    Global(String),
    /// Часть машины ИИ по гнезду (`Vehicle::GetCabin`/`GetBasket`/`GetChassis`): у чужих машин частей в реестре нет,
    /// они живут в бою (№162). Машина и гнездо заглавными.
    Part(i32, String),
}

impl UserData for Handle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_function(MetaMethod::Index, |lua, (this, key): (AnyUserData, mlua::String)| {
            let handle = this.borrow::<Handle>()?.clone();
            let key = text(&key.as_bytes());
            method(lua, handle, &key).map(Value::Function)
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (a, b): (AnyUserData, AnyUserData)| {
            Ok(match (&*a.borrow::<Handle>()?, &*b.borrow::<Handle>()?) {
                (Handle::Entity(x), Handle::Entity(y)) => x == y,
                (Handle::Global(x), Handle::Global(y)) => x == y,
                (Handle::Part(a, s), Handle::Part(b, t)) => a == b && s == t,
                _ => false,
            })
        });
    }
}

fn shared(lua: &Lua) -> Rcs {
    lua.app_data_ref::<Rcs>().expect("общие данные скриптов").clone()
}

/// Вектор Lua (`CVector` из пролога) из точки.
fn vector(lua: &Lua, v: Vec3) -> mlua::Result<Value> {
    let ctor: Function = lua.globals().get("CVector")?;
    ctor.call((v.x, v.y, v.z))
}

/// Точка из вектора Lua: таблица с `x, y, z` или с `[1], [2], [3]`.
fn read_vector(v: &Value) -> Option<Vec3> {
    if let Value::UserData(u) = v {
        if let Ok(v) = u.borrow::<math_api::Vector>() { return Some(v.0) }
        if let Ok(p) = u.borrow::<math_api::AIParam>() { return read_vector(&p.0) }
        return None
    }
    let Value::Table(t) = v else { return None };
    let get = |k: &str, i: i64| t.get::<f32>(k).or_else(|_| t.get::<f32>(i)).ok();
    Some(Vec3::new(get("x", 1)?, get("y", 2)?, get("z", 3)?))
}

fn object(lua: &Lua, id: Option<i32>) -> mlua::Result<Value> {
    match id {
        Some(id) => lua.create_userdata(Handle::Entity(id)).map(Value::UserData),
        None => Ok(Value::Nil),
    }
}

/// Метод объекта по имени. Неизвестный метод записывается в сводку и ничего не делает.
fn method(lua: &Lua, handle: Handle, key: &str) -> mlua::Result<Function> {
    if let Some(f) = submarine_api::method(lua, &handle, key)? { return Ok(f) }
    if let Some(f) = property_api::method(lua, &handle, key)? { return Ok(f) }
    method_inherited(lua, handle, key)
}

fn method_inherited(lua: &Lua, handle: Handle, key: &str) -> mlua::Result<Function> {
    if let Some(f) = gun_api::method(lua, &handle, key)? { return Ok(f) }
    if let Some(f) = body_api::method(lua, &handle, key)? { return Ok(f) }
    if let Some(f) = vehicle_api::method(lua, &handle, key)? { return Ok(f) }
    if let Some(f) = impulse_api::method(lua, &handle, key)? { return Ok(f) }
    if let Some(f) = api::method(lua, &handle, key)? { return Ok(f) }
    let s = shared(lua);
    macro_rules! f {
        ($body:expr) => {
            lua.create_function($body)
        };
    }
    match (&handle, key) {
        // Контейнер объектов (`ObjContainer`). Живость при поиске не проверяется: мёртвый объект оригинал
        // отдаёт, пока он не убран (`Remove`) — скрипты рассчитывают на это (`getObj("Set_Bar_Customer1")`
        // в trExitFromMap32 r3m1: пропавший посетитель убивал триггер выезда к Оракулу ошибкой, #61).
        (Handle::Global(g), "GetEntityByObjName") if g == "g_ObjContainer" => f!(move |lua, (_, name): (Value, mlua::String)| {
            let id = shared(lua).borrow().world.find_present(&text(&name.as_bytes()));
            object(lua, id)
        }),
        (Handle::Global(g), "GetEntityByObjId") if g == "g_ObjContainer" => f!(move |lua, (_, id): (Value, i32)| {
            let sh = shared(lua);
            let sh = sh.borrow();
            let ok = sh.world.get(id).is_some_and(|e| !e.prototype.is_empty() && !sh.world.removed.contains(&id));
            object(lua, ok.then_some(id))
        }),
        (Handle::Global(g), "AllowSave") if g == "g_ObjContainer" => f!(move |lua, (_, allow): (Value, Value)| {
            shared(lua).borrow_mut().save_allowed = truthy(&allow);
            Ok(())
        }),
        (Handle::Global(g), "IsSaveAllowed") if g == "g_ObjContainer" => f!(move |lua, _: Value| Ok(flag(shared(lua).borrow().save_allowed))),
        (Handle::Global(g), "GetPrototypeId") if g == "g_ObjContainer" => f!(move |lua, (_, name): (Value, mlua::String)| Ok(shared(lua).borrow_mut().world.prototype_id(&text(&name.as_bytes())))),
        (Handle::Global(g), "CreateNewObject") if g == "g_ObjContainer" => f!(move |lua, (_, proto, name, parent, belong): (Value, i32, Option<mlua::String>, Option<i32>, Option<i32>)| {
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let w = &mut sh.world;
            let prototype = w.prototypes.get(proto as usize).cloned().unwrap_or_default();
            let (class, kind) = w.class_of(&prototype);
            let parent = parent.filter(|p| *p >= 0 && w.get(*p).is_some());
            let id = w.add(Entity {
                id: 0,
                name: name.map(|n| text(&n.as_bytes())).unwrap_or_default(),
                prototype,
                class,
                belong: belong.unwrap_or(1001),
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
            });
            sh.world.created.push(id);
            // Заготовка заводит своих детей (`ObjPrefab::CreateChildren`): интерьер дома отца r1m3 `InFatherHause_01`.
            sh.world.create_prefab_children(id);
            // Машина: `CreateObject` → `SetRandomSkin` (выбирает бой: ему известны модели частей).
            if sh.world.get(id).is_some_and(|e| matches!(e.kind, Kind::Vehicle(_))) {
                sh.world.random_skins.push(id);
            }
            let team = sh.world.get(id).is_some_and(|e| is_team(&e.class));
            drop(sh);
            if team {
                attach_ai(lua, id);
            }
            Ok(id)
        }),
        // Отношения группировок (`ObjContainer::SetTolerance`, `GetTolerance`, `IncTolerance`).
        (Handle::Global(g), "SetTolerance" | "IncTolerance") if g == "g_ObjContainer" => {
            let set = key == "SetTolerance";
            f!(move |lua, (_, a, b, v): (Value, i32, i32, f32)| {
                let s = shared(lua);
                let sh = s.borrow();
                let mut r = sh.world.relations.borrow_mut();
                // Сюжет: отношение к игроку — у всех игроков сети (#115).
                if set {
                    r.set_story(a, b, v);
                } else {
                    r.inc_story(a, b, v);
                }
                Ok(())
            })
        }
        (Handle::Global(g), "GetTolerance") if g == "g_ObjContainer" => f!(move |lua, (_, a, b): (Value, i32, i32)| Ok(shared(lua).borrow().world.relations.borrow().value(a, b))),
        // Игровое время (`ObjContainer::SetGameTime`, `GetGameTime`, `Get24HourTime`, `PauseGameTime`).
        (Handle::Global(g), "SetGameTime") if g == "g_ObjContainer" => f!(move |lua, (_, t): (Value, Variadic<f32>)| {
            let n = |i: usize| t.get(i).copied().unwrap_or(0.0) as i32;
            shared(lua).borrow_mut().world.time.set(n(0), n(1), n(2), n(3), n(4));
            Ok(())
        }),
        (Handle::Global(g), "GetGameTime" | "Get24HourTime") if g == "g_ObjContainer" => {
            let full = key == "GetGameTime";
            f!(move |lua, _: Variadic<Value>| {
                let time = shared(lua).borrow().world.time;
                let list: Vec<i32> = if full { time.list().to_vec() } else { time.hms().to_vec() };
                let make: Function = lua.globals().get("__AIParam")?;
                make.call::<Value>(lua.create_sequence_from(list)?)
            })
        }
        (Handle::Global(g), "PauseGameTime" | "UnpauseGameTime") if g == "g_ObjContainer" => {
            let pause = key == "PauseGameTime";
            f!(move |lua, _: Variadic<Value>| {
                shared(lua).borrow_mut().world.time_paused = pause;
                Ok(())
            })
        }
        // Менеджер ИИ (`AIManager`): матрицы строит `aireader.lua`.
        (Handle::Global(g), "CreateNewDecisionMatrix") if g == "g_AIManager" => f!(move |lua, _: Value| {
            let s = shared(lua);
            let i = {
                let mut sh = s.borrow_mut();
                sh.matrices.push(Matrix::new());
                sh.matrices.len() - 1
            };
            lua.create_userdata(MatrixHandle(i))
        }),
        (Handle::Global(g), "LoadMatrix") if g == "g_AIManager" => f!(move |lua, (_, file): (Value, mlua::String)| {
            match load_matrix(lua, &text(&file.as_bytes())) {
                Some(i) => lua.create_userdata(MatrixHandle(i)).map(Value::UserData),
                None => Ok(Value::Nil),
            }
        }),
        // Уровень.
        (Handle::Global(g), "GetLevelName") if g == "CurrentLevel" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.level_name.clone())),
        (Handle::Global(g), "GetLandSize") if g == "CurrentLevel" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.level_size / 32.0)),

        (Handle::Part(vehicle, slot), _) => part_method(lua, *vehicle, slot.clone(), key),
        // Объект сцены.
        (Handle::Entity(id), _) => {
            let id = *id;
            let class = s.borrow().world.get(id).map(|e| e.class.clone()).unwrap_or_default();
            match key {
                "GetName" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).map(|e| e.name.clone()))),
                "GetId" => f!(move |_, _: Value| Ok(id)),
                "GetDirection" => f!(move |lua, _: Value| {
                    let dir = shared(lua).borrow().world.get(id).map_or(Vec3::Z, |e| e.rot * Vec3::Z);
                    vector(lua, dir)
                }),
                "GetScale" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).map_or(1.0, |e| e.scale))),
                "Send" => f!(move |lua, (_, receiver, prop, modification): (Value, AnyUserData, mlua::String, mlua::String)| {
                    let receiver = receiver.borrow::<Handle>()?.clone();
                    let add = method(lua, receiver, "AddModifier")?;
                    add.call::<()>((Value::Nil, prop, modification))
                }),
                "GetPrototypeName" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).map(|e| e.prototype.clone()))),
                "GetClassName" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).map(|e| e.class.clone()))),
                "GetBelong" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).map(|e| e.belong))),
                // `Obj::AddModifier(свойство, "действие число")`: `belong` знает любой объект (`Obj::ApplyModifier`),
                // прочее разбирает бой (у машины — `hp`, `maxhp`, `fuel`, `maxfuel`); остальное не меняется ничем.
                "AddModifier" => f!(move |lua, (_, prop, text): (Value, mlua::String, mlua::String)| {
                    let (prop, m) = (self::text(&prop.as_bytes()).to_ascii_lowercase(), crate::world::Modifier::parse(&self::text(&text.as_bytes())));
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    if prop == "belong" {
                        if let Some(belong) = sh.world.get(id).map(|e| e.belong) {
                            sh.world.set_belong(id, m.apply(belong as f32, belong as f32) as i32);
                        }
                    } else {
                        sh.world.commands.push(Command::Modify(id, prop, m));
                    }
                    Ok(())
                }),
                "SetBelong" => f!(move |lua, (_, b): (Value, i32)| {
                    shared(lua).borrow_mut().world.set_belong(id, b);
                    Ok(())
                }),
                "GetPosition" => f!(move |lua, _: Value| {
                    let pos = shared(lua).borrow().world.get(id).map(|e| e.pos);
                    match pos {
                        Some(p) => vector(lua, p),
                        None => Ok(Value::Nil),
                    }
                }),
                "SetPosition" | "SetGamePositionOnGround" => {
                    let ground_call = key == "SetGamePositionOnGround";
                    f!(move |lua, (_, v): (Value, Value)| {
                    if let Some(mut p) = read_vector(&v) {
                        let s = shared(lua);
                        let mut sh = s.borrow_mut();
                        let old = sh.world.get(id).map(|e| e.pos);
                        // Заготовка садится на землю (`ObjPrefab::SetPositionSelf` → `GetGroundPos`) и тащит детей на свой
                        // сдвиг (`ObjPrefab::SetPosition`), а не на просимое место.
                        let parts = sh.world.prefab_parts(id);
                        if sh.world.get(id).is_some_and(|e| e.class == "ObjPrefab") {
                            if let Some(t) = sh.terrain.as_ref() {
                                p.y = t.height(p.x, p.z);
                            }
                        }
                        let shift = p - old.unwrap_or(p);
                        for c in parts {
                            let to = sh.world.entities[c as usize].pos + shift;
                            sh.world.entities[c as usize].pos = to;
                            sh.world.commands.push(Command::SetPosition(c, to));
                        }
                        if let Some(e) = sh.world.get_mut(id) {
                            e.pos = p;
                        }
                        // Высоту и наклон машины на земле ставит бой (рельеф, постройки, колёса).
                        let on_ground = ground_call && sh.world.get(id).is_some_and(|e| matches!(e.kind, Kind::Vehicle(_)));
                        sh.world.commands.push(if on_ground { Command::SetPositionOnGround(id, p) } else { Command::SetPosition(id, p) });
                        // Станции тарелки едут с ней (`Boss04::SetPosition`): со сдвигом корпуса.
                        for (c, sp, _) in boss04_stations(&sh.world, id) {
                            let to = p + (sp - old.unwrap_or(p));
                            sh.world.entities[c as usize].pos = to;
                            sh.world.commands.push(Command::SetPosition(c, to));
                        }
                    }
                    Ok(())
                    })
                }
                "GetSize" => f!(move |lua, _: Value| {
                    let size = shared(lua).borrow().world.get(id).map_or(Vec3::ONE, |e| e.size);
                    vector(lua, size)
                }),
                // `Town::SetOpenGateToPlayer` / `GetOpenGateToPlayer`: пускает ли город игрока.
                "SetOpenGateToPlayer" => f!(move |lua, (_, open): (Value, Value)| {
                    let open = !matches!(open, Value::Nil | Value::Boolean(false)) && !matches!(open, Value::Integer(0)) && !matches!(open, Value::Number(n) if n == 0.0);
                    let s = shared(lua);
                    let w = &mut s.borrow_mut().world;
                    if open {
                        w.closed_gates.remove(&id);
                    } else {
                        w.closed_gates.insert(id);
                    }
                    Ok(())
                }),
                "GetOpenGateToPlayer" => f!(move |lua, _: Value| Ok(flag(!shared(lua).borrow().world.closed_gates.contains(&id)))),
                "AddChild" => f!(move |lua, (_, child): (Value, AnyUserData)| {
                    if let Handle::Entity(c) = *child.borrow::<Handle>()? {
                        let s = shared(lua);
                        let mut sh = s.borrow_mut();
                        // Гость пересел местным триггером в машину мира хоста (№346): хост уберёт свою копию.
                        if sh.local_run && sh.world.player == Some(id) && sh.world.player_vehicle() != Some(c) {
                            sh.took.push(c);
                        }
                        let w = &mut sh.world;
                        w.adopt(id, c);
                        if w.player == Some(id) {
                            w.name_player_vehicle(c);
                            w.ensure_default_parts(c);
                        }
                        // Ящик берёт ребёнка на склад (`Chest::AddChild`).
                        if w.get(id).is_some_and(|e| e.kind == crate::world::Kind::Chest) && w.get(c).is_some_and(|e| e.holder.is_none()) {
                            w.repo_add_object(id, c);
                        }
                    }
                    Ok(())
                }),
                "GetRotation" => f!(move |lua, _: Value| {
                    let r = shared(lua).borrow().world.get(id).map_or(Quat::IDENTITY, |e| e.rot);
                    let ctor: Function = lua.globals().get("Quaternion")?;
                    ctor.call::<Value>((r.x, r.y, r.z, r.w))
                }),
                // `PhysicObj::SetDirection` (`SetDirectionToObject`): носом по направлению, без крена —
                // поворот вокруг вертикали на `atan2(x, z)`, затем вокруг X на `−asin(y)`.
                "SetDirection" => f!(move |lua, (_, d): (Value, Value)| {
                    let Some(dir) = read_vector(&d) else { return Ok(()) };
                    if !dir.is_finite() || dir.length() < 1e-6 {
                        return Ok(());
                    }
                    let r = Quat::from_rotation_y(dir.x.atan2(dir.z)) * Quat::from_rotation_x(-dir.y.clamp(-1.0, 1.0).asin());
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    if let Some(e) = sh.world.get_mut(id) {
                        e.rot = r;
                    }
                    sh.world.commands.push(Command::SetRotation(id, r));
                    Ok(())
                }),
                "SetRotation" => f!(move |lua, (_, q): (Value, Value)| {
                    if matches!(q, Value::Table(_) | Value::UserData(_)) {
                        let r = read_quat(&q);
                        // Скрипты передают и нулевой поворот — тогда остаётся прежний.
                        let Some(r) = (r.length() > 0.001 && r.is_finite()).then(|| r.normalize()) else { return Ok(()) };
                        let s = shared(lua);
                        let mut sh = s.borrow_mut();
                        let old = sh.world.get(id).map(|e| (e.pos, e.rot));
                        if let Some(e) = sh.world.get_mut(id) {
                            e.rot = r;
                        }
                        sh.world.commands.push(Command::SetRotation(id, r));
                        // Дети заготовки поворачиваются вокруг неё на её поворот (`ObjPrefab::SetRotation`).
                        if let Some((pos, old_rot)) = old {
                            let turn = r * old_rot.inverse();
                            for c in sh.world.prefab_parts(id) {
                                let e = &mut sh.world.entities[c as usize];
                                let (to, rot) = (pos + turn * (e.pos - pos), turn * e.rot);
                                (e.pos, e.rot) = (to, rot);
                                sh.world.commands.push(Command::SetPosition(c, to));
                                sh.world.commands.push(Command::SetRotation(c, rot));
                            }
                        }
                        // Станции тарелки поворачиваются вокруг неё (`Boss04::SetRotation`).
                        if let Some((pos, old_rot)) = old {
                            let turn = r * old_rot.inverse();
                            for (c, sp, sr) in boss04_stations(&sh.world, id) {
                                let (to, rot) = (pos + turn * (sp - pos), turn * sr);
                                let e = &mut sh.world.entities[c as usize];
                                (e.pos, e.rot) = (to, rot);
                                sh.world.commands.push(Command::SetPosition(c, to));
                                sh.world.commands.push(Command::SetRotation(c, rot));
                            }
                        }
                    }
                    Ok(())
                }),
                "SetModelName" | "SetSgNode" => f!(move |lua, (_, m): (Value, mlua::String)| {
                    let s = shared(lua); let mut sh = s.borrow_mut();
                    if let Some(e) = sh.world.get_mut(id) {
                        e.model = Some(text(&m.as_bytes()).to_ascii_lowercase());
                    }
                    sh.world.model_changes.insert(id);
                    Ok(())
                }),
                "SetScale" => f!(move |lua, (_, k): (Value, f32)| {
                    let s = shared(lua); let mut sh = s.borrow_mut();
                    if let Some(e) = sh.world.get_mut(id) {
                        e.scale = k;
                    }
                    sh.world.model_changes.insert(id);
                    Ok(())
                }),
                // Скин (`PhysicObj::GetSkin`, `SetSkin`; `Vehicle::SetRandomSkin`). Машину, про модели частей
                // которой бой ещё не знает (только что создана), случайным скином наделит бой в своём шаге.
                "GetSkin" => f!(move |lua, _: Variadic<Value>| {
                    let s = shared(lua);
                    let w = &mut s.borrow_mut().world;
                    let skin = w.get(id).map_or(0, |e| e.skin);
                    if w.random_skins.contains(&id) {
                        w.skin_peek = Some((id, skin));
                    }
                    Ok(skin)
                }),
                "SetSkin" => f!(move |lua, (_, skin): (Value, i32)| {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    let w = &mut sh.world;
                    w.skin_follow.retain(|&(o, _)| o != id);
                    if let Some((src, peeked)) = w.skin_peek.take() {
                        if peeked == skin && src != id && w.random_skins.contains(&src) {
                            w.skin_follow.push((id, src));
                        }
                    }
                    let skin = match w.skin_cache.parts(id) {
                        Some(parts) => crate::skins::set(&w.skin_cache, parts, skin),
                        None => skin,
                    };
                    if let Some(e) = w.get_mut(id) {
                        e.skin = skin;
                    }
                    // Случайный скин нового объекта у оригинала ставится при создании (`CreateObject` → `SetRandomSkin`), до
                    // этого `SetSkin`; у нас просьба ждёт `sync` и затёрла бы скин скрипта (Лиса r1m1 в катсценах не голубая).
                    w.random_skins.retain(|&r| r != id);
                    Ok(())
                }),
                "SetRandomSkin" => f!(move |lua, _: Variadic<Value>| {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    let sh = &mut *sh;
                    if !sh.world.get(id).is_some_and(|e| matches!(e.kind, Kind::Vehicle(_))) {
                        return Ok(());
                    }
                    match sh.world.skin_cache.parts(id).cloned() {
                        Some(parts) => {
                            if let Some(skin) = crate::skins::random(&sh.world.skin_cache, &sh.world.skins_to_load, &parts, &mut sh.rand) {
                                if let Some(e) = sh.world.get_mut(id) {
                                    e.skin = skin;
                                }
                            }
                        }
                        None => sh.world.random_skins.push(id),
                    }
                    Ok(())
                }),
                // Очередь команд ИИ (`Obj::StackOpen`, `StackClose`, `StackLoop`, `Team::SetDestination`).
                "StackOpen" | "StackClose" | "StackLoop" | "SetDestination" => {
                    let key = key.to_string();
                    f!(move |lua, (_, v): (Value, Value)| {
                        attach_ai(lua, id);
                        let s = shared(lua);
                        let mut sh = s.borrow_mut();
                        let Some(ai) = sh.ais.get_mut(&id) else { return Ok(()) };
                        match key.as_str() {
                            "StackOpen" => ai.command_stack_open = true,
                            "StackClose" => ai.command_stack_open = false,
                            "StackLoop" => ai.put_command(ai::CMD_LOOP, Vec::new()),
                            _ => {
                                if let Some(p) = read_vector(&v) {
                                    ai.put_command(1, vec![Param::Vec(p)]);
                                }
                            }
                        }
                        Ok(())
                    })
                }
                // `Obj::ApplyAffixByName`: аффикс с таким именем для типа ресурса объекта.
                "ApplyAffixByName" => f!(move |lua, (_, name): (Value, mlua::String)| {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    let sh = &mut *sh;
                    Ok(flag(crate::affix::apply_by_name(&mut sh.world, id, &text(&name.as_bytes()), &mut sh.rand)))
                }),
                "GetRadius" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).map(|e| e.radius))),
                // `Obj::IsAlive`: не убран и не погиб (`_SetDeadStatus` при гибели). Остов машины у нас остаётся в реестре
                // живым с нулевым здоровьем — для скриптов он мёртв (слежка r1m3: гибель беглеца проваливает квест).
                // Остов в реестре — живой с нулём здоровья; бессмертная с нулём остовом не стала (№169).
                "IsAlive" => f!(move |lua, _: Value| {
                    let s = shared(lua);
                    let w = &s.borrow().world;
                    Ok(w.get(id).is_some_and(|e| e.alive && !(matches!(e.kind, Kind::Vehicle(_)) && e.health.is_some_and(|h| h.0 <= 0.0) && !w.immortal.contains(&id))))
                }),
                "GetParent" => f!(move |lua, _: Value| {
                    let parent = shared(lua).borrow().world.get(id).and_then(|e| e.parent);
                    object(lua, parent)
                }),
                // `Player::GetHealth` / `GetMaxHealth`: здоровье текущей машины, без машины — 0.
                // Финал гонки r4m1 считает возврат страховки через `g_Player`, а не через Vehicle.
                "GetHealth" | "GetMaxHealth" if class == "Player" => {
                    let max = key == "GetMaxHealth";
                    f!(move |lua, _: Value| {
                        let s = shared(lua);
                        let sh = s.borrow();
                        let v = match sh.acting {
                            Some(a) if sh.world.player == Some(id) => Some(a),
                            _ => sh.world.player_vehicle_of(id),
                        };
                        Ok(v.and_then(|v| sh.world.get(v)).and_then(|e| e.health).map_or(0.0, |h| if max { h.1 } else { h.0 }))
                    })
                },
                // Машина ИИ, созданная скриптом на этом шаге, в бой ещё не встала и здоровья в реестре не имеет; у оригинала
                // оно сразу есть — `Health` шасси (`Vehicle::GetHealth` → шасси), по прототипу шасси (№162: караван мода
                // Revision умножает `GetHealth()` новой машины).
                "GetHealth" | "GetMaxHealth" => {
                    let max = key == "GetMaxHealth";
                    f!(move |lua, _: Value| {
                        let s = shared(lua);
                        let w = &s.borrow().world;
                        let h = w.get(id).and_then(|e| e.health).or_else(|| {
                            (class == "Vehicle").then(|| part_proto(w, id, "CHASSIS")).filter(|p| !p.is_empty()).and_then(|p| crate::affix::default(w, &p, crate::affix::MAX_HEALTH)).map(|d| (d.0, d.0))
                        });
                        Ok(h.map(|h| if max { h.1 } else { h.0 }))
                    })
                }
                "SetHealth" => f!(move |lua, (_, h): (Value, f32)| {
                    shared(lua).borrow_mut().world.commands.push(Command::SetHealth(id, h));
                    Ok(())
                }),
                "Remove" => f!(move |lua, _: Value| {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    // Предмет уходит и со склада, ящик — со всем содержимым.
                    if sh.world.get(id).is_some_and(|e| e.holder.is_some() || e.kind == Kind::Chest) {
                        sh.world.remove(id);
                    }
                    // Заготовка уходит с детьми (`ObjPrefab::Remove`).
                    for c in sh.world.prefab_parts(id) {
                        sh.world.entities[c as usize].alive = false;
                        sh.world.erase(c);
                        sh.world.commands.push(Command::Kill(c));
                    }
                    // Команда уходит со всеми машинами (`Team::Remove`: `vehicle->Remove()` для `m_vehicles`). Без этого
                    // `MerCar:Remove()` катсцены тайника r1m3 оставлял машину мэра рядом с актёром `vehMer` и после роликов.
                    if sh.world.get(id).is_some_and(|e| is_team(&e.class)) {
                        for v in sh.team_members(id) {
                            sh.world.entities[v as usize].alive = false;
                            sh.world.erase(v);
                            sh.world.commands.push(Command::Kill(v));
                        }
                    }
                    if let Some(e) = sh.world.get_mut(id) {
                        e.alive = false;
                    }
                    sh.world.erase(id);
                    sh.world.commands.push(Command::Kill(id));
                    Ok(())
                }),
                // Машины команды (`Team::GetVehicle(index)`: `m_vehicles[index]` или nil, `Team::GetNumVehicles`). Без этого
                // `rbteam:GetVehicle(i)` катсцены святилища r3m1 доставался игроку: роботов не переносило, груз шёл ему.
                "GetVehicle" if is_team(&class) => f!(move |lua, (_, n): (Value, Option<i64>)| {
                    let v = shared(lua).borrow().team_members(id).get(n.unwrap_or(0).max(0) as usize).copied();
                    object(lua, v)
                }),
                "GetNumVehicles" if is_team(&class) => f!(move |lua, _: Value| Ok(shared(lua).borrow().team_members(id).len() as i64)),
                // Игрок.
                "GetVehicle" => f!(move |lua, _: Value| {
                    let sh = shared(lua);
                    let v = {
                        let sh = sh.borrow();
                        // Триггер от лица другого игрока сети: машина игрока — его.
                        match sh.acting {
                            Some(a) if sh.world.player == Some(id) => Some(a),
                            _ => sh.world.player_vehicle(),
                        }
                    };
                    object(lua, v)
                }),
                "GetMoney" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).map(|e| e.money))),
                "SetMoney" => f!(move |lua, (_, m): (Value, i64)| {
                    if let Some(e) = shared(lua).borrow_mut().world.get_mut(id) {
                        e.money = m;
                    }
                    Ok(())
                }),
                "AddMoney" => f!(move |lua, (_, m): (Value, i64)| {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    sh.world.add_money(id, m);
                    // Хост сетевой игры: награду скрипта получают и гости (каждый себе); списание — только хост
                    // (issue #34, решение пользователя 27.10.2026).
                    if m > 0 && sh.net_shop.on && sh.net_shop.host && sh.world.player == Some(id) {
                        sh.net_ops.push(crate::net::Op::Money { amount: m.min(i32::MAX as i64) as i32 });
                    }
                    Ok(())
                }),
                // Переменные триггера (`Trigger::SetVar`, `Var`): любое значение Lua по имени.
                "SetVar" => lua.load("return function(self, k, v) local t = __TriggerVars[self:GetId()] or {}; __TriggerVars[self:GetId()] = t; t[k] = __AICopy(v); if __LocalRun then __LocalVars = __LocalVars or {}; __LocalVars[k] = true end end").set_name("SetVar").eval(),
                "Var" => lua.load("return function(self, k) local t = __TriggerVars[self:GetId()]; return __AIParam(t and t[k]) end").set_name("Var").eval(),
                // Список объектов триггера (`AddTriggeredObjectID`; номера без проверки, повтор не отсекается).
                "AddTriggeredObjectID" | "GetTriggeredObjectAmount" | "GetTriggeredObjectID" if matches!(s.borrow().world.get(id).map(|e| e.kind), Some(Kind::Trigger(_))) => {
                    let Some(Kind::Trigger(i)) = s.borrow().world.get(id).map(|e| e.kind) else { unreachable!() };
                    let key = key.to_string();
                    f!(move |lua, (_, n): (Value, Option<i32>)| {
                        let s = shared(lua);
                        let mut sh = s.borrow_mut();
                        let t = &mut sh.triggers[i];
                        Ok(match key.as_str() {
                            "AddTriggeredObjectID" => {
                                t.obj_ids.push(n.unwrap_or(-1));
                                0
                            }
                            "GetTriggeredObjectAmount" => t.obj_ids.len() as i32,
                            _ => n.and_then(|n| usize::try_from(n).ok()).and_then(|n| t.obj_ids.get(n).copied()).unwrap_or(-1),
                        })
                    })
                }
                // `Trigger::AddEvent(событие, имя)`: ещё одно событие триггера; у `GE_TIME_PERIOD` имя — период в
                // секундах, неизвестное событие не добавляется.
                "AddEvent" if matches!(s.borrow().world.get(id).map(|e| e.kind), Some(Kind::Trigger(_))) => {
                    let Some(Kind::Trigger(i)) = s.borrow().world.get(id).map(|e| e.kind) else { unreachable!() };
                    f!(move |lua, (_, event, param): (Value, mlua::String, Option<mlua::String>)| {
                        let (event, param) = (text(&event.as_bytes()).trim().to_string(), param.map(|p| text(&p.as_bytes())).unwrap_or_default());
                        if !event.starts_with("GE_") {
                            return Ok(());
                        }
                        let s = shared(lua);
                        let mut sh = s.borrow_mut();
                        let t = &mut sh.triggers[i];
                        if event == "GE_TIME_PERIOD" {
                            t.period = Some(param.trim().parse().unwrap_or(0.0));
                        } else {
                            t.events.push((event, param));
                        }
                        Ok(())
                    })
                }
                // Триггер (`Trigger::Activate`, `Deactivate`).
                "Activate" | "Deactivate" | "IsActivated" | "GetCallObjName" | "IncCount" | "GetCount" => {
                    let index = match s.borrow().world.get(id).map(|e| e.kind) {
                        Some(Kind::Trigger(i)) => Some(i),
                        _ => None,
                    };
                    let key = key.to_string();
                    f!(move |lua, _: Value| {
                        let Some(i) = index else { return Ok(Value::Nil) };
                        let s = shared(lua);
                        let mut sh = s.borrow_mut();
                        let clock = sh.world.clock;
                        let seq = sh.world.event_seq();
                        let acting = sh.acting;
                        // Гость: включённое местным триггером — тоже местное (№346).
                        if key == "Activate" && sh.local_run {
                            let entry = (sh.world.level_name.clone(), sh.triggers[i].name.clone());
                            sh.local_triggers.insert(entry);
                        }
                        let t = &mut sh.triggers[i];
                        Ok(match key.as_str() {
                            "Activate" => {
                                activate(t, clock, seq);
                                t.inherit = acting;
                                Value::Nil
                            }
                            "Deactivate" => {
                                t.state = State::Off;
                                t.count = 0;
                                t.inherit = None;
                                Value::Nil
                            }
                            "IsActivated" => Value::Boolean(t.state != State::Off),
                            "IncCount" => {
                                t.count += 1;
                                Value::Integer(t.count as i64)
                            }
                            "GetCount" => Value::Integer(t.count as i64),
                            _ => Value::String(lua.create_string(t.call_obj.as_bytes())?),
                        })
                    })
                }
                // Свойства команды (`Team::SetPropertyById`): тактика боя и можно ли её назначать.
                "SetProperty" if is_team(&class) => f!(move |lua, (_, name, value): (Value, mlua::String, Value)| {
                    let name = text(&name.as_bytes());
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    match name.as_str() {
                        "TeamTacticPrototype" => {
                            sh.team_state(id).tactic_name = match &value {
                                Value::String(v) => text(&v.as_bytes()),
                                _ => String::new(),
                            }
                        }
                        "TeamTacticShouldBeAssigned" => sh.team_state(id).assign_tactic = truthy(&value),
                        _ => *sh.report.missing_methods.entry(format!("Team:SetProperty({name})")).or_default() += 1,
                    }
                    Ok(())
                }),
                "_AdjustBehaviour" if is_team(&class) => f!(move |lua, _: Value| {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    let sh = &mut *sh;
                    let matrices = std::mem::take(&mut sh.matrices);
                    if let Some(a) = sh.ais.get(&id).cloned() {
                        combat::adjust_behaviour(sh, &matrices, id, &a);
                    }
                    sh.matrices = matrices;
                    Ok(())
                }),
                // Склад машины (`Vehicle::AddItemsToRepository` и прочие); у игрока — склад его
                // машины (`Player::…`). Ответ — `pushBool`: 1 или nil.
                "AddItemsToRepository" | "RemoveItemsFromRepository" | "HasAmountOfItemsInRepository" | "CanPlaceItemsToRepository" if api::is_kind_of(&class, "Vehicle") || class == "Player" => {
                    let key = key.to_string();
                    let player = class == "Player";
                    f!(move |lua, (_, name, amount): (Value, mlua::String, f64)| {
                        let (name, amount) = (text(&name.as_bytes()), amount as i32);
                        let s = shared(lua);
                        let mut sh = s.borrow_mut();
                        let w = &mut sh.world;
                        let vehicle = if player { w.player_vehicle() } else { Some(id) };
                        let Some(v) = vehicle else { return Ok(flag(false)) };
                        Ok(flag(match key.as_str() {
                            "AddItemsToRepository" => w.vehicle_add_items(v, &name, amount),
                            "RemoveItemsFromRepository" => w.repos.contains_key(&v) && w.repo_remove_items(v, &name, amount),
                            "HasAmountOfItemsInRepository" => w.repos.contains_key(&v) && w.repo_amount(v, &name) >= amount,
                            _ => w.repo_can_place(v, &name, amount),
                        }))
                    })
                }
                "AddObjectToRepository" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, (_, obj): (Value, Option<AnyUserData>)| {
                    let obj = obj.and_then(|o| match &*o.borrow::<Handle>().ok()? {
                        Handle::Entity(e) => Some(*e),
                        _ => None,
                    });
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    Ok(flag(obj.is_some_and(|o| sh.world.vehicle_add_object(id, o))))
                }),
                // Квестовые предметы игрока (`Player::AddQuestItem`): список имён прототипов типа
                // `QUEST_ITEM`, отдельно от склада.
                "IsQuestItemPresent" if class == "Player" => f!(move |lua, (_, name): (Value, mlua::String)| {
                    let name = text(&name.as_bytes());
                    Ok(flag(shared(lua).borrow().world.quest_items.iter().any(|q| *q == name)))
                }),
                "AddQuestItem" | "RemoveQuestItem" if class == "Player" => {
                    let add = key == "AddQuestItem";
                    f!(move |lua, (_, name): (Value, mlua::String)| {
                        let name = text(&name.as_bytes());
                        let s = shared(lua);
                        let mut sh = s.borrow_mut();
                        let w = &mut sh.world;
                        if add {
                            let Some(proto) = w.prototype_name(&name) else {
                                eprintln!("Player::AddQuestItem: нет прототипа {name}");
                                return Ok(0);
                            };
                            if !w.items.resource_of(&proto).is_some_and(|r| w.items.resources.kind_of(r, "QUEST_ITEM")) {
                                eprintln!("Player::AddQuestItem: {name} — не квестовый предмет");
                                return Ok(0);
                            }
                            w.quest_items.push(name);
                            // `SM_QUEST_ITEMS_CHANGED` → энциклопедия: все квестовые предметы игрока.
                            let all = w.quest_items.clone();
                            w.met_protos.extend(all);
                            return Ok(1);
                        }
                        match w.quest_items.iter().position(|q| *q == name) {
                            Some(i) => {
                                w.quest_items.remove(i);
                                let all = w.quest_items.clone();
                                w.met_protos.extend(all);
                                Ok(1)
                            }
                            None => {
                                eprintln!("Player::RemoveQuestItem: квестового предмета {name} нет");
                                Ok(0)
                            }
                        }
                    })
                }
                // Человек (`Npc`): счётчик разговоров ведут скрипты реплик; динамические квесты
                // бармена — у города, а их пока нет.
                "GetSpokenCount" if class == "Npc" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.npcs.get(&id).map_or(0, |n| n.spoken))),
                "SetSpokenCount" if class == "Npc" => f!(move |lua, (_, n): (Value, f64)| {
                    if let Some(npc) = shared(lua).borrow_mut().world.npcs.get_mut(&id) {
                        npc.spoken = n as i32;
                    }
                    Ok(())
                }),
                "HasDynamicQuests" if class == "Npc" => f!(move |lua, _: Value| Ok(flag(crate::dynquests::npc_has_quests(&shared(lua).borrow().world, id)))),
                "HasNotTakenDynamicQuests" if class == "Npc" => f!(move |lua, _: Value| Ok(flag(crate::dynquests::npc_has_not_taken(&shared(lua).borrow().world, id)))),
                // Динамический квест (`DynamicQuest`): взять и награда.
                "Take" if class.starts_with("DynamicQuest") => f!(move |lua, _: Value| {
                    let s = shared(lua);
                    let teams = {
                        let mut sh = s.borrow_mut();
                        crate::dynquests::take(&mut sh, id);
                        std::mem::take(&mut sh.world.dynamic.new_teams)
                    };
                    for t in teams {
                        attach_ai(lua, t);
                    }
                    Ok(())
                }),
                // Езда машины по внешнему пути и её управление из скриптов (`Vehicle::SetExternalPathByName`,
                // `PlaceToEndOfPath`, `SetThrottle`, `SetCustomLinearVelocity`, `SetCustomControlEnabled`);
                // пути нет — путь пуст. Ответ — номер пути (`m_pathIndex`).
                "SetExternalPathByName" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, (_, name): (Value, mlua::String)| {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    let path = sh.world.external_paths.get(&text(&name.as_bytes())).cloned().unwrap_or_default();
                    sh.world.commands.push(Command::ExternalPath(id, path));
                    sh.world.path_index += 1;
                    Ok(sh.world.path_index)
                }),
                "PlaceToEndOfPath" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, _: Value| {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    // `GE_TARGET_REACHED` оригинал рассылает в миг вызова: номер события — сейчас, хоть встанет машина в бою.
                    let seq = sh.world.reserve_event();
                    sh.world.commands.push(Command::PlaceToEndOfPath(id, seq));
                    Ok(())
                }),
                // `Vehicle::GetCabin`/`GetBasket`/`GetChassis` (`pushObject` части гнезда, нет — nil): у машины с частями в
                // реестре (игрок, оставленная) — объект части, у машины ИИ — часть боя по гнезду (`Handle::Part`), если
                // гнездо есть у прототипа. Караваны мода Revision правят так прочность кабины и кузова (№162).
                "GetCabin" | "GetBasket" | "GetChassis" if api::is_kind_of(&class, "Vehicle") => {
                    let slot = key[3..].to_ascii_uppercase();
                    f!(move |lua, _: Value| {
                        let (part, has) = {
                            let s = shared(lua);
                            let sh = s.borrow();
                            let w = &sh.world;
                            let proto = w.get(id).map(|e| e.prototype.to_ascii_lowercase()).unwrap_or_default();
                            let has = w.default_parts.get(&proto).is_some_and(|ps| ps.iter().any(|(s, _)| s.eq_ignore_ascii_case(&slot)));
                            let registry = w.player_vehicle() == Some(id) || w.left_vehicles.contains(&id) || w.get(id).is_some_and(|e| e.children.iter().any(|&c| w.get(c).is_some_and(|p| p.slot.is_some())));
                            (w.part_in(id, &slot), has && !registry)
                        };
                        match part {
                            Some(p) => object(lua, Some(p)),
                            None if has => lua.create_userdata(Handle::Part(id, slot.clone())).map(Value::UserData),
                            None => Ok(Value::Nil),
                        }
                    })
                }
                "SetSteer" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, (_, v): (Value, Value)| {
                    shared(lua).borrow_mut().world.commands.push(Command::Steer(id, num(&v)));
                    Ok(())
                }),
                // `ComplexPhysicObj::CanPartBeAttached(гнездо)`: у предков гнезда стоят части с нужными точками крепления.
                "CanPartBeAttached" if api::is_kind_of(&class, "ComplexPhysicObj") => f!(move |lua, (_, slot): (Value, mlua::String)| {
                    Ok(flag(can_part_be_attached(&shared(lua).borrow().world, id, &text(&slot.as_bytes()))))
                }),
                // `ComplexPhysicObj::SetNewPart(гнездо, прототип)`: новая часть вместо прежней (та убирается), если гнездо
                // можно занять и прототип есть. Части в реестре — у машины игрока и оставленной; у машины ИИ их нет —
                // в сводку. Главное меню мода Revision собирает так случайную витринную машину (№162).
                "SetNewPart" if api::is_kind_of(&class, "ComplexPhysicObj") => f!(move |lua, (_, slot, proto): (Value, mlua::String, mlua::String)| {
                    let (slot, proto) = (text(&slot.as_bytes()), text(&proto.as_bytes()));
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    let w = &mut sh.world;
                    if !can_part_be_attached(w, id, &slot) || !w.classes.contains_key(&proto.to_ascii_lowercase()) {
                        return Ok(flag(false));
                    }
                    w.ensure_default_parts(id);
                    let belong = w.get(id).map_or(-1, |e| e.belong);
                    let part = w.create(&proto);
                    if let Some(e) = w.get_mut(part) {
                        e.belong = belong;
                    }
                    if let Some(old) = w.set_part(id, &slot, Some(part)) {
                        w.remove(old);
                    }
                    Ok(flag(true))
                }),
                // `PhysicObj::GetLinearVelocity`: скорость тела машины боя; не вставшая в бой — ноль.
                "GetLinearVelocity" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, _: Value| {
                    let v = shared(lua).borrow().world.velocities.get(&id).copied().unwrap_or(Vec3::ZERO);
                    vector(lua, v)
                }),
                // `Vehicle::SetLinearVelocity` (`PhysicObj::SetLinearVelocity` с колёсами и прицепом).
                "SetLinearVelocity" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, (_, v): (Value, Value)| {
                    if let Some(v) = read_vector(&v) {
                        shared(lua).borrow_mut().world.commands.push(Command::Velocity(id, v));
                    }
                    Ok(())
                }),
                "SetThrottle" | "SetCustomLinearVelocity" if api::is_kind_of(&class, "Vehicle") => {
                    let throttle = key == "SetThrottle";
                    f!(move |lua, (_, v): (Value, Value)| {
                        let v = num(&v);
                        let c = if throttle { Command::Throttle(id, v) } else { Command::LinearVelocity(id, v) };
                        shared(lua).borrow_mut().world.commands.push(c);
                        Ok(())
                    })
                }
                "SetCustomControlEnabled" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, (_, v): (Value, Value)| {
                    shared(lua).borrow_mut().world.commands.push(Command::CustomControl(id, truthy(&v)));
                    Ok(())
                }),
                // Анимация модели объекта (`SimplePhysicObj::SetNodeAction`, `SetNextForAnimation` → `PhysicBody`):
                // `restart` скрипты не передают — `asBool` от nil, ложь. Действий у модели 32 (вне 0…31 анимации
                // нет); следующее вне -1…31 `PhysicBody::SetNextForAnimation` пропускает.
                "SetNodeAction" => f!(move |lua, (_, action, restart): (Value, Value, Value)| {
                    let action = num(&action) as i32;
                    if (0..32).contains(&action) {
                        shared(lua).borrow_mut().world.commands.push(Command::NodeAction(id, action as usize, truthy(&restart)));
                    }
                    Ok(())
                }),
                "SetNextForAnimation" => f!(move |lua, (_, action, next): (Value, Value, Value)| {
                    let (action, next) = (num(&action) as i32, num(&next) as i32);
                    if (0..32).contains(&action) && (-1..32).contains(&next) {
                        let next = usize::try_from(next).ok();
                        shared(lua).borrow_mut().world.commands.push(Command::NextForAnimation(id, action as usize, next));
                    }
                    Ok(())
                }),
                // `Obj::GetProperty(имя)` → `AIParam` (`AsString`, `AsInt`…): свойства `Obj` (`Prototype`, `Name`, `Belong`) и
                // локации (`Active`, `PassageActive`, `Radius`, `PassageAddress`, `ExitLocation`); прочее — пустое.
                "GetProperty" => f!(move |lua, (_, name): (Value, mlua::String)| {
                    let name = text(&name.as_bytes());
                    let value = {
                        let s = shared(lua);
                        let w = &s.borrow().world;
                        let location = w.get(id).is_some_and(|e| e.kind == Kind::Location);
                        match (name.as_str(), w.get(id)) {
                            ("Prototype", Some(e)) => Value::String(lua.create_string(&e.prototype)?),
                            ("Name", Some(e)) => Value::String(lua.create_string(&e.name)?),
                            ("Mass", Some(e)) if api::is_kind_of(&e.class, "SimplePhysicObj") => Value::Number(w.body_masses.get(&id).copied().unwrap_or_else(|| w.mass_defaults.get(&e.prototype.to_ascii_lowercase()).copied().unwrap_or(1.0)) as f64),
                            ("PrototypeId", Some(e)) => Value::Integer(w.prototypes.iter().position(|p| *p == e.prototype).map_or(-1, |i| i as i64)),
                            ("Belong", Some(e)) => Value::Integer(e.belong as i64),
                            // Прочность части (`VehiclePart::GetPropertyById`): объект части игрока — из свойств (№162).
                            ("Durability" | "MaxDurability", Some(e)) if crate::affix::property_id(&e.class, &name).is_some() => {
                                Value::Number(crate::affix::get(w, id, crate::affix::property_id(&e.class, &name).unwrap_or(0)) as f64)
                            }
                            ("Radius", Some(e)) if location => Value::Number(e.radius as f64),
                            ("Active", Some(_)) if location => Value::Integer(!w.inactive.contains(&id) as i64),
                            ("PassageActive", Some(_)) if location => Value::Integer(!w.passage_off.contains(&id) as i64),
                            ("PassageAddress", Some(_)) if location => Value::String(lua.create_string(w.passages.get(&id).map_or("", |s| s.as_str()))?),
                            ("ExitLocation", Some(_)) if location => Value::String(lua.create_string(w.exit_locations.get(&id).map_or("", |s| s.as_str()))?),
                            _ => w.get(id).and_then(|e| crate::affix::property_id(&e.class, &name)).map_or(Value::Nil, |p| Value::Number(crate::affix::get(w, id, p) as f64)),
                        }
                    };
                    let make: Function = lua.globals().get("__AIParam")?;
                    make.call::<Value>(value)
                }),
                // `Location::SetPropertyById`: `Active` (53; у выезда смена — сообщение интерфейсу 66556), `Radius` (49),
                // `PassageAddress` (54: пустой — локация больше не выезд), `ExitLocation` (55), `PassageActive` (56).
                "SetProperty" if crate::world::kind_of_class(&class) == Kind::Location => f!(move |lua, (_, name, value): (Value, mlua::String, Value)| {
                    let name = text(&name.as_bytes());
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    let sh = &mut *sh;
                    let w = &mut sh.world;
                    let str_of = |v: &Value| match v {
                        Value::String(s) => text(&s.as_bytes()),
                        Value::Integer(i) => i.to_string(),
                        Value::Number(n) => n.to_string(),
                        _ => String::new(),
                    };
                    match name.as_str() {
                        "Active" => {
                            let was = !w.inactive.contains(&id);
                            let now = truthy(&value);
                            if now { w.inactive.remove(&id) } else { w.inactive.insert(id) };
                            if was != now && w.passages.contains_key(&id) {
                                let (level, loc) = (w.level_name.clone(), w.get(id).map(|e| e.name.clone()).unwrap_or_default());
                                sh.levels.on_location_state_changed(&level, &loc, now);
                            }
                        }
                        "PassageActive" => {
                            if truthy(&value) { w.passage_off.remove(&id) } else { w.passage_off.insert(id) };
                        }
                        "Radius" => {
                            if let Some(e) = w.get_mut(id) {
                                e.radius = num(&value);
                            }
                        }
                        "PassageAddress" => {
                            let a = str_of(&value);
                            if a.split(|c: char| "(), ;	".contains(c)).filter(|t| !t.is_empty()).count() == 2 {
                                w.passages.insert(id, a);
                            } else {
                                w.passages.remove(&id);
                            }
                        }
                        "ExitLocation" => {
                            w.exit_locations.insert(id, str_of(&value));
                        }
                        _ => *sh.report.missing_methods.entry(format!("Location:SetProperty({name})")).or_default() += 1,
                    }
                    Ok(())
                }),
                // `Town::SetRuined` (сообщение 66565 → 78: интерфейс помечает город, забывает его цены) и `IsRuined`.
                "SetRuined" if class == "Town" => f!(move |lua, (_, on): (Value, Value)| {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    let sh = &mut *sh;
                    let ruined = truthy(&on);
                    if ruined { sh.world.ruined.insert(id) } else { sh.world.ruined.remove(&id) };
                    let (level, name) = (sh.world.level_name.clone(), sh.world.get(id).map(|e| e.name.clone()).unwrap_or_default());
                    sh.levels.on_town_ruined(&level, &name, ruined);
                    Ok(())
                }),
                "IsRuined" if class == "Town" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.ruined.contains(&id))),
                // `Vehicle::setGodMode`, `setImmortalMode` и их `get…` (`asBool`: 0 — ложь).
                "setGodMode" | "setImmortalMode" if api::is_kind_of(&class, "Vehicle") => {
                    let god = key == "setGodMode";
                    f!(move |lua, (_, on): (Value, Value)| {
                        let s = shared(lua);
                        let w = &mut s.borrow_mut().world;
                        let set = if god { &mut w.god } else { &mut w.immortal };
                        if truthy(&on) {
                            set.insert(id);
                        } else {
                            set.remove(&id);
                        }
                        Ok(())
                    })
                }
                "getGodMode" | "getImmortalMode" if api::is_kind_of(&class, "Vehicle") => {
                    let god = key == "getGodMode";
                    f!(move |lua, _: Value| {
                        let s = shared(lua);
                        let w = &s.borrow().world;
                        Ok(if god { w.god.contains(&id) } else { w.immortal.contains(&id) })
                    })
                }
                // Пути пешехода (`PhysicUnit::AddWalkPathByName`, `SetWalkPathByName`) — пути карты.
                // Босс-дирижабль (`Boss03`): заметить игрока (бой начинается), открыть отсек выпуска дронов, лететь
                // в точку. `StartPlacingDrone` — `false`, когда команда дронов полна.
                // Кран-босс (`BossMetalArm::Die`): взрыв, обломки, объект убирается.
                "Die" if class == "BossMetalArm" => f!(move |lua, _: Value| {
                    shared(lua).borrow_mut().world.commands.push(Command::Boss(id, crate::world::BossOrder::Die));
                    Ok(())
                }),
                "NoticePlayer" if class == "Boss03" => f!(move |lua, _: Value| {
                    shared(lua).borrow_mut().world.commands.push(Command::Boss(id, crate::world::BossOrder::NoticePlayer));
                    Ok(())
                }),
                "StartPlacingDrone" if class == "Boss03" => f!(move |lua, _: Value| {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    let w = &sh.world;
                    let team = w.get(id).and_then(|e| e.children.iter().copied().find(|&c| w.get(c).is_some_and(|t| t.alive && is_team(&t.class))));
                    let drones = team.map_or(0, |t| w.entities[t as usize].children.iter().filter(|&&c| w.get(c).is_some_and(|e| e.alive && matches!(e.kind, Kind::Vehicle(_)))).count());
                    let free = drones < w.boss_max_drones.get(&id).copied().unwrap_or(1);
                    if free {
                        sh.world.commands.push(Command::Boss(id, crate::world::BossOrder::StartPlacingDrone));
                    }
                    Ok(free)
                }),
                // Платформа-босс (`Boss02`): следующая стадия; конец ролика — рука сразу у отпускания контейнера.
                "NextState" if class == "Boss02" || class == "Boss04" => f!(move |lua, _: Value| {
                    shared(lua).borrow_mut().world.commands.push(Command::Boss(id, crate::world::BossOrder::NextState));
                    Ok(())
                }),
                // Дрон тарелки под рукой скрипта стоит и не стреляет.
                "SetCustomControl" if class == "Boss04Drone" => f!(move |lua, (_, on): (Value, Value)| {
                    let on = match on {
                        Value::Boolean(b) => b,
                        Value::Integer(i) => i != 0,
                        Value::Number(n) => n != 0.0,
                        _ => false,
                    };
                    shared(lua).borrow_mut().world.commands.push(Command::Boss(id, crate::world::BossOrder::CustomControl(on)));
                    Ok(())
                }),
                "SetJustMovedContainerToBlock" if class == "Boss02" => f!(move |lua, _: Value| {
                    shared(lua).borrow_mut().world.commands.push(Command::Boss(id, crate::world::BossOrder::JustMovedToBlock));
                    Ok(())
                }),
                "StartMoving" if class == "Boss03" => f!(move |lua, (_, to, dir): (Value, Value, Value)| {
                    if let (Some(to), Some(dir)) = (read_vector(&to), read_vector(&dir)) {
                        shared(lua).borrow_mut().world.commands.push(Command::Boss(id, crate::world::BossOrder::StartMoving(to, dir)));
                    }
                    Ok(())
                }),
                "AddWalkPathByName" | "SetWalkPathByName" if class == "PhysicUnit" => {
                    let set = key == "SetWalkPathByName";
                    f!(move |lua, (_, name): (Value, mlua::String)| {
                        let name = text(&name.as_bytes());
                        let s = shared(lua);
                        let mut sh = s.borrow_mut();
                        let w = &mut sh.world;
                        let path = w.external_paths.get(&name).cloned().unwrap_or_default();
                        let proto = w.get(id).map(|e| e.prototype.to_ascii_lowercase()).unwrap_or_default();
                        let props = w.walker_props.get(&proto).copied().unwrap_or_default();
                        let walker = w.walkers.entry(id).or_insert_with(|| crate::walkers::Walker::new(props));
                        let ok = if set { walker.set_path(&name, &path) } else { walker.add_path(&name, &path) };
                        if ok && sh.net_shop.on && sh.net_shop.host {
                            sh.net_ops.push(crate::net::Op::WalkPath { id, name: name.clone(), set });
                        }
                        if !ok {
                            println!("Error: path '{name}' не {} пешеходу {id}", if set { "задан" } else { "добавлен" });
                        }
                        Ok(ok)
                    })
                }
                // `CinematicMover::SetObjAndPath(объект, путь, время)`: объект летит по пути `camera_paths.xml` из того
                // места, где стоит, за `время` секунд; потом движок убирается.
                "SetObjAndPath" if class == "CinematicMover" => f!(move |lua, (_, obj, path, time): (Value, i32, mlua::String, f32)| {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    let sh = &mut *sh;
                    sh.movers.remove(&id);
                    let Some((pos, rot)) = sh.world.get(obj).filter(|e| e.alive).map(|e| (e.pos, e.rot)) else { return Ok(()) };
                    let root = sh.cine_root.clone();
                    let Some(mut p) = sh.cine.path_copy(&text(&path.as_bytes()), &root) else { return Ok(()) };
                    p.insert(0, crate::cinematic::PathState { point: pos, rot, zoom: 1.0, speed: 1.0, fly_time: 0.0 });
                    p.full_time = time;
                    p.calc_fly_times(1);
                    sh.movers.insert(id, (obj, p, 0.0));
                    Ok(())
                }),
                // Орудия под рукой скрипта (`Vehicle::SetCustomControlWeapons`, `…TargetObj`, `…Target`) и огонь
                // (`FireFromWeaponCustom2`).
                "SetCustomControlWeapons" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, (_, mode): (Value, i32)| {
                    let s = shared(lua);
                    let w = &mut s.borrow_mut().world;
                    w.custom_weapons.entry(id).or_insert((0, Vec3::ZERO, -1)).0 = mode;
                    Ok(())
                }),
                "SetCustomControlWeaponsTargetObj" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, (_, target): (Value, i32)| {
                    let s = shared(lua);
                    let w = &mut s.borrow_mut().world;
                    w.custom_weapons.entry(id).or_insert((0, Vec3::ZERO, -1)).2 = target;
                    Ok(())
                }),
                "SetCustomControlWeaponsTarget" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, (_, at): (Value, Value)| {
                    let at = read_vector(&at).unwrap_or(Vec3::ZERO);
                    let s = shared(lua);
                    let w = &mut s.borrow_mut().world;
                    w.custom_weapons.entry(id).or_insert((0, Vec3::ZERO, -1)).1 = at;
                    Ok(())
                }),
                "FireFromWeaponCustom2" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, (_, on, target): (Value, Value, i32)| {
                    let s = shared(lua);
                    let w = &mut s.borrow_mut().world;
                    if w.get(target).is_some() {
                        w.fire_points.remove(&id);
                        w.custom_fire.insert(id, (truthy(&on), target));
                    }
                    Ok(())
                }),
                // `Obj::SetNameFromScript`.
                "SetNameFromScript" => f!(move |lua, (_, name): (Value, mlua::String)| {
                    shared(lua).borrow_mut().world.rename(id, &text(&name.as_bytes()));
                    Ok(())
                }),
                "SetCanBeDistractedFromMoving" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, (_, on): (Value, Value)| {
                    let s = shared(lua);
                    let w = &mut s.borrow_mut().world;
                    if truthy(&on) { w.distractable.insert(id) } else { w.distractable.remove(&id) };
                    Ok(())
                }),
                // `Vehicle::HoldFire(мс)`, у команды — каждой её машине (`Team::HoldFire`).
                "HoldFire" if api::is_kind_of(&class, "Vehicle") || is_team(&class) => f!(move |lua, (_, ms): (Value, i32)| {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    let vehicles = if sh.world.get(id).is_some_and(|e| is_team(&e.class)) { sh.team_vehicles(id) } else { vec![id] };
                    for v in vehicles {
                        sh.world.commands.push(Command::HoldFire(v, ms.max(0) as u32));
                    }
                    Ok(())
                }),
                "TakeOffAllGuns" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, _: Value| {
                    shared(lua).borrow_mut().world.commands.push(Command::TakeOffGuns(id));
                    Ok(())
                }),
                // Топливо (`Vehicle::GetFuel`, `GetMaxFuel`; у игрока — его машины).
                "GetFuel" | "GetMaxFuel" if api::is_kind_of(&class, "Vehicle") || class == "Player" => {
                    let max = key == "GetMaxFuel";
                    f!(move |lua, _: Value| {
                        let s = shared(lua);
                        let w = &s.borrow().world;
                        let v = if w.get(id).is_some_and(|e| e.kind == Kind::Player) { w.player_vehicle() } else { Some(id) };
                        let f = v.and_then(|v| w.fuel.get(&v)).copied().unwrap_or_default();
                        Ok(if max { f.1 } else { f.0 })
                    })
                }
                "SetEnabled" | "SetDestroyed" if class == "BreakableObject" => {
                    let destroyed = key == "SetDestroyed";
                    f!(move |lua, _: Value| {
                        shared(lua).borrow_mut().world.commands.push(Command::Break(id, destroyed));
                        Ok(())
                    })
                }
                "IsPlayerInside" if class == "InfectionZone" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.zones_inside.contains(&id))),
                "ResetTimeOut" if class == "InfectionZone" => f!(move |lua, _: Value| {
                    shared(lua).borrow_mut().world.commands.push(Command::ResetZone(id));
                    Ok(())
                }),
                // Скорость и момент (`Vehicle::SetCruisingSpeed` — не больше `GetMaxSpeed`, `LimitMaxSpeed`, `SetMaxSpeed`
                // и `SetMaxTorque` — кабине, `SetForcedMaxTorque`) и их `Get…`: числа — в `World::speeds`, их накладывает бой.
                "SetCruisingSpeed" | "LimitMaxSpeed" | "SetMaxSpeed" | "SetMaxTorque" | "SetForcedMaxTorque" if api::is_kind_of(&class, "Vehicle") => {
                    let key = key.to_string();
                    f!(move |lua, (_, v): (Value, f32)| {
                        let s = shared(lua);
                        let mut sh = s.borrow_mut();
                        // `Vehicle::SetMaxSpeed/SetMaxTorque` пишут свойство объекту кабины (`GetCabin()->SetMaxSpeed`):
                        // у машины с частью-объектом (игрок, оставленные им) — в её свойства, бой подхватит при
                        // пересборке (`parts_changed`); у машин ИИ (части из прототипов) — в `speeds`, как раньше.
                        if matches!(key.as_str(), "SetMaxSpeed" | "SetMaxTorque") {
                            if let Some(cabin) = sh.world.part_in(id, "CABIN") {
                                crate::affix::set(&mut sh.world, cabin, if key == "SetMaxSpeed" { crate::affix::MAX_SPEED } else { crate::affix::MAX_TORQUE }, v);
                                sh.world.parts_changed.insert(id);
                                return Ok(());
                            }
                        }
                        let max = sh.world.speed_now.get(&id).map_or(f32::MAX, |n| n.0);
                        let sp = sh.world.speeds.entry(id).or_default();
                        match key.as_str() {
                            "SetCruisingSpeed" => sp.cruising = Some(v.max(0.0).min(max)),
                            "LimitMaxSpeed" => sp.limit = Some(v),
                            "SetMaxSpeed" => sp.cabin_speed = Some(v),
                            "SetMaxTorque" => sp.cabin_torque = Some(v),
                            _ => sp.forced_torque = Some(v),
                        }
                        Ok(())
                    })
                }
                "UnlimitMaxSpeed" | "ResetForcedMaxTorque" if api::is_kind_of(&class, "Vehicle") => {
                    let limit = key == "UnlimitMaxSpeed";
                    f!(move |lua, _: Value| {
                        let s = shared(lua);
                        let mut sh = s.borrow_mut();
                        let sp = sh.world.speeds.entry(id).or_default();
                        if limit { sp.limit = None } else { sp.forced_torque = None }
                        Ok(())
                    })
                }
                "GetMaxSpeed" | "GetCruisingSpeed" | "GetMaxTorque" if api::is_kind_of(&class, "Vehicle") => {
                    let k = match key { "GetMaxSpeed" => 0, "GetCruisingSpeed" => 1, _ => 2 };
                    f!(move |lua, _: Value| {
                        let n = shared(lua).borrow().world.speed_now.get(&id).copied().unwrap_or_default();
                        Ok([n.0, n.1, n.2][k])
                    })
                }
                // Прицеп (`Vehicle::AttachTrailer`): объект `<имя>_Trailer` по прототипу, ребёнок машины; встаёт в мир
                // боем и цепляется в точке сцепки. Второй прицеп не цепляется.
                "AttachTrailer" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, (_, proto): (Value, mlua::String)| {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    let w = &mut sh.world;
                    if w.trailers.get(&id).is_some_and(|&t| w.get(t).is_some_and(|e| e.alive)) {
                        println!("Warning: attaching trailer twice to {id}");
                        return Ok(());
                    }
                    let proto = text(&proto.as_bytes());
                    let (class, kind) = w.class_of(&proto);
                    let Some((name, pos, rot)) = w.get(id).map(|e| (format!("{}_Trailer", e.name), e.pos, e.rot)).filter(|_| matches!(kind, Kind::Vehicle(_))) else {
                        eprintln!("Error: attaching invalid trailer {proto} to {id}");
                        return Ok(());
                    };
                    let mut e = Entity::new(name, proto, class, kind, -1, None);
                    (e.pos, e.rot) = (pos, rot);
                    let t = w.add(e);
                    w.adopt(id, t);
                    w.created.push(t);
                    w.random_skins.push(t);
                    w.trailers.insert(id, t);
                    w.new_trailers.insert(t);
                    Ok(())
                }),
                "GetTrailer" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, _: Value| {
                    let t = { let s = shared(lua); let w = &s.borrow().world; w.trailers.get(&id).copied().filter(|&t| w.get(t).is_some_and(|e| e.alive)) };
                    object(lua, t)
                }),
                "TrailerExists" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, _: Value| {
                    let s = shared(lua);
                    let w = &s.borrow().world;
                    Ok(w.trailers.get(&id).is_some_and(|&t| w.get(t).is_some_and(|e| e.alive)))
                }),
                // `Vehicle::DetachTrailer`: шарнир снят, прицеп убран (`Remove`).
                "DetachTrailer" if api::is_kind_of(&class, "Vehicle") => f!(move |lua, _: Value| {
                    shared(lua).borrow_mut().world.detach_trailer(id);
                    Ok(())
                }),
                // Спутник (`NPCMotionController::setVehicleUnderControl`, `getVehicleUnderControl`): машина без проверки типа.
                "setVehicleUnderControl" if class == "NPCMotionController" => f!(move |lua, (_, v): (Value, AnyUserData)| {
                    if let Handle::Entity(v) = *v.borrow::<Handle>()? {
                        shared(lua).borrow_mut().world.controllers.entry(id).or_default().vehicle = v;
                    }
                    Ok(())
                }),
                "getVehicleUnderControl" if class == "NPCMotionController" => f!(move |lua, _: Value| {
                    let v = shared(lua).borrow().world.controllers.get(&id).map(|c| c.vehicle).filter(|&v| v >= 0);
                    object(lua, v)
                }),
                "GetReward" if class.starts_with("DynamicQuest") => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.dynamic.get(id).map_or(0, |q| q.reward))),
                _ => missing(lua, &if class.is_empty() { "Obj".to_string() } else { class }, key),
            }
        }
        // Квесты (`QuestStateManager`): ответы «да/нет» — 1 или nil.
        (Handle::Global(g), "TakeQuest" | "CompleteQuest" | "CompleteQuestIfTaken" | "FailQuest" | "FailQuestIfTaken") if g == "g_QuestStateManager" => {
            let key = key.to_string();
            f!(move |lua, (_, name): (Value, mlua::String)| {
                let name = text(&name.as_bytes());
                let q = quest_states(lua);
                let env = LuaEnv(lua);
                match key.as_str() {
                    "TakeQuest" => q.take(&env, &name),
                    "CompleteQuest" => q.complete(&env, &name, false),
                    "CompleteQuestIfTaken" => q.complete(&env, &name, true),
                    "FailQuest" => q.fail(&env, &name, false),
                    _ => q.fail(&env, &name, true),
                }
                Ok(())
            })
        }
        (Handle::Global(g), "IsQuestTaken" | "IsQuestComplete" | "IsQuestFailed" | "CanQuestBeGiven") if g == "g_QuestStateManager" => {
            let key = key.to_string();
            f!(move |lua, (_, name): (Value, mlua::String)| {
                let name = text(&name.as_bytes());
                let q = quest_states(lua);
                Ok(flag(match key.as_str() {
                    "IsQuestTaken" => q.is_taken(&name),
                    "IsQuestComplete" => q.is_complete(&name),
                    "IsQuestFailed" => q.is_failed(&name),
                    _ => q.can_be_given(&name),
                }))
            })
        }
        // Разговор (`RepliesManager`, `ConversationWnd`, `TalkWithNpcDlg`, `MotherPanel`): окна
        // разговора — у интерфейса, сюда приходят просьбы скриптов реплик.
        (Handle::Global(g), "SetConditionValue") if g == "RepliesManager" => f!(move |lua, (_, v): (Value, Value)| {
            shared(lua).borrow_mut().talk.cond = match v {
                Value::Integer(i) => i as i32,
                Value::Number(f) => f as i32,
                _ => 0,
            };
            Ok(())
        }),
        (Handle::Global(g), "Init") if g == "RepliesManager" => f!(move |_, _: Value| Ok(1)),
        (Handle::Global(g), "EndConversation") if g == "ConversationWnd" => f!(move |lua, _: Value| {
            shared(lua).borrow_mut().talk.flags |= TALK_END;
            Ok(())
        }),
        // `ShowDynamicQuestsMenu`: флаг меню квестов — темы поручений города ставит разговор
        // (`Conversation::set_npc_reply`); 0 — человек не бармен.
        (Handle::Global(g), "ShowDynamicQuestsMenu") if g == "ConversationWnd" => f!(move |lua, _: Value| {
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let barman = sh.talk.npc.is_some_and(|n| sh.world.npcs.get(&n).is_some_and(|n| n.barman));
            sh.talk.flags |= TALK_QUESTS;
            Ok(barman as i32)
        }),
        (Handle::Global(g), "GetCurrentDynamicQuest") if g == "ConversationWnd" => f!(move |lua, _: Value| {
            let q = shared(lua).borrow().talk.dyn_quest;
            object(lua, q)
        }),
        (Handle::Global(g), "Show") if g == "TalkWithNpcDlg" => f!(move |lua, (_, npc): (Value, i32)| {
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let ok = sh.world.get(npc).is_some_and(|e| e.alive) && sh.world.npcs.contains_key(&npc);
            if ok {
                sh.talk.flags |= TALK_START;
                sh.talk.show = Some(npc);
            }
            Ok(ok as i32)
        }),
        (Handle::Global(g), "Hide") if g == "TalkWithNpcDlg" => f!(move |lua, (_, leave): (Value, Value)| {
            shared(lua).borrow_mut().talk.hide = Some(truthy(&leave));
            Ok(())
        }),
        (Handle::Global(g), "LeaveTown") if g == "MotherPanel" => f!(move |lua, (_, quick): (Value, Value)| {
            // Панель закрывает интерфейс, а машину выводит бой — командой, по порядку со следующими командами скрипта.
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            sh.talk.leave_town = Some(truthy(&quick));
            sh.world.commands.push(Command::LeaveTown(truthy(&quick)));
            Ok(())
        }),
        // `g_Console:executeCommand("\\имя значение")`: переменная консоли, которую трогают скрипты, — пружина камеры
        // катсцены (`cinematic_spring_coeff`); прочее, и постэффекты катсцен r2m1 (`g_postEffect cinematic01`), — консоли.
        (Handle::Global(g), "executeCommand") if g == "console" => f!(move |lua, (_, cmd): (Value, mlua::String)| {
            let cmd = text(&cmd.as_bytes());
            let line = cmd.trim_start_matches(['\\', '/']);
            let (name, value) = line.split_once(' ').map_or((line, ""), |(n, v)| (n, v.trim()));
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            match name.to_ascii_lowercase().as_str() {
                "cinematic_spring_coeff" => {
                    if let Ok(v) = value.parse() {
                        sh.cine.spring = v;
                    }
                }
                // Прочее — консоли игры (её команды и переменные `config.cfg`).
                _ => sh.console.commands.push(cmd.clone()),
            }
            Ok(())
        }),
        // Окно здоровья босса (`MainGameInterfaceWnd::SetupForBoss`): -1 — убрать; ответ — 1, если окно снято или босс
        // есть в мире (`BossIndicatorWnd::GetBoss`).
        (Handle::Global(g), "SetupForBoss") if g == "MainGameInterface" => f!(move |lua, (_, boss): (Value, i32)| {
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            sh.boss_indicator = boss;
            Ok(i32::from(boss == -1 || sh.world.get(boss).is_some_and(|e| e.alive && is_boss(&e.class))))
        }),
        (Handle::Global(g), "GetHeight") if g == "g_ObjContainer" => f!(move |lua, (_, x, z): (Value, f32, f32)| {
            Ok(shared(lua).borrow().terrain.as_ref().map_or(0.0, |t| t.height(x, z)))
        }),
        (Handle::Global(g), "SetConditionalClosingForTown" | "IsTownWithConditionalClosing") if g == "TownDlg" => {
            let set = key == "SetConditionalClosingForTown";
            f!(move |lua, (_, town, level, on): (Value, mlua::String, mlua::String, Option<Value>)| {
                let (town, level) = (text(&town.as_bytes()), text(&level.as_bytes()));
                let s = shared(lua);
                let mut sh = s.borrow_mut();
                let at = sh.conditional_closing.iter().position(|(t, l)| t.eq_ignore_ascii_case(&town) && l.eq_ignore_ascii_case(&level));
                if !set {
                    return Ok(at.is_some());
                }
                match (on.as_ref().is_some_and(truthy), at) {
                    (true, None) => sh.conditional_closing.push((town, level)),
                    (false, Some(i)) => {
                        sh.conditional_closing.remove(i);
                    }
                    _ => {}
                }
                Ok(false)
            })
        }
        (Handle::Global(g), "PrintF" | "Print") if g == "console" => f!(move |lua, (_, args): (Value, Variadic<Value>)| {
            let parts: Vec<String> = args
                .iter()
                .map(|v| match v {
                    Value::String(s) => text(&s.as_bytes()),
                    other => other.to_string().unwrap_or_default(),
                })
                .collect();
            let line = parts.join(" ");
            println!("lua: {}", line.trim_end());
            shared(lua).borrow_mut().console.out.push(line);
            Ok(())
        }),
        (Handle::Global(g), "InputLine") if g == "console" => f!(move |lua, (_, line): (Value, mlua::String)| {
            shared(lua).borrow_mut().console.input.push(text(&line.as_bytes()));
            Ok(1)
        }),
        (Handle::Global(g), "Toggle") if g == "console" => f!(move |lua, (_, open): (Value, Value)| {
            shared(lua).borrow_mut().console.toggle = Some(truthy(&open));
            Ok(true)
        }),
        (Handle::Global(g), "Clear") if g == "console" => f!(move |lua, _: Variadic<Value>| {
            shared(lua).borrow_mut().console.clear = true;
            Ok(1)
        }),
        (Handle::Global(g), "SetScreenSize") if g == "console" => f!(move |lua, (_, size): (Value, f32)| {
            shared(lua).borrow_mut().console.screen = Some(size);
            Ok(1)
        }),
        (Handle::Global(g), _) if g == "Cinematic" => cinematic_method(lua, key),
        // Окно сообщения скрипта (`MsgManager::ShowMsgBox` → `RunMsgBoxDlg`): в оригинале оно модальное
        // и держит вызов (`DoModal`), пока игрок не ответит. Здесь триггер исполняется сопрограммой:
        // просьба уходит интерфейсу (`Shared::ask`), сопрограмма уступает, а ответ (номер кнопки)
        // возвращает её к жизни (`Script::answer`). Сообщения без строки — -1, как в оригинале; вне
        // сопрограммы ждать нельзя — «Отмена» (3).
        // Группы оружия: запомнить перед тем, как отнять машину, вернуть после (`WeaponGroupManager`).
        (Handle::Global(g), "SaveWeaponGroups") if g == "WeaponGroupManager" => f!(move |lua, _: Variadic<Value>| {
            shared(lua).borrow_mut().world.weapon_groups.save();
            Ok(())
        }),
        (Handle::Global(g), "RestoreWeaponGroups") if g == "WeaponGroupManager" => f!(move |lua, _: Variadic<Value>| {
            let sh = shared(lua);
            let mut sh = sh.borrow_mut();
            let w = &mut sh.world;
            let (guns, catalog) = (w.player_gun_slots(), w.items.clone());
            w.weapon_groups.restore(&catalog, &guns);
            Ok(())
        }),
        // Справка (`HelpManager::ShowHelp`, `EnableAutoHelp`, `IsAutoHelpEnabled`, `ResetAutoHelp`): окно покажет интерфейс.
        (Handle::Global(g), "ShowHelp") if g == "HelpManager" => f!(move |lua, (_, id, allow): (Value, mlua::String, Value)| {
            let allow = !matches!(allow, Value::Nil | Value::Boolean(false)) && !matches!(allow, Value::Integer(0));
            shared(lua).borrow_mut().help.requests.push((text(&id.as_bytes()), allow));
            Ok(())
        }),
        (Handle::Global(g), "EnableAutoHelp") if g == "HelpManager" => f!(move |lua, (_, on): (Value, Value)| {
            let on = !matches!(on, Value::Nil | Value::Boolean(false)) && !matches!(on, Value::Integer(0));
            let sh = shared(lua);
            let h = &mut sh.borrow_mut().help;
            h.dirty |= h.autohelp != on;
            h.autohelp = on;
            Ok(())
        }),
        (Handle::Global(g), "IsAutoHelpEnabled") if g == "HelpManager" => f!(move |lua, _: Value| Ok(flag(shared(lua).borrow().help.autohelp))),
        (Handle::Global(g), "ResetAutoHelp") if g == "HelpManager" => f!(move |lua, _: Value| {
            let sh = shared(lua);
            let h = &mut sh.borrow_mut().help;
            h.dirty |= !h.shown.is_empty();
            h.shown.clear();
            Ok(())
        }),
        (Handle::Global(g), "ShowMsgBox") if g == "MsgManager" => {
            lua.load("return function(self, id, pause) local co = coroutine.running() local r = __AskMsgBox(id, pause, co ~= nil) if r then return r end return coroutine.yield('msgbox') end")
                .set_name("ShowMsgBox")
                .eval()
        }
        // Панель катсцены (`CinemaPanel::AddMessage`, `ClearMessages`).
        (Handle::Global(g), "AddMessage") if g == "g_CinemaPanel" => f!(move |lua, (_, id, delay): (Value, Value, Value)| {
            shared(lua).borrow_mut().cine.panel.add(num(&id) as i32, num(&delay));
            Ok(())
        }),
        (Handle::Global(g), "ClearMessages") if g == "g_CinemaPanel" => f!(move |lua, _: Value| {
            shared(lua).borrow_mut().cine.panel.clear_messages();
            Ok(())
        }),
        (Handle::Global(g), "AllowNavPoints" | "AllowVehicles" | "AllowTurrets" | "AllowDistances") if g == "Radar" => {
            let key = key.to_string();
            f!(move |lua, (_, allow): (Value, Value)| {
                let allow = truthy(&allow);
                let sh = shared(lua);
                let r = &mut sh.borrow_mut().radar;
                match key.as_str() {
                    "AllowNavPoints" => r.nav_points = allow,
                    "AllowVehicles" => r.vehicles = allow,
                    "AllowTurrets" => r.turrets = allow,
                    _ => r.distances = allow,
                }
                Ok(())
            })
        }
        (Handle::Global(g), "SetScanRadius") if g == "Radar" => f!(move |lua, (_, radius): (Value, f32)| {
            shared(lua).borrow_mut().radar.scan_radius = Some(radius);
            Ok(())
        }),
        // Журнал (`JournalWnd`): история, книги, энциклопедия.
        (Handle::Global(g), "AddHistory") if g == "Journal" => f!(move |lua, (_, id, time): (Value, mlua::String, Value)| {
            let time = unwrap_param(time);
            // Время — `AIParam` со списком чисел: таблица `GetGameTime` (`AsNumList`) или сам список.
            let list = match &time {
                Value::Table(t) => t.get::<Vec<i32>>("AsNumList").or_else(|_| t.sequence_values::<i32>().collect()).unwrap_or_default(),
                _ => Vec::new(),
            };
            Ok(shared(lua).borrow_mut().journal.add_history(&text(&id.as_bytes()), list) as i32)
        }),
        (Handle::Global(g), "AddBook") if g == "Journal" => f!(move |lua, (_, name, txt): (Value, mlua::String, mlua::String)| {
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let added = sh.journal.add_book(&text(&name.as_bytes()), &text(&txt.as_bytes()));
            // Новая книга — сообщение игроку (`AddFadingMsgByStrId("fm_book_got")`).
            if added == Some(true) {
                sh.messages.push(Message { important: false, by_id: true, text: "fm_book_got".into(), params: Vec::new() });
            }
            Ok(added.is_some() as i32)
        }),
        // В восстановленном коде `pushInt(0/1)`, но тогда `not BookExists(…)` в `AddBook` из
        // `dialoghelpers.lua` всегда ложно и книги не добавлялись бы, а в игре они есть: ответ — 1 или nil.
        (Handle::Global(g), "BookExists") if g == "Journal" => f!(move |lua, (_, name): (Value, mlua::String)| Ok(flag(shared(lua).borrow().journal.book_exists(&text(&name.as_bytes()))))),
        (Handle::Global(g), "AddPrototypeToEncyclopaedia") if g == "Journal" => f!(move |lua, (_, name): (Value, mlua::String)| {
            let name = text(&name.as_bytes());
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let sh = &mut *sh;
            let cat = sh.world.items.clone();
            Ok(sh.journal.enc_add(&cat, &name) as i32)
        }),
        (Handle::Global(g), "AddClanToEncyclopaedia") if g == "Journal" => f!(move |lua, (_, belong): (Value, i32)| {
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let sh = &mut *sh;
            let cat = sh.world.items.clone();
            Ok(sh.journal.enc_add_clan(&cat, belong) as i32)
        }),
        (Handle::Global(g), "ShowAllInEncyclopaedia") if g == "Journal" => f!(move |lua, _: Value| {
            // `ShowAll`: все прототипы и все именованные группировки.
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let sh = &mut *sh;
            let cat = sh.world.items.clone();
            sh.journal.enc.add_all(&cat);
            let mut named: Vec<i32> = cat.named_belongs.iter().copied().collect();
            named.sort_unstable();
            for b in named {
                sh.journal.enc_add_clan(&cat, b);
            }
            sh.journal.version += 1;
            Ok(())
        }),
        // Сведения о картах (`LevelInfoManager`): видимость, известные и посещённые карты.
        (Handle::Global(g), "AddVisibilityCircleForLevel") if g == "LevelInfoManager" => f!(move |lua, (_, level, origin, radius): (Value, mlua::String, Value, f32)| {
            let origin = read_vector(&origin).unwrap_or(Vec3::ZERO);
            Ok(shared(lua).borrow_mut().levels.add_circle(&text(&level.as_bytes()), origin, radius) as i32)
        }),
        (Handle::Global(g), "AddVisibilityRectForLevel") if g == "LevelInfoManager" => f!(move |lua, (_, level, x0, y0, w, h): (Value, mlua::String, f32, f32, f32, f32)| {
            Ok(shared(lua).borrow_mut().levels.add_rect(&text(&level.as_bytes()), x0, y0, w, h) as i32)
        }),
        (Handle::Global(g), "ClearVisibilityMapForLevel") if g == "LevelInfoManager" => f!(move |lua, (_, level): (Value, mlua::String)| {
            shared(lua).borrow_mut().levels.clear_vis(&text(&level.as_bytes()));
            Ok(())
        }),
        (Handle::Global(g), "AddKnownLevel") if g == "LevelInfoManager" => f!(move |lua, (_, level): (Value, mlua::String)| {
            Ok(shared(lua).borrow_mut().levels.add_known(&text(&level.as_bytes())) as i32)
        }),
        (Handle::Global(g), "IsLevelKnown") if g == "LevelInfoManager" => f!(move |lua, (_, level): (Value, mlua::String)| Ok(flag(shared(lua).borrow().levels.known.contains(&text(&level.as_bytes()))))),
        (Handle::Global(g), "IsLevelVisited") if g == "LevelInfoManager" => f!(move |lua, (_, level): (Value, mlua::String)| Ok(flag(shared(lua).borrow().levels.visited.contains(&text(&level.as_bytes()))))),
        (Handle::Global(g), _) => missing(lua, g, key),
    }
}

/// Да или нет для Lua, как `LuaContext::pushBool`: 1 или nil.
fn flag(yes: bool) -> Value {
    if yes { Value::Integer(1) } else { Value::Nil }
}

/// Значение Lua как флаг `AIParam::GetAsID() != 0`.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Boolean(b) => *b,
        Value::Integer(i) => *i != 0,
        Value::Number(n) => *n != 0.0,
        Value::String(s) => !matches!(text(&s.as_bytes()).trim(), "" | "0" | "false"),
        _ => false,
    }
}

/// Метод части машины ИИ (`Handle::Part`, №162): `GetProperty` (`Prototype`, `Durability`, `MaxDurability`),
/// `SetProperty` (`Durability`, `MaxDurability` — командой бою), `GetName`/`GetPrototypeName`. Прототип части — гнезда
/// прототипа машины (`<Parts>`), прочность по умолчанию — прочность этого прототипа.
fn part_method(lua: &Lua, vehicle: i32, slot: String, key: &str) -> mlua::Result<Function> {
    match key {
        "GetPrototypeName" | "GetName" => lua.create_function(move |lua, _: Value| Ok(part_proto(&shared(lua).borrow().world, vehicle, &slot))),
        "GetProperty" => lua.create_function(move |lua, (_, name): (Value, mlua::String)| {
            let name = text(&name.as_bytes());
            let value = {
                let s = shared(lua);
                let w = &s.borrow().world;
                match name.as_str() {
                    "Prototype" => Value::String(lua.create_string(part_proto(w, vehicle, &slot))?),
                    "Durability" => Value::Number(part_durability(w, vehicle, &slot, false) as f64),
                    "MaxDurability" => Value::Number(part_durability(w, vehicle, &slot, true) as f64),
                    _ => Value::Nil,
                }
            };
            let make: Function = lua.globals().get("__AIParam")?;
            make.call::<Value>(value)
        }),
        "SetProperty" => lua.create_function(move |lua, (_, name, value): (Value, mlua::String, Value)| {
            let name = text(&name.as_bytes());
            let v = num(&value);
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let (cur, max) = match name.as_str() {
                "Durability" => (Some(v), None),
                "MaxDurability" => (None, Some(v.max(0.0))),
                _ => {
                    *sh.report.missing_methods.entry(format!("VehiclePart:SetProperty({name})")).or_default() += 1;
                    return Ok(());
                }
            };
            let e = sh.world.ai_part_durability.entry((vehicle, slot.clone())).or_insert((None, None));
            if let Some(m) = max {
                e.1 = Some(m);
                e.0 = e.0.map(|c| c.min(m));
            }
            if cur.is_some() {
                e.0 = cur;
            }
            sh.world.commands.push(Command::PartDurability(vehicle, slot.clone(), cur, max));
            Ok(())
        }),
        _ => missing(lua, "VehiclePart", key),
    }
}

/// `ComplexPhysicObj::CanPartBeAttached`: части машины — из реестра (игрок, оставленная), иначе — прототипа.
fn can_part_be_attached(w: &World, vehicle: i32, slot: &str) -> bool {
    let Some(e) = w.get(vehicle) else { return false };
    let vp = e.prototype.to_ascii_lowercase();
    let Some(tree) = w.slot_trees.get(&vp) else { return false };
    let mut parts: HashMap<String, String> = e.children.iter().filter_map(|&c| w.get(c)).filter_map(|p| Some((p.slot.clone()?, p.prototype.clone()))).collect();
    if parts.is_empty() {
        parts = w.default_parts.get(&vp).map(|ps| ps.iter().cloned().collect()).unwrap_or_default();
    }
    crate::generator::can_attach_by(tree, &parts, slot, |p| w.load_points.get(&p.to_ascii_lowercase()).cloned().unwrap_or_default())
}

/// Прототип части гнезда `slot` машины ИИ: из `<Parts>` её прототипа.
fn part_proto(w: &World, vehicle: i32, slot: &str) -> String {
    if let Some(p) = w.part_in(vehicle, slot).and_then(|p| w.get(p)) { return p.prototype.clone() }
    if let Some(parts) = w.live_parts.get(&vehicle) { return parts.iter().find(|(s, _)| s.eq_ignore_ascii_case(slot)).map(|(_, p)| p.clone()).unwrap_or_default() }
    let vp = w.get(vehicle).map(|e| e.prototype.to_ascii_lowercase()).unwrap_or_default();
    w.default_parts.get(&vp).and_then(|ps| ps.iter().find(|(s, _)| s.eq_ignore_ascii_case(slot)).map(|(_, p)| p.clone())).unwrap_or_default()
}

/// Прочность части машины ИИ: заданная скриптом, иначе — прочность прототипа части (наибольшая = текущая).
fn part_durability(w: &World, vehicle: i32, slot: &str, max: bool) -> f32 {
    let set = w.ai_part_durability.get(&(vehicle, slot.to_string())).copied().unwrap_or((None, None));
    let base = crate::affix::default(w, &part_proto(w, vehicle, slot), crate::affix::DURABILITY).map_or(0.0, |d| d.0);
    let m = set.1.unwrap_or(base);
    if max { m } else { set.0.unwrap_or(m) }
}

/// Метода нет: записать в сводку и вернуть пустую функцию.
fn missing(lua: &Lua, class: &str, key: &str) -> mlua::Result<Function> {
    *shared(lua).borrow_mut().report.missing_methods.entry(format!("{class}:{key}")).or_default() += 1;
    lua.create_function(|_, _: Variadic<Value>| Ok(Value::Nil))
}

/// Включить триггер (`Trigger::Activate`): ждёт событий, таймер отсчитывается заново.
fn activate(t: &mut Trigger, clock: f64, seq: u64) {
    if t.has_script {
        // Выключенный подписывается на события объектов сейчас: поднятое до включения (тем же скриптом строкой выше —
        // `PlaceToEndOfPath` в `BOSSOILMINENDCINIMATIC` r1m3 перед `TActivate("RUNTORUNERENDRACE")`) его не будит.
        if t.state == State::Off {
            t.since = seq;
        }
        t.state = State::Wait;
        t.due = clock + t.period.unwrap_or(0.0) as f64;
    }
}

/// Число из значения Lua (`asFloat`): не число — 0.
fn num(v: &Value) -> f32 {
    match v {
        Value::Integer(i) => *i as f32,
        Value::Number(n) => *n as f32,
        Value::String(s) => {
            let s = text(&s.as_bytes()); let s = s.trim_start();
            (1..=s.len()).rev().filter(|&i| s.is_char_boundary(i)).find_map(|i| s[..i].parse::<f32>().ok()).unwrap_or(0.0)
        }
        Value::UserData(u) => u.borrow::<math_api::AIParam>().map(|p| num(&p.0)).unwrap_or(0.0),
        _ => 0.0,
    }
}

fn unwrap_param(v: Value) -> Value {
    if let Value::UserData(u) = &v { if let Ok(p) = u.borrow::<math_api::AIParam>() { return p.0.clone() } }
    v
}

/// Катсцена карты (`Cinematic` при загрузке уровня): затемнение и пружина камеры из `config.cfg`,
/// папка путей — карта, сообщения панели — строки карты (`strings.xml`) и общие
/// (`ui_pathToStrings`).
fn new_cinematic(root: &Path, map_dir: &Path) -> crate::cinematic::Cinematic {
    let config = crate::game::read_config(root);
    let f = |k: &str, d: f32| config.get(k).and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(d);
    let global = config.get("ui_pathtostrings").map_or_else(|| root.join("data/if/diz/strings.xml"), |p| root.join(p.replace('\\', "/")));
    let panel = crate::cinematic::Panel::load(&[global, crate::level::map_file(map_dir, "strings.xml")]);
    let mut c = crate::cinematic::Cinematic::new(f("cinematicfadeperiod", 1.0), f("cinematic_spring_coeff", 0.7), panel);
    c.set_folder(&crate::level::MapFiles::of(map_dir).dir);
    c
}

/// Цели катсцены — куда смотреть и от чего считать точки (`_GetPointToLookAt`, `_GetBasePoint`):
/// места живых объектов реестра (машины — как в кадре, `Shared::cine_poses`).
fn cine_objects(sh: &mut Shared) {
    let ids = [sh.cine.cur.look_at_id, sh.cine.cur.base_id];
    let objects = ids
        .iter()
        .filter(|&&id| id != -1)
        .filter_map(|&id| sh.world.get(id).filter(|e| e.alive).map(|e| (id, sh.cine_poses.get(&id).copied().unwrap_or((e.pos, e.rot)))))
        .collect();
    sh.cine.set_objects(objects);
}

/// Ход катсцены (`HandleCinematic`) с местами целей.
fn cine_handle(sh: &mut Shared, dt: f32) {
    cine_objects(sh);
    sh.cine.handle(dt);
}

/// Методы катсцены (`GetCinematic()`, `RT_CLASS_EXPORTS(Cinematic)`): флаги — `asBool`, числа —
/// `asFloat`.
fn cinematic_method(lua: &Lua, key: &str) -> mlua::Result<Function> {
    macro_rules! f {
        ($body:expr) => {
            lua.create_function($body)
        };
    }
    let root = shared(lua).borrow().cine_root.clone();
    match key {
        "Load" => f!(move |lua, (_, file): (Value, mlua::String)| Ok(flag(shared(lua).borrow_mut().cine.load(&text(&file.as_bytes()), &root)))),
        "SetPath" => f!(move |lua, (_, name): (Value, mlua::String)| Ok(flag(shared(lua).borrow_mut().cine.set_path(&text(&name.as_bytes()))))),
        "SetPathFromPos" => f!(move |lua, (_, pos, rot, name): (Value, Value, Value, mlua::String)| {
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            sh.cine.set_path(&text(&name.as_bytes()));
            sh.cine.set_from_pos(read_vector(&pos).unwrap_or(Vec3::ZERO), read_quat(&rot));
            Ok(())
        }),
        "Play" => f!(move |lua, (_, t): (Value, Value)| {
            shared(lua).borrow_mut().cine.play(num(&t));
            Ok(())
        }),
        // В оригинале и время, и номер точки читаются из первого аргумента.
        "PlayFromPoint" => f!(move |lua, (_, t): (Value, Value)| {
            shared(lua).borrow_mut().cine.play_from_point(num(&t), num(&t) as i32);
            Ok(())
        }),
        "Stop" => f!(move |lua, _: Value| {
            shared(lua).borrow_mut().cine.stop();
            Ok(())
        }),
        "InPlay" => f!(move |lua, _: Value| Ok(flag(shared(lua).borrow().cine.in_play()))),
        "StartCinematic" => f!(move |lua, _: Value| {
            shared(lua).borrow_mut().cine.start();
            Ok(())
        }),
        "LoadDefaults" => f!(move |lua, _: Value| {
            shared(lua).borrow_mut().cine.load_defaults();
            Ok(())
        }),
        "SetAim" => f!(move |lua, (_, at): (Value, Value)| {
            shared(lua).borrow_mut().cine.set_aim(read_vector(&at).unwrap_or(Vec3::ZERO));
            Ok(())
        }),
        "SetAimToID" | "SetBaseToId" => {
            let aim = key == "SetAimToID";
            f!(move |lua, (_, id): (Value, Value)| {
                let id = num(&id) as i32;
                let s = shared(lua);
                let cur = &mut s.borrow_mut().cine.cur;
                if aim {
                    cur.look_at_id = id;
                } else {
                    cur.base_id = id;
                }
                Ok(())
            })
        }
        "SetRelativePoints" | "SetRelativeRotations" | "SetLookTo" | "SetWaitWhenStop" | "SetLerpFromPreviousItem" => {
            let key = key.to_string();
            f!(move |lua, (_, v): (Value, Value)| {
                let v = truthy(&v);
                let s = shared(lua);
                let cur = &mut s.borrow_mut().cine.cur;
                match key.as_str() {
                    "SetRelativePoints" => cur.relative_points = v,
                    "SetRelativeRotations" => cur.relative_rotations = v,
                    "SetLookTo" => cur.look_to = v,
                    "SetWaitWhenStop" => cur.wait_when_stop = v,
                    _ => cur.lerp_from_previous = v,
                }
                Ok(())
            })
        }
        "SetFolder" => f!(move |lua, (_, folder): (Value, mlua::String)| {
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let folder = sh.cine_root.join(text(&folder.as_bytes()).replace('\\', "/"));
            sh.cine.set_folder(&folder);
            Ok(())
        }),
        // Облёт: фи, тэта, радиус, время, откуда, имя пути.
        "FlyAround" => f!(move |lua, (_, phi, theta, radius, time, from, name): (Value, Value, Value, Value, Value, Value, Value)| {
            let name = match &name {
                Value::String(n) => text(&n.as_bytes()),
                _ => String::new(),
            };
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            cine_objects(&mut sh);
            sh.cine.fly_around(num(&phi), num(&theta), num(&radius), num(&time), read_vector(&from).unwrap_or(Vec3::ZERO), &name);
            Ok(())
        }),
        _ => missing(lua, "Cinematic", key),
    }
}

/// Кватернион из таблицы Lua (`Quaternion`): `x, y, z, w` или `[1]…[4]`.
fn read_quat(v: &Value) -> Quat {
    if let Value::UserData(u) = v { return u.borrow::<math_api::Quaternion>().map(|q| q.0).unwrap_or(Quat::IDENTITY) }
    let Value::Table(t) = v else { return Quat::IDENTITY };
    let get = |k: &str, i: i64, d: f32| t.get::<f32>(k).or_else(|_| t.get::<f32>(i)).unwrap_or(d);
    Quat::from_xyzw(get("x", 1, 0.0), get("y", 2, 0.0), get("z", 3, 0.0), get("w", 4, 1.0))
}

/// Глобальные функции катсцен (`globalscriptfuncs.cpp`, `server.cpp`).
fn install_cinematic(lua: &Lua, g: &Table) -> mlua::Result<()> {
    g.set("GetCinematic", lua.create_function(|lua, _: Variadic<Value>| lua.create_userdata(Handle::Global("Cinematic".into())))?)?;
    // `SetCinematicFadeParams(вход, выход)`: оба — числа (логическое значение — ошибка, флаг не
    // меняется), флаги 1 и 2 текущего ролика.
    g.set(
        "SetCinematicFadeParams",
        lua.create_function(|lua, args: Variadic<Value>| {
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            if args.len() != 2 {
                return Ok(());
            }
            for (i, bit) in [(0, 1), (1, 2)] {
                let (Value::Integer(_) | Value::Number(_)) = &args[i] else { return Ok(()) };
                if num(&args[i]).abs() > 0.000_01 {
                    sh.cine.cur.flags |= bit;
                } else {
                    sh.cine.cur.flags &= !bit;
                }
            }
            Ok(())
        })?,
    )?;
    // `SetCinematicCinemaPanel(видна)`: флаг 4 — ролик без панели (полос и сообщений).
    g.set(
        "SetCinematicCinemaPanel",
        lua.create_function(|lua, v: Value| {
            let visible = match &v {
                Value::Boolean(b) => *b,
                Value::Integer(_) | Value::Number(_) => num(&v) != 0.0,
                Value::Nil => false,
                _ => return Ok(()),
            };
            let s = shared(lua);
            let cur = &mut s.borrow_mut().cine.cur;
            if visible {
                cur.flags &= 0xFB;
            } else {
                cur.flags |= 4;
            }
            Ok(())
        })?,
    )?;
    // `ChangeMode`: 0 или «GS_GAME» — в игру, 1 или «GS_CINEMATIC» — катсцена.
    g.set(
        "ChangeMode",
        lua.create_function(|lua, v: Value| {
            let state = match &v {
                Value::Integer(_) | Value::Number(_) => num(&v) as i32,
                Value::String(s) => match text(&s.as_bytes()).as_str() {
                    "GS_GAME" => 0,
                    "GS_CINEMATIC" => 1,
                    _ => return Ok(()),
                },
                _ => return Ok(()),
            };
            if matches!(state, 0 | 1) {
                let s = shared(lua);
                let mut sh = s.borrow_mut();
                cine_objects(&mut sh);
                sh.cine.change_mode(state == 1);
            }
            Ok(())
        })?,
    )?;
    // `UpdateCinematic(время)` — ход катсцены на это время (`HandleCinematic`).
    g.set(
        "UpdateCinematic",
        lua.create_function(|lua, v: Value| {
            let s = shared(lua);
            cine_handle(&mut s.borrow_mut(), num(&v));
            Ok(())
        })?,
    )?;
    // `EndCinematic()` (`n_EndCinematic`): только снимает признак катсцены на сервере.
    g.set(
        "EndCinematic",
        lua.create_function(|lua, _: Variadic<Value>| {
            shared(lua).borrow_mut().cine.in_cinematic = false;
            Ok(())
        })?,
    )?;
    // Все объекты и так идут в катсцене (`m_flags` объекта с рождения 17, бит 0x10 — «в катсцене»).
    g.set("AddToCinematic", lua.create_function(|_, _: Variadic<Value>| Ok(()))?)?;
    g.set(
        "SetCameraBehindPlayerVehicle",
        lua.create_function(|lua, _: Variadic<Value>| {
            shared(lua).borrow_mut().camera_behind = true;
            Ok(())
        })?,
    )?;
    g.set(
        "SetCameraDirectionToObj",
        lua.create_function(|lua, v: Value| {
            if let Value::Integer(_) | Value::Number(_) = v {
                shared(lua).borrow_mut().camera_to = Some(num(&v) as i32);
            }
            Ok(())
        })?,
    )?;
    // `GetCameraPos()`: место камеры, её поворот (вида) и точка, куда она смотрит.
    g.set(
        "GetCameraPos",
        lua.create_function(|lua, _: Variadic<Value>| {
            let cam = shared(lua).borrow().cine.cam;
            let (forward, _) = crate::cinematic::view_dirs(cam.rot);
            let q: Function = lua.globals().get("Quaternion")?;
            let rot: Value = q.call((cam.rot.x, cam.rot.y, cam.rot.z, cam.rot.w))?;
            Ok((vector(lua, cam.pos)?, rot, vector(lua, cam.pos + forward * 100.0)?))
        })?,
    )?;
    // `RuleConsole("имя значение")`: переменные консоли катсцены; прочие — в сводку.
    g.set(
        "RuleConsole",
        lua.create_function(|lua, cmd: mlua::String| {
            let cmd = text(&cmd.as_bytes());
            let mut parts = cmd.split_whitespace();
            let (Some(name), value) = (parts.next(), parts.next().and_then(|v| v.parse::<f32>().ok())) else { return Ok(()) };
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            match (name.to_ascii_lowercase().as_str(), value) {
                ("cinematic_spring_coeff", Some(v)) => sh.cine.spring = v,
                ("cinematicfadeperiod", Some(v)) => sh.cine.fade_period = v,
                _ => *sh.report.missing.entry(format!("RuleConsole({name})")).or_default() += 1,
            }
            Ok(())
        })?,
    )?;
    Ok(())
}

/// Векторы — таблицы с полями `x, y, z`, как их читают скрипты (`pos.x`).
pub(crate) mod api;
mod gun_api;
mod body_api;
mod vehicle_api;
mod debug_api;
mod profile_api;
mod impulse_api;
mod object_api;
mod diagnostic_api;
pub(crate) mod node_api;
pub(crate) mod submarine_api;
mod property_api;
mod factory;
pub(crate) mod math_api;
pub(crate) use api::is_kind_of;

const PRELUDE: &str = r#"
__TriggerVars = {}
function __iter(t) if type(t) == "table" then return next, t, nil end return t end
"#;

pub struct Script {
    pub lua: Lua,
    root: PathBuf,
    pub shared: Rcs,
    /// Квесты и их состояния (`g_QuestStateManager`): отдельно от `Shared`, потому что их
    /// обработчики исполняют Lua посреди пересчёта.
    pub quests: Rc<crate::quests::QuestStates>,
    /// Триггер, который ждёт ответа окна сообщения (сопрограмма), и триггеры этого шага после него.
    /// Триггер, ждущий ответа окна сообщения: сопрограмма, номер, имя, от чьего лица, остальные триггеры шага.
    waiting: Option<(mlua::Thread, usize, String, Option<i32>, Vec<(usize, String, i32, Option<i32>)>)>,
    /// Покинутые карты этой игры (`SaveVisitedMap` во временную папку, `<карта>.xml` сейва): сцена карты без
    /// игрока, записанная при отъезде, по имени карты. Вернувшись, игрок застаёт её такой (`LoadVisitedMap`).
    saved_maps: HashMap<String, crate::formats::xml::Element>,
    /// Команды спутников, уехавшие с игроком: их ход и ИИ (у оригинала команда переезжает объектом целиком).
    passing_teams: Vec<(i32, Option<TeamState>, Option<Ai>)>,
    /// Сеть, гость: сюжет общий и идёт у хоста (`MULTYPLAYER-TODO.md`, «Сюжет и катсцены») — триггеры карты не
    /// срабатывают. Города, торговля, реплики и квесты бармена — не триггеры карты, они идут.
    pub muted: bool,
    /// Сетевая игра (хост или гость): действуют личные триггеры (`netpersonal`, №282).
    pub net: bool,
}


/// Квестам — Lua для обработчиков и игровое время.
struct LuaEnv<'a>(&'a Lua);

impl crate::quests::Env for LuaEnv<'_> {
    /// `_ExecuteFunctionCode`: имя без знаков ` :.;,(){}[]` — вызов функции, иначе — кусок кода.
    fn exec(&self, code: &str, chunk: &str) {
        let lua = self.0;
        let r = if !code.contains(|c: char| " :.;,(){}[]".contains(c)) {
            match lua.globals().get::<Function>(code) {
                Ok(f) => f.call::<()>(()),
                Err(e) => Err(e),
            }
        } else {
            let bytes = encoding_rs::WINDOWS_1251.encode(code).0.into_owned();
            lua.load(&compat50(&bytes)[..]).set_name(chunk).exec()
        };
        if let Err(e) = r {
            println!("квесты: ошибка в {chunk}: {}", e.to_string().lines().next().unwrap_or(""));
            shared(lua).borrow_mut().report.error(chunk, &e);
        }
    }

    fn game_time(&self) -> i64 {
        shared(self.0).borrow().world.time.ms
    }
}

fn quest_states(lua: &Lua) -> Rc<crate::quests::QuestStates> {
    lua.app_data_ref::<Rc<crate::quests::QuestStates>>().expect("квесты").clone()
}

impl Script {
    /// Журнал с тем, что ему нужно знать об игре (квесты, реестр, карта игрока).
    pub fn with_journal<R>(&self, f: impl FnOnce(&mut crate::journal::Journal, &crate::journal::Ctx) -> R) -> R {
        let mut sh = self.shared.borrow_mut();
        let sh = &mut *sh;
        let level = sh.world.level_name.clone();
        let ctx = crate::journal::Ctx { quests: &self.quests, world: &sh.world, level: &level };
        f(&mut sh.journal, &ctx)
    }

    /// События квестов для журнала: оригинал ставит их в очередь (`EnqueueMessage(66538/66539)`), и
    /// интерфейс разбирает их в начале следующего кадра. `true` — что-то пришло.
    pub fn pump_journal(&self) -> bool {
        let events = std::mem::take(&mut *self.quests.journal.borrow_mut());
        // Смены состояний динамических квестов (`66547`).
        let dynamic = std::mem::take(&mut self.shared.borrow_mut().world.dynamic.changed);
        if events.is_empty() && dynamic.is_empty() {
            return false;
        }
        self.with_journal(|j, ctx| {
            for (id, taken) in events {
                j.on_quest_event(ctx, id, taken);
            }
        });
        let mut sh = self.shared.borrow_mut();
        let sh = &mut *sh;
        let level = sh.world.level_name.clone();
        let ctx = crate::journal::Ctx { quests: &self.quests, world: &sh.world, level: &level };
        for id in dynamic {
            sh.journal.on_dynamic_event(&ctx, id, &mut sh.rand);
        }
        true
    }
}

impl Script {
    /// Lua с загруженными скриптами игры (`core.lua`, затем `server.lua`) и триггерами карты.
    pub fn new(root: &Path, world: World, map_dir: &Path) -> Result<Self> {
        let bindings = world.initial_bindings.clone();
        let lua = Lua::new();
        let shared = Rc::new(RefCell::new(Shared {
            world,
            triggers: Vec::new(),
            report: Report::default(),
            cine: new_cinematic(root, map_dir),
            cine_events: Vec::new(),
            cine_poses: HashMap::new(),
            console: ConsoleIo::default(),
            camera_behind: false,
            camera_to: None,
            camera_angle: None,
            cine_root: root.to_path_buf(),
            matrices: Vec::new(),
            matrix_names: HashMap::new(),
            funcs: Vec::new(),
            ais: HashMap::new(),
            teams: HashMap::new(),
            passmap: None,
            tactics: combat::Tactics::load(root),
            combat: combat::Props::load(&root.join("data/gamedata/globalproperties.xml")),
            roles: HashMap::new(),
            on_paths: Default::default(),
            fighters: HashMap::new(),
            notices: Vec::new(),
            rand: combat::Rand::start(),
            reached: Vec::new(),
            enemy_destroyed: Vec::new(),
            caravan_hits: Vec::new(),
            forced_fire: HashMap::new(),
            weather: Vec::new(),
            net_weather: None,
            music: Vec::new(),
            net_ops: Vec::new(),
            radio_paused: false,
            death_menu: false,
            boss_indicator: -1,
            movers: HashMap::new(),
            terrain: None,
            conditional_closing: Default::default(),
            location_timeouts: Default::default(),
            location_checks: Default::default(),
            booster_escort: false,
            world_steps: 0,
            time_scale: 1.0,
            time_scales: [0.0, 1.0, 2.0],
            bindings,
            bindings_changed: false,
            binding_resets: Vec::new(),
            dump_scene: Vec::new(),
            dump_sound: false,
            graph: node_api::Graph::load(root, map_dir),
            submarines: BTreeMap::new(),
            video: None,
            effects: Vec::new(),
            radar: RadarSettings::default(),
            autosave: None,
            net_save_paths: Vec::new(),
            net_save_busy: false,
            help: HelpState::default(),
            net_shop: Default::default(),
            skin_preview: None,
            net_chest: Default::default(),
            save_allowed: true,
            messages: Vec::new(),
            talk: Talk::default(),
            journal: crate::journal::Journal::new(crate::journal::QuestInfos::load(&root.join(
                crate::game::read_config(root).get("pathtoquestinfo").map(String::as_str).unwrap_or("data/if/diz/QuestInfoGlobal.xml").replace('\\', "/"),
            ))),
            levels: crate::levelinfo::LevelInfos::load(root),
            ask: None,
            acting: None,
            personal_ran: false,
            forward: Vec::new(),
            local_triggers: HashSet::new(),
            local_run: false,
            took: Vec::new(),
            remote_triggers: true,
            passage: None,
        }));
        lua.set_app_data(shared.clone());
        {
            let mut sh = shared.borrow_mut();
            let (size, cell) = (sh.world.level_size, sh.world.pass_cell);
            sh.passmap = crate::squad::PassMap::load(&crate::level::map_file(map_dir, "passmap.raw"), size, cell);
        }
        // Квесты (`Server::Init`): описания из `Quests` в `globalproperties.xml`.
        let quests_path = xml::load(&root.join("data/gamedata/globalproperties.xml"))
            .ok()
            .and_then(|d| find_attr(&d, "Quests"))
            .unwrap_or_else(|| "data/gamedata/Quests.xml".into());
        let quests = Rc::new(crate::quests::QuestStates::new(Rc::new(crate::quests::Quests::load(&root.join(quests_path.replace('\\', "/"))))));
        lua.set_app_data(quests.clone());
        let mut script = Script { lua, root: root.to_path_buf(), shared, quests, waiting: None, saved_maps: HashMap::new(), passing_teams: Vec::new(), muted: false, net: false };
        script.install().map_err(|e| anyhow::anyhow!("{e}"))?;
        script.run_file("data\\scripts\\core.lua");
        // Окна интерфейса заводит менеджер интерфейса (`TruxxUIManager`).
        script.run_file("data\\scripts\\GuiObjects.lua");
        script.run_file("data\\scripts\\server.lua");
        // Состояния квестов карты (`Server::Load`, до сцены и триггеров): обработчики «можно дать»
        // квестов без предшественников исполняются уже здесь.
        let states = xml::load(&crate::level::map_file(map_dir, "QuestStates.xml")).ok();
        script.quests.load(&LuaEnv(&script.lua), states.as_ref());
        {
            let q = &script.quests;
            let n = q.quests.list.len() as i32;
            let given = (0..n).filter(|&i| q.state(i).is_some_and(|s| s.can_be_given)).count();
            let taken = (0..n).filter(|&i| q.state(i).is_some_and(|s| s.taken)).count();
            println!("квесты: {n}, дают {given}, взято {taken}");
        }
        script.load_map_scripts(map_dir);
        Ok(script)
    }

    /// Скрипты карты (`Server::Load`, после сцены): триггеры карты и катсцен (`LoadTriggersFromXML`
    /// дважды), игрок для скриптов (`InitPlayer` из `server.lua` заводит `g_Player`), ИИ команд.
    /// Ход триггеров посещённой карты и сейва ложится потом (`apply_saved_triggers`).
    fn load_map_scripts(&mut self, map_dir: &Path) {
        self.shared.borrow_mut().booster_escort = false;
        for f in ["triggers.xml", "cinematriggers.xml"] {
            self.load_triggers(&crate::level::map_file(map_dir, f));
        }
        if let Ok(init) = self.lua.globals().get::<mlua::Function>("InitPlayer") {
            if let Err(e) = init.call::<()>(()) {
                self.shared.borrow_mut().report.error("InitPlayer", &e);
            }
        }
        // Команды сцены получают ИИ при загрузке (`Team::_InternalPostLoad` → `AIInit`): стоят в
        // «Defend», пока не заметят врага. У посещённой — ИИ, что был.
        let teams: Vec<i32> = {
            let sh = self.shared.borrow();
            sh.world.entities.iter().filter(|e| e.alive && is_team(&e.class) && !sh.ais.contains_key(&e.id)).map(|e| e.id).collect()
        };
        for id in teams {
            attach_ai(&self.lua, id);
        }
    }

    /// Игрок уезжает (`ObjContainer::_PassToMapAfterFading` и `CleanLevel` перед связанной картой):
    /// идущие поручения забыты (`DynamicQuest::PassToAnotherMap`), квесты не с картой назначения
    /// проваливаются (`QuestStateManager::OnPlayerPassToMap`), игрок с машиной и грузом выходит из
    /// мира, а мир карты остаётся среди посещённых. `placed` — что бой ставил в мир по просьбам скриптов.
    pub fn leave_map(&mut self, target: &str) -> Option<crate::world::Passed> {
        crate::dynquests::pass_to_another_map(&mut self.shared.borrow_mut());
        self.quests.on_pass_to_map(&LuaEnv(&self.lua), target);
        self.pump_journal();
        let mut sh = self.shared.borrow_mut();
        let passed = sh.world.take_passed();
        // Команды спутников едут со своим ходом и ИИ; роли боя с карты не переезжают.
        let teams: Vec<i32> = passed.iter().flat_map(|p| &p.entities).filter(|e| is_team(&e.class)).map(|e| e.id).collect();
        self.passing_teams = teams.into_iter().map(|t| (t, sh.teams.remove(&t), sh.ais.remove(&t))).collect();
        let name = sh.world.level_name.clone();
        sh.levels.on_leave_level(&name);
        passed
    }

    /// Сцена покинутой карты (`SaveVisitedMap`): её ждёт возвращение игрока (`take_saved_map`) и сейв.
    pub fn store_visited(&mut self, scene: crate::formats::xml::Element) {
        let name = self.shared.borrow().world.level_name.clone();
        self.saved_maps.insert(name, scene);
    }

    /// Ход и переменные триггеров текущей карты по номеру объекта — для сейва и сцены покидаемой карты
    /// (`Trigger::SaveToXML`): переменные лежат в Lua (`__TriggerVars`). У посещённых карт они уже в их сценах.
    pub fn trigger_states(&self) -> HashMap<i32, crate::save::TriggerState> {
        use crate::save::{TriggerState, Var};
        let sh = self.shared.borrow();
        let vars: Option<Table> = self.lua.globals().get("__TriggerVars").ok();
        let mut out = HashMap::new();
        for t in sh.triggers.iter() {
            let state = match t.state {
                State::Off => "TS_OFF",
                State::Wait => "TS_EVENTWAIT",
                State::Action => "TS_ACTION",
            };
            let mut list = Vec::new();
            if let Some(Ok(table)) = vars.as_ref().map(|v| v.get::<Table>(t.entity)) {
                for (k, v) in table.pairs::<String, Value>().flatten() {
                    let var = match v {
                        Value::Number(n) => Var::Float(n as f32),
                        Value::Integer(n) => Var::Float(n as f32),
                        Value::Boolean(b) => Var::Float(b as i32 as f32),
                        Value::String(s) => Var::Str(text(&s.as_bytes())),
                        Value::Table(t) if t.contains_key("x").unwrap_or(false) => Var::Vector(glam::Vec3::new(t.get("x").unwrap_or(0.0), t.get("y").unwrap_or(0.0), t.get("z").unwrap_or(0.0))),
                        Value::Table(t) => Var::IdList(t.sequence_values::<i32>().flatten().collect()),
                        Value::UserData(u) => {
                            if let Ok(v) = u.borrow::<math_api::Vector>() { Var::Vector(v.0) }
                            else if let Ok(q) = u.borrow::<math_api::Quaternion>() { Var::Quaternion(q.0) }
                            else { continue }
                        }
                        _ => continue,
                    };
                    list.push((k, var));
                }
                list.sort_by(|a, b| a.0.cmp(&b.0));
            }
            out.insert(t.entity, TriggerState { id: Some(t.entity), state: state.into(), count: t.count, vars: list, obj_ids: t.obj_ids.clone() });
        }
        out
    }

    /// Ход и переменные триггеров из сцены сейва (`World::saved_triggers`) — триггерам карты.
    pub fn apply_saved_triggers(&self) {
        use crate::save::Var;
        let saved = std::mem::take(&mut self.shared.borrow_mut().world.saved_triggers);
        if saved.is_empty() {
            return;
        }
        let vars: Option<Table> = self.lua.globals().get("__TriggerVars").ok();
        let mut sh = self.shared.borrow_mut();
        for t in sh.triggers.iter_mut() {
            let Some(st) = saved.get(&t.name) else { continue };
            t.state = match st.state.as_str() {
                "TS_OFF" => State::Off,
                "TS_ACTION" => State::Action,
                _ => State::Wait,
            };
            t.count = st.count;
            t.obj_ids = st.obj_ids.clone();
            if let (Some(vars), false) = (vars.as_ref(), st.vars.is_empty()) {
                let Ok(table) = self.lua.create_table() else { continue };
                for (k, v) in &st.vars {
                    let _ = match v {
                        Var::Float(f) => table.set(k.as_str(), *f as f64),
                        Var::Str(s) => table.set(k.as_str(), s.as_str()),
                        Var::Vector(p) => self.lua.globals().get::<Function>("CVector").and_then(|c| c.call::<Value>((p.x, p.y, p.z))).and_then(|v| table.set(k.as_str(), v)),
                        Var::Quaternion(q) => self.lua.globals().get::<Function>("Quaternion").and_then(|c| c.call::<Value>((q.x,q.y,q.z,q.w))).and_then(|v| table.set(k.as_str(), v)),
                        Var::IdList(values) => self.lua.create_sequence_from(values.clone()).and_then(|v| table.set(k.as_str(), v)),
                    };
                }
                let _ = vars.set(t.entity, table);
            }
        }
        // В старом сейве триггер прибытия выключен из-за ошибки Lua, а проверка дистанции ещё идёт.
        if sh.booster_escort
            && sh.world.find("STRCK_vehicle_0").is_some()
            && sh.triggers.iter().any(|t| t.name == "SettlerSupplytruckLength" && t.state == State::Wait)
        {
            if let Some(arrival) = sh.triggers.iter_mut().find(|t| t.name == "SinPlace" && t.state == State::Off) {
                activate(arrival, 0.0, 0);
            }
        }
    }

    /// Сейв (`LoadSavedGame` после загрузки карты): состояния квестов, ход и переменные триггеров,
    /// интерфейс (карты, видимость, журнал, радар), игровое время, отношения. Посещённые карты сейва
    /// ждут, когда игрок на них вернётся (`saved_maps`).
    /// Начало карты для энциклопедии (`IE_CUST_START_LEVEL` → `OnStartLevel`, раз за игру) и машина игрока
    /// (`SM_PLAYER_VEHICLE_CHANGED` при загрузке: `AddVehicle` — машина, части, группировка).
    pub fn enc_start(&self) {
        let mut sh = self.shared.borrow_mut();
        let sh = &mut *sh;
        let cat = sh.world.items.clone();
        sh.journal.enc.init_once(&cat);
        if let Some(v) = sh.world.player_vehicle() {
            let proto = sh.world.get(v).map(|e| e.prototype.clone()).unwrap_or_default();
            let belong = sh.world.get(v).map_or(-1, |e| e.belong);
            let parts: Vec<(String, String)> = sh.world.parts_of(v).into_iter().filter_map(|(s, o)| Some((s, sh.world.get(o)?.prototype.clone()))).collect();
            sh.journal.enc_add_vehicle(&cat, &proto, &parts, belong);
        }
        sh.journal.version += 1;
    }

    pub fn apply_save(&mut self, l: &crate::save::Loaded) {
        self.shared.borrow_mut().world.stats = l.stats.clone();
        // `MainGameInterfaceWnd::GameDataLoad`: вернуть плашку выбранного скриптом босса.
        self.shared.borrow_mut().boss_indicator = l.gui.as_ref().and_then(|g| g.child("MainGameInterface"))
            .and_then(|m| m.attr("bossId")).and_then(|id| id.parse().ok()).unwrap_or(-1);
        // Условные выезды городов (`TownDlg::GameDataLoad`): список заново из `<TownDlg>`. Скрипт ставит их один раз
        // (`tr_Start0` на r1m3), и без этого после загрузки Пешт выпускал без вопроса о мосте.
        {
            let mut sh = self.shared.borrow_mut();
            sh.conditional_closing.clear();
            for c in l.gui.iter().filter_map(|g| g.child("TownDlg")).flat_map(|t| t.children_named("ConditionalClosingInfo")) {
                let (town, level) = (c.attr("TownName").unwrap_or("").to_string(), c.attr("LevelName").unwrap_or("").to_string());
                if !sh.conditional_closing.iter().any(|(t, lv)| *t == town && *lv == level) {
                    sh.conditional_closing.push((town, level));
                }
            }
        }
        // Команды: путь и строй (`Team::LoadRuntimeValues`, `Formation`).
        let teams = std::mem::take(&mut self.shared.borrow_mut().world.saved_teams);
        for (id, n) in teams {
            let mut sh = self.shared.borrow_mut();
            let path: Option<Vec<glam::Vec2>> = n.child("Path").and_then(|p| p.attr("PathPoints")).map(|t| {
                t.split(';').filter_map(|xy| {
                    let (x, z) = xy.split_once(',')?;
                    Some(glam::Vec2::new(x.trim().parse().ok()?, z.trim().parse().ok()?))
                }).collect()
            });
            let state = sh.team_state(id);
            if let Some(f) = n.child("Formation") {
                let v = |k: &str| f.attr_floats(k).filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2]));
                if let Some(p) = v("Pos") {
                    state.formation.pos = p;
                }
                if let Some(d) = v("Direction") {
                    state.formation.dir = d;
                }
                state.formation.set_path(path.clone());
                if let Some(np) = f.attr("NumPathPoint").and_then(|v| v.trim().parse::<i32>().ok()) {
                    state.formation.point = np;
                }
            } else if let Some(p) = path {
                state.formation.set_path(Some(p));
            }
        }
        // ИИ объектов: заводится по матрице прототипа и получает записанное состояние.
        let saved = std::mem::take(&mut self.shared.borrow_mut().world.saved_ais);
        let mut ids: Vec<i32> = saved.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            attach_ai(&self.lua, id);
            if let Some(ai) = self.shared.borrow_mut().ais.get_mut(&id) {
                ai.load_xml(&saved[&id]);
            }
        }
        if let Some(q) = &l.quests {
            let mut doc = q.clone();
            doc.name = "quests".into();
            self.quests.load(&LuaEnv(&self.lua), Some(&doc));
        }
        self.apply_saved_triggers();
        {
            let mut sh = self.shared.borrow_mut();
            let sh = &mut *sh;
            (sh.world.time.ms, sh.world.time.ms0) = l.time;
            if let Some(rel) = l.scene.child("relationship").filter(|r| r.attr("FormatType").is_some_and(|f| f.trim() == "1")) {
                sh.world.relations.borrow_mut().load_format1(rel);
            }
            if let Some(g) = &l.gui {
                // Группы оружия (`WeaponGroupManager::LoadFromXml`).
                if let Some(wg) = g.child("WeaponGroupManager") {
                    sh.world.weapon_groups = crate::weapongroups::WeaponGroups::load_xml(wg);
                }
                // Гость сети: свои личные отклонения отношений поверх таблицы хоста (#115).
                if let Some(nr) = g.child("NetRelations") {
                    sh.world.net_relations = crate::world::parse_net_relations(nr);
                    sh.world.overlay_net_relations();
                }
                if let Some(li) = g.child("LevelInfoManager") {
                    sh.levels.load_save(li);
                }
                sh.levels.load_saved_list(Some(g));
                sh.journal.load_save(g);
                if let Some(r) = g.child("Radar") {
                    let flag = |a: &str| r.attr(a).map(|v| matches!(v.trim(), "1" | "true"));
                    let rs = &mut sh.radar;
                    rs.nav_points = flag("NavPointsAllowed").unwrap_or(rs.nav_points);
                    rs.vehicles = flag("VehiclesAllowed").unwrap_or(rs.vehicles);
                    rs.turrets = flag("TurretsAllowed").unwrap_or(rs.turrets);
                    rs.distances = flag("DistancesAllowed").unwrap_or(rs.distances);
                    rs.scan_radius = r.attr_f32("ScanRadius").or(rs.scan_radius);
                }
            }
            // Описания идущих поручений: оригинал заводит их по первой просьбе (`GetQuestInfoForDynamicQuest` — метка
            // опрашивает каждый кадр), а у нас — по событию «пошло», которого после загрузки нет: журнал терял
            // поручение, метка — цель (#86).
            let sh = &mut *sh;
            let going: Vec<i32> = sh.world.dynamic.quests.values().filter(|q| q.status == crate::dynquests::Status::Processing).map(|q| q.id).collect();
            for id in going {
                if let Some(q) = sh.world.dynamic.quests.get(&id) {
                    sh.journal.dynamic_info(q, &sh.world, &mut sh.rand);
                    // Старый сейв мог застать караван после неудачного поиска пути. Команда уже
                    // опустела, а поручение ещё активно. Повторяем отправление при загрузке.
                    if q.kind == crate::dynquests::Type::Convoy
                        && !sh.teams.get(&q.caravan).is_some_and(|t| t.formation.path.is_some())
                        && !sh.team_members(q.caravan).is_empty()
                    {
                        if let (Some(dest), Some(ai)) = (sh.world.get(q.location), sh.ais.get_mut(&q.caravan)) {
                            let target = Param::Vec(dest.pos);
                            let searching = ai.command_processed && ai.commands.get(ai.cur_command)
                                .is_some_and(|c| c.num == 1 && c.params.first() == Some(&target));
                            if ai.commands.is_empty() || searching {
                                ai.put_command(1, vec![target]);
                            }
                        }
                    }
                }
            }
        }
        self.saved_maps = l.visited.iter().cloned().collect();
        self.restore_isl_version();
        self.pump_journal();
    }

    /// ISL держит версию кампании в переменных `GlobalVar` и копирует её на новую карту через `GAME_VERSION`.
    /// После загрузки Lua создаётся заново. Если старая сборка успела потерять значение текущей карты,
    /// версия кампании остаётся в сохранённой сцене Края, где её записал первый `GlobalVar`.
    fn restore_isl_version(&self) {
        let globals = self.lua.globals();
        if globals.get::<mlua::String>("ISL_VERSION").is_err() {
            return;
        }
        let Some(id) = self.shared.borrow().world.find("GlobalVar") else { return };
        let Ok(vars) = globals.get::<Table>("__TriggerVars") else { return };
        let Ok(table) = vars.get::<Table>(id).or_else(|_| self.lua.create_table()) else { return };
        let version = table.get::<String>("ISLVersion").ok().filter(|v| !v.is_empty()).or_else(|| {
            let start = self.saved_maps.get("r1m1")?;
            let trigger = start.children_named("Object").find(|n| n.attr("Name") == Some("GlobalVar"))?;
            crate::save::trigger_state(trigger).vars.into_iter().find_map(|(name, value)| {
                match value {
                    crate::save::Var::Str(version) if name == "ISLVersion" && !version.is_empty() => Some(version),
                    _ => None,
                }
            })
        });
        if let Some(version) = version {
            if table.set("ISLVersion", version.as_str()).is_ok() && vars.set(id, table).is_ok() {
                let _ = globals.set("GAME_VERSION", version);
            }
        }
    }

    /// Сцена посещённой карты, если игрок на ней был (её `LoadVisitedMap` читает вместо сцены карты).
    pub fn take_saved_map(&mut self, map: &str) -> Option<crate::formats::xml::Element> {
        self.saved_maps.remove(map)
    }

    /// Сцены посещённых карт (для сейва) по имени карты.
    pub fn visited_scenes(&self) -> Vec<(&str, &crate::formats::xml::Element)> {
        let mut v: Vec<(&str, &crate::formats::xml::Element)> = self.saved_maps.iter().map(|(k, v)| (k.as_str(), v)).collect();
        v.sort_by(|a, b| a.0.cmp(b.0));
        v
    }

    /// Сколько номеров объектов уже выдано (`m_lastId`): мир новой карты начнёт свои с него.
    pub fn next_id(&self) -> usize {
        let sh = self.shared.borrow();
        self.saved_maps.values().map(crate::save::last_id_of).chain([sh.world.entities.len()]).max().unwrap_or(0)
    }

    /// Новая карта в том же запуске (`LoadMap` с `isContinuousMap`): реестр и всё, что живёт с картой
    /// (триггеры, катсцена, ИИ, бой, карта проходимости), — новые, а Lua, состояния квестов (их
    /// `LoadFromXmlFile` грузит один раз), журнал, отношения и случайности остаются. Посещённая карта
    /// приходит реестром из своей сцены (`again`), ход её триггеров — из неё же (`apply_saved_triggers`).
    pub fn enter_map(&mut self, world: World, again: bool, map_dir: &Path) {
        {
            let mut sh = self.shared.borrow_mut();
            let sh = &mut *sh;
            // Что у оригинала живёт всю игру, а не с картой: статистика, группы оружия (`WeaponGroupManager` интерфейса) и
            // имена целей поручений «уничтожить» (`DynamicQuestDestroy::m_namesForTargets` — статический). Раньше группы
            // оружия сбрасывались каждым переездом.
            let stats = std::mem::take(&mut sh.world.stats);
            let groups = std::mem::take(&mut sh.world.weapon_groups);
            let names = std::mem::take(&mut sh.world.dynamic.names);
            sh.world = world;
            sh.submarines.clear();
            sh.graph.change_map(&sh.cine_root, map_dir);
            sh.world.stats = stats;
            sh.world.weapon_groups = groups;
            if sh.world.dynamic.names.is_empty() {
                sh.world.dynamic.names = names;
            }
            sh.save_allowed = true;
            sh.triggers.clear();
            sh.ais.clear();
            sh.teams.clear();
            sh.roles.clear();
            sh.fighters.clear();
            for (t, state, ai) in std::mem::take(&mut self.passing_teams) {
                if let Some(s) = state {
                    sh.teams.insert(t, s);
                }
                if let Some(a) = ai {
                    sh.ais.insert(t, a);
                }
            }
            // `GE_GAME_START` получает каждая загрузка карты.
            sh.world.started = false;
            sh.cine = new_cinematic(&self.root, map_dir);
            sh.cine_events.clear();
            (sh.camera_behind, sh.camera_to) = (false, None);
            sh.notices.clear();
            sh.reached.clear();
            sh.enemy_destroyed.clear();
            sh.caravan_hits.clear();
            sh.forced_fire.clear();
            sh.weather.clear();
            sh.messages.clear();
            sh.talk = Talk::default();
            (sh.ask, sh.passage) = (None, None);
            let (size, cell) = (sh.world.level_size, sh.world.pass_cell);
            sh.passmap = crate::squad::PassMap::load(&crate::level::map_file(map_dir, "passmap.raw"), size, cell);
        }
        self.waiting = None;
        self.load_map_scripts(map_dir);
        let sh = self.shared.borrow();
        println!("карта {}: триггеров {}, объектов {}{}", sh.world.level_name, sh.triggers.len(), sh.world.entities.iter().filter(|e| e.alive).count(), if again { " (посещённая)" } else { "" });
    }

    /// Функции движка, которыми пользуются скрипты.
    fn install(&self) -> mlua::Result<()> {
        let lua = &self.lua;
        lua.load(PRELUDE).set_name("пролог").exec()?;
        let g = lua.globals();
        math_api::install(lua, &g)?;
        g.set("IMPULSES", lua.create_userdata(Handle::Global("IMPULSES".into()))?)?;
        // `n_GetComputerName` (globalscriptfuncs.cpp): Win32 ANSI-имя, число аргументов не проверяется.
        g.set("GetComputerName", lua.create_function(|lua, _: Variadic<Value>| {
            #[cfg(windows)]
            let name = {
                let mut buffer = [0u8; 1024];
                let mut size = buffer.len() as u32;
                unsafe { windows_sys::Win32::System::WindowsProgramming::GetComputerNameA(buffer.as_mut_ptr(), &mut size); }
                buffer[..buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len())].to_vec()
            };
            #[cfg(not(windows))]
            let name = std::env::var("HOSTNAME").unwrap_or_default().into_bytes();
            lua.create_string(name)
        })?)?;
        // `math.random` / `math.randomseed` (`lmathlib.c` Lua 5.0) на общем `rand()` движка, как в оригинале: CRT один
        // на игру и засеян временем (`srand(time)`), поэтому `random(9)` главного меню каждый запуск разный. Свой
        // `rand()` Lua 5.1 из `mlua` никто не засевает — он повторял бы одно и то же. `compat.lua` берёт
        // `random = math.random` уже отсюда.
        let math: Table = g.get("math")?;
        math.set(
            "random",
            lua.create_function(|lua, args: Variadic<Value>| {
                let r = (shared(lua).borrow_mut().rand.next() % 32767) as f64 / 32767.0;
                let int = |i: usize| -> mlua::Result<f64> {
                    match args.get(i) {
                        Some(Value::Integer(n)) => Ok(*n as f64),
                        Some(Value::Number(n)) => Ok(n.trunc()),
                        Some(Value::String(s)) => s.to_str()?.trim().parse::<f64>().map(f64::trunc).map_err(|_| mlua::Error::runtime(format!("bad argument #{} to 'random' (number expected)", i + 1))),
                        _ => Err(mlua::Error::runtime(format!("bad argument #{} to 'random' (number expected)", i + 1))),
                    }
                };
                match args.len() {
                    0 => Ok(r),
                    1 => {
                        let m = int(0)?;
                        if m < 1.0 {
                            return Err(mlua::Error::runtime("bad argument #1 to 'random' (interval is empty)"));
                        }
                        Ok((r * m).floor() + 1.0)
                    }
                    2 => {
                        let (l, u) = (int(0)?, int(1)?);
                        if l > u {
                            return Err(mlua::Error::runtime("bad argument #2 to 'random' (interval is empty)"));
                        }
                        Ok((r * (u - l + 1.0)).floor() + l)
                    }
                    _ => Err(mlua::Error::runtime("wrong number of arguments")),
                }
            })?,
        )?;
        math.set(
            "randomseed",
            lua.create_function(|lua, seed: f64| {
                shared(lua).borrow_mut().rand = crate::combat::Rand::new(seed as i64 as u32);
                Ok(())
            })?,
        )?;
        let root = self.root.clone();
        g.set(
            "EXECUTE_SCRIPT",
            lua.create_function(move |lua, path: mlua::String| {
                run_file(lua, &root, &text(&path.as_bytes()));
                Ok(())
            })?,
        )?;
        // Вывод скриптов (`println`, `print`, `LOG` в оригинале идут в консоль и лог).
        for name in ["println", "print", "LOG", "_ALERT"] {
            // `println` — и в консоль (`g_Console:PrintF`), остальные — только в лог.
            let to_console = name == "println";
            g.set(
                name,
                lua.create_function(move |lua, args: Variadic<Value>| {
                    let parts: Vec<String> = args
                        .iter()
                        .map(|v| match v {
                            Value::String(s) => text(&s.as_bytes()),
                            other => other.to_string().unwrap_or_else(|_| format!("{other:?}")),
                        })
                        .collect();
                    println!("lua: {}", parts.join("\t"));
                    if to_console {
                        shared(lua).borrow_mut().console.out.push(format!("{}\n", parts.join("\t")));
                    }
                    Ok(())
                })?,
            )?;
        }
        g.set(
            "GET_GLOBAL_OBJECT",
            lua.create_function(|lua, name: mlua::String| {
                let name = text(&name.as_bytes());
                if name == "g_Player" {
                    let player = shared(lua).borrow().world.player;
                    return object(lua, player);
                }
                if name == "g_CurrentNpc" {
                    let npc = shared(lua).borrow().talk.npc;
                    return object(lua, npc);
                }
                lua.create_userdata(Handle::Global(name)).map(Value::UserData)
            })?,
        )?;
        // Просьба окна сообщения (см. `MsgManager:ShowMsgBox`): `nil` — окно ждёт ответа, число — ответ сразу.
        g.set(
            "__AskMsgBox",
            lua.create_function(|lua, (id, pause, waits): (Value, Value, bool)| {
                let id = match &id {
                    Value::String(s) => text(&s.as_bytes()).trim().parse::<i32>().unwrap_or(-1),
                    other => num(other) as i32,
                };
                let sh = shared(lua);
                let mut sh = sh.borrow_mut();
                let Some(msg) = sh.cine.panel.msgs.get(&id).cloned() else {
                    println!("MsgManager::ShowMsgBox error - MsgInfo for msg with id {id} not found");
                    return Ok(Some(-1));
                };
                if !waits {
                    *sh.report.missing.entry("ShowMsgBox вне триггера".into()).or_default() += 1;
                    return Ok(Some(3));
                }
                // Пауза, если не сказано `false` (`SpawnMessageBox` и `false` превращает в паузу).
                let pause = !matches!(pause, Value::Boolean(false));
                println!("окно сообщения {id}: {}", msg.text);
                // От лица другого игрока: спросить его, мир хоста не останавливать.
                let remote = sh.acting;
                sh.ask = Some(Ask { id, text: msg.text, buttons: msg.buttons, pause: pause && remote.is_none(), remote });
                Ok(None)
            })?,
        )?;
        // Переезд на другую карту (`n_PassToMap` → `ObjContainer::PassToMap`): карта, локация на ней,
        // курс (-1 — от парной локации выезда), без затемнения. Машина игрока неуязвима, пока экран
        // темнеет (`fadingTimeBeforeNextMap`); дальше переезд доводит бой (`Drive::passage_frame`).
        g.set(
            "PassToMap",
            lua.create_function(|lua, args: Variadic<Value>| {
                let (Some(Value::String(map)), Some(Value::String(loc))) = (args.first(), args.get(1)) else { return Ok(()) };
                let angle = match args.get(2) {
                    Some(Value::Integer(i)) => *i as i32,
                    Some(Value::Number(f)) => *f as i32,
                    _ => -1,
                };
                let immediate = match args.get(3) {
                    Some(Value::Boolean(b)) => *b,
                    Some(Value::Integer(i)) => *i != 0,
                    Some(Value::Number(f)) => *f as i32 != 0,
                    _ => false,
                };
                let (map, location) = (text(&map.as_bytes()), text(&loc.as_bytes()));
                println!("Passing to map '{map}', location '{location}', angle = {angle}, immediate = {}", immediate as i32);
                // Переезд, уже начатый, затирается (как в оригинале).
                let sh = shared(lua);
                let initiator = sh.borrow().acting;
                sh.borrow_mut().passage = Some(Passage { map, location, angle, immediate, fading: 0.0, initiator });
                Ok(())
            })?,
        )?;
        // Сейвы (`SavesManager:AutoSave`, `AutoSave()` из `dialoghelpers.lua`): просьба движку — запишет он.
        let saves = lua.create_table()?;
        saves.set(
            "AutoSave",
            lua.create_function(|lua, (_, name): (Value, Option<mlua::String>)| {
                shared(lua).borrow_mut().autosave = Some(name.map(|n| text(&n.as_bytes())).unwrap_or_default());
                Ok(1)
            })?,
        )?;
        g.set("SavesManager", saves)?;
        // Всплывающие сообщения (`GetFadingMsgParams`): первый параметр — текст или `id` строки,
        // остальные — параметры; дробное число усекается до целого, логическое — «true»/«false».
        for (name, important, by_id) in [
            ("AddFadingMsgFormatted", false, false),
            ("AddFadingMsgByStrIdFormatted", false, true),
            ("AddImportantFadingMsgFormatted", true, false),
            ("AddImportantFadingMsgByStrIdFormatted", true, true),
        ] {
            g.set(
                name,
                lua.create_function(move |lua, args: Variadic<Value>| {
                    let Some(Value::String(first)) = args.first() else { return Ok(()) };
                    let params: Vec<MsgParam> = args
                        .iter()
                        .skip(1)
                        .filter_map(|a| match a {
                            Value::Integer(i) => Some(MsgParam::Num(*i as i64)),
                            Value::Number(f) => Some(MsgParam::Num(*f as i64)),
                            Value::Boolean(b) => Some(MsgParam::Str(if *b { "true" } else { "false" }.into())),
                            Value::String(s) => Some(MsgParam::Str(text(&s.as_bytes()))),
                            _ => None,
                        })
                        .collect();
                    let text = text(&first.as_bytes());
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    // Хост сетевой игры: сообщение сюжета видят и гости (`drive/netops.rs`).
                    if sh.net_shop.on && sh.net_shop.host {
                        let params = params.iter().filter_map(|p| match p {
                            MsgParam::Num(n) => Some((true, n.to_string())),
                            MsgParam::Str(s) => Some((false, s.clone())),
                            _ => None,
                        });
                        sh.net_ops.push(crate::net::Op::Fading { important, by_id, text: text.clone(), params: params.collect() });
                    }
                    sh.messages.push(Message { important, by_id, text, params });
                    Ok(())
                })?,
            )?;
        }
        // `SetCoordinateForQuest(квест, точка[, карта])`: цель квеста на карте (без карты — на
        // текущей) становится точкой.
        g.set(
            "SetCoordinateForQuest",
            lua.create_function(|lua, (quest, pos, level): (mlua::String, Value, Option<mlua::String>)| {
                let Some(pos) = read_vector(&pos) else { return Ok(()) };
                let s = shared(lua);
                let mut sh = s.borrow_mut();
                let level = level.map(|l| text(&l.as_bytes())).unwrap_or_else(|| sh.world.level_name.clone());
                sh.journal.infos.set_coordinate(&text(&quest.as_bytes()), &level, pos);
                Ok(())
            })?,
        )?;
        // Погода (`UpdateWeather`, `SetWeather`): её держит `Drive`, сюда приходят просьбы.
        g.set(
            "UpdateWeather",
            lua.create_function(|lua, _: Variadic<Value>| {
                shared(lua).borrow_mut().weather.push(None);
                Ok(())
            })?,
        )?;
        g.set(
            "SetWeather",
            lua.create_function(|lua, id: Value| {
                let n = match id {
                    Value::Integer(i) => i as i64,
                    Value::Number(f) => f as i64,
                    _ => -1,
                };
                if n >= 0 {
                    shared(lua).borrow_mut().weather.push(Some(n as usize));
                }
                Ok(())
            })?,
        )?;
        install_cinematic(lua, &g)?;
        debug_api::install(lua, &g)?;
        profile_api::install(lua, &g)?;
        object_api::install(lua, &g)?;
        diagnostic_api::install(lua, &g)?;
        node_api::install(lua, &g)?;
        // Музыка: своя музыка скрипта и возврат к музыке карты — окну (`music::Music`).
        g.set(
            "PlayCustomMusic",
            lua.create_function(|lua, name: Value| {
                if let Value::String(n) = name {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    let name = n.to_string_lossy().to_string();
                    if sh.net_shop.on && sh.net_shop.host {
                        sh.net_ops.push(crate::net::Op::Music(Some(name.clone())));
                    }
                    sh.music.push(Some(name));
                }
                Ok(())
            })?,
        )?;
        // Эффект в мире (`n_CreateEffectTTLed`: живёт TTL мс; `n_CreateEffectInsertedInRemove`: уходит, отыграв).
        for (name, ttl) in [("CreateEffectTTLed", true), ("CreateEffectInsertedInRemove", false)] {
            g.set(
                name,
                lua.create_function(move |lua, (model, pos, _rot, last): (Value, Value, Value, Value)| {
                    let (Value::String(m), Some(p)) = (model, read_vector(&pos)) else { return Ok(()) };
                    let life = match last {
                        Value::Integer(i) if ttl => Some(i as f32 / 1000.0),
                        Value::Number(f) if ttl => Some(f as f32 / 1000.0),
                        _ => None,
                    };
                    shared(lua).borrow_mut().effects.push((m.to_string_lossy().to_string(), p, life));
                    Ok(())
                })?,
            )?;
        }
        g.set(
            "PlayVideo",
            lua.create_function(|lua, file: Value| {
                if let Value::String(f) = file {
                    shared(lua).borrow_mut().video = Some(f.to_string_lossy().to_string());
                }
                Ok(())
            })?,
        )?;
        for (name, pause) in [("PauseRadio", true), ("ResumeRadio", false)] {
            g.set(name, lua.create_function(move |lua, _: Variadic<Value>| {
                shared(lua).borrow_mut().radio_paused = pause;
                Ok(())
            })?)?;
        }
        g.set("StopPlayingCustomMusic", lua.create_function(|lua, _: Variadic<Value>| {
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            if sh.net_shop.on && sh.net_shop.host {
                sh.net_ops.push(crate::net::Op::Music(None));
            }
            sh.music.push(None);
            Ok(())
        })?)?;
        g.set("ShowDeathMenu", lua.create_function(|lua, _: Variadic<Value>| {
            shared(lua).borrow_mut().death_menu = true;
            Ok(())
        })?)?;
        // `ShowHostileVehicles(показать)`: банды зон и команды машин, враждебных игроку, замирают и прячутся
        // (`Team::SetTeamFrozen` → `Vehicle::ShowVehicle`) или возвращаются.
        g.set("ShowHostileVehicles", lua.create_function(|lua, show: Value| {
            if !matches!(show, Value::Boolean(_) | Value::Integer(_) | Value::Number(_)) {
                return Ok(());
            }
            let frozen = !truthy(&show);
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let w = &mut sh.world;
            let player = w.player.and_then(|p| w.get(p)).map_or(-1, |p| p.belong);
            let mut teams = Vec::new();
            for e in w.entities.iter().filter(|e| e.alive) {
                if e.class == "InfectionTeam" {
                    teams.push(e.id);
                } else if matches!(e.kind, Kind::Vehicle(_)) && w.relations.borrow().tolerance(e.belong, player) <= crate::game::ENEMY {
                    if let Some(t) = e.parent.filter(|&p| w.get(p).is_some_and(|t| is_team(&t.class))) {
                        teams.push(t);
                    }
                }
            }
            for t in teams {
                if frozen { w.frozen_teams.insert(t) } else { w.frozen_teams.remove(&t) };
            }
            Ok(())
        })?)?;
        g.set("SetGameSpeed", lua.create_function(|lua, speed: f32| {
            shared(lua).borrow_mut().time_scale = speed;
            Ok(())
        })?)?;
        g.set("GetGameSpeed", lua.create_function(|lua, _: Variadic<Value>| Ok(shared(lua).borrow().time_scale))?)?;
        for (index, get, set) in [
            (0, "GetMinTimescale", "SetMinTimescale"),
            (1, "GetNormalTimescale", "SetNormalTimescale"),
            (2, "GetMaxTimescale", "SetMaxTimescale"),
        ] {
            g.set(get, lua.create_function(move |lua, _: Variadic<Value>| Ok(shared(lua).borrow().time_scales[index]))?)?;
            g.set(set, lua.create_function(move |lua, args: Variadic<Value>| {
                if args.len() == 1 && matches!(args[0], Value::Integer(_) | Value::Number(_)) {
                    shared(lua).borrow_mut().time_scales[index] = num(&args[0]);
                }
                Ok(())
            })?)?;
        }
        // Эти нативы пусты и в поставленной игре (globalscriptfuncs.cpp); результатов Lua нет.
        for name in ["StartRendering", "IsPlayingCampaign", "ResetFogOfWar", "SetSpellBookCheated", "SetCameraZoom",
            "SetBelongColor", "MinimapAddMark", "MinimapDelMark", "VTunePause", "VTuneResume"] {
            g.set(name, lua.create_function(|_, _: Variadic<Value>| Ok(()))?)?;
        }
        // Application::setZoom пуст, getZoom всегда возвращает 1 (m3dapp.cpp, RVA 0x5AA900/0x5AA910).
        g.set("GetCameraZoom", lua.create_function(|_, _: Variadic<Value>| Ok(1.0))?)?;
        g.set("SetCameraAngle", lua.create_function(|lua, args: Variadic<Value>| {
            if args.len() == 1 && matches!(args[0], Value::Integer(_) | Value::Number(_)) {
                shared(lua).borrow_mut().camera_angle = Some(num(&args[0]));
            }
            Ok(())
        })?)?;
        // `SetCameraPos(место, рыск, тангаж, крен)`: оригинал только проверяет аргументы.
        g.set("SetCameraPos", lua.create_function(|_, _: Variadic<Value>| Ok(()))?)?;
        // `Assert(выражение)`: ложь или число не больше 0.0001 — `SYS_ERROR("exprValue")`.
        g.set("Assert", lua.create_function(|lua, v: Value| {
            let failed = match &v {
                Value::Nil => true,
                Value::Boolean(b) => !b,
                Value::Integer(i) => (*i as f64) <= 0.000_1,
                Value::Number(n) => *n <= 0.000_1,
                _ => false,
            };
            if failed {
                shared(lua).borrow_mut().report.error("Assert", &mlua::Error::runtime("exprValue"));
            }
            Ok(())
        })?)?;
        Ok(())
    }

    /// Дать объекту ИИ по матрице его прототипа (`DecisionMatrix`).
    pub fn attach_ai(&self, id: i32) {
        attach_ai(&self.lua, id);
    }

    /// Ход катсцены перед шагом мира (`HandleCinematic(dt)` в `FrameMove` до `Client::Update`).
    pub fn cinematic(&self, dt: f32) {
        cine_handle(&mut self.shared.borrow_mut(), dt);
    }

    /// После шага мира: ход без времени, снова взгляд на цель (`HandleCinematic(0)`,
    /// `UpdateCameraRotation`), кадр панели катсцены (её `OnPaint`, часы — `dt`).
    pub fn cinematic_after(&self, dt: f32) {
        let mut sh = self.shared.borrow_mut();
        let sh = &mut *sh;
        cine_handle(sh, 0.0);
        if sh.cine.state != crate::cinematic::State::NotInited {
            sh.cine.update_camera_rotation();
        }
        sh.cine.panel_frame(dt);
    }

    /// Машина игрока погибла (`Vehicle::_SetDeadStatus`): `callScriptFunc("PlayerDead", GetPosition())` — `server.lua`
    /// ставит над остовом пустышку и облетает её катсценой (`FlyAround`).
    pub fn player_dead(&self, at: Vec3) {
        let r = self.lua.globals().get::<Function>("PlayerDead").and_then(|f| {
            let pos = self.lua.globals().get::<Function>("CVector")?.call::<Value>((at.x, at.y, at.z))?;
            f.call::<()>(pos)
        });
        if let Err(e) = r {
            self.shared.borrow_mut().report.error("PlayerDead", &e);
        }
    }

    /// Выполнить строку Lua (текст в UTF-8 переводится в cp1251, как у файлов игры).
    pub fn exec(&self, code: &str) {
        let bytes = encoding_rs::WINDOWS_1251.encode(code).0.into_owned();
        if let Err(e) = self.lua.load(&compat50(&bytes)[..]).set_name("--lua").exec() {
            self.shared.borrow_mut().report.error("--lua", &e);
        }
    }

    pub fn run_file(&self, path: &str) {
        run_file(&self.lua, &self.root, path);
    }

    /// Строка консоли (`executeScriptCommand`: источник `console_string`): ошибка — текстом.
    pub fn exec_console(&self, code: &str) -> Result<(), String> {
        let bytes = encoding_rs::WINDOWS_1251.encode(code).0.into_owned();
        self.lua.load(&compat50(&bytes)[..]).set_name("console_string").exec().map_err(|e| e.to_string())
    }

    /// Файл Lua из консоли (`/conScript`): ошибка — текстом.
    pub fn exec_console_file(&self, path: &str) -> Result<(), String> {
        let full = self.root.join(path.replace('\\', "/"));
        let bytes = std::fs::read(&full).map_err(|e| format!("{}: {e}", full.display()))?;
        self.lua.load(&compat50(&bytes)[..]).set_name(path).exec().map_err(|e| e.to_string())
    }

    /// Имя Lua для дополнения в консоли (`_GET_MOST_APPROPRIATE_GLOBAL_NAME` из `globalfunctions.lua`).
    pub fn complete_global(&self, partial: &str) -> Option<String> {
        let f: Function = self.lua.globals().get("_GET_MOST_APPROPRIATE_GLOBAL_NAME").ok()?;
        let name = encoding_rs::WINDOWS_1251.encode(partial).0.into_owned();
        let out: mlua::String = f.call(self.lua.create_string(&name).ok()?).ok()?;
        Some(text(&out.as_bytes()))
    }

    /// Скрипт реплики с человеком `npc` (`RepliesManager::ExecuteScript`): `g_CurrentNpc` на время
    /// скрипта; ошибка — в сводку. `false` — скрипт не выполнился.
    pub fn reply_script(&self, code: &str, npc: i32) -> bool {
        if code.is_empty() {
            return true;
        }
        self.shared.borrow_mut().talk.npc = Some(npc);
        let bytes = encoding_rs::WINDOWS_1251.encode(code).0.into_owned();
        let r = self.lua.load(&compat50(&bytes)[..]).set_name("ConversationWnd").exec();
        let mut sh = self.shared.borrow_mut();
        sh.talk.npc = None;
        match r {
            Ok(()) => true,
            Err(e) => {
                println!("реплика: ошибка скрипта: {}", e.to_string().lines().next().unwrap_or(""));
                sh.report.error("ConversationWnd", &e);
                false
            }
        }
    }

    /// Условие реплики (`GetFirstFitReply`): выражение оборачивается в
    /// `if (…) then RepliesManager:SetConditionValue(1) else … (0) end` (`FixScriptCondition`); до
    /// скрипта итог — 1, поэтому условие с ошибкой проходит, как в оригинале.
    pub fn reply_condition(&self, cond: &str, npc: i32) -> bool {
        self.shared.borrow_mut().talk.cond = 1;
        if !cond.is_empty() {
            let code = format!("if ({cond}) then RepliesManager:SetConditionValue( 1 ) else RepliesManager:SetConditionValue( 0 ) end");
            if !self.reply_script(&code, npc) {
                println!("реплика: не выполнилось условие");
            }
        }
        self.shared.borrow().talk.cond != 0
    }

    /// Триггеры из файла карты (`triggers.xml`, `cinematriggers.xml`): каждый скрипт становится
    /// функцией `trigger<Имя>`, сам триггер — объектом сцены с этим именем.
    fn load_triggers(&mut self, file: &Path) {
        let Ok(doc) = xml::load(file) else { return };
        let level = self.shared.borrow().world.level_name.to_ascii_lowercase();
        for t in doc.children_named("trigger") {
            let Some(name) = t.attr("Name") else { continue };
            let mut trigger = Trigger {
                name: name.to_string(),
                entity: -1,
                state: if t.attr("active").map(str::trim) == Some("0") { State::Off } else { State::Wait },
                period: None,
                due: 0.0,
                events: Vec::new(),
                has_script: false,
                fly_path: String::new(),
                msg_id: -1,
                call_obj: String::new(),
                call_event: "GE_UNKNOWN".into(),
                call_obj_id: -1,
                count: 0,
                obj_ids: Vec::new(),
                since: 0,
                acting: None,
                inherit: None,
                swaps_player: t.child("script").is_some_and(|s| swaps_player(&s.text)),
            };
            for e in t.children_named("event") {
                let id = e.attr("eventid").unwrap_or("").trim().to_string();
                if id == "GE_START_CINEMATIC_FLY" {
                    trigger.fly_path = e.attr("flypath").unwrap_or("").to_string();
                }
                if id == "GE_START_CINEMATIC_MSG" {
                    trigger.msg_id = e.attr("msgid").and_then(|v| v.trim().parse().ok()).unwrap_or(-1);
                }
                if id == "GE_TIME_PERIOD" {
                    trigger.period = Some(e.attr_f32("timeout").unwrap_or(0.0));
                } else {
                    trigger.events.push((id, e.attr("ObjName").unwrap_or("").to_string()));
                }
            }
            if let Some(script) = t.child("script") {
                let body = match level.as_str() {
                    "r1m1" => booster_companion_spawn(name, &script.text),
                    "r1m2" => booster_construction_script(name, &script.text),
                    _ => None,
                };
                if name == "SinPlace" && body.is_some() {
                    self.shared.borrow_mut().booster_escort = true;
                }
                let (body, _, _) = encoding_rs::WINDOWS_1251.encode(body.as_deref().unwrap_or(&script.text));
                let mut code = format!("function trigger{name}( trigger )\n").into_bytes();
                code.extend_from_slice(&body);
                code.extend_from_slice(b"\nend");
                match self.lua.load(&compat50(&code)[..]).set_name(format!("trigger {name}")).exec() {
                    Ok(()) => trigger.has_script = true,
                    Err(e) => self.shared.borrow_mut().report.error(&format!("триггер {name}"), &e),
                }
            }
            // Триггер без скрипта не включается (`ActivateIfNeeded`).
            if !trigger.has_script {
                trigger.state = State::Off;
            }
            trigger.due = trigger.period.unwrap_or(0.0) as f64;
            let mut sh = self.shared.borrow_mut();
            let index = sh.triggers.len();
            // Триггер из сейва встаёт на свой номер.
            if let Some(id) = sh.world.saved_triggers.get(name).and_then(|t| t.id) {
                sh.world.want(id);
            }
            trigger.entity = sh.world.add(Entity {
                id: 0,
                name: name.to_string(),
                prototype: "trigger".into(),
                class: "Trigger".into(),
                belong: -1,
                pos: Vec3::ZERO,
                rot: Quat::IDENTITY,
                radius: 0.0,
                parent: None,
                children: Vec::new(),
                kind: Kind::Trigger(index),
                alive: true,
                health: None,
                money: 0,
                size: Vec3::ZERO,
                model: None,
                scale: 1.0,
                destination: None,
                moving: false,
                holder: None,
                slot: None,
                skin: 0,
            });
            sh.triggers.push(trigger);
        }
    }

    /// Шаг скриптов: время, события, срабатывание триггеров (`Trigger::OnEvent`, `Update`).
    /// `deaths` — имена объектов, погибших на этом шаге.
    pub fn update(&mut self, dt: f32, deaths: &[String], inside: &mut HashSet<(i32, i32)>) {
        // Окно сообщения триггера держит игру (`DoModal` с паузой), пока игрок не ответит.
        if self.waiting.is_some() {
            return;
        }
        if dt > 0.0 {
            self.shared.borrow_mut().world_steps += 1;
        }
        // Сроки взятых квестов (`QuestStateManager::Update` из `ObjContainer::Update`).
        self.quests.update(&LuaEnv(&self.lua));
        // Пешеходы (`PhysicUnit::Update`): ход по путям, место на земле, анимации, конец пути; погибший лежит
        // минуту (`RagDoll::SetDeadTimer`) и пропадает.
        {
            let mut sh = self.shared.borrow_mut();
            let sh = &mut *sh;
            let player = sh.world.player_vehicle().and_then(|v| sh.world.get(v)).filter(|e| e.alive).map(|e| e.pos);
            let dist = sh.combat.walk_dist;
            let ids: Vec<i32> = sh.world.walkers.keys().copied().collect();
            for id in ids {
                let Some((pos, rot)) = sh.world.get(id).map(|e| (e.pos, e.rot)) else { continue };
                let rand = &mut sh.rand;
                let mut rand01 = || rand.unit();
                let Some(w) = sh.world.walkers.get_mut(&id) else { continue };
                if let Some(t) = w.dead.as_mut() {
                    *t -= dt;
                    if *t <= 0.0 {
                        sh.world.walkers.remove(&id);
                        sh.world.commands.push(Command::Kill(id));
                    }
                    continue;
                }
                let step = w.update(dt, pos, rot * Vec3::Z, player, dist, &mut rand01);
                if let Some(mut p) = step.pos {
                    p.y = sh.terrain.as_ref().map_or(p.y, |t| t.height(p.x, p.z));
                    sh.world.commands.push(Command::SetPosition(id, p));
                    if let Some(e) = sh.world.get_mut(id) {
                        e.pos = p;
                    }
                }
                if let Some(d) = step.dir {
                    let r = Quat::from_rotation_y(d.x.atan2(d.z));
                    sh.world.commands.push(Command::SetRotation(id, r));
                    if let Some(e) = sh.world.get_mut(id) {
                        e.rot = r;
                    }
                }
                if let Some(a) = step.action {
                    sh.world.commands.push(Command::NodeAction(id, a, true));
                }
                if step.reached {
                    sh.world.raise("GE_TARGET_REACHED", id);
                }
            }
        }
        // Движки по путям камеры (`CinematicMover::Update`): место и поворот объекта на этот миг, путь кончился —
        // движок убирается.
        {
            let mut sh = self.shared.borrow_mut();
            let sh = &mut *sh;
            let mut done = Vec::new();
            for (&mover, (obj, path, time)) in sh.movers.iter_mut() {
                if !sh.world.get(*obj).is_some_and(|e| e.alive) || !sh.world.get(mover).is_some_and(|e| e.alive) {
                    done.push(mover);
                    continue;
                }
                if let Some((pos, rot, _)) = path.camera_for_time(*time, 1.0) {
                    sh.world.commands.push(Command::SetPosition(*obj, pos));
                    sh.world.commands.push(Command::SetRotation(*obj, rot));
                    if let Some(e) = sh.world.get_mut(*obj) {
                        (e.pos, e.rot) = (pos, rot);
                    }
                }
                *time += dt;
                if *time >= path.full_time {
                    done.push(mover);
                }
            }
            for m in done {
                sh.movers.remove(&m);
                sh.world.remove(m);
            }
        }
        let mut due = Vec::new();
        {
            let mut sh = self.shared.borrow_mut();
            let first = !sh.world.started;
            sh.world.started = true;
            // Сведения о картах: начало карты (`OnStartLevel`, по событию «карта началась»), и каждый
            // кадр — клетка видимости под машиной игрока (`UpdateVisibilityMaps`).
            {
                let sh = &mut *sh;
                let level = sh.world.level_name.clone();
                if first {
                    let dir = self.root.join("data/maps").join(&level);
                    sh.levels.on_start_level(&sh.world, &dir);
                }
                let player = sh.world.player_vehicle().and_then(|v| sh.world.get(v)).map(|e| e.pos);
                sh.levels.update_grid(&level, player);
            }
            sh.world.clock += dt as f64;
            let clock = sh.world.clock;
            // События катсцены (`PostPlayerEvent`) — триггерам и бою.
            let cine = std::mem::take(&mut sh.cine.events);
            for e in cine.iter().filter(|e| !matches!(e, crate::cinematic::Event::In)) {
                println!("t={:.1} с: катсцена: {e:?}", clock);
            }
            sh.cine_events = cine.clone();
            // Игровое время идёт в `GameTimeMult` раз быстрее, кроме катсцен (`m_InCinematic`) и
            // паузы (`ObjContainer::Update`).
            let level = sh.world.level_name.clone();
            sh.world.stats.add_time(crate::stats::REAL_TIME, &level, (dt as f64 * 1000.0) as i64);
            if !sh.cine.in_cinematic && !sh.world.time_paused {
                let mult = sh.combat.game_time_mult;
                sh.world.stats.add_time(crate::stats::GAME_TIME, &level, (mult as f64 * dt as f64 * 1000.0) as i64);
                sh.world.time.advance(mult * dt);
            }
            let events: Vec<(String, i32, u64)> = std::mem::take(&mut sh.world.events);
            // Динамические квесты (`Town::Update`, `DynamicQuest*::Update` и их события).
            let plain: Vec<(String, i32)> = events.iter().map(|(e, id, _)| (e.clone(), *id)).collect();
            submarine_api::update(&mut sh, dt, &plain);
            crate::dynquests::update(&mut sh, dt, deaths, &plain);
            let raised: Vec<(String, String, u64)> = events.into_iter().map(|(ev, id, seq)| (ev, sh.world.get(id).map(|e| e.name.clone()).unwrap_or_default(), seq)).collect();
            // Кто где: машины в локациях (`GE_OBJECT_ENTERS_LOCATION` и соседние события).
            // Локации видят машины и платформу-босса (`m_targetClasses`: `Vehicle`, `Boss02`).
            let remote_off = !sh.remote_triggers;
            // Машина скрипта (`CreateVehicleEx`) для локаций есть сразу, ещё до сборки боем (`Kind::Vehicle(None)` до `sync`):
            // окно делает за кадр несколько шагов и `sync` после них, и иначе первые кадры локаций (`m_numFramesPassed <= 2`)
            // проходили без неё — облёт главного меню начинался через 0,3–0,7 с (№149). Машины на прилавке (`holder`) — не в мире.
            let movers: Vec<(i32, Vec3, i32, f32)> = sh.world.entities.iter().filter(|e| e.alive && ((matches!(e.kind, Kind::Vehicle(_)) && e.holder.is_none() && !matches!(e.class.as_str(), "Boss03" | "Boss04" | "Boss04Station" | "Boss04Drone")) || e.class == "Boss02")).filter(|e| !(remote_off && sh.world.remote.contains(&e.id))).map(|e| (e.id, e.pos, e.belong, sh.world.intersection_radii.get(&e.prototype.to_ascii_lowercase()).copied().unwrap_or(0.0))).collect();
            let mut location_events: HashMap<i32, Vec<(&'static str, i32)>> = HashMap::new();
            // Неактивная локация (`Active`, свойство 53) никого не проверяет (`Location::Update`): ни событий, ни переезда.
            let mut locations: HashSet<i32> = sh.triggers.iter().flat_map(|t| t.events.iter()).filter(|(e, _)| e.contains("LOCATION")).filter_map(|(_, o)| sh.world.find(o)).filter(|l| !sh.world.inactive.contains(l)).collect();
            // Локации перехода с включённым проездом (`LOCATION_PASSAGE`, `m_bPassageActive`) переносят игрока сами.
            let passages: Vec<i32> = sh.world.passages.keys().copied().filter(|id| !sh.world.inactive.contains(id) && !sh.world.passage_off.contains(id) && sh.world.get(*id).is_some_and(|e| e.alive)).collect();
            locations.extend(passages.iter().copied());
            // Локации с людьми (`Location::m_npcs` — дети-люди): въезд машины игрока зовёт их к разговору.
            let npc_locations: HashSet<i32> = sh.world.npcs.keys().filter_map(|&n| sh.world.get(n).filter(|e| e.alive).and_then(|e| e.parent)).filter(|&l| sh.world.get(l).is_some_and(|e| e.alive && e.kind == Kind::Location)).collect();
            locations.extend(npc_locations.iter().copied());
            // `Location::Update` работает только при идущем времени (`elapsedTime >= 0.001`): под панелью города (пауза)
            // локации молчат. Иначе машина, стоящая в городе без пути въезда у ворот (Пешт), каждый шаг будила
            // `GE_OBJECT_IN_LOCATION`, и `tr_PeshtTrue` перетирал выбор «переехать через мост».
            if dt < 0.001 {
                locations.clear();
            }
            let player_vehicle = sh.world.player_vehicle();
            let mut talk_location = None;
            let mut pass_to: Option<String> = None;
            let mut locations: Vec<i32> = locations.into_iter().collect();
            locations.sort_unstable();
            for &loc in &locations {
                let is_passage = sh.world.passages.contains_key(&loc);
                let (center, radius, belong, name) = sh.world.get(loc).map(|e| (e.pos, e.radius, e.belong, e.name.clone())).unwrap_or_default();
                // `TimeOutFinished`/`SetTimeOut(m_lookingTimeOut)`: «объект в локации» — раз в `LookingTimeOut` (1 с по
                // умолчанию), для всех, кто внутри, а не каждый шаг.
                let looking = sh.world.src.get(&loc).and_then(|n| n.attr_f32("LookingTimeOut")).unwrap_or(1.0);
                let timeout = sh.location_timeouts.entry(loc).or_insert(0.0);
                let report_inside = if *timeout > 0.0 {
                    *timeout -= dt;
                    false
                } else {
                    *timeout = looking;
                    true
                };
                // `Location::Update`: въезд и выезд — не каждый шаг, а раз в 0,3–0,7 с (`m_timeForNextCheck`, `rand()`) и в
                // первые два кадра. Проверка каждый шаг ловила въезд на самой кромке: скрипт выезда останавливал там
                // машину, и откат на сантиметры давал «выехал — въехал» и второе «Покинуть локацию?» на затемнении (#79).
                let (next, frames) = sh.location_checks.entry(loc).or_insert((0.0, 0));
                *frames += 1;
                *next = (*next - dt).max(0.0);
                let check = *next == 0.0 || *frames <= 2;
                if check {
                    let r = sh.rand.unit();
                    sh.location_checks.get_mut(&loc).unwrap().0 = r * 0.399_999_98 + 0.300_000_01;
                }
                // `Location::_MustCheckObject`: локация с группировкой замечает только машины, чья
                // группировка ей «своя»; у локаций войск (`_enter`, `_defend`, `_attack`, `_deploy`,
                // `_caravan` в имени — `_InternalPostLoad`) годится любое отношение. Иначе выезд с
                // карты (`ToR1M2`, группировка игрока) срабатывал бы на караван и ставил игрока к выезду.
                let troops = ["_enter", "_defend", "_attack", "_deploy", "_caravan"].iter().any(|k| name.contains(k));
                let supply_destination = sh.booster_escort && name == "STRCKcoord";
                let supply_truck = supply_destination.then(|| sh.world.find("STRCK_vehicle_0")).flatten();
                let relations = sh.world.relations.clone();
                let checks = |who, b| {
                    if supply_destination {
                        supply_truck == Some(who)
                    } else {
                        belong == -1 || troops || relations.borrow().tolerance(b, belong) == crate::game::OWN
                    }
                };
                for &(who, at, mover_belong, intersection_radius) in &movers {
                    if !checks(who, mover_belong) {
                        continue;
                    }
                    // Прицеп в составе машины не является участником переезда между картами.
                    if is_passage && sh.world.trailers.values().any(|&trailer| trailer == who) {
                        inside.remove(&(loc, who));
                        continue;
                    }
                    // `Location::_CheckIncomingOutgoingObjects`: пересечение двух сфер через
                    // `IntersectionManager`, а не попадание центра машины в локацию (фальстарт r4m1).
                    let was_in = inside.contains(&(loc, who));
                    let now_in = if check { at.distance(center) <= radius + intersection_radius } else { was_in };
                    let list = location_events.entry(loc).or_default();
                    if now_in && !was_in {
                        list.push(("GE_OBJECT_ENTERS_LOCATION", who));
                        inside.insert((loc, who));
                        if Some(who) == player_vehicle && sh.passage.is_none() && passages.contains(&loc) {
                            pass_to = sh.world.passages.get(&loc).cloned();
                        }
                        if Some(who) == player_vehicle && npc_locations.contains(&loc) && !sh.world.inactive.contains(&loc) {
                            talk_location = Some(loc);
                        }
                    } else if !now_in && was_in {
                        list.push(("GE_OBJECT_LEAVES_LOCATION", who));
                        inside.remove(&(loc, who));
                    }
                    if now_in && report_inside {
                        list.push(("GE_OBJECT_IN_LOCATION", who));
                    }
                }
            }
            if talk_location.is_some() {
                sh.talk.location = talk_location;
            }
            // `Location::Update`: въезд машины игрока в проезд — статистика карты с нуля
            // (`ZeroStatisticsForLevel`) и переезд (`PassToMap(карта, локация, -1, false)`).
            if let Some(address) = pass_to {
                let words: Vec<&str> = address.split(|c: char| "(), ;\t".contains(c)).filter(|t| !t.is_empty()).collect();
                if let [map, location] = words[..] {
                    let level = sh.world.level_name.clone();
                    sh.world.stats.zero_level(&level);
                    println!("Passing to map '{map}', location '{location}', angle = -1, immediate = 0");
                    sh.passage = Some(Passage { map: map.to_string(), location: location.to_string(), angle: -1, immediate: false, fading: 0.0, initiator: None });
                }
            }
            let sh = &mut *sh;
            let personal = self.personal_rules(&sh.world.level_name);
            let passing = sh.passage.as_ref().is_some_and(|p| !p.immediate);
            let net_passing = !sh.world.remote.is_empty() && passing;
            for t in sh.triggers.iter_mut() {
                if t.state != State::Wait {
                    continue;
                }
                let mut fire: Option<String> = None;
                let mut acting = None;
                if t.period.is_some() && clock >= t.due {
                    t.due = clock + t.period.unwrap_or(0.0) as f64;
                    fire = Some(t.name.clone());
                    t.call_event = "GE_TIME_PERIOD".into();
                    t.call_obj_id = t.entity;
                }
                for (event, obj) in &t.events {
                    let hit = match event.as_str() {
                        "GE_GAME_START" => first,
                        "GE_START_CINEMATIC_FLY" => cine.iter().any(|c| matches!(c, crate::cinematic::Event::StartFly(p) if *p == t.fly_path)),
                        "GE_START_CINEMATIC_MSG" => cine.iter().any(|c| matches!(c, crate::cinematic::Event::StartMsg(m) if *m == t.msg_id)),
                        e if e.contains("CINEMATIC") => cine.iter().any(|c| c.name() == e),
                        "GE_OBJECT_DIE" | "GE_OBJECT_DIE_SENSE" => {
                            let hit = deaths.iter().any(|d| d.eq_ignore_ascii_case(obj));
                            if let Some(id) = sh.world.find_present(obj).filter(|_| hit) {
                                if !t.obj_ids.contains(&id) {
                                    t.obj_ids.push(id);
                                }
                            }
                            hit
                        },
                        // Бессмертная машина без здоровья — каждый шаг (бой); смертная его не шлёт, она гибнет.
                        // Сеть: переезд уже идёт (сбор у выезда) — второй выезд не спрашивает: хост, подъехав к
                        // начавшему переезд гостю, иначе получал своё «Выехать?», и окно останавливало мир.
                        e if e.contains("LOCATION") && net_passing => false,
                        e if e.contains("LOCATION") && passing && sh.world.find(obj).is_some_and(|loc| sh.world.passages.contains_key(&loc)) => false,
                        e if e.contains("LOCATION") => {
                            let mut hit = false;
                            if let Some(list) = sh.world.find(obj).and_then(|loc| location_events.get(&loc)) {
                                for &(_, who) in list.iter().filter(|(k, _)| *k == e) {
                                    // `Trigger::_OnObjectChangesLocation`: все вызвавшие событие
                                    // машины, без повторов, даже если действие уже назначено.
                                    if !t.obj_ids.contains(&who) { t.obj_ids.push(who); }
                                    hit = true;
                                }
                            }
                            hit
                        },
                        // Прочее — события, поднятые объектами (`CauseEvent`): цель достигнута, без здоровья,
                        // выезд из города по условию.
                        _ => raised.iter().any(|(ev, name, seq)| ev == event && name.eq_ignore_ascii_case(obj) && *seq >= t.since),
                    };
                    if hit && fire.is_none() {
                        fire = Some(obj.clone());
                        t.call_event = event.clone();
                        t.call_obj_id = sh.world.find_present(obj).unwrap_or(-1);
                        // Событие локации от машины другого игрока сети (а своей там нет) — скрипт от его лица.
                        if event.contains("LOCATION") {
                            let whos: Vec<i32> = sh.world.find(obj).and_then(|loc| location_events.get(&loc)).map(|l| l.iter().filter(|(k, _)| k == event).map(|(_, w)| *w).collect()).unwrap_or_default();
                            if !whos.iter().any(|w| Some(*w) == player_vehicle) {
                                acting = whos.into_iter().find(|w| sh.world.remote.contains(w));
                            }
                        }
                    }
                }
                // Личный триггер сети (№282) — только от своей машины: чужая в локации его не будит.
                if fire.is_some() && acting.is_some() && personal.is_some_and(|p| p.triggers.contains(&t.name)) {
                    t.obj_ids.retain(|w| !sh.world.remote.contains(w));
                    continue;
                }
                if let Some(by) = fire {
                    t.state = State::Action;
                    t.call_obj = by;
                    t.acting = acting.or(t.inherit);
                }
            }
            for (i, t) in sh.triggers.iter_mut().enumerate() {
                if t.state == State::Action && t.has_script {
                    t.state = State::Wait;
                    due.push((i, t.name.clone(), t.entity, t.acting.take()));
                }
            }
        }
        // Команды караванов поручений получают ИИ (`CreateNewObject` команды → `AIInit`).
        let teams = std::mem::take(&mut self.shared.borrow_mut().world.dynamic.new_teams);
        for t in teams {
            attach_ai(&self.lua, t);
        }
        // Группы оружия по машине игрока (`ValidateWeaponGroups` при смене машины, `OnVehiclePartChanged`).
        {
            let mut sh = self.shared.borrow_mut();
            let w = &mut sh.world;
            let guns = w.player_gun_slots();
            let catalog = w.items.clone();
            if w.player_vehicle().is_some() {
                w.weapon_groups.validate(&catalog, &guns);
            }
        }
        // Встреченное за шаг — в энциклопедию (`EncyclopaediaWnd::GameDataUpdate`).
        {
            let mut sh = self.shared.borrow_mut();
            let sh = &mut *sh;
            let (protos, clans, objs) = (std::mem::take(&mut sh.world.met_protos), std::mem::take(&mut sh.world.met_clans), std::mem::take(&mut sh.world.met_objs));
            if !protos.is_empty() || !clans.is_empty() || !objs.is_empty() {
                let cat = sh.world.items.clone();
                for p in protos {
                    sh.journal.enc_add(&cat, &p);
                }
                // `AddObj`: машина — `AddVehicle` (части из реестра), прочее — `AddPrototype`.
                for o in objs {
                    let Some(e) = sh.world.get(o) else { continue };
                    let (proto, belong, vehicle) = (e.prototype.clone(), e.belong, matches!(e.kind, Kind::Vehicle(_)));
                    if vehicle {
                        let parts: Vec<(String, String)> = sh.world.parts_of(o).into_iter().filter_map(|(s, p)| Some((s, sh.world.get(p)?.prototype.clone()))).collect();
                        sh.journal.enc_add_vehicle(&cat, &proto, &parts, belong);
                    } else {
                        sh.journal.enc_add(&cat, &proto);
                    }
                }
                for c in clans {
                    sh.journal.enc_add_clan(&cat, c);
                }
            }
        }
        // ИИ объектов: шаг двухуровневого автомата каждого (`AI::AIUpdate`).
        {
            let mut sh = self.shared.borrow_mut();
            let sh = &mut *sh;
            combat::take_notices(sh);
            // По номерам объектов: порядок — часть повторяемости прогона (ИИ тянет `rand()`).
            let mut ids: Vec<i32> = sh.ais.keys().copied().collect();
            ids.sort_unstable();
            for id in ids {
                // `Team::_TeamUpdate`: бой пересматривается в тот же шаг, ИИ шагает раз в 0,3 с.
                if sh.teams.get(&id).is_some_and(|t| t.need_adjust) {
                    let matrices = std::mem::take(&mut sh.matrices);
                    if let Some(a) = sh.ais.get(&id).cloned() {
                        combat::adjust_behaviour(sh, &matrices, id, &a);
                    }
                    sh.matrices = matrices;
                    sh.team_state(id).need_adjust = false;
                }
                if let Some(team) = sh.teams.get_mut(&id) {
                    team.timer -= dt;
                    if team.timer > 0.0 {
                        continue;
                    }
                    team.timer = TEAM_TIMEOUT;
                }
                let Some(mut a) = sh.ais.remove(&id) else { continue };
                let matrices = std::mem::take(&mut sh.matrices);
                a.update(&matrices, &mut WorldActions { sh, id, matrices: &matrices });
                sh.matrices = matrices;
                // Ушли от целей — команда сама велит себе ехать к ним.
                if sh.teams.get(&id).is_some_and(|t| t.must_move) {
                    sh.team_state(id).must_move = false;
                    a.ins_command(1, vec![Param::Vec(combat::targets_center(sh, id))]);
                }
                sh.ais.insert(id, a);
            }
            // Строй идёт по пути каждый шаг (`Formation::Update`).
            let teams: Vec<i32> = sh.teams.keys().copied().collect();
            for id in teams {
                let vehicles: Vec<(Vec3, f32)> = sh.team_vehicles(id).iter().filter_map(|&v| sh.world.get(v)).map(|e| (e.pos, sh.world.speed_now.get(&e.id).map_or(TEAM_SPEED, |s| s.1))).collect();
                if let Some(team) = sh.teams.get_mut(&id) {
                    team.formation.update(dt, &vehicles);
                }
            }
        }
        if !self.muted {
            let due = self.forward_to_guests(due);
            self.run_triggers(due);
            return;
        }
        // Гость сети: свои — только личные триггеры (№282) и местные (присланные хостом, №346).
        let level = self.shared.borrow().world.level_name.clone();
        let personal = self.personal_rules(&level);
        let local = self.shared.borrow().local_triggers.clone();
        self.run_triggers(due.into_iter().filter(|d| personal.is_some_and(|p| p.triggers.contains(&d.1)) || local.contains(&(level.clone(), d.1.clone()))).collect());
    }

    /// Хост сети: триггер, пересаживающий игрока, от лица гостя не выполняется здесь, а уходит гостю (решение пользователя
    /// 23.11.2026, №346, #123: «Взять уцелевший грузовик» мода nekto пересаживал хоста). Триггер по времени у хоста
    /// гаснет — иначе уходил бы каждый период.
    fn forward_to_guests(&self, due: Vec<(usize, String, i32, Option<i32>)>) -> Vec<(usize, String, i32, Option<i32>)> {
        if !self.net {
            return due;
        }
        let mut sh = self.shared.borrow_mut();
        let mut keep = Vec::with_capacity(due.len());
        for d in due {
            let (i, acting) = (d.0, d.3);
            match acting.filter(|_| sh.triggers.get(i).is_some_and(|t| t.swaps_player)) {
                Some(vehicle) => {
                    if sh.triggers[i].period.is_some() {
                        sh.triggers[i].state = State::Off;
                    }
                    println!("сеть: триггер {} — гостю (машина {vehicle})", d.1);
                    sh.forward.push((vehicle, d.1));
                }
                None => keep.push(d),
            }
        }
        keep
    }

    /// Гость сети: выполнить у себя триггер, присланный хостом (`net::Op::RunTrigger`, №346); он и что он включит — местные.
    pub fn run_forwarded(&mut self, name: &str) {
        let (level, found) = {
            let sh = self.shared.borrow();
            (sh.world.level_name.clone(), sh.triggers.iter().position(|t| t.name == name && t.has_script).map(|i| (i, sh.triggers[i].entity)))
        };
        let Some((i, entity)) = found else { return };
        println!("сеть: хост прислал триггер {name}");
        self.shared.borrow_mut().local_triggers.insert((level, name.to_string()));
        let before = self.shared.borrow().world.player_vehicle();
        self.run_triggers(vec![(i, name.to_string(), entity, None)]);
        // Прежняя машина — оставленная: видна гостю (мод даёт минуту забрать из неё груз), её части остаются объектами.
        let mut sh = self.shared.borrow_mut();
        if let Some(old) = before.filter(|&o| sh.world.player_vehicle() != Some(o)) {
            sh.world.left_vehicles.insert(old);
        }
    }

    /// Гость: идёт ли местный триггер (`local_run` и `__LocalRun` для `SetVar`).
    fn set_local_run(&self, name: &str) {
        let on = self.muted && {
            let sh = self.shared.borrow();
            sh.local_triggers.contains(&(sh.world.level_name.clone(), name.to_string()))
        };
        self.shared.borrow_mut().local_run = on;
        let _ = self.lua.globals().set("__LocalRun", on);
    }

    /// Личные триггеры и переменные карты `level` в сетевой игре (`netpersonal`, №282); вне сети — нет.
    pub fn personal_rules(&self, level: &str) -> Option<&'static crate::netpersonal::Rules> {
        if !self.net {
            return None;
        }
        crate::netpersonal::get(&self.root).map(level)
    }

    /// Гость сети: ход личных триггеров и значения личных переменных — до наложения итога хоста, чтобы вернуть их после.
    pub fn personal_keep(&self) -> PersonalKept {
        let level = self.shared.borrow().world.level_name.clone();
        if !self.net {
            return PersonalKept::default();
        }
        let p = self.personal_rules(&level);
        let sh = self.shared.borrow();
        // Местные триггеры гостя (№346) — как личные: и ход, и переменные, которые они писали (`__LocalVars`); и на
        // карте, где личного списка нет.
        let local = |name: &str| sh.local_triggers.contains(&(level.clone(), name.to_string()));
        let triggers = sh.triggers.iter().filter(|t| p.is_some_and(|p| p.triggers.contains(&t.name)) || local(&t.name)).map(|t| (t.name.clone(), t.state, t.count, t.inherit)).collect();
        let mut names: Vec<String> = p.map(|p| p.vars.iter().cloned().collect()).unwrap_or_default();
        if let Ok(lv) = self.lua.globals().get::<Table>("__LocalVars") {
            names.extend(lv.pairs::<String, Value>().filter_map(|kv| kv.ok().map(|(k, _)| k)));
        }
        let mut vars = Vec::new();
        if let Ok(all) = self.lua.globals().get::<Table>("__TriggerVars") {
            for t in sh.triggers.iter() {
                let Ok(table) = all.get::<Table>(t.entity) else { continue };
                for name in &names {
                    if let Ok(v) = table.get::<Value>(name.as_str()) {
                        if !v.is_nil() {
                            vars.push((t.entity, name.clone(), v));
                        }
                    }
                }
            }
        }
        PersonalKept { triggers, vars }
    }

    fn cine_running(&self) -> bool {
        self.shared.borrow().cine.mode == crate::cinematic::Mode::Cinematic
    }

    /// Выполнился личный триггер (`netpersonal`, №282): `personal_ran`, а начатая им катсцена — своя
    /// (`Cinematic::personal`).
    fn mark_personal_cine(&self, trigger: &str, was_cine: bool) {
        let level = self.shared.borrow().world.level_name.clone();
        if !self.personal_rules(&level).is_some_and(|p| p.triggers.contains(trigger)) {
            return;
        }
        let started = !was_cine && self.cine_running();
        let mut sh = self.shared.borrow_mut();
        sh.personal_ran = true;
        if started {
            sh.cine.personal = true;
        }
    }

    /// Вернуть личное, снятое `personal_keep`, после итога хоста.
    pub fn personal_restore(&self, kept: PersonalKept) {
        {
            let mut sh = self.shared.borrow_mut();
            for (name, state, count, inherit) in kept.triggers {
                if let Some(t) = sh.triggers.iter_mut().find(|t| t.name == name) {
                    (t.state, t.count, t.inherit) = (state, count, inherit);
                }
            }
        }
        let Ok(all) = self.lua.globals().get::<Table>("__TriggerVars") else { return };
        for (entity, name, v) in kept.vars {
            let table = match all.get::<Table>(entity) {
                Ok(t) => t,
                Err(_) => match self.lua.create_table() {
                    Ok(t) => {
                        let _ = all.set(entity, t.clone());
                        t
                    }
                    Err(_) => continue,
                },
            };
            let _ = table.set(name.as_str(), v);
        }
    }

    /// Вызвать функции сработавших триггеров по порядку. Каждая идёт сопрограммой: уступила (ждёт
    /// окна сообщения) — остальные ждут вместе с ней (`Script::answer`).
    fn run_triggers(&mut self, mut due: Vec<(usize, String, i32, Option<i32>)>) {
        due.reverse();
        while let Some((i, name, entity, acting)) = due.pop() {
            *self.shared.borrow_mut().report.fired.entry(name.clone()).or_default() += 1;
            if std::env::var_os("EXM_DEBUG_TRIGGERS").is_some() {
                println!("триггер {name} (время {:.2} с)", self.shared.borrow().world.clock);
            }
            self.shared.borrow_mut().acting = acting;
            self.set_local_run(&name);
            let was_cine = self.cine_running();
            let result = self.lua.globals().get::<Function>(format!("trigger{name}")).and_then(|f| {
                let this = self.lua.create_userdata(Handle::Entity(entity))?;
                let thread = self.lua.create_thread(f)?;
                thread.resume::<()>(this)?;
                Ok(thread)
            });
            self.shared.borrow_mut().acting = None;
            self.set_local_run("");
            self.mark_personal_cine(&name, was_cine);
            match result {
                Ok(thread) if thread.status() == mlua::ThreadStatus::Resumable => {
                    due.reverse();
                    self.waiting = Some((thread, i, name, acting, due));
                    return;
                }
                Ok(_) => {}
                Err(e) => self.trigger_failed(i, &name, &e),
            }
            // `Trigger::Update`: список живёт до конца вызова скрипта; при ожидании
            // окна сообщения он ещё нужен сопрограмме и очищается в `answer`.
            if let Some(t) = self.shared.borrow_mut().triggers.get_mut(i) { t.obj_ids.clear(); }
        }
    }

    fn trigger_failed(&mut self, i: usize, name: &str, e: &mlua::Error) {
        let mut sh = self.shared.borrow_mut();
        sh.report.error(&format!("триггер {name}"), e);
        // Ошибка выключает скрипт триггера навсегда (`m_bScriptPresent = false`).
        if let Some(t) = sh.triggers.get_mut(i) {
            t.has_script = false;
        }
    }

    /// Ждёт ли триггер ответа окна сообщения (игра стоит).
    pub fn waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// Ждёт ли триггер ответа другого игрока сети (выполняется от его лица): мир хоста не стоит.
    pub fn waiting_remote(&self) -> bool {
        self.waiting.as_ref().is_some_and(|w| w.3.is_some())
    }

    /// Ответ окна сообщения (номер кнопки: 1 — «Да»/«ОК», 2 — «Нет», 3 — «Отмена»): ждавший
    /// триггер продолжается, за ним — остальные триггеры того шага.
    pub fn answer(&mut self, r: i32) {
        let Some((thread, i, name, acting, rest)) = self.waiting.take() else { return };
        println!("окно сообщения: ответ {r}");
        self.shared.borrow_mut().acting = acting;
        self.set_local_run(&name);
        let was_cine = self.cine_running();
        let result = thread.resume::<()>(r);
        self.shared.borrow_mut().acting = None;
        self.set_local_run("");
        self.mark_personal_cine(&name, was_cine);
        match result {
            Ok(()) if thread.status() == mlua::ThreadStatus::Resumable => {
                self.waiting = Some((thread, i, name, acting, rest));
                return;
            }
            Ok(()) => {}
            Err(e) => self.trigger_failed(i, &name, &e),
        }
        if let Some(t) = self.shared.borrow_mut().triggers.get_mut(i) { t.obj_ids.clear(); }
        self.run_triggers(rest);
    }

    /// Глобальная таблица (для проверок из движка).
    #[allow(dead_code)]
    pub fn globals(&self) -> Table {
        self.lua.globals()
    }
}

/// Lua 5.0 обходила таблицу прямо: `for k, v in t do`. В 5.1 так нельзя, поэтому такой обход
/// (выражение без скобок) оборачивается в `__iter`, которая для таблицы отдаёт `next`, а
/// итератор возвращает как есть.
///
/// Ручной разбор вместо `regex` (−600 КБ exe): ровно `\bfor(\s+[\w\s,]+\s+in\s+)([\w.]+)(\s+do\b)` →
/// `for$1__iter($2)$3` с жадностью `regex` (из нескольких `in` берётся последний подходящий); сверено с `regex` на
/// 3 млн случайных строк. Буквы и пробелы — только ASCII: `regex` с Unicode считал буквой и пару байт cp1251, похожую
/// на UTF-8 (`\xd0\xb0` — «Ра»), но в заголовке `for` кириллица в Lua и так недопустима.
pub fn compat50(code: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let space = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r');
    let at = |i: usize| code.get(i).copied();
    // Конец совпадения с `for` в `i`: (конец $1, конец $2, конец всего).
    let matched = |i: usize| -> Option<(usize, usize, usize)> {
        let p = i + 3;
        if !at(p).is_some_and(space) {
            return None;
        }
        let run = p + code[p..].iter().take_while(|&&b| word(b) || space(b) || b == b',').count();
        // `\s+ [\w\s,]+ \s+` перед `in`: от `p` не меньше трёх знаков, перед `in` — пробел.
        (p + 3..run).rev().find_map(|j| {
            if &code[j..(j + 2).min(code.len())] != b"in" || !space(code[j - 1]) {
                return None;
            }
            let k = j + 2 + code[j + 2..].iter().take_while(|&&b| space(b)).count();
            let m = k + code[k..].iter().take_while(|&&b| word(b) || b == b'.').count();
            let q = m + code[m..].iter().take_while(|&&b| space(b)).count();
            let ok = k > j + 2 && m > k && q > m && code[q..].starts_with(b"do") && !at(q + 2).is_some_and(word);
            ok.then_some((k, m, q + 2))
        })
    };
    let mut out: Option<Vec<u8>> = None;
    let (mut i, mut copied) = (0, 0);
    while i + 3 <= code.len() {
        if &code[i..i + 3] == b"for" && (i == 0 || !word(code[i - 1])) {
            if let Some((k, m, end)) = matched(i) {
                let o = out.get_or_insert_with(|| Vec::with_capacity(code.len() + 64));
                o.extend_from_slice(&code[copied..k]);
                o.extend_from_slice(b"__iter(");
                o.extend_from_slice(&code[k..m]);
                o.push(b')');
                o.extend_from_slice(&code[m..end]);
                (i, copied) = (end, end);
                continue;
            }
        }
        i += 1;
    }
    match out {
        Some(mut o) => {
            o.extend_from_slice(&code[copied..]);
            o.into()
        }
        None => code.into(),
    }
}

fn run_file(lua: &Lua, root: &Path, path: &str) {
    let file = root.join(path.replace('\\', "/"));
    // Имена файлов в скриптах записаны в другом регистре, чем на диске.
    let file = if file.exists() {
        file
    } else {
        let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
        let want = file.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        std::fs::read_dir(&dir).ok().and_then(|d| d.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase() == want))).unwrap_or(file)
    };
    let s = shared(lua);
    let Ok(code) = std::fs::read(&file) else {
        s.borrow_mut().report.errors.push(format!("{path}: файла нет"));
        return;
    };
    s.borrow_mut().report.files.push(path.to_string());
    if let Err(e) = lua.load(&compat50(&code)[..]).set_name(path).exec() {
        s.borrow_mut().report.error(path, &e);
    }
}

/// Станции тарелки (`Boss04::m_stations`: живые дети класса `Boss04Station`) с местом и поворотом; у других объектов
/// и у погибшей тарелки (станции отпущены) — пусто.
fn boss04_stations(w: &crate::world::World, ship: i32) -> Vec<(i32, Vec3, Quat)> {
    let Some(e) = w.get(ship).filter(|e| e.class == "Boss04") else { return Vec::new() };
    e.children.iter().filter_map(|&c| w.get(c).filter(|s| s.alive && s.class == "Boss04Station").map(|s| (c, s.pos, s.rot))).collect()
}

/// Первое значение атрибута `name` в дереве XML.
fn find_attr(e: &xml::Element, name: &str) -> Option<String> {
    e.attr(name).map(str::to_string).or_else(|| e.children.iter().find_map(|c| find_attr(c, name)))
}

#[cfg(test)]
mod tests {
    /// Ответы — от прежнего `regex` (`\bfor(\s+[\w\s,]+\s+in\s+)([\w.]+)(\s+do\b)`).
    #[test]
    fn compat50_matches_old_regex() {
        let f = |s: &str| String::from_utf8(super::compat50(s.as_bytes()).into_owned()).unwrap();
        assert_eq!(f("for k, v in t do end"), "for k, v in __iter(t) do end");
        assert_eq!(f("for i, x in a.b.c do end"), "for i, x in __iter(a.b.c) do end");
        assert_eq!(f("for\tk\tin\ttbl\tdo\n"), "for\tk\tin\t__iter(tbl)\tdo\n");
        assert_eq!(f("for k, v in pairs(t) do end"), "for k, v in pairs(t) do end");
        assert_eq!(f("xfor k in t do end"), "xfor k in t do end");
        assert_eq!(f("for k in t\tdo_it() end"), "for k in t\tdo_it() end");
        assert_eq!(f("for a in b in c do end"), "for a in b in __iter(c) do end");
        // Странность регулярки, повторена: жадный `[\w\s,]+` съедает `k in t do for j`, внешний обход не обёрнут.
        assert_eq!(f("for k in t do for j in h do end end"), "for k in t do for j in __iter(h) do end end");
        assert!(matches!(super::compat50(b"print(1)"), std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn cheats_use_computer_name_and_keep_anticheat() {
        let (_, script) = r1m1();
        script.lua.load(r#"
            assert(type(GetComputerName()) == 'string')
            assert(#GetComputerName() > 0)
            assert(GetComputerName() == GetComputerName('ignored', 123))
            local before = GetPlayerMoney()
            anticheat = 0
            GiveMoney(1234)
            assert(GetPlayerMoney() == before + 1234)
            god(1)
            assert(GetPlayerVehicle():getGodMode())
            god(0)
            assert(not GetPlayerVehicle():getGodMode())
        "#).exec().unwrap();
        assert!(script.shared.borrow().report.errors.is_empty());
    }

    #[test]
    fn native_timescales_and_properties() {
        let (_, script) = r1m1();
        script.lua.load(r#"
            assert(GetMinTimescale() == 0 and GetNormalTimescale() == 1 and GetMaxTimescale() == 2)
            SetMinTimescale(0.25) SetNormalTimescale(1.5) SetMaxTimescale(3)
            assert(GetMinTimescale() == 0.25 and GetNormalTimescale() == 1.5 and GetMaxTimescale() == 3)
            SetGameSpeed(0.5) assert(GetGameSpeed() == 0.5)
            local v = GetPlayerVehicle()
            assert(v:GetPropertyId('Belong') == 0)
            assert(v:GetPropertyId('missing') == -1)
            assert(v:GetPropertyById(0).AsInt == v:GetBelong())
            assert(v:IsKindOf('Vehicle') == 1 and v:IsKindOf('ComplexPhysicObj') == 1)
            assert(v:IsKindOf('Obj') == 1 and v:IsKindOf('Object') == 1)
            assert(v:IsKindOf('Gun') == nil and v:IsKindOf('vehicle') == nil)
            assert(math.abs(v:GetDirection():length() - 1) < 0.0001)
            local cabin = v:GetCabin()
            assert(cabin == v:GetPartByName('CABIN'))
            local id = cabin:GetPropertyId('MaxSpeed')
            assert(id == 23)
            cabin:SetPropertyById(id, 25)
            assert(cabin:GetPropertyById(id).AsFloat == 25)
            cabin:SetPropertyById(id, __AIParam(30))
            assert(cabin:GetPropertyById(id).AsFloat == 30)
            local detached = v:TakeOffPart('CABIN')
            assert(detached == cabin)
            assert(v:GetCabin() == nil and v:GetPartByName('CABIN') == nil)
            v:SetPartByName('CABIN', detached)
            assert(v:GetCabin() == cabin)
            GetCinematic():SetFolder('data/maps/r1m1')
            assert(GetCinematic():GetFolder() == 'data/maps/r1m1/')
            SetCameraZoom(2) assert(GetCameraZoom() == 1)
        "#).exec().unwrap();
    }

    #[test]
    fn native_trigger_events_and_repository() {
        let (_, script) = r1m1();
        let trigger = script.shared.borrow().triggers[0].entity;
        script.globals().set("tested_trigger", object(&script.lua, Some(trigger)).unwrap()).unwrap();
        let workshop = script.shared.borrow().world.counters.keys().find(|(_, c)| *c == crate::world::Counter::GunsAndGadgets).unwrap().0;
        script.globals().set("tested_workshop", object(&script.lua, Some(workshop)).unwrap()).unwrap();
        script.lua.load(r#"
            local t = tested_trigger
            t:AddEvent('GE_OBJECT_DIE', 'First')
            t:AddEvent('GE_OBJECT_DIE', 'Second')
            t:DelEventObj('GE_OBJECT_DIE', 'First')
            assert(t:GetCallObjId() == -1)
            assert(t:GetCallEvent() == 'GE_UNKNOWN')
            local r = tested_workshop:GetRepositoryByType(3)
            assert(r == tested_workshop:GetRepositoryByTypename('GunsAndGadgets'))
            assert(tested_workshop:GetRepositoryByType(99) == nil)
            assert(tested_workshop:GetRepositoryByTypename('bad') == nil)
            assert(r:IsKindOf('GeomRepository') == 1)
            assert(r:CanPlaceItems('hornet01', 1) == 1)
            assert(r:AddItems('hornet01', 1) == 1)
            assert(r:HasAmountOfItems('hornet01', 1) == 1)
            assert(r:RemoveItems('hornet01', 1) == 1)
        "#).exec().unwrap();
        let sh = script.shared.borrow();
        let t = &sh.triggers[0];
        assert!(!t.events.iter().any(|(e, o)| e == "GE_OBJECT_DIE" && o == "First"));
        assert!(t.events.iter().any(|(e, o)| e == "GE_OBJECT_DIE" && o == "Second"));
    }

    #[test]
    fn gun_natives_change_runtime_not_pool_capacity() {
        let (_, script) = r1m1();
        script.lua.load(r#"
            local v = GetPlayerVehicle()
            v:SetNewPart('CABIN_SMALL_GUN', 'hornet01')
            local g = v:GetPartByName('CABIN_SMALL_GUN')
            local capacity = g:GetProperty('ShellsInPool').AsInt
            local charge = g:GetProperty('ChargeSize').AsInt
            g:SetShellsInPool(17)
            g:SetShellsInCurrentCharge(100000)
            assert(g:GetShellsInPool() == 17)
            assert(g:GetProperty('ShellsInPool').AsInt == capacity)
            assert(g:GetShellsInCurrentCharge() == charge)
            g:SetShellsInCurrentCharge(0)
            assert(g:GetShellsInCurrentCharge() == 0)
            g:SetChargeState(7) assert(g:GetChargeState() == 7)
            g:SetChargeState(1) assert(g:GetChargeState() == 1)
            g:SetChargeState(0) assert(g:GetChargeState() == 0)
            local a = CreateVehicleEx('Sml301','NativeGunAI',CVector(200,300,200),1002)
            local ag = a:GetPartByName('CABIN_SMALL_GUN')
            assert(ag ~= nil)
            ag:SetShellsInPool(9) ag:SetShellsInCurrentCharge(0)
            assert(ag:GetShellsInPool() == 9 and ag:GetShellsInCurrentCharge() == 0)
        "#).exec().unwrap();
    }

    #[test]
    fn native_original_export_catalog_has_class_handlers() {
        use mlua::ObjectLike;
        let (_, script) = r1m1();
        for line in include_str!("script/exports.tsv").lines() {
            let columns: Vec<_> = line.split('\t').collect();
            if columns[0] == "GLOBAL" {
                let value: Value = script.lua.globals().get(columns[1]).unwrap();
                assert!(!matches!(value, Value::Nil), "global {}", columns[1]);
                continue;
            }
            let (class, key) = columns[1].split_once(':').unwrap();
            if matches!(class, "SgNode" | "Static2DPath" | "DecisionMatrix") {
                let make: Function = script.lua.globals().get("CreateObjectByClassName").unwrap();
                let object: AnyUserData = make.call(class).unwrap();
                let method: Value = object.get(key).unwrap();
                assert!(matches!(method, Value::Function(_)), "{class}:{key}");
                continue;
            }
            let global = match class {
                "AIManager" => Some("g_AIManager"), "CinemaPanel" => Some("g_CinemaPanel"),
                "Cinematic" => Some("Cinematic"), "GameImpulse" => Some("IMPULSES"), "IConsole" => Some("console"),
                "JournalWnd" => Some("Journal"), "Level" => Some("CurrentLevel"),
                "MainGameInterfaceWnd" => Some("MainGameInterface"), "ObjContainer" => Some("g_ObjContainer"),
                "QuestStateManager" => Some("g_QuestStateManager"), "RadarWnd" => Some("Radar"),
                "ConversationWnd" | "HelpManager" | "LevelInfoManager" | "MotherPanel" | "MsgManager" | "RepliesManager" |
                "SavesManager" | "TalkWithNpcDlg" | "TownDlg" | "WeaponGroupManager" => Some(class), _ => None,
            };
            let handle = if let Some(global) = global { Handle::Global(global.into()) } else {
                let class = if class == "ComplexPhysicObj" { "Vehicle" } else { class };
                let mut sh = script.shared.borrow_mut();
                let kind = if class == "Trigger" { Kind::Trigger(0) } else { crate::world::kind_of_class(class) };
                let id = sh.world.add(Entity::new("".into(), "".into(), class.into(), kind, -1, None));
                Handle::Entity(id)
            };
            super::method(&script.lua, handle, key).unwrap();
        }
        assert!(script.shared.borrow().report.missing_methods.is_empty(), "{:?}", script.shared.borrow().report.missing_methods);
    }

    #[test]
    fn native_math_values_match_original_operations() {
        let (_, script) = r1m1();
        script.lua.load(r#"
            local v=CVector(3,4,0)
            assert(type(v)=='userdata' and v.internalTag==1001 and v:lengthSq()==25)
            local n=v:normalize()
            assert(v.x==3 and math.abs(n.x-0.6)<0.00001)
            assert(v:dot(CVector(1,2,3))==11 and v:cross(CVector(0,0,1)).x==4)
            assert(not pcall(function() return v*v end))
            assert(v:zero()==v and v.x==0 and v:one()==v and v.z==1)
            local q=Quaternion()
            assert(type(q)=='userdata' and q.internalTag==1003 and q.w==0)
            assert(q:Identity()==q and q.w==1)
            assert(q:RotY(0.4)==0.4 and math.abs(q.y-math.sin(0.2))<0.00001)
            local identity=q*q:getInversed()
            assert(math.abs(identity.w-1)<0.00001)
            q:FromAxisAngle(CVector(2,0,0),math.pi)
            assert(math.abs(q.x-2)<0.00001)
            assert(tostring(CVector(1,2,3))=='(1.000, 2.000, 3.000)')
            local a,b=__AIParam(1),__AIParam(2)
            assert(a:Cmp(b)==-1 and a<b and not(a<=b))
            a.AsFloat=3
            assert(a.AsFloat==3 and a:Cmp(b)==1 and a<=b)
            assert(__AIParam(nil).AsInt==-1)
            assert(__AIParam('12 34 56').AsVector.z==56)
            local list=__AIParam({10,20,30}).AsNumList
            assert(list[0]==10 and list[2]==30)
            assert(type(__AIParam(CVector(1,2,3)).AsRange)=='userdata')
        "#).exec().unwrap();
    }

    #[test]
    fn native_factory_instances_and_property_catalog() {
        let (_, script) = r1m1();
        let before = script.shared.borrow().radar.nav_points;
        script.lua.load(r#"
            local radar = GET_GLOBAL_OBJECT('Radar')
            assert(radar:GetClassName() == 'RadarWnd' and radar:IsKindOf('Object'))
            radar:SetTest(17)
            local own = CreateObjectByClassName('RadarWnd')
            assert(own:GetClassName() == 'RadarWnd')
            own:AllowNavPoints(0)
            local level = CreateObjectByClassName('Level')
            assert(level:GetLevelName() == '' and level:GetLandSize() == 0)
            local wnd = CreateObjectByClassName('ButtonWnd')
            assert(wnd and wnd:IsKindOf('Wnd'))
            assert(CreateObjectByClassName('Vehicle') == nil)
            local container = CreateObjectByClassName('ObjContainer')
            assert(container:size() == 0)
            local proto = container:GetPrototypeId('Sml301')
            local id = container:CreateNewObject(proto, 'LocalVehicle', -1, 1002)
            local v = container:GetEntityByObjId(id)
            assert(v and v:GetName() == 'LocalVehicle' and v:IsKindOf('Vehicle'))
            v:SetProperty('DriftCoeff', 0.25)
            assert(v:GetPropertyById(12).AsFloat == 0.25)
            local pos = GetPlayerVehicle():GetPosition()
            GetPlayerVehicle():SetPropertyById(4, __AIParam(CVector(pos.x+1,pos.y,pos.z)))
            assert(GetPlayerVehicle():GetPropertyById(4).AsVector.x == pos.x+1)
        "#).exec().unwrap();
        let sh = script.shared.borrow();
        assert_eq!(sh.radar.test, 17);
        assert_eq!(sh.radar.nav_points, before);
        assert!(sh.world.find("LocalVehicle").is_none());
        assert!(sh.report.missing.is_empty() && sh.report.missing_methods.is_empty());
    }

    #[test]
    fn native_scene_nodes_and_ai_parts() {
        let (_, script) = r1m1();
        let model = script.shared.borrow().graph.models.iter().filter(|(_, c)| *c == "SgGameUnitNode").map(|(m, _)| m.clone()).min().unwrap();
        script.lua.globals().set("api_model", model).unwrap();
        script.lua.load(r#"
            local n = CreateNodeTTLed(api_model, CVector(1,2,3), Quaternion(), 250, 'ApiNode')
            assert(n and n:IsKindOf('SgNode') and n:GetOrigin().z == 3)
            assert(GetNodeByName('ApiNode') == n)
            assert(RemoveNode(n) == 1 and GetNodeByName('ApiNode') == nil)
            assert(CreateNodeTTLed('__missing', CVector(), Quaternion(), 10) == nil)
            local a = CreateVehicleEx('Sml301', 'ApiPartsAI', CVector(100,300,100), 1002)
            assert(a:SetNewPart('CABIN_SMALL_GUN', 'hornet01'))
            local gun = a:GetPartByName('CABIN_SMALL_GUN')
            assert(gun and gun:GetPrototypeName() == 'hornet01')
            local detached = a:TakeOffPart('CABIN_SMALL_GUN')
            assert(detached == gun and a:GetPartByName('CABIN_SMALL_GUN') == nil)
            a:SetPartByName('CABIN_SMALL_GUN', detached)
            assert(a:GetPartByName('CABIN_SMALL_GUN') == gun)
        "#).exec().unwrap();
        assert!(script.shared.borrow().report.missing_methods.is_empty());
    }

    #[test]
    fn native_submarine_moves_opens_and_boards() {
        let (game, script) = r1m1();
        let id = {
            let mut sh = script.shared.borrow_mut();
            sh.world.classes.insert("apisubmarine".into(), "Submarine".into());
            let mut props = submarine_api::Props::load(&game, "apisubmarine");
            props.speed = 5.0; props.acceleration = 2.0;
            sh.world.submarine_prototypes.insert("apisubmarine".into(), props);
            let id = sh.world.create("ApiSubmarine"); sh.world.rename(id, "ApiSubmarine");
            let mut node = xml::Element::new("Object");
            node.set("PlacePosition", "0 0 0").set("PortPosition", "0 0 10").set("NextMap", "r1m2").set("NextMapLocation", "FromR1M1");
            sh.world.src.insert(id, node); sh.cine_events.clear();
            id
        };
        script.lua.load(r#"
            local s = getObj('ApiSubmarine')
            s:InitPosition()
            assert(s:GetPosition().z == 0 and s:GetPropertyId('PortPosition') == 76)
            assert(s:GetPropertyById(76).AsVector.z == 10)
            s:StartMotionToPort()
        "#).exec().unwrap();
        let mut sh = script.shared.borrow_mut();
        for _ in 0..1200 { submarine_api::update(&mut sh, 1.0/60.0, &[]); }
        assert!((sh.world.get(id).unwrap().pos.z - 10.0).abs() < 0.001);
        let vehicle = sh.world.player_vehicle().unwrap();
        assert!(sh.world.commands.iter().any(|c| matches!(c, Command::ExternalPath(v, _) if *v == vehicle)));
        submarine_api::update(&mut sh, 0.0, &[("GE_TARGET_REACHED".into(), vehicle)]);
        assert_eq!(sh.passage.as_ref().unwrap().map, "r1m2");
        assert!(!sh.passage.as_ref().unwrap().immediate);
    }

    #[test]
    fn native_factory_and_town_caravan() {
        let (_, script) = r1m1();
        script.lua.load(r#"
            local p = CreateObjectByClassName('Static2DPath')
            p:Push(3, 4) p:Push(5, 6)
            assert(p:GetCount() == 2 and p:GetX(0) == 3 and p:GetY(1) == 6)
            p:Remove(0)
            assert(p:GetCount() == 1 and p:GetX(0) == 5 and p:IsKindOf('Object'))
            local town = getObj('TheTown')
            assert(town:SpawnCaravanToLocation('__missing_location') == nil)
            local team = town:SpawnCaravanToLocation('TheOilVillage_enter')
            assert(team and team:GetName() == 'TheTown_Caravan0')
            assert(not pcall(function() town:GetChild(0) end))
        "#).exec().unwrap();
        let sh = script.shared.borrow();
        let team = sh.world.find("TheTown_Caravan0").unwrap();
        assert_eq!(sh.world.get(team).unwrap().parent, sh.world.find("TheTown"));
        assert!(sh.ais.contains_key(&team));
        assert!(sh.world.dynamic.caravans.iter().any(|ask| ask.team == team));
        assert!(sh.report.missing_methods.is_empty());
    }

    #[test]
    fn native_body_velocities_roundtrip() {
        let (_, script) = r1m1();
        script.lua.load(r#"
            local v = GetPlayerVehicle()
            v:SetAngularVelocity(CVector(0.1, 0.2, 0.3))
            local a = v:GetAngularVelocity()
            assert(math.abs(a.y - 0.2) < 0.0001)
            v:SetLinearVelocity(CVector(2, 3, 4))
            assert(v:GetLinearVelocity().z == 4)
            v:SetUpdatingByODE(false)
            v:SetUpdatingByODE(true)
        "#).exec().unwrap();
        assert!(script.shared.borrow().report.missing_methods.is_empty());
    }

    #[test]
    fn native_vehicle_controls_and_visibility() {
        let (_, script) = r1m1();
        script.lua.load(r#"
            local v = GetPlayerVehicle()
            v:SetThrottle(0.7)
            v:SetThrottle(2)
            assert(math.abs(v:GetThrottle() - 0.7) < 0.0001)
            v:SetSteer(1.2)
            assert(math.abs(v:GetSteer() - 1.2) < 0.0001)
            v:SetHorn(1) assert(v:GetHorn() == 1)
            v:SetHorn(0) assert(v:GetHorn() == nil)
            v:SetInvisible()
            v:FireFromWeaponCustom(1, CVector(100, 300, 200))
        "#).exec().unwrap();
        {
            let sh = script.shared.borrow();
            let v = sh.world.player_vehicle().unwrap();
            assert!(sh.world.invisible.contains(&v));
            assert_eq!(sh.world.fire_points[&v], (true, Vec3::new(100.0, 300.0, 200.0)));
        }
        script.lua.load("GetPlayerVehicle():SetVisible(); GetPlayerVehicle():FireFromWeaponCustom(0, CVector(0,0,0))").exec().unwrap();
        let sh = script.shared.borrow();
        let v = sh.world.player_vehicle().unwrap();
        assert!(!sh.world.invisible.contains(&v));
        assert!(!sh.world.fire_points[&v].0);
        assert!(sh.report.missing_methods.is_empty());
    }

    #[test]
    fn legacy_profile_natives_preserve_original_types_and_persist() {
        let (_, script) = r1m1();
        let temp = std::env::temp_dir().join(format!("exm179-legacy-profile-{}", std::process::id()));
        std::fs::create_dir_all(temp.join("data/profiles/Test")).unwrap();
        std::fs::write(temp.join("data/config.cfg"), "profile=\"Test\"\n").unwrap();
        let source = temp.join("data/profiles/Test/profile.xml");
        let original = b"<Profile><Params><Param Id=\"PP_MOTION_BLUR_ALPHA\"><Value GAIParam_Value=\"0.25\" /></Param></Params></Profile>";
        std::fs::write(&source, original).unwrap();
        script.shared.borrow_mut().cine_root = temp.clone();
        script.lua.load(r#"
            assert(GetProfileMotionBlur() == nil and GetProfileBloom() == nil)
            assert(GetProfileMotionBlurAlpha() == 0.25)
            SetProfileMotionBlur(1) assert(GetProfileMotionBlur() == nil)
            SetProfileMotionBlur(true) assert(GetProfileMotionBlur() == 1)
            SetProfileBloom(true) assert(GetProfileBloom() == 1)
            SetProfileMotionBlurAlpha(0.9) assert(GetProfileMotionBlurAlpha() == 0.25)
            SetProfileMotionBlurAlpha(true) assert(GetProfileMotionBlurAlpha() == 0)
        "#).exec().unwrap();
        // Пишется в `profile.xml` профиля, как `Profile::SetParam` + `SaveProfile` (№321); Alpha — «yes», как у оригинала.
        assert_eq!(crate::settings::profile_param(&temp, "Test", "PP_BLOOM").as_deref(), Some("yes"));
        assert_eq!(crate::settings::profile_param(&temp, "Test", "PP_MOTION_BLUR_ALPHA").as_deref(), Some("yes"));
        assert_ne!(std::fs::read(&source).unwrap(), original);
        profile_api::install(&script.lua, &script.globals()).unwrap();
        script.lua.load("assert(GetProfileBloom() == 1 and GetProfileMotionBlur() == 1 and GetProfileMotionBlurAlpha() == 0)").exec().unwrap();
        std::fs::remove_dir_all(&temp).unwrap();
    }

    #[test]
    fn native_impulses_load_bind_unbind_and_save() {
        let (_, script) = r1m1();
        let temp = std::env::temp_dir().join(format!("exm179-bindings-{}", std::process::id()));
        std::fs::create_dir_all(temp.join("data/profiles/Test")).unwrap();
        std::fs::create_dir_all(temp.join("data/scripts")).unwrap();
        std::fs::write(temp.join("data/config.cfg"), "profile=\"Test\"\n").unwrap();
        std::fs::write(temp.join("data/profiles/Test/profile.xml"), "<Profile/>").unwrap();
        let original = b"IMPULSES:UnbindAll()\nassert(type(GetComputerName()) == 'string')\nIMPULSES:BindKey1('GS_GAME','KEY_A','IM_CAR_LIGHTS')\n";
        let source = temp.join("data/scripts/defaultkeybindings.lua");
        std::fs::write(&source, original).unwrap();
        script.shared.borrow_mut().cine_root = temp.clone();
        script.lua.load(r#"
            assert(IMPULSES:LoadFromDefaults() == 1)
            assert(IMPULSES:BindKey2('GS_GAME','KEY_CONTROL','KEY_A','IM_CAR_HORN') == 1)
            assert(IMPULSES:BindKey1('bad','KEY_A','IM_CAR_HORN') == 0)
            assert(IMPULSES:SaveToProfile() == 1)
            IMPULSES:UnbindAll()
            assert(IMPULSES:LoadFromProfile() == 1)
            assert(IMPULSES:UnbindKey1('GS_GAME','KEY_A','IM_CAR_HORN') == 1)
            assert(IMPULSES:SaveToDefaults() == 1)
        "#).exec().unwrap();
        let sh = script.shared.borrow();
        assert_eq!(sh.bindings.list.len(), 1);
        assert_eq!(sh.bindings.list[0].impulse, "IM_CAR_LIGHTS");
        assert!(sh.binding_resets.iter().any(|r| r.as_deref() == Some("IM_CAR_HORN")));
        // Как у оригинала (№321): `SaveToProfile` — в папку профиля, `SaveToDefaults` — в `pathToDefaultKeyBindings`.
        assert!(temp.join("data/profiles/Test/keybindings.lua").is_file());
        let saved = String::from_utf8_lossy(&std::fs::read(&source).unwrap()).to_string();
        assert!(saved.contains("IM_CAR_LIGHTS") && !saved.contains("IM_CAR_HORN"));
        drop(sh);
        std::fs::remove_dir_all(temp).unwrap();
    }
    use super::*;
    use crate::game::Game;

    fn r1m1() -> (Game, Script) {
        let game = Game::open(Game::locate(None).expect("папка игры")).expect("игра");
        let dir = game.root.join("data/maps/r1m1");
        let world = World::load(&game, &dir, "r1m1", 4096.0);
        let script = Script::new(&game.root, world, &dir).expect("скрипты");
        (game, script)
    }

    /// №282 (issue #114): итог сюжета хоста у гостя не затирает личное (`netpersonal`: переменная берега Пешта, ход
    /// триггеров переезда), а общее — переменные, ход прочих триггеров, ворота городов (Пешт открывается по сюжету) —
    /// доходит.
    #[test]
    fn guest_keeps_personal_triggers_under_host_world() {
        let game = Game::open(Game::locate(None).expect("папка игры")).expect("игра");
        let load = || {
            let dir = game.root.join("data/maps/r1m3");
            let world = World::load(&game, &dir, "r1m3", 8192.0);
            Script::new(&game.root, world, &dir).expect("скрипты")
        };
        let mut host = load();
        host.net = true;
        let mut guest = load();
        (guest.net, guest.muted) = (true, true);
        host.exec(r#"SetVar("globalEnterToPesht", 1) SetVar("exmShared", 5) TActivate("tr_RolikAndPosLeavePesht") TActivate("tr_OpenTownAndShowButtonInPesht") GetEntityByName("Pesht"):SetOpenGateToPlayer(false)"#);
        guest.exec(r#"SetVar("globalEnterToPesht", -1) SetVar("exmShared", 0)"#);
        let doc = crate::worldsync::collect(&game, &host);
        crate::worldsync::apply(&game, &guest, &doc, 0.0);
        let int = |code: &str| guest.lua.load(code).eval::<i64>().expect(code);
        assert_eq!(int(r#"return GetVar("globalEnterToPesht").AsInt"#), -1, "личная переменная гостя");
        assert_eq!(int(r#"return GetVar("exmShared").AsInt"#), 5, "общая переменная — хоста");
        let on = |name: &str| guest.shared.borrow().triggers.iter().find(|t| t.name == name).map(|t| t.state != State::Off).expect(name);
        assert!(!on("tr_RolikAndPosLeavePesht"), "личный триггер хост не включает");
        assert!(on("tr_OpenTownAndShowButtonInPesht"), "общий триггер — как у хоста");
        let sh = guest.shared.borrow();
        let pesht = sh.world.find("Pesht").expect("Пешт");
        assert!(sh.world.closed_gates.contains(&pesht), "ворота Пешта — как у хоста");
    }

    /// №346 (#123, решение пользователя 23.11.2026): триггер, пересаживающий игрока, от лица гостя хост не выполняет, а
    /// отдаёт гостю; гость выполняет его у себя (пересел, машина — в `took`), включённое им — местное, и итог хоста не
    /// затирает ни его ход, ни записанную им переменную.
    #[test]
    fn swap_trigger_runs_at_acting_guest() {
        let game = Game::open(Game::locate(None).expect("папка игры")).expect("игра");
        let dir = game.root.join("data/maps/r1m1");
        let file = std::env::temp_dir().join(format!("exm_346_{}.xml", std::process::id()));
        std::fs::write(&file, r#"<triggers>
<trigger Name="exmSwap" active="0"><event timeout="0.001" eventid="GE_TIME_PERIOD"/><script>
  local v = CreateNewObject{ prototypeName = "Bug01", objName = "exmVan", belong = 1100 }
  -- g_Player:AddChild(закомментировано)
  CapturePlayerVehicle(0, "garage")
  g_Player:AddChild(getObj("exmVan"))
  SetVar("exmOld", 7)
  TActivate("exmAfter")
  trigger:Deactivate()
</script></trigger>
<trigger Name="exmAfter" active="0"><event timeout="60" eventid="GE_TIME_PERIOD"/><script>trigger:Deactivate()</script></trigger>
<trigger Name="exmPlain" active="0"><event timeout="0.001" eventid="GE_TIME_PERIOD"/><script>SetVar("exmPlain", 1) trigger:Deactivate()</script></trigger>
</triggers>"#).unwrap();
        let load = || {
            let world = World::load(&game, &dir, "r1m1", 8192.0);
            let mut s = Script::new(&game.root, world, &dir).expect("скрипты");
            s.load_triggers(&file);
            s
        };
        let (mut host, mut guest) = (load(), load());
        host.net = true;
        (guest.net, guest.muted) = (true, true);
        let mut inside = HashSet::new();
        let guest_car = 424_242;
        {
            let mut sh = host.shared.borrow_mut();
            for t in sh.triggers.iter_mut().filter(|t| t.name == "exmSwap" || t.name == "exmPlain") {
                t.state = State::Wait;
                t.inherit = Some(guest_car);
            }
        }
        let before = host.shared.borrow().world.player_vehicle();
        host.update(0.1, &[], &mut inside);
        {
            let sh = host.shared.borrow();
            assert_eq!(sh.forward, vec![(guest_car, "exmSwap".to_string())]);
            assert_eq!(sh.world.player_vehicle(), before, "хост не пересел");
            assert!(sh.report.fired.contains_key("exmPlain"), "обычный триггер от лица гостя — у хоста");
            assert!(sh.triggers.iter().any(|t| t.name == "exmSwap" && t.state == State::Off), "по времени — гаснет у хоста");
        }
        let old = guest.shared.borrow().world.player_vehicle();
        guest.run_forwarded("exmSwap");
        let van = guest.shared.borrow().world.find("exmVan").expect("машина создана");
        {
            let sh = guest.shared.borrow();
            assert_eq!(sh.world.player_vehicle(), Some(van), "гость пересел; ошибки {:?}", sh.report.errors);
            assert_eq!(sh.took, vec![van]);
            assert!(old.is_some_and(|o| sh.world.left_vehicles.contains(&o)));
            assert!(sh.local_triggers.contains(&("r1m1".to_string(), "exmAfter".to_string())));
        }
        let doc = crate::worldsync::collect(&game, &host);
        crate::worldsync::apply(&game, &guest, &doc, 0.0);
        assert_eq!(guest.lua.load(r#"return GetVar("exmOld").AsInt"#).eval::<i64>().unwrap(), 7);
        assert!(guest.shared.borrow().triggers.iter().any(|t| t.name == "exmAfter" && t.state != State::Off), "местный триггер гостя ждёт");
        let _ = std::fs::remove_file(&file);
    }

    /// Настоящие скрипты r4m1: выезд из Кефа создаёт нефтевоз, конец пути запускает ролик,
    /// его завершение пересаживает игрока; второй ролик возвращает личную машину.
    #[test]
    fn kef_oil_vehicle_roundtrip() {
        let (game, mut script) = r1m1();
        let passed = script.leave_map("r4m1").unwrap();
        let dir = game.root.join("data/maps/r4m1");
        let mut world = World::load_after(&game, &dir, "r4m1", 8192.0, script.next_id());
        world.put_passed(passed);
        script.enter_map(world, false, &dir);
        let mut inside = HashSet::new();
        script.exec("TDeactivate('trStartMap'); TActivate('trCreateMolokovoz')");
        let old = script.shared.borrow().world.player_vehicle().unwrap();
        {
            let mut sh = script.shared.borrow_mut();
            let town = sh.world.find("TheKef").unwrap();
            sh.world.raise("GE_LEAVE_TOWN", town);
        }
        script.update(0.1, &[], &mut inside);
        let oil = script.shared.borrow().world.find("PlayerMolokovoz").expect("нефтевоз создан при выезде");
        let trailer = script.shared.borrow().world.trailers[&oil];
        {
            let sh = script.shared.borrow();
            assert_eq!(sh.world.get(trailer).unwrap().belong, sh.world.get(oil).unwrap().belong, "прицеп наследует белонг тягача при создании");
        }
        assert_eq!(script.shared.borrow().world.player_vehicle(), Some(old));
        script.shared.borrow_mut().world.raise("GE_TARGET_REACHED", old);
        script.update(0.1, &[], &mut inside);
        script.update(0.2, &[], &mut inside);
        assert_eq!(script.shared.borrow().report.fired.get("cinMolokovozFirst"), Some(&1), "конец выезда запустил ролик нефтевоза");
        script.shared.borrow_mut().cine.events.push(crate::cinematic::Event::End);
        script.update(0.1, &[], &mut inside);
        assert_eq!(script.shared.borrow().world.player_vehicle(), Some(oil));
        {
            let sh = script.shared.borrow();
            let belong = sh.world.get(sh.world.player.unwrap()).unwrap().belong;
            assert_eq!(sh.world.get(oil).unwrap().belong, belong);
            assert_eq!(sh.world.get(trailer).unwrap().belong, belong, "при пересадке белонг получает и прицеп");
        }
        assert_eq!(script.shared.borrow().world.find("OilPlayerCar"), Some(old));
        script.exec("GetPlayerVehicle():SetBelong(1025)");
        assert_eq!(script.shared.borrow().world.get(trailer).unwrap().belong, 1025);
        script.exec("GetPlayerVehicle():AddModifier('belong', '= 1001')");
        assert_eq!(script.shared.borrow().world.get(trailer).unwrap().belong, 1001);
        script.exec("TActivate('cinPlCarReturn_End')");
        script.shared.borrow_mut().cine.events.push(crate::cinematic::Event::End);
        script.update(0.1, &[], &mut inside);
        assert_eq!(script.shared.borrow().world.player_vehicle(), Some(old));
        assert!(script.shared.borrow().report.errors.is_empty(), "{:?}", script.shared.borrow().report.errors);
    }

    fn race() -> (Game, Script, HashSet<(i32, i32)>, i32) {
        let (game, mut script) = r1m1();
        let old = script.shared.borrow().world.player_vehicle().unwrap();
        let passed = script.leave_map("r4m1").unwrap();
        let dir = game.root.join("data/maps/r4m1");
        let mut world = World::load_after(&game, &dir, "r4m1", 8192.0, script.next_id());
        world.put_passed(passed);
        script.enter_map(world, false, &dir);
        for t in &mut script.shared.borrow_mut().triggers { t.state = State::Off; }
        let mut inside = HashSet::new();
        script.exec("TActivate('GlobalVar')");
        script.update(0.2, &[], &mut inside);
        script.exec("TActivate('trA')");
        script.update(1.1, &[], &mut inside);
        // В игре это делает Drive, поставив созданные скриптом машины в физический мир.
        for (i, e) in script.shared.borrow_mut().world.entities.iter_mut().filter(|e| e.alive && matches!(e.kind, Kind::Vehicle(_))).enumerate() {
            e.kind = Kind::Vehicle(Some(i));
            e.health = Some((1000.0, 1000.0));
        }
        (game, script, inside, old)
    }

    /// #79: машина на кромке выезда, «Да», на шаг выехала и вернулась — локация замечает въезд раз в 0,3–0,7 с, как
    /// `Location::Update`, и второго «Покинуть локацию?» на затемнении нет.
    #[test]
    fn exit_question_is_not_repeated_by_edge_flicker() {
        let (_game, mut script) = r1m1();
        let mut inside = HashSet::new();
        script.exec("TakeQuest('d_FindBenInSouth_Quest') CompleteQuest('d_FindBenInSouth_Quest')");
        {
            // В игре это делает Drive, поставив машину игрока в физический мир.
            let mut sh = script.shared.borrow_mut();
            let v = sh.world.player_vehicle().unwrap();
            sh.world.entities[v as usize].kind = Kind::Vehicle(Some(0));
        }
        let (center, radius) = {
            let sh = script.shared.borrow();
            let loc = sh.world.get(sh.world.find("ToR1M2").unwrap()).unwrap();
            (loc.pos, loc.radius)
        };
        let at = |dz: f32| format!("GetPlayerVehicle():SetPosition(CVector({}, {}, {}))", center.x, center.y, center.z + radius + dz);
        script.exec(&at(30.0));
        settle(&mut script, &mut inside);
        script.exec(&at(-1.0));
        settle(&mut script, &mut inside);
        assert_eq!(script.shared.borrow().report.fired.get("triggerExitToMap12"), Some(&1));
        assert!(script.waiting(), "окно 8801 ждёт ответа");
        script.answer(1);
        assert!(script.shared.borrow().passage.is_some());
        for _ in 0..20 {
            script.exec(&at(30.0));
            script.update(0.02, &[], &mut inside);
            script.exec(&at(-1.0));
            for _ in 0..5 {
                script.update(0.02, &[], &mut inside);
            }
        }
        assert_eq!(script.shared.borrow().report.fired.get("triggerExitToMap12"), Some(&1), "второе окно выезда");
    }

    #[test]
    fn trailer_does_not_reopen_passage_after_answer() {
        for answer in [1, 0] {
            let (_, mut script) = r1m1();
            let mut inside = HashSet::new();
            script.exec("TakeQuest('d_FindBenInSouth_Quest') CompleteQuest('d_FindBenInSouth_Quest') GetPlayerVehicle():AttachTrailer('MolokovozTrailer')");
            let (player, trailer, center, outside) = {
                let sh = script.shared.borrow();
                let player = sh.world.player_vehicle().unwrap();
                let trailer = sh.world.trailers[&player];
                let loc = sh.world.get(sh.world.find("ToR1M2").unwrap()).unwrap();
                (player, trailer, loc.pos, loc.pos + Vec3::Z * (loc.radius + 50.0))
            };
            {
                let mut sh = script.shared.borrow_mut();
                sh.world.get_mut(player).unwrap().pos = outside;
                sh.world.get_mut(trailer).unwrap().pos = outside;
            }
            settle(&mut script, &mut inside);
            script.shared.borrow_mut().world.get_mut(player).unwrap().pos = center;
            settle(&mut script, &mut inside);
            assert!(script.waiting(), "окно должно появиться при въезде тягача");
            script.answer(answer);
            script.shared.borrow_mut().world.get_mut(trailer).unwrap().pos = center;
            settle(&mut script, &mut inside);
            assert!(!script.waiting(), "прицеп не должен снова открывать окно после ответа {answer}");
            let sh = script.shared.borrow();
            assert_eq!(sh.report.fired.get("triggerExitToMap12"), Some(&1));
            assert_eq!(sh.passage.is_some(), answer == 1);
        }
    }

    /// Шаги по 0,02 с, пока каждая локация не проверит въезд и выезд (`m_timeForNextCheck` — до 0,7 с).
    fn settle(script: &mut Script, inside: &mut HashSet<(i32, i32)>) {
        for _ in 0..40 {
            script.update(0.02, &[], inside);
        }
    }

    #[test]
    fn race_false_start_returns_personal_vehicle() {
        let (_game, mut script, mut inside, old) = race();
        script.exec("GetPlayerVehicle():SetPosition(getPos('RaceStart8_loc') + CVector(0,3,0))");
        settle(&mut script, &mut inside);
        script.exec("GetPlayerVehicle():SetPosition(getPos('RaceStart8_loc') + CVector(0,3,20))");
        settle(&mut script, &mut inside);
        assert_eq!(script.shared.borrow().report.fired.get("trFalseStar"), Some(&1));
        script.update(0.2, &[], &mut inside);
        script.shared.borrow_mut().cine.events.push(crate::cinematic::Event::End);
        script.update(0.02, &[], &mut inside);
        assert_eq!(script.shared.borrow().world.player_vehicle(), Some(old));
        assert!(script.shared.borrow().save_allowed);
        assert!(script.shared.borrow().report.errors.is_empty(), "{:?}", script.shared.borrow().report.errors);
    }

    #[test]
    fn race_opponents_continue_and_trigger_list_is_cleared() {
        let (_game, mut script, mut inside, _) = race();
        script.exec("TDeactivate('trFalseStar'); TDeactivate('trRaceTimer'); TActivate('trFormulaMoving'); \
            getObj('FormulaCar1'):SetPosition(getPos('FormulaPath01_loc')); \
            getObj('FormulaCar2'):SetPosition(getPos('FormulaPath01_loc'))");
        script.shared.borrow_mut().world.commands.clear();
        settle(&mut script, &mut inside);
        let sh = script.shared.borrow();
        for name in ["FormulaCar1", "FormulaCar2"] {
            let id = sh.world.find(name).unwrap();
            assert!(sh.world.commands.iter().any(|c| matches!(c, Command::ExternalPath(v, path) if *v == id && !path.is_empty() && ["L", "M", "R"].iter().any(|side| sh.world.external_paths.get(&format!("Gonka_1-2_{side}")) == Some(path)))), "{name} получил следующий участок пути");
        }
        assert!(sh.triggers.iter().find(|t| t.name == "trFormulaMoving").unwrap().obj_ids.is_empty());
        assert!(sh.report.errors.is_empty(), "{:?}", sh.report.errors);
    }

    #[test]
    fn race_two_laps_finish_and_return_personal_vehicle() {
        let (_game, mut script, mut inside, old) = race();
        script.exec("TDeactivate('trFalseStar'); TDeactivate('trRaceTimer')");
        for lap in 1..=2 {
            for point in [2, 3, 4, 5, 6, 7, 8, 1] {
                script.exec(&format!("GetPlayerVehicle():SetPosition(getPos('CheckPoint{point}_loc'))"));
                settle(&mut script, &mut inside);
            }
            let n: i32 = script.lua.load("return GetVar('LapCount0').AsInt").eval().unwrap();
            assert_eq!(n, lap);
        }
        script.update(0.02, &[], &mut inside);
        assert_eq!(script.shared.borrow().report.fired.get("trFinishRace"), Some(&1));
        script.shared.borrow_mut().cine.events.push(crate::cinematic::Event::End);
        script.update(0.02, &[], &mut inside);
        assert_eq!(script.shared.borrow().world.player_vehicle(), Some(old), "ошибки: {:?}; триггеры: {:?}", script.shared.borrow().report.errors, script.shared.borrow().report.fired);
        assert!(script.shared.borrow().save_allowed);
        assert!(script.shared.borrow().report.errors.is_empty(), "{:?}", script.shared.borrow().report.errors);
    }

    /// Записать покидаемую карту сценой (`SaveVisitedMap`), как это делает бой: здесь — без физики.
    fn store_scene(game: &Game, script: &mut Script) {
        let scene = scene_of(game, script);
        script.store_visited(scene);
    }

    /// Сцена мира скриптов, как её пишет посещённая карта (`visited_scene`).
    fn scene_of(game: &Game, script: &Script) -> crate::formats::xml::Element {
        let triggers = script.trigger_states();
        let scene = {
            let sh = script.shared.borrow();
            let (anims, wander_teams) = (HashMap::new(), HashMap::new());
            let snapshot = crate::save::Snapshot {
                game,
                map: &sh.world.level_name,
                world: &sh.world,
                visited: Vec::new(),
                triggers,
                quests: Vec::new(),
                journal: &sh.journal,
                conditional_closing: &sh.conditional_closing,
                levels: &sh.levels,
                radar: (500.0, [false; 4]),
                boss_indicator: sh.boss_indicator,
                camera: (glam::Vec3::ZERO, 0.0, 0.0),
                desired_distance: 25.0,
                rope_links: HashMap::new(),
                breakables: HashMap::new(),
                recollections: Vec::new(),
                time_diff: 0.0,
                ais: &sh.ais,
                unit_parts: HashMap::new(),
                ext_paths: HashMap::new(),
                bosses: HashMap::new(),
                arms: HashMap::new(),
                arm_loads: HashMap::new(),
                boss_nodes: HashMap::new(),
                headlights: std::collections::HashSet::new(),
                motions: HashMap::new(),
                chest_life: HashMap::new(),
                part_anims: &anims,
                debris: Vec::new(),
                part_groups: HashMap::new(),
                decal_ids: Vec::new(),
                wanderers: &[],
                wander_teams: &wander_teams,
                teams: &sh.teams,
                zones: Vec::new(),
                weather: None,
                wetness: None,
                inside: std::collections::HashSet::new(),
            };
            crate::save::visited_scene(&snapshot, script.next_id())
        };
        scene
    }

    fn quest(script: &Script, name: &str) -> crate::quests::State {
        let id = script.quests.quests.list.iter().position(|q| q.name == name).expect(name);
        script.quests.state(id as i32).unwrap_or_default()
    }

    /// Имена объектов — с учётом регистра (`ObjContainer::m_nameToIdMap`): триггер `BOTANIK` и человек `Botanik`
    /// на r1m1 — разные объекты, `TActivate("BOTANIK")` включает триггер (на r1m2 так не брался квест Жонса).
    #[test]
    fn names_are_case_sensitive() {
        let (_game, script) = r1m1();
        let sh = script.shared.borrow();
        let (upper, lower) = (sh.world.find("BOTANIK").unwrap(), sh.world.find("Botanik").unwrap());
        assert_ne!(upper, lower);
        assert!(matches!(sh.world.get(upper).unwrap().kind, Kind::Trigger(_)));
        assert!(!matches!(sh.world.get(lower).unwrap().kind, Kind::Trigger(_)));
        assert!(sh.world.find("botanik").is_none());
    }

    /// `Team:GetVehicle(i)` — машина команды по номеру, за концом — nil, `GetNumVehicles` — их число; сразу после
    /// `TeamCreate`, в том же скрипте (катсцена святилища r3m1 переносит так роботов).
    #[test]
    fn team_get_vehicle_is_team_member() {
        let (_game, script) = r1m1();
        script.exec("local t = TeamCreate(\"TestTeam\",1002,CVector(3080,300,1460),{\"Sml301\",\"Sml301\"},nil,1) \
            __n = t:GetNumVehicles() __v0 = t:GetVehicle(0):GetName() __v1 = t:GetVehicle(1):GetName() __v2 = t:GetVehicle(2)");
        let g = script.lua.globals();
        assert_eq!(g.get::<i32>("__n").unwrap(), 2);
        assert_eq!(g.get::<String>("__v0").unwrap(), "TestTeam_vehicle_0");
        assert_eq!(g.get::<String>("__v1").unwrap(), "TestTeam_vehicle_1");
        assert!(g.get::<Value>("__v2").unwrap().is_nil());
    }

    /// Концовка у тарелки r4m2: после второй катсцены сообщение 8901 ждёт ответа, затем скрипт просит Game Over.
    #[test]
    fn r4m2_ending_message_then_death_menu() {
        let (game, mut script) = r1m1();
        let passed = script.leave_map("r4m2").unwrap();
        let dir = game.root.join("data/maps/r4m2");
        let mut world = World::load_after(&game, &dir, "r4m2", 8192.0, script.next_id());
        world.put_passed(passed);
        script.enter_map(world, false, &dir);
        for t in &mut script.shared.borrow_mut().triggers { t.state = State::Off; }
        let mut inside = HashSet::new();
        script.exec("TActivate('cinPlateFirst')");
        script.update(0.2, &[], &mut inside);
        script.shared.borrow_mut().cine.events.push(crate::cinematic::Event::End);
        script.update(0.1, &[], &mut inside);
        script.shared.borrow_mut().cine.events.push(crate::cinematic::Event::End);
        script.update(0.1, &[], &mut inside);
        assert!(script.waiting(), "концовка ждёт ответа на сообщение: сработали {:?}, ошибки {:?}", script.shared.borrow().report.fired, script.shared.borrow().report.errors);
        let ask = script.shared.borrow_mut().ask.take().expect("сообщение 8901");
        assert_eq!(ask.id, 8901);
        assert!(!script.shared.borrow().death_menu, "Game Over — только после ответа");
        script.answer(1);
        assert!(script.shared.borrow().death_menu, "после ответа открывается Game Over");
        assert!(script.shared.borrow().report.errors.is_empty(), "{:?}", script.shared.borrow().report.errors);
    }

    /// Окно сообщения в триггере (`SpawnMessageBox` → `MsgManager:ShowMsgBox`): сопрограмма уступает,
    /// интерфейс получает строку 8801 с двумя кнопками, ответ продолжает триггер с номером кнопки.
    #[test]
    fn msgbox_waits_in_trigger() {
        let (_game, mut script) = r1m1();
        script.exec("function triggerTestAsk(trigger) __answered = SpawnMessageBox(\"8801\") end");
        script.run_triggers(vec![(usize::MAX, "TestAsk".into(), -1, None)]);
        assert!(script.waiting(), "триггер ждёт ответа");
        let ask = script.shared.borrow_mut().ask.take().expect("просьба окна");
        assert_eq!(ask.buttons, 2);
        assert_eq!(ask.text, "Вы желаете покинуть эту область?");
        script.answer(1);
        assert!(!script.waiting());
        assert_eq!(script.lua.globals().get::<i32>("__answered").unwrap(), 1);
        // Вне триггера ждать нельзя — «Отмена»; строки нет — -1.
        script.exec("__outside = SpawnMessageBox(\"8801\") __none = SpawnMessageBox(\"123456\")");
        assert_eq!(script.lua.globals().get::<i32>("__outside").unwrap(), 3);
        assert_eq!(script.lua.globals().get::<i32>("__none").unwrap(), -1);
    }

    /// Выезд r3m1 → r3m2 к Оракулу (#61): посетителя бара `Set_Bar_Customer1`, которого ищет скрипт
    /// триггера выезда, в оригинале убить нельзя, и поиск находит его всегда. Если он всё же погиб
    /// (не убран), поиск обязан находить его, как контейнер оригинала, — иначе ошибка скрипта убивает
    /// триггер навсегда (`m_bScriptPresent = false`) и окно переезда больше не появляется.
    #[test]
    fn oracle_exit_survives_dead_bar_customer() {
        let (game, mut script) = r1m1();
        let passed = script.leave_map("r3m1").unwrap();
        let dir = game.root.join("data/maps/r3m1");
        let mut world = World::load_after(&game, &dir, "r3m1", 4096.0, script.next_id());
        world.put_passed(passed);
        script.enter_map(world, false, &dir);
        script.exec("TakeQuest('r3m1_GoToOracle')");
        let customer = script.shared.borrow().world.find("Set_Bar_Customer1").expect("посетитель бара");
        script.shared.borrow_mut().world.entities[customer as usize].alive = false;
        // Погибший находится (`GetObjIdByObjName` живость не проверяет), убранный (`Obj::Remove`) — нет.
        script.exec("__dead = GetEntityByName('Set_Bar_Customer1') ~= nil");
        assert!(script.lua.globals().get::<bool>("__dead").unwrap(), "погибший посетитель находится");
        let (i, entity) = {
            let sh = script.shared.borrow();
            let (i, t) = sh.triggers.iter().enumerate().find(|(_, t)| t.name == "trExitFromMap32").expect("триггер выезда");
            (i, t.entity)
        };
        let errors = script.shared.borrow().report.errors.len();
        script.run_triggers(vec![(i, "trExitFromMap32".into(), entity, None)]);
        assert!(script.waiting(), "окно предложения переезда ждёт ответа");
        script.shared.borrow_mut().ask.take();
        script.answer(1);
        {
            let sh = script.shared.borrow();
            assert_eq!(sh.passage.as_ref().map(|p| (p.map.as_str(), p.location.as_str())), Some(("r3m2", "FromR3M1")), "переезд заказан");
            assert!(sh.triggers[i].has_script, "триггер не умер от ошибки скрипта");
            assert_eq!(sh.report.errors.len(), errors, "{:?}", &sh.report.errors[errors..]);
        }
        script.shared.borrow_mut().world.remove(customer);
        script.exec("__gone = GetEntityByName('Set_Bar_Customer1') == nil");
        assert!(script.lua.globals().get::<bool>("__gone").unwrap(), "убранный не находится");
    }

    /// Пропавший из сейва человек возвращается сценой карты (#61): в оригинале люди бессмертны, их
    /// пропажа — только от своей ошибки; без человека скрипт, который его ищет, умирает навсегда.
    #[test]
    fn missing_bar_customer_is_healed_from_scene() {
        let (game, mut script) = r1m1();
        let passed = script.leave_map("r3m1").unwrap();
        let dir = game.root.join("data/maps/r3m1");
        let mut world = World::load_after(&game, &dir, "r3m1", 4096.0, script.next_id());
        world.put_passed(passed);
        script.enter_map(world, false, &dir);
        let customer = script.shared.borrow().world.find("Set_Bar_Customer1").expect("посетитель бара");
        script.shared.borrow_mut().world.remove(customer);
        assert!(script.shared.borrow().world.find_present("Set_Bar_Customer1").is_none());
        // Карта записана уже без него (старая ошибка) и читается обратно: сцена его возвращает.
        store_scene(&game, &mut script);
        let scene = script.take_saved_map("r3m1").expect("r3m1 записана");
        crate::level::set_scene(&dir, Some(crate::level::visited_scene(&game, &dir, scene)));
        let world = World::load_after(&game, &dir, "r3m1", 4096.0, script.next_id());
        crate::level::set_scene(&dir, None);
        let healed = world.find_present("Set_Bar_Customer1").expect("посетитель возвращён сценой");
        assert!(world.get(healed).unwrap().alive);
        assert!(world.npcs.contains_key(&healed));
    }

    /// #99: правка гаджета охлаждения на орудии не «запекается» при переезде — после переезда снятое в кузов орудие
    /// возвращается к перезарядке прототипа.
    #[test]
    fn gadget_reload_survives_passage() {
        use crate::affix::RECHARGING_TIME;
        let (game, mut script) = r1m1();
        let (car, gun, gun_slot, base, slot, spare) = {
            let mut sh = script.shared.borrow_mut();
            let w = &mut sh.world;
            let car = w.player_vehicle().unwrap();
            let proto = w.get(car).unwrap().prototype.clone();
            let mut parts: Vec<(String, String)> = crate::generator::default_parts(&game, &proto).into_iter().collect();
            parts.sort();
            for (slot, p) in parts {
                let obj = w.create(&p);
                w.set_part(car, &slot, Some(obj));
            }
            let (gun_slot, gun) = w.parts_of(car).into_iter().find(|(s, _)| s.contains("GUN")).unwrap();
            let base = crate::affix::get(w, gun, RECHARGING_TIME);
            // Номер второго гаджета (в кузове) меньше: при загрузке сцены он читается раньше установленного.
            let spare = w.create("cooling_system_guns");
            w.add_thing(car, spare);
            let g = w.create("cooling_system_guns");
            let slot = crate::gadgets::valid_slot(w, car, g, None).unwrap();
            assert!(crate::gadgets::add(w, car, g, slot));
            (car, gun, gun_slot, base, slot, spare)
        };
        // Сейв и загрузка (машина игрока с частями и гаджетом) — мир заново.
        let dir1 = game.root.join("data/maps/r1m1");
        let reload = |script: &mut Script| {
            let scene = scene_of(&game, script);
            crate::level::set_scene(&dir1, Some(scene));
            let w = World::load(&game, &dir1, "r1m1", 4096.0);
            crate::level::set_scene(&dir1, None);
            script.shared.borrow_mut().world = w;
        };
        reload(&mut script);
        let old = {
            let mut sh = script.shared.borrow_mut();
            let w = &mut sh.world;
            let old = crate::gadgets::in_slot(w, car, slot).expect("гаджет из сейва");
            let now = crate::affix::get(w, gun, RECHARGING_TIME);
            assert!((now - base * 0.8).abs() < 1e-3, "после загрузки: {base} -> {now}");
            // Загруженный установленным гаджет — в кузов, на его гнездо — другой.
            assert_eq!(crate::gadgets::remove(w, car, slot), Some(old));
            w.add_thing(car, old);
            assert!(w.repos[&car].items.iter().any(|it| it.obj == old), "снятый — в кузове");
            assert!((crate::affix::get(w, gun, RECHARGING_TIME) - base).abs() < 1e-3);
            w.repo_take(car, spare);
            assert!(crate::gadgets::add(w, car, spare, slot));
            old
        };
        reload(&mut script);
        {
            let mut sh = script.shared.borrow_mut();
            let w = &mut sh.world;
            assert_eq!(crate::gadgets::in_slot(w, car, slot), Some(spare), "снятый в кузов гаджет не встаёт в гнездо после загрузки");
            assert!(w.repos[&car].items.iter().any(|it| it.obj == old), "снятый — в кузове");
            w.set_part(car, &gun_slot, None);
            let after = crate::affix::get(w, gun, RECHARGING_TIME);
            assert!((after - base).abs() < 1e-3, "снятое после загрузки: {base} -> {after}");
            assert!(w.add_thing(car, gun));
        }
        reload(&mut script);
        {
            let mut sh = script.shared.borrow_mut();
            let w = &mut sh.world;
            assert!(w.repos[&car].items.iter().any(|it| it.obj == gun));
            let after = crate::affix::get(w, gun, RECHARGING_TIME);
            assert!((after - base).abs() < 1e-3, "снятое орудие из второго сейва: {base} -> {after}");
            w.set_part(car, &gun_slot, Some(gun));
        }
        let passed = script.leave_map("r1m2").expect("игрок уезжает");
        store_scene(&game, &mut script);
        let dir2 = game.root.join("data/maps/r1m2");
        let mut w2 = World::load_after(&game, &dir2, "r1m2", 6144.0, script.next_id());
        w2.put_passed(passed);
        script.enter_map(w2, false, &dir2);
        let mut sh = script.shared.borrow_mut();
        let w = &mut sh.world;
        let now = crate::affix::get(w, gun, RECHARGING_TIME);
        assert!((now - base * 0.8).abs() < 1e-3, "после переезда: {base} -> {now}");
        let gun_slot = w.get(gun).unwrap().slot.clone().unwrap();
        w.set_part(car, &gun_slot, None);
        let after = crate::affix::get(w, gun, RECHARGING_TIME);
        assert!((after - base).abs() < 1e-3, "снятое орудие: {base} -> {after}");
        assert!(crate::gadgets::remove(w, car, slot).is_some());
    }

    /// Переезд r1m1 → r1m2 → r1m1: объекты игрока едут со своими номерами и именами, с частями,
    /// грузом и деньгами; игрок сцены r1m2 уходит; идущее поручение города забыто; квест с картами
    /// `r1m2` проваливается при отъезде на r1m1; r1m1 возвращается такой, какой её оставили.
    #[test]
    fn passage_round_trip() {
        let (game, mut script) = r1m1();
        let (player, car, item, dynamic) = {
            let mut sh = script.shared.borrow_mut();
            let sh = &mut *sh;
            let w = &mut sh.world;
            let (player, car) = (w.player.unwrap(), w.player_vehicle().unwrap());
            w.get_mut(player).unwrap().money = 777;
            w.quest_items.push("quest_potato".into());
            let item = w.create("potato");
            assert!(w.repo_add_object(car, item), "картошка в кузове");
            let (town, oil) = (w.find("TheTown").unwrap(), w.find("TheOilVillage").unwrap());
            let q = crate::dynquests::create(sh, crate::dynquests::Type::Reach, oil, town).expect("поручение");
            crate::dynquests::take(sh, q);
            (player, car, item, q)
        };
        let n1 = script.shared.borrow().world.entities.len();
        script.exec("TakeQuest(\"BuyKollizey_Quest\")");
        assert!(quest(&script, "BuyKollizey_Quest").taken);
        let marked = {
            let mut sh = script.shared.borrow_mut();
            let t = &mut sh.triggers[0];
            t.count = 5;
            t.name.clone()
        };

        let passed = script.leave_map("r1m2").expect("игрок уезжает");
        store_scene(&game, &mut script);
        assert!(passed.entities.iter().any(|e| e.id == item), "груз едет с машиной");
        assert_eq!(quest(&script, "BuyKollizey_Quest").status, crate::quests::Status::NotComplete);
        let dir2 = game.root.join("data/maps/r1m2");
        let first = script.next_id();
        assert!(first >= n1);
        let mut w2 = World::load_after(&game, &dir2, "r1m2", 6144.0, first);
        assert!(w2.entities.iter().filter(|e| e.alive).all(|e| e.id as usize >= first), "номера новой карты — после выданных");
        let scene_player = w2.player.expect("игрок сцены r1m2");
        w2.put_passed(passed);
        assert_eq!((w2.player, w2.player_vehicle()), (Some(player), Some(car)));
        assert!(!w2.get(scene_player).unwrap().alive, "игрок сцены убран");
        assert_eq!(w2.get(player).unwrap().money, 777);
        assert_eq!(w2.find("Player1"), Some(player));
        assert!(w2.repos[&car].items.iter().any(|it| it.obj == item));
        assert_eq!(w2.quest_items, ["quest_potato"]);
        script.enter_map(w2, false, &dir2);
        assert!(script.shared.borrow().world.started == false && !script.shared.borrow().triggers.is_empty());

        let passed = script.leave_map("r1m1").expect("обратно");
        store_scene(&game, &mut script);
        assert_eq!(quest(&script, "BuyKollizey_Quest").status, crate::quests::Status::Failed);
        let scene = script.take_saved_map("r1m1").expect("r1m1 посещена");
        let dir1 = game.root.join("data/maps/r1m1");
        crate::level::set_scene(&dir1, Some(crate::level::visited_scene(&game, &dir1, scene)));
        let mut w1 = World::load_after(&game, &dir1, "r1m1", 4096.0, script.next_id());
        assert!(w1.dynamic.get(dynamic).is_none(), "поручение забыто");
        assert!(w1.player.is_none() && w1.get(car).is_none_or(|e| !e.alive), "в сохранённой карте игрока нет");
        w1.put_passed(passed);
        assert_eq!(w1.player_vehicle(), Some(car));
        assert!(w1.find("TheTown").is_some());
        script.enter_map(w1, true, &dir1);
        script.apply_saved_triggers();
        crate::level::set_scene(&dir1, None);
        let sh = script.shared.borrow();
        assert_eq!(sh.triggers.len(), 131, "триггеры r1m1");
        assert_eq!(sh.triggers.iter().find(|t| t.name == marked).map(|t| t.count), Some(5), "ход триггера сохранён");
        assert!(script.visited_scenes().iter().any(|(m, _)| *m == "r1m2"));
    }
}
