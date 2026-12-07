//! Сеть: транспорт и сессия мультиплеера (этап N1). Хост — играющий игрок (listen-server), без выделенного сервера:
//! `Session::host` принимает рукопожатия, ведёт список игроков и пересылает позы каждого игрока остальным;
//! `Session::join` стучится к хосту и шлёт свои позы. Сокет — `std::net::UdpSocket` без блокировки, опрос — `Session::poll`
//! в главном потоке на каждом шаге (потоки не нужны: `Rc`/`RefCell` и `mlua` не `Send`). Формат — свой, бинарный,
//! little-endian: `"EX"`, тип сообщения, тело. UDP ненадёжен: позы идут потоком (потерянная заменяется следующей),
//! `Joined`/`Left` хост повторяет три раза (клиент отсекает повторы), `Hello` клиент повторяет, пока нет `Welcome`.
//! К самой игре модуль пока не подключён — `main.rs` только заводит сессию по аргументам и печатает события (этап N2
//! повесит на них призраков), поэтому часть API до тех пор не читается (`allow(dead_code)`).
#![allow(dead_code)]

use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

/// Версия протокола: хост отказывает клиенту с другой (`Hello::version`).
pub const VERSION: u16 = 28;
/// Сколько игроков в сессии, считая хоста (слоты `0..MAX_PLAYERS`, хост — слот 0).
pub const MAX_PLAYERS: usize = 8;
/// Сколько молчания считать разрывом.
pub const TIMEOUT: Duration = Duration::from_secs(5);
/// Пока карта грузится, игра не опрашивает сеть: после переезда и смены мира хоста столько тишины разрывом не считается.
const LOAD_GRACE: Duration = Duration::from_secs(90);
/// Как часто клиент повторяет `Hello`, пока нет `Welcome`.
const HELLO_RETRY: Duration = Duration::from_millis(500);
/// Как часто шлётся `Ping`, если собеседник живёт без поз.
const KEEPALIVE: Duration = Duration::from_millis(1000);
/// Повторы `Joined`/`Left` после первой отправки.
const RESENDS: [Duration; 2] = [Duration::from_millis(200), Duration::from_millis(400)];
/// Длина ника в символах.
pub const NICK_CHARS: usize = 24;
const MAGIC: [u8; 2] = *b"EX";
/// Больше стольких пакетов за один опрос не читать (чтобы шквал не съел шаг).
const MAX_READ: usize = 4096;
/// Сколько номеров чужого урона помнить (повторы `Damage` отсекаются по ним).
const SEEN_DAMAGE: usize = 512;
/// Частей в `Outfit` не больше стольких (пакет не должен расти без края).
pub const MAX_PARTS: usize = 32;
/// Снимок мира для подключения (сжатый сейв хоста) идёт кусками такого размера.
pub const SNAP_CHUNK: usize = 1024;
/// Снимок больше этого не принимается (чужой пакет не должен занять всю память).
pub const SNAP_MAX: usize = 64 << 20;
/// Сколько кусков гость просит, не дождавшись их, когда переспрашивает пропавший и как часто повторяет `SnapReq`.
const SNAP_WINDOW: usize = 64;
const SNAP_RETRY: Duration = Duration::from_millis(250);
const SNAP_REQ_RETRY: Duration = Duration::from_millis(1000);
/// Итог сюжета хоста (`worldsync`): кусков не больше стольких, повтор неподтверждённого — так часто.
pub const WORLD_MAX_CHUNKS: usize = 256;
const WORLD_RETRY: Duration = Duration::from_millis(500);
/// Сделка гостя (`netshop::diff`, сжатый XML) не больше стольких байт; сколько номеров чужих сделок помнить.
pub const TRADE_MAX: usize = 1400;
const SEEN_TRADES: usize = 256;

/// Идентификатор игрока: 4 символа `[A-Z0-9]` (`--net-id XXXX` или случайный).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct NetId([u8; 4]);

impl NetId {
    /// Разбор `--net-id`: ровно 4 символа `A-Z`/`0-9` (строчные поднимаются).
    pub fn parse(s: &str) -> Option<NetId> {
        let up = s.to_ascii_uppercase();
        let b = up.as_bytes();
        (b.len() == 4 && b.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())).then(|| NetId([b[0], b[1], b[2], b[3]]))
    }

    /// Случайный идентификатор без крейтов: время, номер процесса и счётчик вызовов через splitmix64.
    pub fn random() -> NetId {
        use std::sync::atomic::{AtomicU64, Ordering};
        static CALLS: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
        let mut z = nanos ^ ((std::process::id() as u64) << 32) ^ CALLS.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        const ALPHABET: &[u8; 36] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        let mut id = [0u8; 4];
        for c in &mut id {
            *c = ALPHABET[(z % 36) as usize];
            z /= 36;
        }
        NetId(id)
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("????")
    }
}

impl std::fmt::Display for NetId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::fmt::Debug for NetId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NetId({})", self.as_str())
    }
}

/// Игрок сессии: слот (хост — 0), ник, идентификатор.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerInfo {
    pub slot: u8,
    pub nick: String,
    pub id: NetId,
    /// Аватар (`модель:скин:облик`, `ui::menu::avatar::Avatar`); пусто — не выбран.
    pub avatar: String,
}

/// Поза машины: владелец считает её сам и шлёт потоком, у остальных она — удалённая машина. Машина игрока — ключ 0,
/// машины ИИ хоста — номер в его `Drive::others` + 1.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Pose {
    pub id: NetId,
    pub key: u32,
    /// Номер шага владельца: по нему отбрасываются опоздавшие пакеты.
    pub step: u32,
    /// Прототип машины (по нему у приёмника строится модель призрака).
    pub proto: String,
    /// Карта владельца: на другой карте призрак не показывается.
    pub map: String,
    pub pos: [f32; 3],
    /// Поворот кватернионом `x y z w`.
    pub rot: [f32; 4],
    pub vel: [f32; 3],
    pub ang: [f32; 3],
    pub health: f32,
    /// Прочность кабины и кузова владельца (броня окна сведений о цели, `Unit::durability`; №216): у призрака машины
    /// ИИ — та же, урон по ней применяет только владелец.
    pub armor: [f32; 2],
    pub alive: bool,
    /// Группировка машины (цвет на радаре, кто кому враг).
    pub belong: i32,
    /// Поворот руля, радианы (колёса призрака поворачивают так же).
    pub steer: f32,
    /// Вид последнего урона (`Unit::last_damage`): по нему призрак гибнет так же — взрывом, огнём.
    pub damage: u8,
    /// Какие орудия жмут спуск: бит по орудию в порядке гнёзд (`Drive::gun_order`).
    pub fire: u16,
    /// Свёртка снаряжения (`Outfit::hash`): сменилась — призрак ждёт `Outfit` и пересобирается.
    pub outfit: u32,
    /// Куда смотрят орудия.
    pub aim: Option<[f32; 3]>,
    /// Фары включены (issue #34: у призрака — так же).
    pub lights: bool,
    pub braking: bool,
    /// Гудок держится (у призрака звучит там же).
    pub horn: bool,
    /// Камера игрока — место и направление взгляда (только у машины игрока, ключ 0; протокол 23, №283): хост по ней
    /// решает, видит ли игрок клетку (`Drive::cell_visible`), — банды и странники не появляются у гостя на глазах.
    pub cam: Option<([f32; 3], [f32; 3])>,
}

/// Снаряжение машины: прототип и части по гнёздам — у приёмника машина собирается так же (`vehicle::build_with`), с
/// теми же орудиями в том же порядке.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Outfit {
    pub id: NetId,
    pub key: u32,
    pub entity: i32,
    pub proto: String,
    pub parts: Vec<(String, String)>,
    /// Изменённые свойства частей по гнёздам (аффиксы: урон, темп, дальность орудий, мощность кабины…) — номер
    /// свойства и значение (`affix::Props`).
    pub props: Vec<(String, Vec<(u8, f32)>)>,
    /// Скин машины владельца (`Vehicle::m_skinNumber`): у призрака тот же. В свёртку не входит — сменился без
    /// перемены частей, и призрак переодевается, а не пересобирается.
    pub skin: i32,
    /// Имя машины в мире владельца (`object_names.xml` знает уникальных — «Бандит Гриша»): окну сведений о цели.
    pub name: String,
    /// Прицеп на сцепке: ключ тягача у того же владельца (протокол 25, №345/№347, #123). Призрак прицепа не бьётся о
    /// призрак тягача и не цель — как прицеп у оригинала (`InfoCone`, пространство тягача).
    pub towed_by: Option<u32>,
}

impl Outfit {
    /// Свёртка FNV-1a прототипа, частей (по порядку гнёзд) и их изменённых свойств.
    pub fn hash(proto: &str, parts: &[(String, String)], props: &[(String, Vec<(u8, f32)>)]) -> u32 {
        let mut h: u32 = 0x811C_9DC5;
        let mut eat = |b: &[u8]| {
            for &b in b.iter().chain(std::iter::once(&0)) {
                h ^= b as u32;
                h = h.wrapping_mul(0x0100_0193);
            }
        };
        eat(proto.as_bytes());
        for (slot, part) in parts {
            eat(slot.as_bytes());
            eat(part.as_bytes());
        }
        for (slot, values) in props {
            eat(slot.as_bytes());
            for (id, v) in values {
                eat(&[*id]);
                eat(&v.to_le_bytes());
            }
        }
        h
    }
}

/// Износ машины игрока (`MULTYPLAYER-TODO.md`): у призрака — те же разбитые меши, дым разрушенных групп и прочность
/// частей, что у владельца. Идёт при перемене (не чаще `WEAR_EVERY` шагов) и повтором.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Wear {
    pub id: NetId,
    pub key: u32,
    pub parts: Vec<WearPart>,
}

/// Износ одной части: гнездо, прочность, вариант каждой группы мешей (`breakage::Groups::variants`), дым разрушенных
/// групп (группа, эффект, место в осях части).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct WearPart {
    pub slot: String,
    pub durability: f32,
    pub variants: Vec<u8>,
    pub jaded: Vec<(u8, String, [f32; 3])>,
    /// Декали: сколько поставлено всего и последние (`decals::NET_RECENT`): номер, вид, меш, середина и нормаль в осях
    /// части. Призрак ставит те, что новее принятых.
    pub decal_seq: u32,
    pub decals: Vec<(u32, u16, u16, [f32; 6])>,
    /// Вмятины части (№108, `deform::Dents::list`) целиком: середина и вдавливание в осях части, радиус — в мм,
    /// складки — в тысячных. Призрак берёт список владельца как есть.
    pub dents: Vec<[i16; 14]>,
}

/// Урон по чужой машине: считает тот, кто стрелял, а применяет владелец машины (`Drive::hurt_unit`). Идёт с повторами,
/// приёмник отсекает повторы по `(from, seq)`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Damage {
    pub epoch: u32,
    /// Кто бил (подставляет хост по адресу).
    pub from: NetId,
    /// Чья машина и какая (ключ позы).
    pub to: NetId,
    pub key: u32,
    /// Чья машина била (ключ позы стрелка у `from`).
    pub by: u32,
    pub seq: u32,
    pub part: u16,
    pub raw: f32,
    /// Вид урона (`PIERCING`…) и чем (снаряд, волна).
    pub kind: u8,
    pub agent: u8,
    /// Куда попало — в осях машины-жертвы (точка, направление, нормаль): у владельца разбивается тот же меш
    /// (`VehiclePart::BreakModel`). Таран и вода — без точки.
    pub hit: Option<[f32; 9]>,
    /// Вид декали попадания (`decals::Catalog`, `DamageInfo::decalId`): владелец ставит ту же дырку.
    pub decal: Option<u16>,
}

/// Ключ урона по турели (`Damage::key`): этот бит и сетевой номер турели (`drive/netkeys.rs`, №221: не индекс
/// `Level::targets` — у хоста и гостя он разный). Турели живут у хоста — урон
/// гостя по ним идёт ему.
pub const TURRET_KEY: u32 = 1 << 30;
pub const ARM_LOAD_KEY: u32 = 1 << 29;
/// Ключ позы, снаряжения и урона прицепа игрока-гостя (у хоста прицеп — машина ИИ со своим ключом `номер + 1`), №344.
pub const TRAILER_KEY: u32 = 1 << 28;

/// Турелей в `Turrets` не больше стольких (рядом с гостями их единицы).
pub const MAX_TURRETS: usize = 64;

/// Турель хоста для гостей (`drive/ghosts.rs`): сетевой номер (`drive/netkeys.rs`), куда целится, стреляет ли, здоровье. Гость стреляет своей
/// копией туда же — вхолостую: по нему бьют пули хоста.
#[derive(Clone, Debug, PartialEq)]
pub struct TurretState {
    pub target: u32,
    pub aim: [f32; 3],
    pub firing: bool,
    pub health: f32,
}

/// Катсцена хоста: камера и что на панели. Пока она идёт, у гостей та же камера и та же панель, а машина стоит.
/// Сообщение панели — номером строки (`msg`, -1 — нет; у всех одна сборка и одни строки карты): гость берёт по нему
/// текст, портрет говорящего и голос; `text` — запасной, если строки у гостя нет. Прокрутка — номер и сколько едет.
#[derive(Clone, Debug, PartialEq)]
pub struct Cine {
    /// Шаг хоста (`sim::Net::steps`, протокол 24, №289): гость раскладывает позы камеры по времени хоста и рисует её
    /// плавно между ними, а не скачком на каждый пакет.
    pub step: u32,
    pub active: bool,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub zoom: f32,
    pub panel: bool,
    pub gui_hidden: bool,
    pub fade: Option<u8>,
    pub text: String,
    pub msg: i32,
    pub scroll_msg: i32,
    pub scroll_time: f32,
}

/// Хост едет на другую карту (`MULTYPLAYER-TODO.md`, «Переходы между картами»): ждёт у выезда, пока все игроки не
/// соберутся в круге `pos`/`radius`; `ready` — кто уже в нём, `go` — собрались (или переезд сюжетный), экран темнеет и
/// мир сменится. Пустая `map` — ожидание отменено.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct PassWait {
    pub map: String,
    pub pos: [f32; 3],
    pub radius: f32,
    pub ready: Vec<NetId>,
    pub go: bool,
    /// Кто начал переезд (решение пользователя 27.10.2026: сбор — у него, отменяет он); `None` — хост.
    pub initiator: Option<NetId>,
}

/// Хост: безопасная расстановка (`drive/netplace.rs`) — после сюжетной катсцены или телепорта хоста скриптом кому из
/// гостей куда встать: место на земле и курс в градусах. Номер отсекает повторы (хост шлёт трижды).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Place {
    pub seq: u32,
    pub spots: Vec<(NetId, [f32; 3], f32)>,
    /// Место поставил скрипт (триггер от лица гостя: разворот у закрытого выезда) — гость встаёт и с выключенным
    /// «Телепортироваться к хосту»; иначе это сбор к хосту на сюжетных моментах.
    pub forced: bool,
}

/// Хост: действие скриптов над миром (`drive/netops.rs`) — гость повторяет его у себя: постройки и люди скриптов, их
/// перемещения и анимации, снос и поломка, ломаемые объекты расстановки, музыка и эффекты скриптов. Номера объектов —
/// хоста. Идут потоком по порядку, с подтверждением (`Ops`, `OpsAck`).
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Spawn(Spawn),
    Move { id: i32, pos: [f32; 3], rot: [f32; 4] },
    Kill { id: i32 },
    /// `SetNodeAction`: действие анимации и начать ли его заново.
    Anim { id: i32, action: u16, restart: bool },
    /// `SetNextForAnimation`: после действия `action` — `next` (или ничего).
    Next { id: i32, action: u16, next: Option<u16> },
    /// `SetEnabled`/`SetDestroyed` ломаемого объекта из скрипта.
    Break { id: i32, destroyed: bool },
    /// Ломаемый объект расстановки сорван или убран (сетевой номер — `drive/netkeys.rs`, не индекс расстановки).
    Placement { index: u32, removed: bool },
    /// `PlayCustomMusic` (`None` — `StopPlayingCustomMusic`).
    Music(Option<String>),
    /// Сообщение панели из скрипта (`AddFadingMsg…`, `AddImportantFadingMsg…`): «Вы получили новое задание», сюжетные
    /// подсказки. Параметры — числа (`true`) или строки.
    Fading { important: bool, by_id: bool, text: String, params: Vec<(bool, String)> },
    /// Путь пешеходу (`SetWalkPathByName` — заменить, иначе `AddWalkPathByName` — добавить): дальше он идёт сам.
    WalkPath { id: i32, name: String, set: bool },
    /// Эффект скрипта (`CreateEffectTTLed`, `CreateEffectInsertedInRemove`): имя, место, сколько живёт.
    Effect { name: String, pos: [f32; 3], life: Option<f32> },
    /// Деньги игроку от скрипта хоста (`Player:AddMoney` > 0 — награды сюжетных и дополнительных квестов; issue #34:
    /// награда всем, списания — только у хоста): каждый гость — себе.
    Money { amount: i32 },
    /// Турель карты разрушена (сетевой номер — `drive/netkeys.rs`).
    Turret { target: u32 },
    /// Игрок `to` убил машину группировки `belong` — его охотам (`DynamicQuestManager::ConsiderPlayerKill`) и статистике.
    Credit { to: NetId, belong: i32 },
    BossIndicator { id: i32 },
    ArmState { id: i32, dir: [f32; 3], action: u16, elapsed: i32, exploded: u32, load: i32 },
    PlatformState { id: i32, pos: [f32; 3], rot: [f32; 4], action: u16, elapsed: i32, stage: i32, dead: bool },
    BossBar { status: Option<(String, String, f32, f32)> },
    /// Триггер, пересаживающий игрока, от лица гостя `to` — выполняет он сам (протокол 26, №346).
    RunTrigger { to: NetId, name: String },
}

/// Объект, который скрипт хоста поставил в мир (пустышка, узел, фонарь, ломаемый объект, человек катсцены).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Spawn {
    pub id: i32,
    pub parent: i32,
    pub proto: String,
    pub name: String,
    pub model: String,
    pub skin: u8,
    pub scale: f32,
    pub belong: i32,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
}

impl Default for Cine {
    fn default() -> Cine {
        Cine { step: 0, active: false, pos: [0.0; 3], rot: [0.0; 4], zoom: 0.0, panel: false, gui_hidden: false, fade: None, text: String::new(), msg: -1, scroll_msg: -1, scroll_time: 0.0 }
    }
}

/// Сообщение протокола.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Hello { version: u16, password: String, nick: String, id: NetId, avatar: String },
    /// Хост принял: слот, карта, игроки и номер действий скриптов, с которого гостю пойдут следующие (вход без снимка —
    /// прогон `--join`; снимок потом задаёт свой).
    Welcome { slot: u8, map: String, players: Vec<PlayerInfo>, ops: u32, epoch: u32, run: u64 },
    Reject { text: String },
    Pose(Pose),
    Joined(PlayerInfo),
    Left(PlayerInfo),
    Ping,
    Bye,
    Kick,
    Outfit(Outfit),
    Damage(Damage),
    DamageAck { epoch: u32, seq: u32 },
    Cine(Cine),
    Wear(Wear),
    /// Гость: пришлите снимок мира (повторяется, пока нет `SnapInfo`). Номер просьбы: новый — собрать мир заново
    /// (возрождение), тот же — `SnapInfo` потерялся.
    SnapReq { nonce: u32 },
    /// Хост: снимок готов, столько байт; последний номер действий скриптов, который он уже несёт.
    SnapInfo { nonce: u32, size: u32, ops: u32 },
    /// Гость: пришлите кусок номер `index`.
    SnapGet { nonce: u32, index: u32 },
    /// Хост: кусок снимка.
    SnapChunk { nonce: u32, index: u32, data: Vec<u8> },
    /// Хост: мир сменился (загрузил сейв, начал сначала после гибели) — на такой карте; гости берут снимок заново.
    /// Номер сброса отсекает повторы (хост шлёт трижды).
    WorldReset { epoch: u32, map: String, restore: bool, world_rev: u32 },
    /// Хост: кусок итога сюжета ревизии `rev` (`worldsync`, сжатый XML) — `index` из `total`. Повторяется, пока гость
    /// не подтвердит ревизию.
    World { rev: u32, index: u16, total: u16, data: Vec<u8> },
    /// Гость: ревизия итога принята целиком.
    WorldAck { rev: u32 },
    /// Гость: своя сделка на общих прилавках (`netshop::diff`) — хост применит; номер отсекает повторы.
    Trade { epoch: u32, seq: u32, data: Vec<u8> },
    TradeAck { epoch: u32, seq: u32 },
    /// Гость: держать предмет мастерской (сделка открыта) или отпустить (`None`).
    BusyReq { key: Option<crate::netshop::Key> },
    /// Хост: все замки — кто какой предмет держит, и отказы «предмета уже нет» (кому, на что).
    BusyList { locks: Vec<(NetId, crate::netshop::Key)>, refused: Vec<(NetId, crate::netshop::Key)> },
    /// Хост: ожидание у выезда (повторяется, пока идёт).
    PassWait(PassWait),
    /// Хост: гостям встать на эти места.
    Place(Place),
    /// Хост: действия скриптов с номера `first` подряд (на карте `map`); повторяются, пока гость не подтвердит.
    Ops { map: String, first: u32, ops: Vec<Op> },
    /// Гость: действия по номер `upto` включительно приняты.
    OpsAck { upto: u32 },
    /// Гость: сорвал или убрал ломаемый объект расстановки (сетевой номер) — хост сменит его у себя и разошлёт всем.
    Broke { index: u32, removed: bool },
    /// Хост: турели рядом с гостями — куда целятся, стреляют ли, здоровье (без повторов: идут потоком).
    Turrets(Vec<TurretState>),
    /// Хост: окно сообщения триггера, выполняемого от лица гостя `to` (выезд с карты, «Выехать?»): номер вопроса, текст,
    /// кнопки. Хост повторяет, пока не придёт ответ.
    Ask { to: NetId, seq: u32, text: String, buttons: u32 },
    /// Гость: ответ на вопрос `seq` (номер кнопки) — хосту с повторами.
    Answer { seq: u32, r: i32 },
    /// Гость пересел местным триггером в машину мира хоста (номер объекта): хост убирает свою (протокол 26, №346).
    Took { vehicle: i32 },
    /// Гость: начатый им переезд отменён (Esc) — хосту с повторами.
    PassCancel,
    /// Подготовка общего сохранения и ответ гостя с его личными данными.
    SaveRequest { epoch: u32, seq: u32, loading: bool },
    SavePart { epoch: u32, seq: u32, index: u16, total: u16, data: Vec<u8> },
    SaveAck { epoch: u32, seq: u32 },
    SaveRelease { epoch: u32, seq: u32 },
    SaveReleaseAck { epoch: u32, seq: u32 },
}

const T_HELLO: u8 = 1;
const T_WELCOME: u8 = 2;
const T_REJECT: u8 = 3;
const T_POSE: u8 = 4;
const T_JOINED: u8 = 5;
const T_LEFT: u8 = 6;
const T_PING: u8 = 7;
const T_BYE: u8 = 8;
const T_OUTFIT: u8 = 9;
const T_DAMAGE: u8 = 10;
const T_CINE: u8 = 11;
const T_SNAP_REQ: u8 = 12;
const T_SNAP_INFO: u8 = 13;
const T_SNAP_GET: u8 = 14;
const T_SNAP_CHUNK: u8 = 15;
const T_WORLD_RESET: u8 = 16;
const T_WORLD: u8 = 17;
const T_WORLD_ACK: u8 = 18;
const T_TRADE: u8 = 19;
const T_BUSY_REQ: u8 = 20;
const T_BUSY_LIST: u8 = 21;
const T_PASS_WAIT: u8 = 22;
const T_PLACE: u8 = 23;
const T_OPS: u8 = 24;
const T_OPS_ACK: u8 = 25;
const T_BROKE: u8 = 26;
const T_WEAR: u8 = 27;
const T_TURRETS: u8 = 28;
const T_ASK: u8 = 29;
const T_ANSWER: u8 = 30;
const T_PASS_CANCEL: u8 = 31;
const T_SAVE_REQUEST: u8 = 32;
const T_SAVE_PART: u8 = 33;
const T_SAVE_ACK: u8 = 34;
const T_SAVE_RELEASE: u8 = 35;
const T_SAVE_RELEASE_ACK: u8 = 36;
const T_TRADE_ACK: u8 = 37;
const T_DAMAGE_ACK: u8 = 38;
const T_TOOK: u8 = 39;
const T_KICK: u8 = 40;

/// Свойств одной части в `Outfit`, групп мешей и дымов в `Wear` — не больше стольких.
const MAX_PROPS: usize = 40;
const MAX_GROUPS: usize = 64;
/// Декалей части в одном износе — не больше (`decals::NET_RECENT`, с запасом).
const MAX_WEAR_DECALS: usize = 16;
/// Вмятин части в одном износе — не больше (`deform::MAX_DENTS`).
pub const MAX_WEAR_DENTS: usize = 24;

const OP_SPAWN: u8 = 1;
const OP_MOVE: u8 = 2;
const OP_KILL: u8 = 3;
const OP_ANIM: u8 = 4;
const OP_NEXT: u8 = 5;
const OP_BREAK: u8 = 6;
const OP_PLACEMENT: u8 = 7;
const OP_MUSIC: u8 = 8;
const OP_EFFECT: u8 = 9;
const OP_WALK_PATH: u8 = 10;
const OP_FADING: u8 = 11;
const OP_TURRET: u8 = 12;
const OP_CREDIT: u8 = 13;
const OP_MONEY: u8 = 14;
const OP_BOSS_INDICATOR: u8 = 15;
const OP_ARM_STATE: u8 = 16;
const OP_PLATFORM_STATE: u8 = 17;
const OP_BOSS_BAR: u8 = 18;
const OP_RUN_TRIGGER: u8 = 19;

/// Пакет действий скриптов — не больше стольких байт (и действий), чтобы пройти без дробления.
const OPS_BYTES: usize = 1100;
const OPS_PER_PACKET: usize = 255;
/// Сколько неподтверждённых действий хост помнит; как часто повторяет их.
const OPS_KEEP: usize = 8192;
const OPS_RETRY: Duration = Duration::from_millis(250);

/// Строку — не длиннее `max` байт, по границе символа.
fn clip(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut n = max;
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    &s[..n]
}

/// Ник для показа: без управляющих символов, не длиннее `NICK_CHARS`, не пустой.
pub fn clean_nick(s: &str) -> String {
    let nick: String = s.chars().filter(|c| !c.is_control()).take(NICK_CHARS).collect();
    let nick = nick.trim().to_string();
    if nick.is_empty() { "Игрок".to_string() } else { nick }
}

struct Out(Vec<u8>);

impl Out {
    fn new(kind: u8) -> Out {
        Out(vec![MAGIC[0], MAGIC[1], kind])
    }
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) { self.0.extend_from_slice(&v.to_le_bytes()); }
    fn f32(&mut self, v: f32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f32s(&mut self, v: &[f32]) {
        for &x in v {
            self.f32(x);
        }
    }
    /// Строка: байт длины (до 255) и UTF-8.
    fn str(&mut self, s: &str) {
        let s = clip(s, 255);
        self.u8(s.len() as u8);
        self.0.extend_from_slice(s.as_bytes());
    }
    fn id(&mut self, id: NetId) {
        self.0.extend_from_slice(&id.0);
    }
    /// Длинная строка: два байта длины (до `max`).
    fn text(&mut self, s: &str, max: usize) {
        let s = clip(s, max);
        self.u16(s.len() as u16);
        self.0.extend_from_slice(s.as_bytes());
    }
    fn key(&mut self, k: &crate::netshop::Key) {
        self.u32(k.building as u32);
        self.u8(k.counter);
        self.u16(k.x as i16 as u16);
        self.u16(k.y as i16 as u16);
        self.str(&k.proto);
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn op(&mut self, op: &Op) {
        match op {
            Op::Spawn(s) => {
                self.u8(OP_SPAWN);
                self.i32(s.id);
                self.i32(s.parent);
                self.str(&s.proto);
                self.str(&s.name);
                self.str(&s.model);
                self.u8(s.skin);
                self.f32(s.scale);
                self.i32(s.belong);
                self.f32s(&s.pos);
                self.f32s(&s.rot);
            }
            Op::Move { id, pos, rot } => {
                self.u8(OP_MOVE);
                self.i32(*id);
                self.f32s(pos);
                self.f32s(rot);
            }
            Op::Kill { id } => {
                self.u8(OP_KILL);
                self.i32(*id);
            }
            Op::Anim { id, action, restart } => {
                self.u8(OP_ANIM);
                self.i32(*id);
                self.u16(*action);
                self.u8(*restart as u8);
            }
            Op::Next { id, action, next } => {
                self.u8(OP_NEXT);
                self.i32(*id);
                self.u16(*action);
                self.u16(next.map_or(u16::MAX, |n| n.min(u16::MAX - 1)));
            }
            Op::Break { id, destroyed } => {
                self.u8(OP_BREAK);
                self.i32(*id);
                self.u8(*destroyed as u8);
            }
            Op::Placement { index, removed } => {
                self.u8(OP_PLACEMENT);
                self.u32(*index);
                self.u8(*removed as u8);
            }
            Op::Music(name) => {
                self.u8(OP_MUSIC);
                self.u8(name.is_some() as u8);
                if let Some(n) = name {
                    self.str(n);
                }
            }
            Op::Fading { important, by_id, text, params } => {
                self.u8(OP_FADING);
                self.u8(*important as u8 | (*by_id as u8) << 1);
                self.text(text, 1024);
                self.u8(params.len().min(16) as u8);
                for (num, p) in params.iter().take(16) {
                    self.u8(*num as u8);
                    self.str(p);
                }
            }
            Op::WalkPath { id, name, set } => {
                self.u8(OP_WALK_PATH);
                self.i32(*id);
                self.str(name);
                self.u8(*set as u8);
            }
            Op::Effect { name, pos, life } => {
                self.u8(OP_EFFECT);
                self.str(name);
                self.f32s(pos);
                self.f32(life.unwrap_or(-1.0));
            }
            Op::Turret { target } => {
                self.u8(OP_TURRET);
                self.u32(*target);
            }
            Op::Credit { to, belong } => {
                self.u8(OP_CREDIT);
                self.id(*to);
                self.i32(*belong);
            }
            Op::Money { amount } => {
                self.u8(OP_MONEY);
                self.i32(*amount);
            }
            Op::BossIndicator { id } => { self.u8(OP_BOSS_INDICATOR); self.i32(*id); }
            Op::ArmState { id, dir, action, elapsed, exploded, load } => {
                self.u8(OP_ARM_STATE); self.i32(*id); self.f32s(dir); self.u16(*action); self.i32(*elapsed); self.u32(*exploded); self.i32(*load);
            }
            Op::PlatformState { id, pos, rot, action, elapsed, stage, dead } => {
                self.u8(OP_PLATFORM_STATE); self.i32(*id); self.f32s(pos); self.f32s(rot); self.u16(*action); self.i32(*elapsed); self.i32(*stage); self.u8(*dead as u8);
            }
            Op::BossBar { status } => {
                self.u8(OP_BOSS_BAR); self.u8(status.is_some() as u8);
                if let Some((prototype, name, cur, max)) = status { self.str(prototype); self.str(name); self.f32(*cur); self.f32(*max); }
            }
            Op::RunTrigger { to, name } => { self.u8(OP_RUN_TRIGGER); self.id(*to); self.str(name); }
        }
    }
    fn player(&mut self, p: &PlayerInfo) {
        self.u8(p.slot);
        self.id(p.id);
        self.str(&p.nick);
        self.str(&p.avatar);
    }
}

struct In<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.p..self.p.checked_add(n)?)?;
        self.p += n;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> { Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?)) }
    /// Число с плавающей точкой: `NaN` и бесконечность в физику не пускаем.
    fn f32(&mut self) -> Option<f32> {
        let v = f32::from_le_bytes(self.take(4)?.try_into().ok()?);
        v.is_finite().then_some(v)
    }
    fn f32s<const N: usize>(&mut self) -> Option<[f32; N]> {
        let mut a = [0.0; N];
        for x in &mut a {
            *x = self.f32()?;
        }
        Some(a)
    }
    fn str(&mut self) -> Option<String> {
        let n = self.u8()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }
    fn text(&mut self) -> Option<String> {
        let n = self.u16()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }
    fn flag(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
    fn id(&mut self) -> Option<NetId> {
        let b = self.take(4)?;
        b.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()).then(|| NetId([b[0], b[1], b[2], b[3]]))
    }
    fn key(&mut self) -> Option<crate::netshop::Key> {
        let building = self.u32()? as i32;
        let counter = self.u8()?;
        let x = self.u16()? as i16 as i32;
        let y = self.u16()? as i16 as i32;
        Some(crate::netshop::Key { building, counter, x, y, proto: self.str()? })
    }
    fn i32(&mut self) -> Option<i32> {
        self.take(4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn op(&mut self) -> Option<Op> {
        Some(match self.u8()? {
            OP_SPAWN => Op::Spawn(Spawn {
                id: self.i32()?,
                parent: self.i32()?,
                proto: self.str()?,
                name: self.str()?,
                model: self.str()?,
                skin: self.u8()?,
                scale: self.f32()?,
                belong: self.i32()?,
                pos: self.f32s()?,
                rot: self.f32s()?,
            }),
            OP_MOVE => Op::Move { id: self.i32()?, pos: self.f32s()?, rot: self.f32s()? },
            OP_KILL => Op::Kill { id: self.i32()? },
            OP_ANIM => Op::Anim { id: self.i32()?, action: self.u16()?, restart: self.flag()? },
            OP_NEXT => {
                let (id, action, next) = (self.i32()?, self.u16()?, self.u16()?);
                Op::Next { id, action, next: (next != u16::MAX).then_some(next) }
            }
            OP_BREAK => Op::Break { id: self.i32()?, destroyed: self.flag()? },
            OP_PLACEMENT => Op::Placement { index: self.u32()?, removed: self.flag()? },
            OP_MUSIC => Op::Music(if self.flag()? { Some(self.str()?) } else { None }),
            OP_FADING => {
                let flags = self.u8()?;
                let text = self.text()?;
                let n = self.u8()? as usize;
                if n > 16 {
                    return None;
                }
                let mut params = Vec::with_capacity(n);
                for _ in 0..n {
                    let num = self.flag()?;
                    params.push((num, self.str()?));
                }
                Op::Fading { important: flags & 1 != 0, by_id: flags & 2 != 0, text, params }
            }
            OP_WALK_PATH => Op::WalkPath { id: self.i32()?, name: self.str()?, set: self.flag()? },
            OP_EFFECT => {
                let (name, pos, life) = (self.str()?, self.f32s()?, self.f32()?);
                Op::Effect { name, pos, life: (life >= 0.0).then_some(life) }
            }
            OP_TURRET => Op::Turret { target: self.u32()? },
            OP_CREDIT => Op::Credit { to: self.id()?, belong: self.i32()? },
            OP_MONEY => Op::Money { amount: self.i32()? },
            OP_BOSS_INDICATOR => Op::BossIndicator { id: self.i32()? },
            OP_ARM_STATE => Op::ArmState { id: self.i32()?, dir: self.f32s()?, action: self.u16()?, elapsed: self.i32()?, exploded: self.u32()?, load: self.i32()? },
            OP_PLATFORM_STATE => Op::PlatformState { id: self.i32()?, pos: self.f32s()?, rot: self.f32s()?, action: self.u16()?, elapsed: self.i32()?, stage: self.i32()?, dead: self.flag()? },
            OP_RUN_TRIGGER => Op::RunTrigger { to: self.id()?, name: self.str()? },
            OP_BOSS_BAR => Op::BossBar { status: if self.flag()? { Some((self.str()?, self.str()?, self.f32()?, self.f32()?)) } else { None } },
            _ => return None,
        })
    }
    fn player(&mut self) -> Option<PlayerInfo> {
        let slot = self.u8()?;
        let id = self.id()?;
        let nick = self.str()?;
        Some(PlayerInfo { slot, id, nick, avatar: self.str()? })
    }
}

impl Message {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Message::Hello { version, password, nick, id, avatar } => {
                let mut o = Out::new(T_HELLO);
                o.u16(*version);
                o.id(*id);
                o.str(password);
                o.str(nick);
                o.str(avatar);
                o.0
            }
            Message::Welcome { slot, map, players, ops, epoch, run } => {
                let mut o = Out::new(T_WELCOME);
                o.u8(*slot);
                o.str(map);
                o.u8(players.len().min(MAX_PLAYERS) as u8);
                for p in players.iter().take(MAX_PLAYERS) {
                    o.player(p);
                }
                o.u32(*ops);
                o.u32(*epoch);
                o.u64(*run);
                o.0
            }
            Message::Reject { text } => {
                let mut o = Out::new(T_REJECT);
                o.str(text);
                o.0
            }
            Message::Pose(p) => {
                let mut o = Out::new(T_POSE);
                o.id(p.id);
                o.u32(p.key);
                o.u32(p.step);
                o.str(&p.proto);
                o.str(&p.map);
                o.f32s(&p.pos);
                o.f32s(&p.rot);
                o.f32s(&p.vel);
                o.f32s(&p.ang);
                o.f32(p.health);
                o.f32s(&p.armor);
                o.u8(p.alive as u8);
                o.u32(p.belong as u32);
                o.f32(p.steer);
                o.u8(p.damage);
                o.u16(p.fire);
                o.u32(p.outfit);
                o.u8(p.aim.is_some() as u8);
                if let Some(a) = &p.aim {
                    o.f32s(a);
                }
                o.u8(p.lights as u8 | (p.horn as u8) << 1 | (p.cam.is_some() as u8) << 2 | (p.braking as u8) << 3);
                if let Some((at, dir)) = &p.cam {
                    o.f32s(at);
                    o.f32s(dir);
                }
                o.0
            }
            Message::Outfit(f) => {
                let mut o = Out::new(T_OUTFIT);
                o.id(f.id);
                o.u32(f.key);
                o.i32(f.entity);
                o.str(&f.proto);
                o.u8(f.parts.len().min(MAX_PARTS) as u8);
                for (slot, part) in f.parts.iter().take(MAX_PARTS) {
                    o.str(slot);
                    o.str(part);
                }
                o.u8(f.props.len().min(MAX_PARTS) as u8);
                for (slot, values) in f.props.iter().take(MAX_PARTS) {
                    o.str(slot);
                    o.u8(values.len().min(MAX_PROPS) as u8);
                    for (id, v) in values.iter().take(MAX_PROPS) {
                        o.u8(*id);
                        o.f32(*v);
                    }
                }
                o.i32(f.skin);
                o.str(&f.name);
                o.u32(f.towed_by.unwrap_or(u32::MAX));
                o.0
            }
            Message::Wear(w) => {
                let mut o = Out::new(T_WEAR);
                o.id(w.id);
                o.u32(w.key);
                o.u8(w.parts.len().min(MAX_PARTS) as u8);
                for p in w.parts.iter().take(MAX_PARTS) {
                    o.str(&p.slot);
                    o.f32(p.durability);
                    o.u8(p.variants.len().min(MAX_GROUPS) as u8);
                    for &v in p.variants.iter().take(MAX_GROUPS) {
                        o.u8(v);
                    }
                    o.u8(p.jaded.len().min(MAX_GROUPS) as u8);
                    for (g, name, at) in p.jaded.iter().take(MAX_GROUPS) {
                        o.u8(*g);
                        o.str(name);
                        o.f32s(at);
                    }
                    o.u32(p.decal_seq);
                    o.u8(p.decals.len().min(MAX_WEAR_DECALS) as u8);
                    for (seq, id, mesh, at) in p.decals.iter().take(MAX_WEAR_DECALS) {
                        o.u32(*seq);
                        o.u16(*id);
                        o.u16(*mesh);
                        o.f32s(at);
                    }
                    o.u8(p.dents.len().min(MAX_WEAR_DENTS) as u8);
                    for d in p.dents.iter().take(MAX_WEAR_DENTS) {
                        for &v in d {
                            o.u16(v as u16);
                        }
                    }
                }
                o.0
            }
            Message::Damage(d) => {
                let mut o = Out::new(T_DAMAGE);
                o.u32(d.epoch);
                o.id(d.from);
                o.id(d.to);
                o.u32(d.key);
                o.u32(d.by);
                o.u32(d.seq);
                o.u16(d.part);
                o.f32(d.raw);
                o.u8(d.kind);
                o.u8(d.agent);
                o.u8(d.hit.is_some() as u8);
                if let Some(h) = &d.hit {
                    o.f32s(h);
                }
                o.u16(d.decal.unwrap_or(u16::MAX));
                o.0
            }
            Message::DamageAck { epoch, seq } => { let mut o = Out::new(T_DAMAGE_ACK); o.u32(*epoch); o.u32(*seq); o.0 }
            Message::Cine(c) => {
                let mut o = Out::new(T_CINE);
                o.u32(c.step);
                o.u8(c.active as u8);
                o.f32s(&c.pos);
                o.f32s(&c.rot);
                o.f32(c.zoom);
                o.u8(c.panel as u8);
                o.u8(c.gui_hidden as u8);
                o.u8(c.fade.is_some() as u8);
                o.u8(c.fade.unwrap_or(0));
                o.text(&c.text, 1000);
                o.u32(c.msg as u32);
                o.u32(c.scroll_msg as u32);
                o.f32(c.scroll_time);
                o.0
            }
            Message::Joined(p) => {
                let mut o = Out::new(T_JOINED);
                o.player(p);
                o.0
            }
            Message::Left(p) => {
                let mut o = Out::new(T_LEFT);
                o.player(p);
                o.0
            }
            Message::Ping => Out::new(T_PING).0,
            Message::Bye => Out::new(T_BYE).0,
            Message::Kick => Out::new(T_KICK).0,
            Message::SnapReq { nonce } => {
                let mut o = Out::new(T_SNAP_REQ);
                o.u32(*nonce);
                o.0
            }
            Message::SnapInfo { nonce, size, ops } => {
                let mut o = Out::new(T_SNAP_INFO);
                o.u32(*nonce);
                o.u32(*size);
                o.u32(*ops);
                o.0
            }
            Message::WorldReset { epoch, map, restore, world_rev } => {
                let mut o = Out::new(T_WORLD_RESET);
                o.u32(*epoch);
                o.str(map);
                o.u8(*restore as u8);
                o.u32(*world_rev);
                o.0
            }
            Message::SnapGet { nonce, index } => {
                let mut o = Out::new(T_SNAP_GET);
                o.u32(*nonce);
                o.u32(*index);
                o.0
            }
            Message::SnapChunk { nonce, index, data } => {
                let mut o = Out::new(T_SNAP_CHUNK);
                o.u32(*nonce);
                o.u32(*index);
                let data = &data[..data.len().min(SNAP_CHUNK)];
                o.u16(data.len() as u16);
                o.0.extend_from_slice(data);
                o.0
            }
            Message::World { rev, index, total, data } => {
                let mut o = Out::new(T_WORLD);
                o.u32(*rev);
                o.u16(*index);
                o.u16(*total);
                let data = &data[..data.len().min(SNAP_CHUNK)];
                o.u16(data.len() as u16);
                o.0.extend_from_slice(data);
                o.0
            }
            Message::WorldAck { rev } => {
                let mut o = Out::new(T_WORLD_ACK);
                o.u32(*rev);
                o.0
            }
            Message::Trade { epoch, seq, data } => {
                let mut o = Out::new(T_TRADE);
                o.u32(*epoch);
                o.u32(*seq);
                let data = &data[..data.len().min(TRADE_MAX)];
                o.u16(data.len() as u16);
                o.0.extend_from_slice(data);
                o.0
            }
            Message::TradeAck { epoch, seq } => { let mut o = Out::new(T_TRADE_ACK); o.u32(*epoch); o.u32(*seq); o.0 }
            Message::BusyReq { key } => {
                let mut o = Out::new(T_BUSY_REQ);
                o.u8(key.is_some() as u8);
                if let Some(k) = key {
                    o.key(k);
                }
                o.0
            }
            Message::BusyList { locks, refused } => {
                let mut o = Out::new(T_BUSY_LIST);
                for list in [locks, refused] {
                    let list = &list[..list.len().min(MAX_PLAYERS)];
                    o.u8(list.len() as u8);
                    for (id, k) in list {
                        o.id(*id);
                        o.key(k);
                    }
                }
                o.0
            }
            Message::PassWait(p) => {
                let mut o = Out::new(T_PASS_WAIT);
                o.str(&p.map);
                o.f32s(&p.pos);
                o.f32(p.radius);
                let ready = &p.ready[..p.ready.len().min(MAX_PLAYERS)];
                o.u8(ready.len() as u8);
                for id in ready {
                    o.id(*id);
                }
                o.u8(p.go as u8);
                match p.initiator {
                    Some(id) => {
                        o.u8(1);
                        o.id(id);
                    }
                    None => o.u8(0),
                }
                o.0
            }
            Message::Place(p) => {
                let mut o = Out::new(T_PLACE);
                o.u32(p.seq);
                let spots = &p.spots[..p.spots.len().min(MAX_PLAYERS)];
                o.u8(spots.len() as u8);
                for (id, pos, yaw) in spots {
                    o.id(*id);
                    o.f32s(pos);
                    o.f32(*yaw);
                }
                o.u8(p.forced as u8);
                o.0
            }
            Message::Ops { map, first, ops } => {
                let mut o = Out::new(T_OPS);
                o.str(map);
                o.u32(*first);
                let ops = &ops[..ops.len().min(OPS_PER_PACKET)];
                o.u8(ops.len() as u8);
                for op in ops {
                    o.op(op);
                }
                o.0
            }
            Message::OpsAck { upto } => {
                let mut o = Out::new(T_OPS_ACK);
                o.u32(*upto);
                o.0
            }
            Message::Broke { index, removed } => {
                let mut o = Out::new(T_BROKE);
                o.u32(*index);
                o.u8(*removed as u8);
                o.0
            }
            Message::Ask { to, seq, text, buttons } => {
                let mut o = Out::new(T_ASK);
                o.id(*to);
                o.u32(*seq);
                o.text(text, 1000);
                o.u32(*buttons);
                o.0
            }
            Message::Took { vehicle } => {
                let mut o = Out::new(T_TOOK);
                o.i32(*vehicle);
                o.0
            }
            Message::Answer { seq, r } => {
                let mut o = Out::new(T_ANSWER);
                o.u32(*seq);
                o.i32(*r);
                o.0
            }
            Message::PassCancel => Out::new(T_PASS_CANCEL).0,
            Message::SaveRequest { epoch, seq, loading } => {
                let mut o = Out::new(T_SAVE_REQUEST);
                o.u32(*epoch); o.u32(*seq); o.u8(*loading as u8); o.0
            }
            Message::SaveAck { epoch, seq } | Message::SaveRelease { epoch, seq } | Message::SaveReleaseAck { epoch, seq } => {
                let kind = match self { Message::SaveAck { .. } => T_SAVE_ACK, Message::SaveRelease { .. } => T_SAVE_RELEASE, _ => T_SAVE_RELEASE_ACK };
                let mut o = Out::new(kind);
                o.u32(*epoch); o.u32(*seq);
                o.0
            }
            Message::SavePart { epoch, seq, index, total, data } => {
                let mut o = Out::new(T_SAVE_PART);
                o.u32(*epoch); o.u32(*seq); o.u16(*index); o.u16(*total);
                let data = &data[..data.len().min(SNAP_CHUNK)];
                o.u16(data.len() as u16); o.0.extend_from_slice(data); o.0
            }
            Message::Turrets(list) => {
                let mut o = Out::new(T_TURRETS);
                o.u8(list.len().min(MAX_TURRETS) as u8);
                for t in list.iter().take(MAX_TURRETS) {
                    o.u32(t.target);
                    o.f32s(&t.aim);
                    o.u8(t.firing as u8);
                    o.f32(t.health);
                }
                o.0
            }
        }
    }

    /// Разбор пакета; чужой, обрезанный или с лишним хвостом — `None`.
    pub fn decode(b: &[u8]) -> Option<Message> {
        if b.len() < 3 || b[..2] != MAGIC {
            return None;
        }
        let mut i = In { b, p: 3 };
        let msg = match b[2] {
            T_HELLO => {
                let version = i.u16()?;
                let id = i.id()?;
                let password = i.str()?;
                let nick = i.str()?;
                Message::Hello { version, password, nick, id, avatar: i.str()? }
            }
            T_WELCOME => {
                let slot = i.u8()?;
                let map = i.str()?;
                let n = i.u8()? as usize;
                if n > MAX_PLAYERS {
                    return None;
                }
                let mut players = Vec::with_capacity(n);
                for _ in 0..n {
                    players.push(i.player()?);
                }
                Message::Welcome { slot, map, players, ops: i.u32()?, epoch: i.u32()?, run: i.u64()? }
            }
            T_REJECT => Message::Reject { text: i.str()? },
            T_POSE => {
                let id = i.id()?;
                let key = i.u32()?;
                let step = i.u32()?;
                let proto = i.str()?;
                let map = i.str()?;
                let pos = i.f32s()?;
                let rot = i.f32s()?;
                let vel = i.f32s()?;
                let ang = i.f32s()?;
                let health = i.f32()?;
                let armor = i.f32s()?;
                let alive = i.flag()?;
                let belong = i.u32()? as i32;
                let steer = i.f32()?;
                let damage = i.u8()?;
                let fire = i.u16()?;
                let outfit = i.u32()?;
                let aim = if i.flag()? { Some(i.f32s()?) } else { None };
                let flags = i.u8()?;
                let cam = if flags & 4 != 0 { Some((i.f32s()?, i.f32s()?)) } else { None };
                Message::Pose(Pose { id, key, step, proto, map, pos, rot, vel, ang, health, armor, alive, belong, steer, damage, fire, outfit, aim, lights: flags & 1 != 0, horn: flags & 2 != 0, cam, braking: flags & 8 != 0 })
            }
            T_OUTFIT => {
                let id = i.id()?;
                let key = i.u32()?;
                let entity = i.i32()?;
                let proto = i.str()?;
                let n = i.u8()? as usize;
                if n > MAX_PARTS {
                    return None;
                }
                let mut parts = Vec::with_capacity(n);
                for _ in 0..n {
                    let slot = i.str()?;
                    parts.push((slot, i.str()?));
                }
                let n = i.u8()? as usize;
                if n > MAX_PARTS {
                    return None;
                }
                let mut props = Vec::with_capacity(n);
                for _ in 0..n {
                    let slot = i.str()?;
                    let m = i.u8()? as usize;
                    if m > MAX_PROPS {
                        return None;
                    }
                    let mut values = Vec::with_capacity(m);
                    for _ in 0..m {
                        let id = i.u8()?;
                        values.push((id, i.f32()?));
                    }
                    props.push((slot, values));
                }
                let (skin, name) = (i.i32()?, i.str()?);
                let towed_by = Some(i.u32()?).filter(|&k| k != u32::MAX);
                Message::Outfit(Outfit { id, key, entity, proto, parts, props, skin, name, towed_by })
            }
            T_WEAR => {
                let id = i.id()?;
                let key = i.u32()?;
                let n = i.u8()? as usize;
                if n > MAX_PARTS {
                    return None;
                }
                let mut parts = Vec::with_capacity(n);
                for _ in 0..n {
                    let slot = i.str()?;
                    let durability = i.f32()?;
                    let m = i.u8()? as usize;
                    if m > MAX_GROUPS {
                        return None;
                    }
                    let variants = i.take(m)?.to_vec();
                    let m = i.u8()? as usize;
                    if m > MAX_GROUPS {
                        return None;
                    }
                    let mut jaded = Vec::with_capacity(m);
                    for _ in 0..m {
                        let g = i.u8()?;
                        let name = i.str()?;
                        jaded.push((g, name, i.f32s()?));
                    }
                    let decal_seq = i.u32()?;
                    let m = i.u8()? as usize;
                    if m > MAX_WEAR_DECALS {
                        return None;
                    }
                    let mut decals = Vec::with_capacity(m);
                    for _ in 0..m {
                        decals.push((i.u32()?, i.u16()?, i.u16()?, i.f32s()?));
                    }
                    let m = i.u8()? as usize;
                    if m > MAX_WEAR_DENTS {
                        return None;
                    }
                    let mut dents = Vec::with_capacity(m);
                    for _ in 0..m {
                        let mut d = [0i16; 14];
                        for v in &mut d {
                            *v = i.u16()? as i16;
                        }
                        dents.push(d);
                    }
                    parts.push(WearPart { slot, durability, variants, jaded, decal_seq, decals, dents });
                }
                Message::Wear(Wear { id, key, parts })
            }
            T_DAMAGE => {
                let epoch = i.u32()?;
                let from = i.id()?;
                let to = i.id()?;
                let key = i.u32()?;
                let by = i.u32()?;
                let seq = i.u32()?;
                let part = i.u16()?;
                let raw = i.f32()?;
                let kind = i.u8()?;
                let agent = i.u8()?;
                let hit = if i.flag()? { Some(i.f32s()?) } else { None };
                let decal = Some(i.u16()?).filter(|&d| d != u16::MAX);
                Message::Damage(Damage { epoch, from, to, key, by, seq, part, raw, kind, agent, hit, decal })
            }
            T_DAMAGE_ACK => Message::DamageAck { epoch: i.u32()?, seq: i.u32()? },
            T_CINE => {
                let step = i.u32()?;
                let active = i.flag()?;
                let pos = i.f32s()?;
                let rot = i.f32s()?;
                let zoom = i.f32()?;
                let panel = i.flag()?;
                let gui_hidden = i.flag()?;
                let has_fade = i.flag()?;
                let fade = i.u8()?;
                let text = i.text()?;
                let msg = i.u32()? as i32;
                let scroll_msg = i.u32()? as i32;
                let scroll_time = i.f32()?;
                Message::Cine(Cine { step, active, pos, rot, zoom, panel, gui_hidden, fade: has_fade.then_some(fade), text, msg, scroll_msg, scroll_time })
            }
            T_JOINED => Message::Joined(i.player()?),
            T_LEFT => Message::Left(i.player()?),
            T_PING => Message::Ping,
            T_BYE => Message::Bye,
            T_KICK => Message::Kick,
            T_SNAP_REQ => Message::SnapReq { nonce: i.u32()? },
            T_SNAP_INFO => Message::SnapInfo { nonce: i.u32()?, size: i.u32()?, ops: i.u32()? },
            T_SNAP_GET => Message::SnapGet { nonce: i.u32()?, index: i.u32()? },
            T_WORLD_RESET => {
                let epoch = i.u32()?;
                Message::WorldReset { epoch, map: i.str()?, restore: i.flag()?, world_rev: i.u32()? }
            }
            T_SNAP_CHUNK => {
                let nonce = i.u32()?;
                let index = i.u32()?;
                let n = i.u16()? as usize;
                if n > SNAP_CHUNK {
                    return None;
                }
                Message::SnapChunk { nonce, index, data: i.take(n)?.to_vec() }
            }
            T_WORLD => {
                let rev = i.u32()?;
                let index = i.u16()?;
                let total = i.u16()?;
                let n = i.u16()? as usize;
                if n > SNAP_CHUNK || total == 0 || index >= total || total as usize > WORLD_MAX_CHUNKS {
                    return None;
                }
                Message::World { rev, index, total, data: i.take(n)?.to_vec() }
            }
            T_WORLD_ACK => Message::WorldAck { rev: i.u32()? },
            T_TRADE => {
                let epoch = i.u32()?;
                let seq = i.u32()?;
                let n = i.u16()? as usize;
                if n > TRADE_MAX {
                    return None;
                }
                Message::Trade { epoch, seq, data: i.take(n)?.to_vec() }
            }
            T_TRADE_ACK => Message::TradeAck { epoch: i.u32()?, seq: i.u32()? },
            T_BUSY_REQ => Message::BusyReq { key: if i.flag()? { Some(i.key()?) } else { None } },
            T_BUSY_LIST => {
                let mut lists = [Vec::new(), Vec::new()];
                for list in &mut lists {
                    let n = i.u8()? as usize;
                    if n > MAX_PLAYERS {
                        return None;
                    }
                    for _ in 0..n {
                        let id = i.id()?;
                        list.push((id, i.key()?));
                    }
                }
                let [locks, refused] = lists;
                Message::BusyList { locks, refused }
            }
            T_PASS_WAIT => {
                let map = i.str()?;
                let pos = i.f32s()?;
                let radius = i.f32()?;
                let n = i.u8()? as usize;
                if n > MAX_PLAYERS {
                    return None;
                }
                let mut ready = Vec::with_capacity(n);
                for _ in 0..n {
                    ready.push(i.id()?);
                }
                let go = i.flag()?;
                let initiator = if i.flag()? { Some(i.id()?) } else { None };
                Message::PassWait(PassWait { map, pos, radius, ready, go, initiator })
            }
            T_PLACE => {
                let seq = i.u32()?;
                let n = i.u8()? as usize;
                if n > MAX_PLAYERS {
                    return None;
                }
                let mut spots = Vec::with_capacity(n);
                for _ in 0..n {
                    let id = i.id()?;
                    let pos = i.f32s()?;
                    spots.push((id, pos, i.f32()?));
                }
                Message::Place(Place { seq, spots, forced: i.flag()? })
            }
            T_OPS => {
                let map = i.str()?;
                let first = i.u32()?;
                let n = i.u8()? as usize;
                let mut ops = Vec::with_capacity(n);
                for _ in 0..n {
                    ops.push(i.op()?);
                }
                Message::Ops { map, first, ops }
            }
            T_OPS_ACK => Message::OpsAck { upto: i.u32()? },
            T_BROKE => Message::Broke { index: i.u32()?, removed: i.flag()? },
            T_ASK => Message::Ask { to: i.id()?, seq: i.u32()?, text: i.text()?, buttons: i.u32()? },
            T_ANSWER => Message::Answer { seq: i.u32()?, r: i.i32()? },
            T_TOOK => Message::Took { vehicle: i.i32()? },
            T_PASS_CANCEL => Message::PassCancel,
            T_SAVE_REQUEST => Message::SaveRequest { epoch: i.u32()?, seq: i.u32()?, loading: i.flag()? },
            T_SAVE_ACK => Message::SaveAck { epoch: i.u32()?, seq: i.u32()? },
            T_SAVE_RELEASE => Message::SaveRelease { epoch: i.u32()?, seq: i.u32()? },
            T_SAVE_RELEASE_ACK => Message::SaveReleaseAck { epoch: i.u32()?, seq: i.u32()? },
            T_SAVE_PART => {
                let epoch = i.u32()?; let seq = i.u32()?; let index = i.u16()?; let total = i.u16()?; let n = i.u16()? as usize;
                if n > SNAP_CHUNK || total == 0 || index >= total || total as usize > WORLD_MAX_CHUNKS { return None; }
                Message::SavePart { epoch, seq, index, total, data: i.take(n)?.to_vec() }
            }
            T_TURRETS => {
                let n = i.u8()? as usize;
                if n > MAX_TURRETS {
                    return None;
                }
                let mut list = Vec::with_capacity(n);
                for _ in 0..n {
                    list.push(TurretState { target: i.u32()?, aim: i.f32s()?, firing: i.flag()?, health: i.f32()? });
                }
                Message::Turrets(list)
            }
            _ => return None,
        };
        (i.p == b.len()).then_some(msg)
    }
}

/// Почему игрок или хост пропал (№285: текст сообщения — у получателя, в его строках).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gone {
    /// Ушёл сам (`Bye`).
    Quit,
    Kicked,
    /// Замолчал дольше тайм-аута.
    Timeout,
}

/// Что сессия сообщает игре на очередном `poll`.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Клиент: хост принял (`Welcome`) — свой слот, карта хоста, все игроки (в том числе мы).
    Connected { slot: u8, map: String, players: Vec<PlayerInfo> },
    /// Присоединился игрок (у хоста — клиент, у клиента — другой клиент).
    Joined(PlayerInfo),
    /// Игрок ушёл: `Bye` (`Gone::Quit`) или тайм-аут (`Gone::Timeout`; у гостя о другом госте — всегда `Quit`).
    Left(PlayerInfo, Gone),
    /// Клиент: хост отказал (текст отказа).
    Rejected(String),
    /// Клиент: хоста больше нет (его `Bye` или тайм-аут).
    Disconnected(Gone),
    /// Поза чужого игрока (id — владелец, подставлен хостом, подделать нельзя).
    Pose(Pose),
    /// Снаряжение чужой машины.
    Outfit(Outfit),
    /// Износ чужой машины.
    Wear(Wear),
    /// Урон по своей машине (`key`) от чужого выстрела — применить.
    Damage(Damage),
    /// Клиент: катсцена хоста.
    Cine(Cine),
    /// Хост: игрок просит снимок мира — собрать (`offer_snapshot`).
    SnapshotWanted(NetId),
    /// Клиент: снимок мира принят целиком.
    Snapshot(Vec<u8>),
    /// Клиент: хост сменил мир (на этой карте) — взять снимок заново.
    WorldReset(String, bool),
    /// Клиент: итог сюжета хоста (`worldsync::unpack`) — наложить на свой мир.
    World(Vec<u8>),
    /// Хост: сделка гостя на общих прилавках (`netshop::apply_trade`).
    Trade(NetId, Vec<u8>),
    /// Хост: гость просит замок предмета мастерской или отпускает свой.
    BusyReq(NetId, Option<crate::netshop::Key>),
    /// Клиент: таблица замков хоста и отказы.
    BusyList(Vec<(NetId, crate::netshop::Key)>, Vec<(NetId, crate::netshop::Key)>),
    /// Клиент: хост ждёт у выезда, отменил ожидание или едет.
    PassWait(PassWait),
    /// Клиент: действия скриптов хоста по порядку (на карте), повторы отсечены.
    Ops(String, Vec<Op>),
    /// Клиент: снимок мира несёт все действия, принятые до сих пор, — принятые, но не сделанные, не делать.
    OpsBase,
    /// Хост: гость сорвал или убрал ломаемый объект расстановки.
    Broke(NetId, u32, bool),
    /// Клиент: безопасная расстановка хоста (повторы уже отсечены).
    Place(Place),
    /// Клиент: турели хоста рядом.
    Turrets(Vec<TurretState>),
    /// Клиент: окно сообщения триггера хоста, выполняемого от его лица (повторы с тем же номером — тоже).
    Ask { seq: u32, text: String, buttons: u32 },
    /// Хост: ответ гостя на вопрос `seq`.
    Answer(NetId, u32, i32),
    /// Хост: гость пересел местным триггером в машину мира (её номер), №346.
    Took(NetId, i32),
    /// Хост: гость отменил начатый им переезд.
    PassCancel(NetId),
    SaveRequest(u32),
    SaveData(NetId, u32, Vec<u8>),
    SaveRelease(u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// Клиент шлёт `Hello`, ответа нет.
    Connecting,
    /// Рукопожатие прошло (хост — всегда).
    Connected,
    /// Хост отказал.
    Rejected,
    /// Закрыто: `bye`, `Bye` хоста или тайм-аут.
    Closed,
}

/// Участник у хоста (адрес и когда о нём слышали) или игрок в списке клиента (адреса нет).
struct Peer {
    info: PlayerInfo,
    addr: Option<SocketAddr>,
    heard: Instant,
    /// После Hello клиент может ещё загружать ресурсы до первого опроса сети.
    joining: bool,
    trade_next: u32,
    trade_buffer: HashMap<u32, Vec<u8>>,
}

/// Гость: принимаемый снимок — байты, какие куски есть, когда какой просили.
struct SnapIn {
    data: Vec<u8>,
    have: Vec<bool>,
    asked: Vec<Option<Instant>>,
    got: usize,
}

/// Повтор пакета в `due`.
struct Resend {
    due: Instant,
    to: SocketAddr,
    data: Vec<u8>,
}

pub struct Session {
    socket: UdpSocket,
    host: bool,
    password: String,
    nick: String,
    id: NetId,
    /// Свой аватар (идёт в `Hello` и в списке игроков).
    avatar: String,
    map: String,
    slot: u8,
    state: State,
    /// Все игроки, включая себя (у хоста — слот 0 без адреса).
    peers: Vec<Peer>,
    /// Клиент: куда слать.
    host_addr: Option<SocketAddr>,
    /// Клиент: когда в последний раз слышали хост.
    host_heard: Instant,
    last_hello: Instant,
    last_ping: Instant,
    resend: Vec<Resend>,
    /// Последний номер шага по машинам (игрок, ключ): опоздавшие позы отбрасываются.
    steps: HashMap<(NetId, u32), u32>,
    /// Свой счётчик урона и номера уже принятого чужого (повторы отсекаются).
    damage_seq: u32,
    damage_pending: HashMap<u32, (Damage, Instant)>,
    seen_damage: std::collections::VecDeque<(NetId, u32)>,
    timeout: Duration,
    buf: Vec<u8>,
    /// Хост: готовые снимки мира по игроку (номер просьбы и байты) и кто ждёт (с номером просьбы; собирает игра).
    offers: HashMap<NetId, (u32, Vec<u8>, u32)>,
    wanted: HashMap<NetId, u32>,
    /// Гость: когда просили снимок (`None` — не просили или уже принят) и что принято.
    snap_req: Option<Instant>,
    snap_in: Option<SnapIn>,
    snap_nonce: u32,
    /// Номер сброса мира: у хоста — последний посланный, у гостя — последний принятый.
    epoch: u32,
    previous_epoch: u32,
    run: u64,
    /// Хост: итог сюжета — ревизия и куски, подтверждённая каждым ревизия, когда повторяли.
    world_out: Option<(u32, Vec<Vec<u8>>)>,
    world_seq: u32,
    world_acked: HashMap<NetId, u32>,
    world_sent: Instant,
    /// Гость: собираемая ревизия итога (куски) и последняя принятая целиком.
    world_in: Option<(u32, Vec<Option<Vec<u8>>>)>,
    world_rev: u32,
    /// До какого времени тишина собеседников — не разрыв (`LOAD_GRACE`: переезд, смена мира хоста).
    grace: Option<Instant>,
    /// Гость: номер сделки и ожидающие подтверждения сделки.
    trade_seq: u32,
    trade_pending: HashMap<u32, (Vec<u8>, Instant)>,
    /// Номер расстановки: у хоста — последний посланный, у гостя — последний принятый.
    place_seq: u32,
    /// Хост: действия скриптов — последний номер, неподтверждённые (номер, карта, действие), подтверждённый каждым
    /// игроком номер (есть у тех, кому отдан снимок) и до какого номера и когда слали.
    ops_seq: u32,
    ops_log: std::collections::VecDeque<(u32, String, Op)>,
    ops_acked: HashMap<NetId, u32>,
    ops_sent: HashMap<NetId, (u32, Instant)>,
    /// Гость: какой номер действия ждём (`None` — снимка ещё не было).
    ops_next: Option<u32>,
    /// Сбор личных данных участников для общего сохранения.
    save_seq: Option<u32>,
    save_in: HashMap<NetId, Vec<Option<Vec<u8>>>>,
    save_done: std::collections::HashSet<NetId>,
    save_out: Option<(u32, Vec<Vec<u8>>, Instant)>,
    save_seen: Option<u32>,
    save_releasing: Option<(u32, std::collections::HashSet<NetId>, Instant)>,
    /// Проверки: хост «теряет» первую отдачу этих кусков (снимка и итога сюжета).
    #[cfg(test)]
    snap_lose: std::collections::HashSet<u32>,
    #[cfg(test)]
    world_lose: std::collections::HashSet<u16>,
    #[cfg(test)]
    save_lose: std::collections::HashSet<u16>,
    #[cfg(test)]
    damage_ack_lose: bool,
}

impl Session {
    fn new(socket: UdpSocket, host: bool, password: &str, nick: &str, id: NetId) -> Result<Session> {
        socket.set_nonblocking(true).context("сокет без блокировки")?;
        let now = Instant::now();
        let nick = clean_nick(nick);
        Ok(Session {
            socket,
            host,
            password: password.to_string(),
            nick,
            id,
            avatar: String::new(),
            map: String::new(),
            slot: 0,
            state: if host { State::Connected } else { State::Connecting },
            peers: Vec::new(),
            host_addr: None,
            host_heard: now,
            last_hello: now,
            last_ping: now,
            resend: Vec::new(),
            steps: HashMap::new(),
            damage_seq: 0,
            damage_pending: Default::default(),
            seen_damage: std::collections::VecDeque::new(),
            timeout: TIMEOUT,
            buf: vec![0; 8192],
            offers: HashMap::new(),
            wanted: Default::default(),
            snap_req: None,
            snap_in: None,
            snap_nonce: 0,
            epoch: 0,
            previous_epoch: 0,
            run: (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos() as u64) ^ (std::process::id() as u64).rotate_left(32),
            world_out: None,
            world_seq: 0,
            world_acked: HashMap::new(),
            world_sent: now,
            world_in: None,
            world_rev: 0,
            grace: None,
            trade_seq: 0,
            trade_pending: Default::default(),
            place_seq: 0,
            ops_seq: 0,
            ops_log: Default::default(),
            ops_acked: HashMap::new(),
            ops_sent: HashMap::new(),
            ops_next: None,
            save_seq: None,
            save_in: Default::default(),
            save_done: Default::default(),
            save_out: None,
            save_seen: None,
            save_releasing: None,
            #[cfg(test)]
            snap_lose: Default::default(),
            #[cfg(test)]
            world_lose: Default::default(),
            #[cfg(test)]
            save_lose: Default::default(),
            #[cfg(test)]
            damage_ack_lose: false,
        })
    }

    /// Хост на UDP-порту (0 — любой свободный, см. `local_port`). Пароль обязателен.
    pub fn host(port: u16, password: &str, nick: &str, id: NetId) -> Result<Session> {
        if password.is_empty() {
            bail!("у хоста должен быть пароль");
        }
        let socket = UdpSocket::bind(("0.0.0.0", port)).with_context(|| format!("порт {port} занят"))?;
        let mut s = Session::new(socket, true, password, nick, id)?;
        let me = PlayerInfo { slot: 0, nick: s.nick.clone(), id, avatar: String::new() };
        s.peers.push(Peer { info: me, addr: None, heard: Instant::now(), joining: false, trade_next: 1, trade_buffer: Default::default() });
        Ok(s)
    }

    /// Клиент хоста `адрес:порт`; первый `Hello` уходит сразу, дальше его повторяет `poll`.
    pub fn join(addr: &str, password: &str, nick: &str, id: NetId) -> Result<Session> {
        Session::join_as(addr, password, nick, id, "")
    }

    /// `join` со своим аватаром в первом же `Hello`.
    pub fn join_as(addr: &str, password: &str, nick: &str, id: NetId, avatar: &str) -> Result<Session> {
        let host_addr = addr
            .to_socket_addrs()
            .with_context(|| format!("адрес {addr}: ждётся ip:порт"))?
            .find(SocketAddr::is_ipv4)
            .with_context(|| format!("адрес {addr} не найден"))?;
        let socket = UdpSocket::bind(("0.0.0.0", 0)).context("сокет клиента")?;
        let mut s = Session::new(socket, false, password, nick, id)?;
        s.avatar = clip(avatar, 64).to_string();
        s.host_addr = Some(host_addr);
        s.send_hello();
        Ok(s)
    }

    pub fn is_host(&self) -> bool {
        self.host
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn id(&self) -> NetId {
        self.id
    }
    /// Свой аватар: у хоста — в его строке списка игроков, у клиента — в следующем `Hello` (ставить до подключения:
    /// `join_as`).
    pub fn set_avatar(&mut self, avatar: &str) {
        self.avatar = clip(avatar, 64).to_string();
        if self.host {
            if let Some(me) = self.peers.iter_mut().find(|p| p.addr.is_none()) {
                me.info.avatar = self.avatar.clone();
            }
        }
    }

    /// Пароль сессии (сетевое сохранение хоста хранит его).
    pub fn password(&self) -> &str {
        &self.password
    }
    pub fn nick(&self) -> &str {
        &self.nick
    }
    pub fn slot(&self) -> u8 {
        self.slot
    }
    /// Карта сессии: у хоста — заданная `set_map`, у клиента — из `Welcome`.
    pub fn map(&self) -> &str {
        &self.map
    }
    /// Хост называет карту, которую отдаёт в `Welcome`.
    pub fn set_map(&mut self, map: &str) {
        self.map = map.to_string();
    }
    pub fn local_port(&self) -> u16 {
        self.socket.local_addr().map(|a| a.port()).unwrap_or(0)
    }
    /// Игроки сессии, включая себя (у клиента — после `Welcome`).
    pub fn players(&self) -> impl Iterator<Item = &PlayerInfo> {
        self.peers.iter().map(|p| &p.info)
    }
    /// Есть ли с кем играть: у хоста — хоть один клиент, у клиента — рукопожатие прошло.
    pub fn connected(&self) -> bool {
        if self.host { self.peers.len() > 1 } else { self.state == State::Connected }
    }
    pub fn lineage(&self) -> (u64, u32) { (self.run, self.epoch) }
    pub fn previous_lineage(&self) -> (u64, u32) { (self.run, self.previous_epoch) }
    /// Другая выдержка тайм-аута (для проверок).
    pub fn set_timeout(&mut self, t: Duration) {
        self.timeout = t;
    }

    fn send_raw(&self, to: SocketAddr, data: &[u8]) {
        // Ошибка отправки (хоста ещё нет, сеть моргнула) — как потеря пакета.
        let _ = self.socket.send_to(data, to);
    }

    fn send(&self, to: SocketAddr, msg: &Message) {
        self.send_raw(to, &msg.encode());
    }

    /// Отправка с двумя повторами (`Joined`, `Left`).
    fn send_repeated(&mut self, to: SocketAddr, msg: &Message, now: Instant) {
        let data = msg.encode();
        self.send_raw(to, &data);
        for d in RESENDS {
            self.resend.push(Resend { due: now + d, to, data: data.clone() });
        }
    }

    fn send_hello(&mut self) {
        if let Some(to) = self.host_addr {
            self.send(to, &Message::Hello { version: VERSION, password: self.password.clone(), nick: self.nick.clone(), id: self.id, avatar: self.avatar.clone() });
        }
        self.last_hello = Instant::now();
    }

    /// Послать свою позу: хост — всем клиентам, клиент — хосту (после `Welcome`). Идентификатор ставится свой.
    pub fn send_pose(&mut self, pose: &Pose) {
        let mut p = pose.clone();
        p.id = self.id;
        self.broadcast(&Message::Pose(p));
    }

    /// Послать снаряжение своей машины (так же, как позу).
    pub fn send_outfit(&mut self, outfit: &Outfit) {
        let mut f = outfit.clone();
        f.id = self.id;
        self.broadcast(&Message::Outfit(f));
    }

    /// Послать износ своей машины (так же, как снаряжение).
    pub fn send_wear(&mut self, wear: &Wear) {
        let mut w = wear.clone();
        w.id = self.id;
        self.broadcast(&Message::Wear(w));
    }

    /// Турели хоста — всем клиентам (клиент не шлёт).
    pub fn send_turrets(&mut self, list: Vec<TurretState>) {
        if self.host && !list.is_empty() {
            self.broadcast(&Message::Turrets(list));
        }
    }

    /// Катсцена хоста — всем клиентам (клиент не шлёт).
    pub fn send_cine(&mut self, cine: &Cine) {
        if self.host {
            self.broadcast(&Message::Cine(cine.clone()));
        }
    }

    /// Урон по машине игрока `d.to`: с повторами, клиент — через хоста. Номер ставится свой.
    pub fn send_damage(&mut self, d: &Damage) {
        if self.state != State::Connected || d.to == self.id {
            return;
        }
        self.damage_seq = self.damage_seq.wrapping_add(1);
        let mut d = d.clone();
        d.epoch = self.epoch;
        d.from = self.id;
        d.seq = self.damage_seq;
        let to = if self.host { self.peers.iter().find(|p| p.info.id == d.to).and_then(|p| p.addr) } else { self.host_addr };
        if let Some(to) = to {
            if !self.host && self.peers.iter().any(|p| p.info.slot == 0 && p.info.id == d.to) { self.damage_pending.insert(d.seq, (d.clone(), Instant::now())); }
            self.send_repeated(to, &Message::Damage(d), Instant::now());
        }
    }

    /// Урон ещё не принимали? (повторы — нет)
    fn new_damage(&mut self, d: &Damage) -> bool {
        if self.seen_damage.contains(&(d.from, d.seq)) {
            return false;
        }
        self.seen_damage.push_back((d.from, d.seq));
        while self.seen_damage.len() > SEEN_DAMAGE {
            self.seen_damage.pop_front();
        }
        true
    }

    /// Гость: попросить снимок мира хоста (после `Welcome`); придёт `Event::Snapshot`.
    pub fn request_snapshot(&mut self) {
        if self.host || self.state != State::Connected {
            return;
        }
        self.snap_in = None;
        self.snap_req = Some(Instant::now());
        self.grace = Some(Instant::now() + LOAD_GRACE);
        self.snap_nonce = self.snap_nonce.wrapping_add(1);
        if let Some(a) = self.host_addr {
            self.send(a, &Message::SnapReq { nonce: self.snap_nonce });
        }
    }

    /// Гость: принято байт снимка из скольких (`None` — снимок не идёт).
    pub fn snapshot_progress(&self) -> Option<(usize, usize)> {
        let s = self.snap_in.as_ref()?;
        Some(((s.got * SNAP_CHUNK).min(s.data.len()), s.data.len()))
    }

    /// Хост: снимок для игрока `id` собран — гость начнёт тянуть куски.
    pub fn offer_snapshot(&mut self, id: NetId, data: Vec<u8>) {
        let nonce = self.wanted.remove(&id).unwrap_or(0);
        let Some(to) = self.peers.iter().find(|p| p.info.id == id).and_then(|p| p.addr) else { return };
        // Снимок собран позже последнего итога сюжета и уже несёт его: старый итог гостю не нужен.
        if let Some((rev, _)) = &self.world_out {
            self.world_acked.insert(id, *rev);
        }
        // И все действия скриптов до сих пор: гостю — следующие.
        self.ops_acked.insert(id, self.ops_seq);
        self.ops_sent.remove(&id);
        self.send(to, &Message::SnapInfo { nonce, size: data.len() as u32, ops: self.ops_seq });
        self.offers.insert(id, (nonce, data, self.ops_seq));
    }

    /// Хост: действия скриптов на карте `map` — в поток (уходят в этом же опросе тем, кому отдан снимок).
    pub fn send_ops(&mut self, map: &str, ops: Vec<Op>) {
        if !self.host {
            return;
        }
        for op in ops {
            self.ops_seq = self.ops_seq.wrapping_add(1);
            self.ops_log.push_back((self.ops_seq, map.to_string(), op));
        }
        while self.ops_log.len() > OPS_KEEP {
            self.ops_log.pop_front();
        }
    }

    /// Хост: окно сообщения гостю `to` (повторяет игра, пока нет ответа).
    pub fn send_ask(&mut self, to: NetId, seq: u32, text: &str, buttons: u32) {
        if !self.host {
            return;
        }
        if let Some(addr) = self.peers.iter().find(|p| p.info.id == to).and_then(|p| p.addr) {
            self.send(addr, &Message::Ask { to, seq, text: text.to_string(), buttons });
        }
    }

    /// Гость: ответ на окно хоста — с повторами.
    pub fn send_answer(&mut self, seq: u32, r: i32) {
        if let (false, Some(to)) = (self.host, self.host_addr) {
            self.send_repeated(to, &Message::Answer { seq, r }, Instant::now());
        }
    }

    /// Гость: пересел местным триггером в машину мира хоста — с повторами (№346).
    pub fn send_took(&mut self, vehicle: i32) {
        if let (false, Some(to)) = (self.host, self.host_addr) {
            self.send_repeated(to, &Message::Took { vehicle }, Instant::now());
        }
    }

    /// Гость: отменить начатый им переезд — с повторами.
    pub fn send_pass_cancel(&mut self) {
        if let (false, Some(to)) = (self.host, self.host_addr) {
            self.send_repeated(to, &Message::PassCancel, Instant::now());
        }
    }

    /// Гость: сорвал или убрал ломаемый объект расстановки — хосту с повторами.
    pub fn send_broke(&mut self, index: u32, removed: bool) {
        if let (false, Some(to)) = (self.host, self.host_addr) {
            self.send_repeated(to, &Message::Broke { index, removed }, Instant::now());
        }
    }

    /// Хост: новые действия — сразу, неподтверждённые — снова раз в `OPS_RETRY`; пакетами подряд идущих номеров одной
    /// карты. Забытые (гость отстал больше `OPS_KEEP`) пропускаются.
    fn ops_push(&mut self, now: Instant) {
        let oldest = self.ops_log.front().map_or(self.ops_seq.wrapping_add(1), |o| o.0);
        let targets: Vec<(NetId, SocketAddr, u32)> = self.peers.iter().filter_map(|p| Some((p.info.id, p.addr?, *self.ops_acked.get(&p.info.id)?))).collect();
        for (id, addr, acked) in targets {
            if acked == self.ops_seq {
                continue;
            }
            let (sent, at) = self.ops_sent.get(&id).copied().unwrap_or((acked, now - OPS_RETRY));
            let from = if now.saturating_duration_since(at) >= OPS_RETRY { acked } else if sent != self.ops_seq { sent } else { continue };
            let start = from.wrapping_add(1).wrapping_sub(oldest) as usize;
            if acked.wrapping_add(1).wrapping_sub(oldest) as usize > self.ops_log.len() {
                println!("сеть: {id} отстал от действий скриптов — пропущены {}…{}", acked.wrapping_add(1), oldest.wrapping_sub(1));
                self.ops_acked.insert(id, oldest.wrapping_sub(1));
                continue;
            }
            let mut i = start.min(self.ops_log.len());
            let mut packets = 0;
            while i < self.ops_log.len() && packets < 32 {
                let (first, map) = (self.ops_log[i].0, self.ops_log[i].1.clone());
                let mut ops = Vec::new();
                let mut bytes = 0;
                while i < self.ops_log.len() && self.ops_log[i].1 == map && ops.len() < OPS_PER_PACKET {
                    let mut o = Out(Vec::new());
                    o.op(&self.ops_log[i].2);
                    if !ops.is_empty() && bytes + o.0.len() > OPS_BYTES {
                        break;
                    }
                    bytes += o.0.len();
                    ops.push(self.ops_log[i].2.clone());
                    i += 1;
                }
                self.send(addr, &Message::Ops { map, first, ops });
                packets += 1;
            }
            let upto = self.ops_log.get(i.wrapping_sub(1)).map_or(self.ops_seq, |o| o.0);
            self.ops_sent.insert(id, (upto, if from == acked { now } else { at }));
        }
    }

    /// Гость: действия с номера `first` — по порядку; пропуск — ждать повтора; принятое — подтвердить.
    fn ops_in(&mut self, map: String, first: u32, ops: Vec<Op>, from: SocketAddr, events: &mut Vec<Event>) {
        let Some(next) = self.ops_next else { return };
        let skip = next.wrapping_sub(first) as usize;
        if skip <= ops.len() && next.wrapping_sub(first) < u32::MAX / 2 {
            let fresh: Vec<Op> = ops.into_iter().skip(skip).collect();
            if !fresh.is_empty() {
                self.ops_next = Some(next.wrapping_add(fresh.len() as u32));
                events.push(Event::Ops(map, fresh));
            }
        }
        if let Some(n) = self.ops_next {
            self.send(from, &Message::OpsAck { upto: n.wrapping_sub(1) });
        }
    }

    /// Хост: итог сюжета (`worldsync::pack`) — новой ревизией всем клиентам; дальше куски повторяются тем, кто её не
    /// подтвердил (`host_timers`), и сразу — тем, кто вошёл позже. Слишком большой итог не шлётся.
    pub fn send_world(&mut self, data: &[u8]) {
        if !self.host || data.is_empty() {
            return;
        }
        let chunks: Vec<Vec<u8>> = data.chunks(SNAP_CHUNK).map(<[u8]>::to_vec).collect();
        if chunks.len() > WORLD_MAX_CHUNKS {
            println!("сеть: итог сюжета {} байт — больше предела, не послан", data.len());
            return;
        }
        self.world_seq = self.world_seq.wrapping_add(1);
        let rev = self.world_seq;
        self.world_out = Some((rev, chunks));
        self.world_push(Instant::now());
    }

    /// Хост: куски итога всем, кто не подтвердил его ревизию.
    fn world_push(&mut self, now: Instant) {
        self.world_sent = now;
        let Some((rev, chunks)) = &self.world_out else { return };
        let to: Vec<SocketAddr> = self.peers.iter().filter(|p| self.world_acked.get(&p.info.id) != Some(rev)).filter_map(|p| p.addr).collect();
        for addr in to {
            for (i, c) in chunks.iter().enumerate() {
                #[cfg(test)]
                if self.world_lose.remove(&(i as u16)) {
                    continue;
                }
                self.send(addr, &Message::World { rev: *rev, index: i as u16, total: chunks.len() as u16, data: c.clone() });
            }
        }
    }

    /// Гость: кусок итога; собран целиком — событие и подтверждение. Старая ревизия — только подтверждение (прежнее
    /// потерялось).
    fn world_chunk(&mut self, rev: u32, index: u16, total: u16, data: Vec<u8>, from: SocketAddr, events: &mut Vec<Event>) {
        if rev <= self.world_rev && self.world_rev.wrapping_sub(rev) < u32::MAX / 2 {
            self.send(from, &Message::WorldAck { rev });
            return;
        }
        if self.world_in.as_ref().is_none_or(|w| w.0 != rev || w.1.len() != total as usize) {
            self.world_in = Some((rev, vec![None; total as usize]));
        }
        let Some((_, parts)) = self.world_in.as_mut() else { return };
        parts[index as usize] = Some(data);
        if parts.iter().all(Option::is_some) {
            let bytes: Vec<u8> = parts.drain(..).flatten().flatten().collect();
            self.world_in = None;
            self.world_rev = rev;
            self.send(from, &Message::WorldAck { rev });
            events.push(Event::World(bytes));
        }
    }

    /// Гость: своя сделка на общих прилавках — хосту с повторами (`netshop::diff`, сжатая). Больше `TRADE_MAX` — `false`.
    pub fn send_trade(&mut self, data: &[u8]) -> bool {
        let Some(to) = self.host_addr.filter(|_| !self.host && self.state == State::Connected) else { return false };
        if data.len() > TRADE_MAX {
            return false;
        }
        self.trade_seq = self.trade_seq.wrapping_add(1);
        let now = Instant::now();
        self.trade_pending.insert(self.trade_seq, (data.to_vec(), now));
        self.send_repeated(to, &Message::Trade { epoch: self.epoch, seq: self.trade_seq, data: data.to_vec() }, now);
        true
    }

    pub fn trades_pending(&self) -> bool { !self.trade_pending.is_empty() }

    pub fn save_actions_pending(&self) -> bool { self.trades_pending() || !self.damage_pending.is_empty() }

    fn retry_trades(&mut self, now: Instant) {
        let Some(to) = self.host_addr else { return };
        let mut due = Vec::new();
        for (&seq, (data, at)) in &mut self.trade_pending {
            if now.saturating_duration_since(*at) >= WORLD_RETRY {
                *at = now;
                due.push((seq, data.clone()));
            }
        }
        for (seq, data) in due { self.send(to, &Message::Trade { epoch: self.epoch, seq, data }); }
        let mut due = Vec::new();
        for (damage, at) in self.damage_pending.values_mut() {
            if now.saturating_duration_since(*at) >= WORLD_RETRY { *at = now; due.push(damage.clone()); }
        }
        for damage in due { self.send(to, &Message::Damage(damage)); }
    }

    /// Хост начинает сбор; повторный вызов с тем же номером опрашивает только ещё не ответивших.
    pub fn request_save(&mut self, seq: u32, loading: bool) {
        if !self.host { return; }
        if loading { self.grace = Some(Instant::now() + LOAD_GRACE); }
        if self.save_seq != Some(seq) {
            self.save_seq = Some(seq);
            self.save_in.clear();
            self.save_done.clear();
        }
        for peer in &self.peers {
            if let Some(addr) = peer.addr.filter(|_| !self.save_done.contains(&peer.info.id)) {
                self.send(addr, &Message::SaveRequest { epoch: self.epoch, seq, loading });
            }
        }
    }

    pub fn save_release_done(&self) -> bool {
        self.save_releasing.as_ref().is_none_or(|(_, pending, _)| pending.is_empty())
    }

    /// Гость предлагает данные своего игрока; неподтверждённые куски повторяются до ответа хоста.
    pub fn send_save(&mut self, seq: u32, data: &[u8]) -> bool {
        if self.host || self.save_seen != Some(seq) || data.is_empty() || data.len() > SNAP_CHUNK * WORLD_MAX_CHUNKS { return false; }
        let parts = data.chunks(SNAP_CHUNK).map(<[u8]>::to_vec).collect();
        self.save_out = Some((seq, parts, Instant::now() - WORLD_RETRY));
        self.save_push(Instant::now());
        true
    }

    fn save_push(&mut self, now: Instant) {
        let Some(addr) = self.host_addr else { return };
        let Some((seq, parts, at)) = self.save_out.as_mut() else { return };
        if now.saturating_duration_since(*at) < WORLD_RETRY { return; }
        *at = now;
        let seq = *seq;
        let parts = parts.clone();
        for (index, data) in parts.iter().enumerate() {
            #[cfg(test)]
            if self.save_lose.remove(&(index as u16)) { continue; }
            self.send(addr, &Message::SavePart { epoch: self.epoch, seq, index: index as u16, total: parts.len() as u16, data: data.clone() });
        }
    }

    pub fn release_save(&mut self, seq: u32) {
        if !self.host || self.save_seq != Some(seq) { return; }
        let pending = self.peers.iter().filter(|p| p.addr.is_some()).map(|p| p.info.id).collect();
        self.save_releasing = Some((seq, pending, Instant::now() - WORLD_RETRY));
        self.save_release_push(Instant::now());
    }

    fn save_release_push(&mut self, now: Instant) {
        let Some((seq, pending, at)) = self.save_releasing.as_mut() else { return };
        if now.saturating_duration_since(*at) < WORLD_RETRY { return; }
        *at = now;
        let seq = *seq;
        let targets: Vec<SocketAddr> = self.peers.iter().filter(|p| pending.contains(&p.info.id)).filter_map(|p| p.addr).collect();
        for addr in targets { self.send(addr, &Message::SaveRelease { epoch: self.epoch, seq }); }
    }

    /// Гость: держать предмет мастерской (`Some`) или отпустить — хосту с повторами.
    pub fn send_busy(&mut self, key: Option<crate::netshop::Key>) {
        if let Some(to) = self.host_addr.filter(|_| !self.host && self.state == State::Connected) {
            self.send_repeated(to, &Message::BusyReq { key }, Instant::now());
        }
    }

    /// Хост: таблица замков — всем клиентам.
    pub fn send_busy_list(&mut self, locks: Vec<(NetId, crate::netshop::Key)>, refused: Vec<(NetId, crate::netshop::Key)>) {
        if self.host {
            self.broadcast(&Message::BusyList { locks, refused });
        }
    }

    /// Хост: мир сменился (загрузка, начало сначала) — всем с повторами; прежние снимки больше не годятся.
    pub fn world_reset(&mut self, restore: bool) {
        if !self.host {
            return;
        }
        self.offers.clear();
        self.wanted.clear();
        self.save_seq = None;
        self.save_in.clear();
        self.save_done.clear();
        self.save_releasing = None;
        self.world_out = None;
        self.world_acked.clear();
        self.ops_log.clear();
        self.ops_acked.clear();
        self.ops_sent.clear();
        for peer in &mut self.peers { peer.trade_next = 1; peer.trade_buffer.clear(); }
        self.epoch = self.epoch.wrapping_add(1);
        let msg = Message::WorldReset { epoch: self.epoch, map: self.map.clone(), restore, world_rev: self.world_seq };
        let now = Instant::now();
        // Гости грузят новый мир.
        self.grace = Some(now + LOAD_GRACE);
        let to: Vec<SocketAddr> = self.peers.iter().filter_map(|p| p.addr).collect();
        for a in to {
            self.send_repeated(a, &msg, now);
        }
    }

    /// Хост: ожидание у выезда — всем клиентам (повторяет игра, пока оно идёт). Едет (`go`) — дальше его загрузка: тишина
    /// гостей до `LOAD_GRACE` не разрыв.
    pub fn send_pass(&mut self, p: &PassWait) {
        if !self.host {
            return;
        }
        if p.go {
            self.grace = Some(Instant::now() + LOAD_GRACE);
        }
        self.broadcast(&Message::PassWait(p.clone()));
    }

    /// Хост: безопасная расстановка — всем клиентам с повторами (каждый берёт своё место).
    pub fn send_place(&mut self, spots: Vec<(NetId, [f32; 3], f32)>, forced: bool) {
        if !self.host || spots.is_empty() {
            return;
        }
        self.place_seq = self.place_seq.wrapping_add(1);
        let msg = Message::Place(Place { seq: self.place_seq, spots, forced });
        let now = Instant::now();
        let to: Vec<SocketAddr> = self.peers.iter().filter_map(|p| p.addr).collect();
        for a in to {
            self.send_repeated(a, &msg, now);
        }
    }

    /// Сколько тишины собеседника считать разрывом сейчас.
    fn timeout_at(&self, now: Instant) -> Duration {
        match self.grace {
            Some(g) if now < g => self.timeout.max(LOAD_GRACE),
            _ => self.timeout,
        }
    }

    /// Хост — всем клиентам, клиент — хосту.
    fn broadcast(&mut self, msg: &Message) {
        if self.state != State::Connected {
            return;
        }
        let data = msg.encode();
        if self.host {
            for peer in &self.peers {
                if let Some(a) = peer.addr {
                    self.send_raw(a, &data);
                }
            }
        } else if let Some(a) = self.host_addr {
            self.send_raw(a, &data);
        }
    }

    /// Выйти: `Bye` хоста всем клиентам, клиента — хосту. Повторный вызов ничего не делает; зовётся и из `Drop`.
    pub fn bye(&mut self) {
        if self.state == State::Closed {
            return;
        }
        let was = self.state;
        self.state = State::Closed;
        if was == State::Rejected {
            return;
        }
        let data = Message::Bye.encode();
        let targets: Vec<SocketAddr> = if self.host { self.peers.iter().filter_map(|p| p.addr).collect() } else { self.host_addr.into_iter().collect() };
        for a in targets {
            // Дважды: ответа нет, а потеря — ожидание тайм-аута.
            self.send_raw(a, &data);
            self.send_raw(a, &data);
        }
    }

    /// Хост отключает гостя, используя тот же путь очистки, что при выходе.
    pub fn kick(&mut self, id: NetId) -> Option<Event> {
        if !self.host || self.state == State::Closed {
            return None;
        }
        let i = self.peers.iter().position(|p| p.info.id == id && p.info.slot != 0)?;
        let addr = self.peers[i].addr?;
        let now = Instant::now();
        self.send_repeated(addr, &Message::Kick, now);
        let mut events = Vec::new();
        self.drop_peer(i, now, &mut events, Gone::Kicked);
        events.pop()
    }

    /// Принять всё, что пришло, и сделать то, что пора по времени (повторы, `Ping`, тайм-ауты). Зовётся каждый шаг.
    pub fn poll(&mut self) -> Vec<Event> {
        self.poll_at(Instant::now())
    }

    /// `poll` с заданным «сейчас» (проверки тайм-аутов без ожидания).
    pub fn poll_at(&mut self, now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        if self.state == State::Closed {
            return events;
        }
        let mut buf = std::mem::take(&mut self.buf);
        for _ in 0..MAX_READ {
            match self.socket.recv_from(&mut buf) {
                Ok((n, from)) => {
                    if let Some(msg) = Message::decode(&buf[..n]) {
                        if self.host {
                            self.host_handle(msg, from, now, &mut events);
                        } else {
                            self.client_handle(msg, from, now, &mut events);
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                // Windows сообщает об ICMP «порт закрыт» ошибкой чтения — это не пакет и не повод падать.
                Err(_) => continue,
            }
        }
        self.buf = buf;
        if self.host {
            self.host_timers(now, &mut events);
        } else {
            self.client_timers(now, &mut events);
        }
        let (due, later): (Vec<Resend>, Vec<Resend>) = std::mem::take(&mut self.resend).into_iter().partition(|r| r.due <= now);
        self.resend = later;
        for r in due {
            self.send_raw(r.to, &r.data);
        }
        events
    }

    fn peer_by_addr(&self, addr: SocketAddr) -> Option<usize> {
        self.peers.iter().position(|p| p.addr == Some(addr))
    }

    /// Новая поза свежее прежней? (сравнение с переходом через край `u32`)
    fn fresh(&mut self, pose: &Pose) -> bool {
        match self.steps.get(&(pose.id, pose.key)) {
            Some(&last) if (pose.step.wrapping_sub(last) as i32) <= 0 => false,
            _ => {
                self.steps.insert((pose.id, pose.key), pose.step);
                true
            }
        }
    }

    /// Забыть шаги поз игрока (зашёл заново, ушёл).
    fn forget_steps(&mut self, id: NetId) {
        self.steps.retain(|k, _| k.0 != id);
    }

    fn host_handle(&mut self, msg: Message, from: SocketAddr, now: Instant, events: &mut Vec<Event>) {
        if !matches!(msg, Message::Hello { .. }) {
            if let Some(i) = self.peer_by_addr(from) { self.peers[i].joining = false; }
        }
        match msg {
            Message::Hello { version, password, nick, id, avatar } => {
                if let Some(i) = self.peer_by_addr(from) {
                    // Повтор `Hello` (Welcome потерялся): тот же игрок получает его снова.
                    if self.peers[i].info.id == id {
                        self.peers[i].heard = now;
                        self.send_welcome(from, self.peers[i].info.slot);
                    }
                    return;
                }
                let reject = if version != VERSION {
                    Some(format!("версия протокола {version} не подходит, нужна {VERSION}"))
                } else if password != self.password {
                    Some("неверный пароль".to_string())
                } else if self.peers.iter().any(|p| p.info.id == id) {
                    Some(format!("идентификатор {id} уже занят"))
                } else if self.peers.len() >= MAX_PLAYERS {
                    Some("сервер полон".to_string())
                } else {
                    None
                };
                if let Some(text) = reject {
                    self.send(from, &Message::Reject { text });
                    return;
                }
                let slot = (1..MAX_PLAYERS as u8).find(|s| self.peers.iter().all(|p| p.info.slot != *s)).unwrap_or(1);
                let info = PlayerInfo { slot, nick: clean_nick(&nick), id, avatar: clip(&avatar, 64).to_string() };
                self.peers.push(Peer { info: info.clone(), addr: Some(from), heard: now, joining: true, trade_next: 1, trade_buffer: Default::default() });
                self.forget_steps(id);
                self.world_acked.remove(&id);
                // Действия скриптов — с этого мига (снимок, если будет, задаст свой номер).
                self.ops_acked.insert(id, self.ops_seq);
                self.ops_sent.remove(&id);
                self.send_welcome(from, slot);
                let others: Vec<SocketAddr> = self.peers.iter().filter_map(|p| p.addr).filter(|&a| a != from).collect();
                for a in others {
                    self.send_repeated(a, &Message::Joined(info.clone()), now);
                }
                events.push(Event::Joined(info));
            }
            Message::Pose(mut pose) => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                // Владелец — тот, с чьего адреса пришло, а не то, что написано в пакете; у клиента машина одна — своя (и
                // её прицеп, `TRAILER_KEY`, №344).
                pose.id = self.peers[i].info.id;
                if (pose.key != 0 && pose.key != TRAILER_KEY) || !self.fresh(&pose) {
                    return;
                }
                let data = Message::Pose(pose.clone()).encode();
                for peer in &self.peers {
                    if let Some(a) = peer.addr.filter(|&a| a != from) {
                        self.send_raw(a, &data);
                    }
                }
                events.push(Event::Pose(pose));
            }
            Message::Outfit(mut f) => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                f.id = self.peers[i].info.id;
                f.entity = -1;
                if f.key != 0 && f.key != TRAILER_KEY {
                    return;
                }
                let data = Message::Outfit(f.clone()).encode();
                for peer in &self.peers {
                    if let Some(a) = peer.addr.filter(|&a| a != from) {
                        self.send_raw(a, &data);
                    }
                }
                events.push(Event::Outfit(f));
            }
            Message::Wear(mut w) => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                w.id = self.peers[i].info.id;
                if w.key != 0 {
                    return;
                }
                let data = Message::Wear(w.clone()).encode();
                for peer in &self.peers {
                    if let Some(a) = peer.addr.filter(|&a| a != from) {
                        self.send_raw(a, &data);
                    }
                }
                events.push(Event::Wear(w));
            }
            Message::Damage(mut d) => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                if d.epoch != self.epoch { return; }
                if d.to == self.id {
                    #[cfg(test)]
                    let drop_ack = std::mem::take(&mut self.damage_ack_lose);
                    #[cfg(not(test))]
                    let drop_ack = false;
                    if !drop_ack { self.send(from, &Message::DamageAck { epoch: d.epoch, seq: d.seq }); }
                }
                d.from = self.peers[i].info.id;
                if !self.new_damage(&d) {
                    return;
                }
                if d.to == self.id {
                    events.push(Event::Damage(d));
                } else if let Some(to) = self.peers.iter().find(|p| p.info.id == d.to).and_then(|p| p.addr) {
                    // Чужой урон другому клиенту — дальше, с теми же повторами (номер — стрелка).
                    self.send_repeated(to, &Message::Damage(d), now);
                }
            }
            Message::Ping => {
                if let Some(i) = self.peer_by_addr(from) {
                    self.peers[i].heard = now;
                }
            }
            Message::Bye => {
                if let Some(i) = self.peer_by_addr(from) {
                    self.drop_peer(i, now, events, Gone::Quit);
                }
            }
            Message::SnapReq { nonce } => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                let id = self.peers[i].info.id;
                match self.offers.get(&id) {
                    // `SnapInfo` потерялся.
                    Some((n, data, ops)) if *n == nonce => self.send(from, &Message::SnapInfo { nonce, size: data.len() as u32, ops: *ops }),
                    // Новая просьба (вход, возрождение) — мир собирается заново.
                    _ if self.wanted.get(&id) != Some(&nonce) => {
                        self.grace = Some(now + LOAD_GRACE);
                        self.offers.remove(&id);
                        self.wanted.insert(id, nonce);
                        events.push(Event::SnapshotWanted(id));
                    }
                    _ => {}
                }
            }
            Message::SnapGet { nonce, index } => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                let Some((offered, data, _)) = self.offers.get(&self.peers[i].info.id) else { return };
                if *offered != nonce { return; }
                let at = index as usize * SNAP_CHUNK;
                #[cfg(test)]
                if self.snap_lose.remove(&index) {
                    return;
                }
                if at < data.len() {
                    let chunk = data[at..(at + SNAP_CHUNK).min(data.len())].to_vec();
                    self.send(from, &Message::SnapChunk { nonce, index, data: chunk });
                }
            }
            Message::WorldAck { rev } => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                self.world_acked.insert(self.peers[i].info.id, rev);
            }
            Message::OpsAck { upto } => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                let id = self.peers[i].info.id;
                // Подтверждение старше прежнего (пришло позже) не откатывает.
                let seq = self.ops_seq;
                if let Some(a) = self.ops_acked.get_mut(&id) {
                    if upto.wrapping_sub(*a) < u32::MAX / 2 && seq.wrapping_sub(upto) < u32::MAX / 2 {
                        *a = upto;
                    }
                }
            }
            Message::Broke { index, removed } => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                events.push(Event::Broke(self.peers[i].info.id, index, removed));
            }
            Message::Answer { seq, r } => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                events.push(Event::Answer(self.peers[i].info.id, seq, r));
            }
            Message::Took { vehicle } => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                events.push(Event::Took(self.peers[i].info.id, vehicle));
            }
            Message::PassCancel => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                events.push(Event::PassCancel(self.peers[i].info.id));
            }
            Message::SavePart { epoch, seq, index, total, data } => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                let id = self.peers[i].info.id;
                if epoch != self.epoch || self.save_seq != Some(seq) { return; }
                if self.save_done.contains(&id) {
                    self.send(from, &Message::SaveAck { epoch, seq });
                    return;
                }
                let parts = self.save_in.entry(id).or_insert_with(|| vec![None; total as usize]);
                if parts.len() != total as usize { return; }
                parts[index as usize] = Some(data);
                if parts.iter().all(Option::is_some) {
                    let bytes = self.save_in.remove(&id).unwrap().into_iter().flatten().flatten().collect();
                    self.save_done.insert(id);
                    self.send(from, &Message::SaveAck { epoch, seq });
                    events.push(Event::SaveData(id, seq, bytes));
                }
            }
            Message::SaveReleaseAck { epoch, seq } => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                if epoch != self.epoch { return; }
                if let Some((s, pending, _)) = &mut self.save_releasing {
                    if *s == seq { pending.remove(&self.peers[i].info.id); }
                }
            }
            Message::Trade { epoch, seq, data } => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                if epoch != self.epoch { return; }
                let id = self.peers[i].info.id;
                let next = self.peers[i].trade_next;
                let distance = seq.wrapping_sub(next) as i32;
                if distance < 0 {
                    self.send(from, &Message::TradeAck { epoch, seq });
                    return;
                }
                if distance as usize >= SEEN_TRADES { return; }
                self.peers[i].trade_buffer.entry(seq).or_insert(data);
                let mut ready = Vec::new();
                loop {
                    let next = self.peers[i].trade_next;
                    let Some(data) = self.peers[i].trade_buffer.remove(&next) else { break };
                    self.peers[i].trade_next = next.wrapping_add(1);
                    ready.push((next, data));
                }
                for (seq, data) in ready {
                    self.send(from, &Message::TradeAck { epoch, seq });
                    events.push(Event::Trade(id, data));
                }
            }
            Message::BusyReq { key } => {
                let Some(i) = self.peer_by_addr(from) else { return };
                self.peers[i].heard = now;
                events.push(Event::BusyReq(self.peers[i].info.id, key));
            }
            // Ответы хоста хосту не нужны, катсцену и итог сюжета шлёт только хост.
            Message::Welcome { .. } | Message::Reject { .. } | Message::Joined(_) | Message::Left(_) | Message::Cine(_) | Message::SnapInfo { .. } | Message::SnapChunk { .. } | Message::WorldReset { .. } | Message::World { .. } | Message::BusyList { .. } | Message::PassWait(_) | Message::Place(_) | Message::Ops { .. } | Message::Turrets(_) | Message::Ask { .. } | Message::SaveRequest { .. } | Message::SaveAck { .. } | Message::SaveRelease { .. } | Message::TradeAck { .. } | Message::DamageAck { .. } | Message::Kick => {}
        }
    }

    fn send_welcome(&self, to: SocketAddr, slot: u8) {
        let players: Vec<PlayerInfo> = self.peers.iter().map(|p| p.info.clone()).collect();
        let ops = players.iter().find(|p| p.slot == slot).and_then(|p| self.ops_acked.get(&p.id)).copied().unwrap_or(self.ops_seq);
        self.send(to, &Message::Welcome { slot, map: self.map.clone(), players, ops, epoch: self.epoch, run: self.run });
    }

    /// Убрать игрока у хоста: `Left` остальным (с повторами) и в события.
    fn drop_peer(&mut self, i: usize, now: Instant, events: &mut Vec<Event>, why: Gone) {
        let peer = self.peers.remove(i);
        self.forget_steps(peer.info.id);
        self.offers.remove(&peer.info.id);
        self.save_in.remove(&peer.info.id);
        if let Some((_, pending, _)) = &mut self.save_releasing { pending.remove(&peer.info.id); }
        self.wanted.remove(&peer.info.id);
        self.world_acked.remove(&peer.info.id);
        self.ops_acked.remove(&peer.info.id);
        self.ops_sent.remove(&peer.info.id);
        let others: Vec<SocketAddr> = self.peers.iter().filter_map(|p| p.addr).collect();
        for a in others {
            self.send_repeated(a, &Message::Left(peer.info.clone()), now);
        }
        events.push(Event::Left(peer.info, why));
    }

    fn host_timers(&mut self, now: Instant, events: &mut Vec<Event>) {
        let timeout = self.timeout_at(now);
        while let Some(i) = self.peers.iter().position(|p| p.addr.is_some() && now.saturating_duration_since(p.heard) > if p.joining { timeout.max(LOAD_GRACE) } else { timeout }) {
            self.drop_peer(i, now, events, Gone::Timeout);
        }
        if self.world_out.is_some() && now.saturating_duration_since(self.world_sent) >= WORLD_RETRY {
            self.world_push(now);
        }
        self.ops_push(now);
        self.save_release_push(now);
        if now.saturating_duration_since(self.last_ping) >= KEEPALIVE {
            self.last_ping = now;
            for peer in &self.peers {
                if let Some(a) = peer.addr {
                    self.send(a, &Message::Ping);
                }
            }
        }
    }

    fn client_handle(&mut self, msg: Message, from: SocketAddr, now: Instant, events: &mut Vec<Event>) {
        if Some(from) != self.host_addr {
            return;
        }
        self.host_heard = now;
        match msg {
            Message::Welcome { slot, map, players, ops, epoch, run } => {
                if self.state != State::Connecting {
                    return;
                }
                self.state = State::Connected;
                self.epoch = epoch;
                self.previous_epoch = epoch;
                self.run = run;
                self.ops_next = Some(ops.wrapping_add(1));
                self.slot = slot;
                self.map = map.clone();
                self.peers = players.iter().map(|p| Peer { info: p.clone(), addr: None, heard: now, joining: false, trade_next: 1, trade_buffer: Default::default() }).collect();
                events.push(Event::Connected { slot, map, players });
            }
            Message::Reject { text } => {
                if self.state == State::Connecting {
                    self.state = State::Rejected;
                    events.push(Event::Rejected(text));
                }
            }
            Message::Joined(info) => {
                if self.state == State::Connected && info.id != self.id && self.peers.iter().all(|p| p.info.id != info.id) {
                    self.forget_steps(info.id);
                    self.peers.push(Peer { info: info.clone(), addr: None, heard: now, joining: false, trade_next: 1, trade_buffer: Default::default() });
                    events.push(Event::Joined(info));
                }
            }
            Message::Left(info) => {
                if let Some(i) = self.peers.iter().position(|p| p.info.id == info.id).filter(|_| info.id != self.id) {
                    let peer = self.peers.remove(i);
                    self.forget_steps(peer.info.id);
                    events.push(Event::Left(peer.info, Gone::Quit));
                }
            }
            Message::Pose(pose) => {
                if self.state == State::Connected && pose.id != self.id && self.peers.iter().any(|p| p.info.id == pose.id) && self.fresh(&pose) {
                    events.push(Event::Pose(pose));
                }
            }
            Message::Outfit(f) => {
                if self.state == State::Connected && f.id != self.id && self.peers.iter().any(|p| p.info.id == f.id) {
                    events.push(Event::Outfit(f));
                }
            }
            Message::Wear(w) => {
                if self.state == State::Connected && w.id != self.id && self.peers.iter().any(|p| p.info.id == w.id) {
                    events.push(Event::Wear(w));
                }
            }
            Message::Damage(d) => {
                if self.state == State::Connected && d.epoch == self.epoch && d.to == self.id && self.new_damage(&d) {
                    events.push(Event::Damage(d));
                }
            }
            Message::Cine(c) => {
                if self.state == State::Connected {
                    events.push(Event::Cine(c));
                }
            }
            Message::Turrets(list) => {
                if self.state == State::Connected {
                    events.push(Event::Turrets(list));
                }
            }
            Message::Bye | Message::Kick => {
                if self.state == State::Connected || self.state == State::Connecting {
                    self.state = State::Closed;
                    let why = if matches!(msg, Message::Kick) { Gone::Kicked } else { Gone::Quit };
                    events.push(Event::Disconnected(why));
                }
            }
            Message::SnapInfo { nonce, size, ops } => {
                let size = size as usize;
                if nonce != self.snap_nonce || self.snap_req.is_none() || self.snap_in.is_some() || size == 0 || size > SNAP_MAX {
                    return;
                }
                // Снимок несёт действия скриптов по номер `ops`: принятые до него не делать, ждать следующих.
                self.ops_next = Some(ops.wrapping_add(1));
                events.push(Event::OpsBase);
                let n = size.div_ceil(SNAP_CHUNK);
                self.snap_in = Some(SnapIn { data: vec![0; size], have: vec![false; n], asked: vec![None; n], got: 0 });
                self.snap_timers(now);
            }
            Message::SnapChunk { nonce, index, data } => {
                if nonce != self.snap_nonce { return; }
                let Some(s) = self.snap_in.as_mut() else { return };
                let i = index as usize;
                let at = i * SNAP_CHUNK;
                let want = s.data.len().saturating_sub(at).min(SNAP_CHUNK);
                if i >= s.have.len() || s.have[i] || data.len() != want {
                    return;
                }
                s.data[at..at + want].copy_from_slice(&data);
                s.have[i] = true;
                s.got += 1;
                if s.got == s.have.len() {
                    let s = self.snap_in.take().unwrap();
                    self.snap_req = None;
                    events.push(Event::Snapshot(s.data));
                } else {
                    self.snap_timers(now);
                }
            }
            Message::WorldReset { epoch, map, restore, world_rev } => {
                if self.state == State::Connected && (epoch.wrapping_sub(self.epoch) as i32) > 0 {
                    self.previous_epoch = self.epoch;
                    self.epoch = epoch;
                    self.map = map.clone();
                    self.snap_in = None;
                    self.snap_req = None;
                    self.trade_pending.clear();
                    self.damage_pending.clear();
                    self.trade_seq = 0;
                    self.save_out = None;
                    self.world_in = None;
                    self.world_rev = world_rev;
                    // Дальше — своя загрузка мира хоста.
                    self.grace = Some(now + LOAD_GRACE);
                    events.push(Event::WorldReset(map, restore));
                }
            }
            Message::SaveRequest { epoch, seq, loading } => {
                if epoch == self.epoch && self.state == State::Connected && self.save_seen.is_none_or(|old| (seq.wrapping_sub(old) as i32) > 0) {
                    if loading { self.grace = Some(now + LOAD_GRACE); }
                    self.save_seen = Some(seq);
                    self.save_out = None;
                    events.push(Event::SaveRequest(seq));
                }
            }
            Message::SaveAck { epoch, seq } => {
                if epoch == self.epoch && self.save_out.as_ref().is_some_and(|out| out.0 == seq) { self.save_out = None; }
            }
            Message::TradeAck { epoch, seq } => { if epoch == self.epoch { self.trade_pending.remove(&seq); } }
            Message::DamageAck { epoch, seq } => { if epoch == self.epoch { self.damage_pending.remove(&seq); } }
            Message::SaveRelease { epoch, seq } => {
                if epoch == self.epoch && self.save_seen == Some(seq) {
                    self.send(from, &Message::SaveReleaseAck { epoch, seq });
                    events.push(Event::SaveRelease(seq));
                }
            }
            Message::PassWait(p) => {
                if self.state == State::Connected {
                    // Хост едет: дальше его загрузка, а потом своя.
                    if p.go {
                        self.grace = Some(now + LOAD_GRACE);
                    }
                    events.push(Event::PassWait(p));
                }
            }
            Message::World { rev, index, total, data } => {
                if self.state == State::Connected {
                    self.world_chunk(rev, index, total, data, from, events);
                }
            }
            Message::BusyList { locks, refused } => events.push(Event::BusyList(locks, refused)),
            Message::Place(p) => {
                // Номера хоста растут: повторы прежних (и уже принятых между ними) — мимо.
                if self.state == State::Connected && (p.seq.wrapping_sub(self.place_seq) as i32) > 0 {
                    self.place_seq = p.seq;
                    events.push(Event::Place(p));
                }
            }
            Message::Ops { map, first, ops } => self.ops_in(map, first, ops, from, events),
            Message::Ask { to, seq, text, buttons } => {
                if self.state == State::Connected && to == self.id {
                    events.push(Event::Ask { seq, text, buttons });
                }
            }
            Message::Ping | Message::Hello { .. } | Message::SnapReq { .. } | Message::SnapGet { .. } | Message::WorldAck { .. } | Message::Trade { .. } | Message::BusyReq { .. } | Message::OpsAck { .. } | Message::Broke { .. } | Message::Answer { .. } | Message::Took { .. } | Message::PassCancel | Message::SavePart { .. } | Message::SaveReleaseAck { .. } => {}
        }
    }

    /// Гость: просить недостающие куски снимка — не больше `SNAP_WINDOW` без ответа, пропавшие снова через `SNAP_RETRY`;
    /// пока нет `SnapInfo` — повторять `SnapReq`.
    fn snap_timers(&mut self, now: Instant) {
        let Some(to) = self.host_addr else { return };
        let Some(s) = self.snap_in.as_mut() else {
            if self.snap_req.is_some_and(|t| now.saturating_duration_since(t) >= SNAP_REQ_RETRY) {
                self.snap_req = Some(now);
                self.send(to, &Message::SnapReq { nonce: self.snap_nonce });
            }
            return;
        };
        let waiting = (0..s.have.len()).filter(|&i| !s.have[i] && s.asked[i].is_some_and(|t| now.saturating_duration_since(t) < SNAP_RETRY)).count();
        let mut room = SNAP_WINDOW.saturating_sub(waiting);
        let mut ask = Vec::new();
        for i in 0..s.have.len() {
            if room == 0 {
                break;
            }
            if !s.have[i] && s.asked[i].is_none_or(|t| now.saturating_duration_since(t) >= SNAP_RETRY) {
                s.asked[i] = Some(now);
                ask.push(i as u32);
                room -= 1;
            }
        }
        for index in ask {
            self.send(to, &Message::SnapGet { nonce: self.snap_nonce, index });
        }
    }

    fn client_timers(&mut self, now: Instant, events: &mut Vec<Event>) {
        match self.state {
            State::Connecting => {
                if now.saturating_duration_since(self.last_hello) >= HELLO_RETRY {
                    self.send_hello();
                    self.last_hello = now;
                }
            }
            State::Connected => {
                if now.saturating_duration_since(self.host_heard) > self.timeout_at(now) {
                    self.state = State::Closed;
                    events.push(Event::Disconnected(Gone::Timeout));
                    return;
                }
                if now.saturating_duration_since(self.last_ping) >= KEEPALIVE {
                    self.last_ping = now;
                    if let Some(a) = self.host_addr {
                        self.send(a, &Message::Ping);
                    }
                }
                self.snap_timers(now);
                self.save_push(now);
                self.retry_trades(now);
            }
            State::Rejected | State::Closed => {}
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.bye();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> NetId {
        NetId::parse(s).unwrap()
    }

    fn pose(owner: &str, step: u32) -> Pose {
        Pose { id: id(owner), step, proto: "Sml301".into(), map: "r1m1".into(), pos: [1.0, 2.5, -3.0], rot: [0.0, 0.7071, 0.0, 0.7071], vel: [4.0, 0.0, 5.5], ang: [0.0, 0.1, 0.0], health: 87.5, alive: true, lights: true, horn: true, cam: Some(([1.0, 6.0, -12.0], [0.0, -0.2, 0.98])), ..Default::default() }
    }

    fn info(slot: u8, nick: &str, i: &str) -> PlayerInfo {
        PlayerInfo { slot, nick: nick.into(), id: id(i), avatar: String::new() }
    }

    /// Гонит опрос всех сессий, пока не пройдёт `rounds` кругов; события — по сессиям.
    fn pump(sessions: &mut [&mut Session], rounds: usize) -> Vec<Vec<Event>> {
        let mut all = vec![Vec::new(); sessions.len()];
        for _ in 0..rounds {
            for (s, out) in sessions.iter_mut().zip(all.iter_mut()) {
                out.extend(s.poll());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        all
    }

    fn pair(password: &str) -> (Session, Session) {
        let mut host = Session::host(0, "secret", "Хост", id("HOST")).unwrap();
        host.set_map("r1m1");
        let client = Session::join(&format!("127.0.0.1:{}", host.local_port()), password, "Гость", id("GST1")).unwrap();
        (host, client)
    }

    #[test]
    fn every_message_roundtrips() {
        let messages = vec![
            Message::Hello { version: VERSION, password: "пароль".into(), nick: "Ник Нейм".into(), id: id("AB12"), avatar: "r1_man:2:17".into() },
            Message::Welcome { slot: 2, map: "r1m2".into(), players: vec![info(0, "Хост", "HOST"), info(2, "Гость", "GST1")], ops: 17, epoch: 3, run: 112233 },
            Message::Welcome { slot: 1, map: String::new(), players: vec![], ops: 0, epoch: 0, run: 42 },
            Message::Reject { text: "неверный пароль".into() },
            Message::Pose(pose("ZZ99", 123_456)),
            Message::Pose(Pose { alive: false, proto: String::new(), ..pose("0000", u32::MAX) }),
            Message::Pose(Pose { key: 17, armor: [310.5, 0.0], belong: -5, steer: -0.3, damage: 2, fire: 0b1011, outfit: 0xDEAD_BEEF, aim: Some([10.0, -2.0, 300.5]), braking: true, ..pose("AI01", 9) }),
            Message::Joined(info(3, "Новый", "NEW3")),
            Message::Joined(PlayerInfo { avatar: "mask_lisa:0:0".into(), ..info(4, "С аватаром", "AV04") }),
            Message::Left(info(3, "Новый", "NEW3")),
            Message::Ping,
            Message::Bye,
            Message::Outfit(Outfit { id: id("AB12"), key: 3, entity: 42, proto: "Sml301".into(), parts: vec![("CABIN_SMALL_GUN".into(), "hurricane01".into()), ("BASKET".into(), String::new())], props: vec![("CABIN_SMALL_GUN".into(), vec![(28, 41.5), (29, 600.0)])], skin: 2, name: "BanditCar1".into(), towed_by: Some(7) }),
            Message::Outfit(Outfit { id: id("AB12"), key: 0, entity: -1, proto: String::new(), parts: vec![], props: vec![], skin: -1, name: String::new(), towed_by: None }),
            Message::Wear(Wear { id: id("AB12"), key: 0, parts: vec![WearPart { slot: "CABIN".into(), durability: 120.5, variants: vec![0, 2, 1], jaded: vec![(1, "ET_PS_FIRE_SMALL".into(), [0.1, 0.5, -1.0])], decal_seq: 12, decals: vec![(12, 3, 7, [0.1, 0.2, 0.3, 0.0, 0.0, 1.0])], dents: vec![[120, -350, 2100, 0, 0, -40, 600, -800, 0, 0, 650, 0, 1000, 0]] }] }),
            Message::Damage(Damage { epoch: 2, from: id("AB12"), to: id("HOST"), key: 4, by: 0, seq: 77, part: 3, raw: 12.5, kind: 1, agent: 0, hit: Some([1.0, 2.0, 3.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0]), decal: Some(3) }),
            Message::DamageAck { epoch: 2, seq: 77 },
            Message::Cine(Cine { step: 77, active: true, pos: [1.0, 2.0, 3.0], rot: [0.0, 0.0, 0.0, 1.0], zoom: 1.5, panel: true, gui_hidden: true, fade: Some(128), text: "Отец: пора".into(), msg: 8801, scroll_msg: -1, scroll_time: 2.5 }),
            Message::Cine(Cine::default()),
            Message::SnapReq { nonce: 3 },
            Message::WorldReset { epoch: 7, map: "r1m2".into(), restore: true, world_rev: 5 },
            Message::SnapInfo { nonce: 3, size: 1_234_567, ops: 42 },
            Message::Ops {
                map: "r1m1".into(),
                first: 7,
                ops: vec![
                    Op::Spawn(Spawn { id: 5000, parent: -1, proto: "Лиса".into(), name: "LisaCine".into(), model: "r1_lisa".into(), skin: 2, scale: 1.5, belong: 1100, pos: [1.0, 2.0, 3.0], rot: [0.0, 0.0, 0.0, 1.0] }),
                    Op::Move { id: 5000, pos: [4.0, 5.0, 6.0], rot: [0.0, 1.0, 0.0, 0.0] },
                    Op::Kill { id: 12 },
                    Op::Anim { id: 5000, action: 3, restart: true },
                    Op::Next { id: 5000, action: 3, next: Some(1) },
                    Op::Next { id: 5000, action: 3, next: None },
                    Op::Break { id: 77, destroyed: true },
                    Op::Placement { index: 1234, removed: false },
                    Op::Music(Some("Battle1".into())),
                    Op::Music(None),
                    Op::WalkPath { id: 5000, name: "path_lisa".into(), set: true },
                    Op::Fading { important: true, by_id: true, text: "fm_take_quest".into(), params: vec![(true, "250".into()), (false, "Южный".into())] },
                    Op::Effect { name: "ET_PS_HARD_EXPLOSION".into(), pos: [1.0, 2.0, 3.0], life: Some(2.5) },
                    Op::Effect { name: "ET_PS_FIRE".into(), pos: [1.0, 2.0, 3.0], life: None },
                ],
            },
            Message::OpsAck { upto: 19 },
            Message::Broke { index: 4321, removed: true },
            Message::Turrets(vec![TurretState { target: 7, aim: [1.0, 2.0, 3.0], firing: true, health: 250.5 }]),
            Message::Ops { map: "r1m1".into(), first: 9, ops: vec![Op::Turret { target: 12 }, Op::Credit { to: id("AB12"), belong: 1002 }, Op::BossIndicator { id: 42 }, Op::ArmState { id: 42, dir: [1.0, 0.0, 0.0], action: 3, elapsed: 100, exploded: 1, load: 51 }, Op::PlatformState { id: 42, pos: [1.0, 2.0, 3.0], rot: [0.0, 0.0, 0.0, 1.0], action: 1, elapsed: 20, stage: 2, dead: false }, Op::BossBar { status: Some(("bossMetalArm".into(), "Босс".into(), 3.0, 4.0)) }] },
            Message::SnapGet { nonce: 3, index: 99 },
            Message::SnapChunk { nonce: 3, index: 7, data: (0..SNAP_CHUNK as u32).map(|x| x as u8).collect() },
            Message::SnapChunk { nonce: 3, index: 0, data: vec![] },
            Message::World { rev: 5, index: 2, total: 3, data: vec![1, 2, 3] },
            Message::WorldAck { rev: u32::MAX },
            Message::Trade { epoch: 3, seq: 9, data: vec![7; 300] },
            Message::TradeAck { epoch: 3, seq: 9 },
            Message::BusyReq { key: None },
            Message::BusyReq { key: Some(crate::netshop::Key { building: 4321, counter: 2, x: -1, y: 7, proto: "Кабина".into() }) },
            Message::BusyList { locks: vec![(id("AB12"), crate::netshop::Key { building: 1, counter: 1, x: 0, y: 0, proto: "Cabin01".into() })], refused: vec![(id("CD34"), crate::netshop::ware_key(9, "Ware"))] },
            Message::BusyList { locks: vec![], refused: vec![] },
            Message::PassWait(PassWait { map: "r1m2".into(), pos: [1.0, 2.0, 3.0], radius: 40.0, ready: vec![id("AB12")], go: false, initiator: Some(id("GST1")) }),
            Message::Ask { to: id("GST1"), seq: 7, text: "Выехать?".into(), buttons: 3 },
            Message::Answer { seq: 7, r: 1 },
            Message::Took { vehicle: 4242 },
            Message::PassCancel,
            Message::SaveRequest { epoch: 3, seq: 4, loading: true },
            Message::SaveAck { epoch: 3, seq: 4 },
            Message::SaveRelease { epoch: 3, seq: 4 },
            Message::SaveReleaseAck { epoch: 3, seq: 4 },
            Message::SavePart { epoch: 3, seq: 4, index: 1, total: 2, data: vec![1, 2, 3] },
            Message::PassWait(PassWait::default()),
            Message::Place(Place { seq: 7, spots: vec![(id("AB12"), [1.0, 2.0, 3.0], 90.0), (id("CD34"), [4.0, 5.0, 6.0], -45.0)], forced: true }),
        ];
        for m in messages {
            let bytes = m.encode();
            assert_eq!(Message::decode(&bytes), Some(m.clone()), "{m:?}");
            // Любой обрезанный и любой удлинённый пакет — не сообщение.
            for n in 0..bytes.len() {
                assert_eq!(Message::decode(&bytes[..n]), None, "обрезан до {n}: {m:?}");
            }
            let mut longer = bytes.clone();
            longer.push(0);
            assert_eq!(Message::decode(&longer), None, "{m:?}");
        }
    }

    #[test]
    fn garbage_is_not_a_message() {
        assert_eq!(Message::decode(b""), None);
        assert_eq!(Message::decode(b"HTTP/1.1 200"), None);
        assert_eq!(Message::decode(&[b'E', b'X', 99]), None);
        // Строчный идентификатор и NaN в позе.
        let mut hello = Message::Hello { version: 1, password: "p".into(), nick: "n".into(), id: id("AB12"), avatar: String::new() }.encode();
        hello[5] = b'a';
        assert_eq!(Message::decode(&hello), None);
        let mut bad = Message::Pose(pose("AB12", 1)).encode();
        let health = 87.5f32.to_le_bytes();
        let at = bad.windows(4).position(|w| w == health).expect("здоровье в позе");
        bad[at..at + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(Message::decode(&bad), None);
    }

    #[test]
    fn long_strings_are_clipped_on_char_boundary() {
        let nick = "я".repeat(300);
        let m = Message::Reject { text: nick };
        let Some(Message::Reject { text }) = Message::decode(&m.encode()) else { panic!("не разобралось") };
        assert_eq!(text.len(), 254);
        assert_eq!(clean_nick(&"x".repeat(100)).chars().count(), NICK_CHARS);
        assert_eq!(clean_nick("  \n "), "Игрок");
    }

    #[test]
    fn ids_are_valid() {
        assert_eq!(NetId::parse("ab12"), Some(id("AB12")));
        assert_eq!(NetId::parse("ABC"), None);
        assert_eq!(NetId::parse("ABCDE"), None);
        assert_eq!(NetId::parse("AB-1"), None);
        let a = NetId::random();
        let b = NetId::random();
        assert_ne!(a, b);
        assert!(NetId::parse(a.as_str()) == Some(a));
    }

    #[test]
    fn host_needs_a_password() {
        assert!(Session::host(0, "", "Хост", id("HOST")).is_err());
    }

    #[test]
    fn handshake() {
        let (mut host, mut client) = pair("secret");
        let ev = pump(&mut [&mut host, &mut client], 100);
        let (h, c) = (&ev[0], &ev[1]);
        assert!(h.contains(&Event::Joined(info(1, "Гость", "GST1"))), "{h:?}");
        let want = vec![info(0, "Хост", "HOST"), info(1, "Гость", "GST1")];
        assert!(c.contains(&Event::Connected { slot: 1, map: "r1m1".into(), players: want.clone() }), "{c:?}");
        assert_eq!(client.state(), State::Connected);
        assert_eq!(client.slot(), 1);
        assert_eq!(client.map(), "r1m1");
        assert!(host.connected() && client.connected());
        assert_eq!(client.players().cloned().collect::<Vec<_>>(), want);
        assert_eq!(host.players().cloned().collect::<Vec<_>>(), want);
        // Повторные Hello (потерялся Welcome) не заводят второго игрока.
        client.send_hello();
        pump(&mut [&mut host, &mut client], 20);
        assert_eq!(host.players().count(), 2);
    }

    /// Снимок мира: гость просит, хост собирает (событие) и отдаёт, гость тянет куски окном и переспрашивает пропавшие —
    /// хост «теряет» каждый пятый кусок при первой отдаче.
    #[test]
    fn snapshot_transfer_survives_loss() {
        let (mut host, mut client) = pair("secret");
        pump(&mut [&mut host, &mut client], 50);
        client.request_snapshot();
        let ev = pump(&mut [&mut host, &mut client], 20);
        let wanted: Vec<_> = ev[0].iter().filter(|e| matches!(e, Event::SnapshotWanted(_))).cloned().collect();
        assert_eq!(wanted, vec![Event::SnapshotWanted(id("GST1"))]);
        let data: Vec<u8> = (0..SNAP_CHUNK * 37 + 123).map(|i| (i * 31 % 251) as u8).collect();
        host.snap_lose = (0..38).step_by(5).collect();
        host.offer_snapshot(id("GST1"), data.clone());
        let mut got = None;
        for _ in 0..400 {
            for e in pump(&mut [&mut host, &mut client], 1).remove(1) {
                if let Event::Snapshot(b) = e {
                    got = Some(b);
                }
            }
            if got.is_some() {
                break;
            }
        }
        assert_eq!(got.as_deref(), Some(&data[..]));
        assert!(host.snap_lose.is_empty(), "все потери переспрошены");
        assert!(client.snapshot_progress().is_none());
        // Возрождение: новая просьба — хост собирает мир заново, а не отдаёт прежний.
        client.request_snapshot();
        let ev = pump(&mut [&mut host, &mut client], 20);
        assert_eq!(ev[0].iter().filter(|e| matches!(e, Event::SnapshotWanted(_))).count(), 1, "{:?}", ev[0]);
    }

    #[test]
    fn ops_stream_in_order_after_snapshot() {
        let (mut host, mut client) = pair("secret");
        pump(&mut [&mut host, &mut client], 50);
        // Вход без снимка (`--join`): действия — с мига входа.
        host.send_ops("r1m1", vec![Op::Kill { id: 1 }, Op::Kill { id: 2 }]);
        let ev = pump(&mut [&mut host, &mut client], 10);
        assert!(ev[1].contains(&Event::Ops("r1m1".into(), vec![Op::Kill { id: 1 }, Op::Kill { id: 2 }])), "после входа — сразу");
        client.request_snapshot();
        let ev = pump(&mut [&mut host, &mut client], 10);
        assert!(ev[0].contains(&Event::SnapshotWanted(id("GST1"))));
        host.offer_snapshot(id("GST1"), vec![1, 2, 3]);
        let ev = pump(&mut [&mut host, &mut client], 10);
        assert!(ev[1].contains(&Event::OpsBase) && ev[1].iter().any(|e| matches!(e, Event::Snapshot(_))));
        // Пропуск (пакет с номера 5 раньше 3–4) не событие; дальше всё по порядку, ровно по разу.
        let from = client.host_addr.unwrap();
        let mut early = Vec::new();
        client.ops_in("r1m1".into(), 5, vec![Op::Kill { id: 5 }], from, &mut early);
        assert!(early.is_empty(), "пропуск ждёт повтора");
        host.send_ops("r1m1", vec![Op::Kill { id: 3 }, Op::Kill { id: 4 }]);
        host.send_ops("r1m1", vec![Op::Music(Some("m".into()))]);
        let start = Instant::now();
        let mut got = Vec::new();
        for k in 1..6u64 {
            let t = start + Duration::from_millis(k * 300);
            for _ in 0..5 {
                host.poll_at(t);
                for e in client.poll_at(t) {
                    if let Event::Ops(map, ops) = e {
                        assert_eq!(map, "r1m1");
                        got.extend(ops);
                    }
                }
            }
        }
        assert_eq!(got, vec![Op::Kill { id: 3 }, Op::Kill { id: 4 }, Op::Music(Some("m".into()))], "по порядку и без повторов");
        assert_eq!(host.ops_acked.get(&id("GST1")), Some(&5), "гость подтвердил всё");
    }

    #[test]
    fn world_sync_survives_loss_and_skips_old() {
        let (mut host, mut client) = pair("secret");
        pump(&mut [&mut host, &mut client], 50);
        let data: Vec<u8> = (0..SNAP_CHUNK * 3 + 10).map(|i| (i * 7 % 253) as u8).collect();
        host.world_lose = [0, 2].into_iter().collect();
        host.send_world(&data);
        let start = Instant::now();
        let mut got = Vec::new();
        for k in 1..10u64 {
            let t = start + Duration::from_millis(k * 300);
            for _ in 0..20 {
                host.poll_at(t);
                got.extend(client.poll_at(t).into_iter().filter_map(|e| if let Event::World(b) = e { Some(b) } else { None }));
            }
        }
        assert_eq!(got, vec![data.clone()], "одна ревизия, целиком, после переспроса потерянного");
        assert_eq!(host.world_acked.get(&id("GST1")), Some(&1), "гость подтвердил");
        // Новая ревизия доходит; подтверждённая больше не повторяется.
        host.send_world(&[9; 5]);
        let ev = pump(&mut [&mut host, &mut client], 20);
        assert_eq!(ev[1].iter().filter(|e| matches!(e, Event::World(b) if b == &[9; 5])).count(), 1);
        // Опоздавший кусок старой ревизии — не событие.
        let mut events = Vec::new();
        let from = client.host_addr.unwrap();
        client.world_chunk(1, 0, 1, vec![1], from, &mut events);
        assert!(events.is_empty());
    }

    #[test]
    fn wrong_password_is_rejected() {
        let (mut host, mut client) = pair("не тот");
        let ev = pump(&mut [&mut host, &mut client], 100);
        assert_eq!(ev[1], vec![Event::Rejected("неверный пароль".into())]);
        assert!(ev[0].is_empty());
        assert_eq!(client.state(), State::Rejected);
        assert_eq!(host.players().count(), 1);
        assert!(!host.connected());
    }

    #[test]
    fn wrong_version_and_taken_id_are_rejected() {
        let mut host = Session::host(0, "secret", "Хост", id("HOST")).unwrap();
        let raw = UdpSocket::bind("127.0.0.1:0").unwrap();
        raw.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let to = format!("127.0.0.1:{}", host.local_port());
        let ask = |m: Message, host: &mut Session| {
            raw.send_to(&m.encode(), &to).unwrap();
            std::thread::sleep(Duration::from_millis(20));
            host.poll();
            let mut b = [0u8; 2048];
            let (n, _) = raw.recv_from(&mut b).unwrap();
            Message::decode(&b[..n]).unwrap()
        };
        let old = ask(Message::Hello { version: 99, password: "secret".into(), nick: "Старый".into(), id: id("OLD1"), avatar: String::new() }, &mut host);
        assert_eq!(old, Message::Reject { text: format!("версия протокола 99 не подходит, нужна {VERSION}") });
        let twin = ask(Message::Hello { version: VERSION, password: "secret".into(), nick: "Двойник".into(), id: id("HOST"), avatar: String::new() }, &mut host);
        assert_eq!(twin, Message::Reject { text: "идентификатор HOST уже занят".into() });
        assert_eq!(host.players().count(), 1);
    }

    #[test]
    fn pose_goes_through_host_to_third_player() {
        let mut host = Session::host(0, "secret", "Хост", id("HOST")).unwrap();
        host.set_map("r1m1");
        let addr = format!("127.0.0.1:{}", host.local_port());
        let mut a = Session::join(&addr, "secret", "Анна", id("ANNA")).unwrap();
        let mut b = Session::join(&addr, "secret", "Борис", id("BORS")).unwrap();
        let ev = pump(&mut [&mut host, &mut a, &mut b], 100);
        // Второй клиент узнаёт о первом из Welcome, первый о втором — из Joined.
        let joined_b = Event::Joined(info(2, "Борис", "BORS"));
        let joined_a = Event::Joined(info(1, "Анна", "ANNA"));
        assert!(ev[1].contains(&joined_b) && ev[2].iter().any(|e| matches!(e, Event::Connected { players, .. } if players.contains(&info(1, "Анна", "ANNA")))), "{ev:?}");
        assert!(ev[0].contains(&joined_a) && ev[0].contains(&joined_b));
        assert_eq!(b.players().count(), 3);

        // Анна шлёт позу (с чужим id в пакете — хост поправит), её видят хост и Борис, но не она сама.
        a.send_pose(&Pose { braking: true, ..pose("HOST", 7) });
        let ev = pump(&mut [&mut host, &mut a, &mut b], 30);
        let want = Pose { id: id("ANNA"), braking: true, ..pose("ANNA", 7) };
        assert!(ev[0].contains(&Event::Pose(want.clone())), "{:?}", ev[0]);
        assert!(ev[2].contains(&Event::Pose(want.clone())), "{:?}", ev[2]);
        assert!(!ev[1].iter().any(|e| matches!(e, Event::Pose(_))));

        // Поза хоста — обоим клиентам; опоздавшая (меньший шаг) и повторная отбрасываются.
        host.send_pose(&pose("XXXX", 1));
        a.send_pose(&pose("ANNA", 7));
        a.send_pose(&pose("ANNA", 6));
        a.send_pose(&pose("ANNA", 8));
        let ev = pump(&mut [&mut host, &mut a, &mut b], 30);
        let from_host = Event::Pose(Pose { id: id("HOST"), ..pose("HOST", 1) });
        assert!(ev[1].contains(&from_host) && ev[2].contains(&from_host));
        let steps = |e: &[Event]| e.iter().filter_map(|e| if let Event::Pose(p) = e { Some((p.id, p.step)) } else { None }).collect::<Vec<_>>();
        assert_eq!(steps(&ev[2]), vec![(id("HOST"), 1), (id("ANNA"), 8)]);
        assert_eq!(steps(&ev[0]), vec![(id("ANNA"), 8)]);
    }

    #[test]
    fn outfit_and_damage_go_through_host() {
        let mut host = Session::host(0, "secret", "Хост", id("HOST")).unwrap();
        host.set_map("r1m1");
        let addr = format!("127.0.0.1:{}", host.local_port());
        let mut a = Session::join(&addr, "secret", "Анна", id("ANNA")).unwrap();
        let mut b = Session::join(&addr, "secret", "Борис", id("BORS")).unwrap();
        pump(&mut [&mut host, &mut a, &mut b], 100);

        // Снаряжение Анны видят хост и Борис; машины ИИ (ключ не 0) от клиента хост не пересылает.
        let f = Outfit { id: id("XXXX"), key: 0, entity: -1, proto: "Sml301".into(), parts: vec![("CABIN_SMALL_GUN".into(), "hurricane01".into())], props: vec![("CABIN_SMALL_GUN".into(), vec![(28, 50.0)])], skin: 1, name: String::new(), towed_by: None };
        a.send_outfit(&f);
        a.send_outfit(&Outfit { key: 5, ..f.clone() });
        a.send_pose(&Pose { key: 5, ..pose("ANNA", 3) });
        let ev = pump(&mut [&mut host, &mut a, &mut b], 30);
        let want = Event::Outfit(Outfit { id: id("ANNA"), ..f.clone() });
        for e in [&ev[0], &ev[2]] {
            assert_eq!(e.iter().filter(|e| matches!(e, Event::Outfit(_))).collect::<Vec<_>>(), vec![&want], "{e:?}");
            assert!(!e.iter().any(|e| matches!(e, Event::Pose(_))));
        }

        // Урон Анны по Борису — через хоста, один раз, хотя уходит с повторами; от кого — подставлено хостом.
        a.send_damage(&Damage { epoch: 0, from: id("BORS"), to: id("BORS"), key: 0, by: 0, seq: 0, part: 2, raw: 30.0, kind: 1, agent: 0, hit: None, decal: None });
        a.send_damage(&Damage { epoch: 0, from: id("XXXX"), to: id("HOST"), key: 7, by: 0, seq: 0, part: 0, raw: 5.0, kind: 0, agent: 1, hit: None, decal: None });
        let ev = pump(&mut [&mut host, &mut a, &mut b], 400);
        let got = |e: &[Event]| e.iter().filter_map(|e| if let Event::Damage(d) = e { Some(d.clone()) } else { None }).collect::<Vec<_>>();
        let to_b = got(&ev[2]);
        assert_eq!(to_b.len(), 1, "{to_b:?}");
        assert_eq!((to_b[0].from, to_b[0].raw, to_b[0].part), (id("ANNA"), 30.0, 2));
        let to_host = got(&ev[0]);
        assert_eq!(to_host.len(), 1, "{to_host:?}");
        assert_eq!((to_host[0].from, to_host[0].key), (id("ANNA"), 7));
        assert!(got(&ev[1]).is_empty());

        // Катсцену шлёт только хост.
        a.send_cine(&Cine { active: true, ..Default::default() });
        host.send_cine(&Cine { active: true, text: "т".into(), ..Default::default() });
        let ev = pump(&mut [&mut host, &mut a, &mut b], 30);
        for e in [&ev[1], &ev[2]] {
            assert_eq!(e.iter().filter(|e| matches!(e, Event::Cine(c) if c.active && c.text == "т")).count(), 1, "{e:?}");
        }
        assert!(!ev[0].iter().any(|e| matches!(e, Event::Cine(_))));
    }

    #[test]
    fn client_bye_and_drop_tell_everyone() {
        let mut host = Session::host(0, "secret", "Хост", id("HOST")).unwrap();
        let addr = format!("127.0.0.1:{}", host.local_port());
        let mut a = Session::join(&addr, "secret", "Анна", id("ANNA")).unwrap();
        let mut b = Session::join(&addr, "secret", "Борис", id("BORS")).unwrap();
        pump(&mut [&mut host, &mut a, &mut b], 100);
        a.bye();
        let ev = pump(&mut [&mut host, &mut b], 60);
        let left = Event::Left(info(1, "Анна", "ANNA"), Gone::Quit);
        // Left идёт трижды, а событие — одно.
        assert_eq!(ev[0].iter().filter(|e| **e == left).count(), 1);
        assert_eq!(ev[1].iter().filter(|e| **e == left).count(), 1);
        assert_eq!(host.players().count(), 2);
        assert_eq!(b.players().count(), 2);
        // Слот освобождается: новый клиент садится на 1.
        let mut c = Session::join(&addr, "secret", "Вера", id("VERA")).unwrap();
        let ev = pump(&mut [&mut host, &mut b, &mut c], 100);
        assert!(ev[0].contains(&Event::Joined(info(1, "Вера", "VERA"))), "{:?}", ev[0]);
        drop(c);
        let ev = pump(&mut [&mut host, &mut b], 60);
        assert!(ev[0].contains(&Event::Left(info(1, "Вера", "VERA"), Gone::Quit)));
    }

    #[test]
    fn host_kick_disconnects_only_selected_guest() {
        let mut host = Session::host(0, "secret", "Хост", id("HOST")).unwrap();
        let addr = format!("127.0.0.1:{}", host.local_port());
        let mut a = Session::join(&addr, "secret", "Анна", id("ANNA")).unwrap();
        let mut b = Session::join(&addr, "secret", "Борис", id("BORS")).unwrap();
        pump(&mut [&mut host, &mut a, &mut b], 100);

        assert!(a.kick(id("BORS")).is_none());
        assert!(host.kick(id("HOST")).is_none());
        let player = host.players().find(|p| p.id == id("ANNA")).unwrap().clone();
        assert_eq!(host.kick(player.id), Some(Event::Left(player.clone(), Gone::Kicked)));
        assert!(host.kick(player.id).is_none());
        let ev = pump(&mut [&mut host, &mut a, &mut b], 60);
        assert_eq!(ev[1], vec![Event::Disconnected(Gone::Kicked)]);
        assert!(ev[2].contains(&Event::Left(player, Gone::Quit)));
        assert_eq!(a.state(), State::Closed);
        assert_eq!(b.state(), State::Connected);
        assert_eq!(host.players().count(), 2);
    }

    #[test]
    fn host_bye_disconnects_clients() {
        let (mut host, mut client) = pair("secret");
        pump(&mut [&mut host, &mut client], 100);
        host.bye();
        let ev = pump(&mut [&mut client], 30);
        assert_eq!(ev[0], vec![Event::Disconnected(Gone::Quit)]);
        assert_eq!(client.state(), State::Closed);
    }

    #[test]
    fn joining_player_may_load_before_first_network_poll() {
        let (mut host, mut client) = pair("secret");
        pump(&mut [&mut host, &mut client], 100);
        let now = Instant::now();
        let peer = host.peers.iter_mut().find(|p| p.addr.is_some()).unwrap();
        peer.joining = true;
        peer.heard = now;
        let from = peer.addr.unwrap();
        let later = now + TIMEOUT + Duration::from_secs(1);
        assert!(host.poll_at(later).is_empty());
        host.host_handle(Message::Ping, from, later, &mut Vec::new());
        assert_eq!(host.poll_at(later + TIMEOUT + Duration::from_secs(1)).len(), 1);
    }

    #[test]
    fn silence_times_out() {
        let (mut host, mut client) = pair("secret");
        pump(&mut [&mut host, &mut client], 100);
        // Клиент закончил вход и уже обменивается пакетами.
        let from = host.peers.iter().find_map(|p| p.addr).unwrap();
        host.host_handle(Message::Ping, from, Instant::now(), &mut Vec::new());
        let later = Instant::now() + TIMEOUT + Duration::from_secs(1);
        // Хост перестал слышать клиента.
        let ev = host.poll_at(later);
        assert_eq!(ev, vec![Event::Left(info(1, "Гость", "GST1"), Gone::Timeout)]);
        assert_eq!(host.players().count(), 1);
        // Клиент перестал слышать хост.
        let ev = client.poll_at(later);
        assert_eq!(ev, vec![Event::Disconnected(Gone::Timeout)]);
        assert_eq!(client.state(), State::Closed);
        assert!(client.poll_at(later).is_empty());
    }

    #[test]
    fn personal_save_retries_and_binds_data_to_player_and_request() {
        let (mut host, mut guest) = pair("secret");
        pump(&mut [&mut host, &mut guest], 100);
        host.request_save(7, false);
        let ev = pump(&mut [&mut host, &mut guest], 20);
        assert!(ev[1].contains(&Event::SaveRequest(7)));
        let data = vec![42; SNAP_CHUNK * 3 + 11];
        guest.save_lose.insert(1);
        assert!(guest.send_save(7, &data));
        let ev = pump(&mut [&mut host, &mut guest], 700);
        assert!(ev[0].contains(&Event::SaveData(id("GST1"), 7, data)));
        assert!(guest.save_out.is_none());
        host.release_save(7);
        let ev = pump(&mut [&mut host, &mut guest], 40);
        assert!(ev[1].contains(&Event::SaveRelease(7)));
        assert!(host.save_release_done());
        host.request_save(8, false);
        let ev = pump(&mut [&mut host, &mut guest], 20);
        assert!(ev[1].contains(&Event::SaveRequest(8)));
        assert!(!guest.send_save(7, &[1]));
    }

    #[test]
    fn trades_wait_for_missing_predecessor_and_old_world_is_rejected() {
        let (mut host, mut guest) = pair("secret");
        pump(&mut [&mut host, &mut guest], 100);
        let to = guest.host_addr.unwrap();
        guest.send(to, &Message::Trade { epoch: 0, seq: 2, data: vec![2] });
        let ev = pump(&mut [&mut host, &mut guest], 40);
        assert!(!ev[0].iter().any(|e| matches!(e, Event::Trade(..))));
        guest.send(to, &Message::Trade { epoch: 0, seq: 1, data: vec![1] });
        let ev = pump(&mut [&mut host, &mut guest], 40);
        let trades: Vec<_> = ev[0].iter().filter_map(|e| if let Event::Trade(_, d) = e { Some(d.clone()) } else { None }).collect();
        assert_eq!(trades, vec![vec![1], vec![2]]);
        host.world_reset(true);
        pump(&mut [&mut host, &mut guest], 40);
        guest.send(to, &Message::Trade { epoch: 0, seq: 3, data: vec![3] });
        guest.send(to, &Message::Trade { epoch: 1, seq: 1, data: vec![4] });
        let ev = pump(&mut [&mut host, &mut guest], 40);
        let trades: Vec<_> = ev[0].iter().filter_map(|e| if let Event::Trade(_, d) = e { Some(d.clone()) } else { None }).collect();
        assert_eq!(trades, vec![vec![4]]);
    }

    #[test]
    fn boss_hit_retries_without_double_damage() {
        let (mut host, mut guest) = pair("secret");
        pump(&mut [&mut host, &mut guest], 100);
        host.damage_ack_lose = true;
        guest.send_damage(&Damage { epoch: 0, from: id("GST1"), to: id("HOST"), key: ARM_LOAD_KEY | 17, by: 0, seq: 0, part: 0, raw: 50.0, kind: 0, agent: 0, hit: None, decal: None });
        assert!(guest.save_actions_pending());
        let events = pump(&mut [&mut host, &mut guest], 900);
        assert_eq!(events[0].iter().filter(|e| matches!(e, Event::Damage(_))).count(), 1);
        assert!(!guest.save_actions_pending());
    }

    #[test]
    fn reload_rejects_old_snapshot_packets_and_resets() {
        let (mut host, mut client) = pair("secret");
        pump(&mut [&mut host, &mut client], 100);
        let from = client.host_addr.unwrap();
        let now = Instant::now();
        let mut events = Vec::new();
        client.request_snapshot();
        let old = client.snap_nonce;
        client.client_handle(Message::SnapInfo { nonce: old, size: 3, ops: 0 }, from, now, &mut events);
        assert!(client.snap_in.is_some());
        client.client_handle(Message::WorldReset { epoch: 2, map: "r1m1".into(), restore: true, world_rev: 5 }, from, now, &mut events);
        assert!(client.snap_in.is_none());
        client.client_handle(Message::World { rev: 5, index: 0, total: 1, data: vec![99] }, from, now, &mut events);
        assert!(!events.iter().any(|e| matches!(e, Event::World(_))));
        client.request_snapshot();
        let current = client.snap_nonce;
        client.client_handle(Message::SnapInfo { nonce: old, size: 3, ops: 0 }, from, now, &mut events);
        assert!(client.snap_in.is_none());
        client.client_handle(Message::SnapInfo { nonce: current, size: 3, ops: 0 }, from, now, &mut events);
        client.client_handle(Message::SnapChunk { nonce: old, index: 0, data: vec![1, 2, 3] }, from, now, &mut events);
        assert!(client.snap_in.is_some());
        client.client_handle(Message::WorldReset { epoch: 1, map: "old".into(), restore: true, world_rev: 0 }, from, now, &mut events);
        assert_eq!(client.map, "r1m1");
        client.client_handle(Message::SnapChunk { nonce: current, index: 0, data: vec![4, 5, 6] }, from, now, &mut events);
        assert!(events.contains(&Event::Snapshot(vec![4, 5, 6])));
    }

    /// Переезд: хост сказал «едем» — пока он и гости грузят карту (опроса нет), тишина до `LOAD_GRACE` не разрыв, дальше — разрыв.
    #[test]
    fn passage_silence_is_not_a_drop() {
        let (mut host, mut client) = pair("secret");
        pump(&mut [&mut host, &mut client], 100);
        host.send_pass(&PassWait { map: "r1m2".into(), go: true, ..Default::default() });
        let ev = pump(&mut [&mut host, &mut client], 20);
        assert!(ev[1].iter().any(|e| matches!(e, Event::PassWait(p) if p.go && p.map == "r1m2")), "{:?}", ev[1]);
        let loading = Instant::now() + TIMEOUT * 4;
        assert!(host.poll_at(loading).is_empty());
        assert!(client.poll_at(loading).is_empty());
        assert_eq!(client.state(), State::Connected);
        let gone = Instant::now() + LOAD_GRACE + Duration::from_secs(1);
        assert_eq!((host.timeout_at(gone), client.timeout_at(gone)), (TIMEOUT, TIMEOUT));
    }

    /// Безопасная расстановка: доходит один раз, хоть хост и повторяет её; следующая — снова доходит.
    #[test]
    fn place_arrives_once_despite_repeats() {
        let (mut host, mut client) = pair("secret");
        pump(&mut [&mut host, &mut client], 100);
        let me = client.id();
        host.send_place(vec![(me, [10.0, 50.0, 20.0], 90.0)], false);
        let mut got = pump(&mut [&mut host, &mut client], 20).swap_remove(1);
        for later in [300, 500] {
            host.poll_at(Instant::now() + Duration::from_millis(later));
            got.extend(pump(&mut [&mut host, &mut client], 20).swap_remove(1));
        }
        let places: Vec<&Place> = got.iter().filter_map(|e| if let Event::Place(p) = e { Some(p) } else { None }).collect();
        assert_eq!(places.len(), 1, "{got:?}");
        assert_eq!(places[0].spots, vec![(me, [10.0, 50.0, 20.0], 90.0)]);
        host.send_place(vec![(me, [1.0, 2.0, 3.0], 0.0)], false);
        let ev = pump(&mut [&mut host, &mut client], 20);
        assert!(ev[1].iter().any(|e| matches!(e, Event::Place(p) if p.spots[0].1 == [1.0, 2.0, 3.0])), "{:?}", ev[1]);
    }

    #[test]
    fn pings_keep_the_link_alive() {
        let (mut host, mut client) = pair("secret");
        pump(&mut [&mut host, &mut client], 100);
        // Шесть «секунд» шагами по секунде: Ping ходят, никто не отваливается.
        let mut t = Instant::now();
        for _ in 0..6 {
            t += Duration::from_secs(1);
            let (h, c) = (host.poll_at(t), client.poll_at(t));
            std::thread::sleep(Duration::from_millis(10));
            assert!(h.is_empty() && c.is_empty(), "{h:?} {c:?}");
        }
        assert_eq!(host.players().count(), 2);
        assert_eq!(client.state(), State::Connected);
    }
}
