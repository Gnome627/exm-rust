//! exm — новый движок для ресурсов Ex Machina / Hard Truck Apocalypse.
//!
//! Этап 1: просмотр карты. Грузит уровень из оригинальной папки `data` и показывает
//! ландшафт, воду и расставленные модели со свободной камерой.

/// Подпись в главном меню и консоли. Публичная альфа — 0.x.0.0, хотфиксы — 0.x.h.0,
/// сборки dev увеличивают четвёртое число.
pub const RELEASE: &str = "Ex Machina on Rust public alpha v 0.1.2.16";

/// №266: mimalloc вместо системного распределителя — кадр делает тысячи мелких выделений (частицы, команды, строки).
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod camera;
mod cpp;
mod cinematic;
mod drive;
mod puddles;
mod dust;
mod sim;
mod worker;
mod net;
mod netsave;
mod netpersonal;
mod worldsync;
mod netchest;
mod netshop;
mod formats;
mod game;
mod graphics;
mod grass;
mod input;
mod journal;
mod levelinfo;
mod level;
mod broad;
mod physics;
mod pilot;
mod render;
mod repository;
mod roads;
mod smoke;
mod traps;
mod gunwear;
mod affix;
mod anim;
mod ai;
mod combat;
mod companions;
mod dialogs;
mod dynquests;
mod quests;
mod garage;
mod generator;
mod wanderers;
mod weather;
mod zones;
mod save;
mod script;
mod settings;
mod strings;
mod shop;
mod squad;
mod stats;
mod towns;
mod ui;
mod world;
mod vehicle;
mod skins;
mod traces;
mod console;
mod sound;
mod music;
mod audio;
mod effects;
mod particles;
mod radio;
mod video;
mod ragdoll;
mod loading;
mod perf;
mod frame_pacer;
mod frame_profile;
mod posteffects;
mod camerashake;

/// Кадр (в прогоне — шаг с синхронизацией) дольше этого — фриз: о нём отдельная строка с разбивкой. В прогоне порог
/// задаёт `EXM_LONG_MS` (и любая загрузка с диска тогда печатается).
const LONG_FRAME_MS: f64 = 20.0;
mod walkers;
mod bosses;
mod breakage;
mod decals;
mod deform;
mod gadgets;
mod weapongroups;

use anyhow::{bail, Context, Result};
use camera::Camera;
use drive::Drive;
use game::Game;
use glam::{Mat4, Vec3};
use level::Level;
use render::Renderer;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

/// Больше стольких шагов физики за кадр не делать (см. `App::update`).
const MAX_STEPS_PER_FRAME: f32 = 4.0;
/// Сколько нажатий за сетевое сохранение откладывается (без автоповтора; сохранение держит мир не дольше 20 с).
const HELD_INPUT_MAX: usize = 512;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

const USAGE: &str = "\
exm [карта] [параметры]

  карта                 имя из data/maps; без неё — главное меню (карта mainmenu, новая игра — с r1m1)
  --game <путь>         папка игры (где лежит data); иначе ищется от текущей папки
  --cam x y z рыск танг камера: позиция и углы в градусах (рыск 0 — на север)
  --shot <файл.png>     нарисовать один кадр без окна и сохранить
  --size <ШxВ>          размер окна или снимка (по умолчанию 1600x900)
  --fog <начало> <конец> туман в метрах (по умолчанию как в игре: 256 1434)
  --info                напечатать сводку по карте и выйти
  --drive <сек>         вместе с --shot: проехать на машине игрока столько секунд и снять
  --car x z рыск        поставить машину игрока в другое место карты
  --throttle <-1..1>    газ для --drive (по умолчанию 1)
  --brake <с>           с этой секунды --drive газ меняется на обратный (тормоз)
  --fire                в --drive держать гашетку
  --fire-from сек       с какой секунды держать гашетку (по умолчанию с первой)
  --turn сек рыск тангаж  с этой секунды смотреть в другую сторону
  --trailer прототип    прицепить к машине игрока прицеп (MolokovozTrailer)
  --scripts             загрузить скрипты игры и триггеры карты, напечатать сводку
  --vehicle прототип    другая машина игрока (проверка: Ural01, Belaz01…)
  --part гнездо прототип  поставить в гнездо другую часть, можно несколько раз
  --look <рыск> <тангаж>  куда смотрит камера следования в --drive (туда наводятся орудия)
  --steer <-1..1>       руль для --drive (по умолчанию 0)
  --lua 'код'           выполнить строку Lua после загрузки скриптов, можно несколько раз
  --lua-at сек 'код'    выполнить строку Lua на этой секунде --drive (телепорт, проверки)
  --save-to сек папка   записать сейв в папку на этой секунде прогона
  --load папка          начать с сейва (формат оригинала: папка с maps/currentmap.xml)
  -console              консоль, как у игры: клавиша ~, строка Lua или /команда (/conCmdList — список)
  --con сек 'строка'    в прогоне: открыть консоль и набрать строку на этой секунде
  --host <порт>         принять игроков по сети на UDP-порту (listen-server: играет и хост); нужен --password
  --join <ip:порт>      присоединиться к хосту; нужен --password
  --password <пароль>   пароль сессии (у хоста обязателен)
  --nick <имя>          ник в сети (по умолчанию «Игрок»)
  --net-id <XXXX>       свой сетевой идентификатор, 4 символа A-Z0-9 (иначе случайный)
  --net-wait <сек>      в --shot: до начала прогона ждать подключения (хост — первого игрока, клиент — ответа хоста)
  --avatar <м:с:о>      аватар в сетевой игре: модель, скин, облик (r1_man:0:12)
  --skip-intro          катсцены первой секунды карты (вступление r1m1) кончаются сразу; с --car машина
                        через секунду встаёт в точку снова (конец вступления ставит её на старт)

Управление машиной — по раскладке профиля (`keybindings.lua`): газ, тормоз, руль, ручной тормоз,
гудок, снаряжение.
Камера как в игре: щелчок в окне забирает мышь, она вращает камеру вокруг машины, колесо
меняет дистанцию; Tab отпускает мышь; C — камеры по кругу (за машиной, с бампера, свободная — стрелки).
Без машины: WASD — движение, Q/E — вниз/вверх, правая кнопка мыши — обзор, Shift — быстрее, колесо —
скорость. Esc в езде — меню игры (продолжить, настройки, выход), в окнах — закрывает их, в катсцене —
пропускает её; пробел — следующее сообщение катсцены.
В прогоне меню: --press сек IM_MODE_GAME_MENU (или KEY_ESCAPE) — меню игры, --mouse сек x y down|up — щелчки
по нему, --press сек 'TEXT:строка' — набрать в поле ввода меню; без карты прогон начинается в главном меню.";

struct Args {
    map: String,
    /// Карта не задана: запуск в главное меню (`mainMenuLevelName`), как у игры.
    menu: bool,
    /// Размер задан `--size`: окно этого размера, а не из настроек.
    size_set: bool,
    game: Option<PathBuf>,
    cam: Option<[f32; 5]>,
    shot: Option<PathBuf>,
    size: (u32, u32),
    fog: (f32, f32),
    info: bool,
    drive: Option<f32>,
    car: Option<[f32; 3]>,
    throttle: f32,
    brake: Option<f32>,
    look: Option<(f32, f32)>,
    fire: bool,
    steer: f32,
    outfit: drive::Outfit,
    /// Загрузить скрипты игры и триггеры карты и напечатать сводку.
    scripts: bool,
    /// С какой секунды держать гашетку и когда перевести взгляд: секунда, рыск, тангаж.
    fire_from: f32,
    turn: Option<(f32, f32, f32)>,
    /// С такой секунды прицел ведёт объект сцены по имени (`--aim-at сек имя`): взгляд камеры — на его середину.
    aim_at: Option<(f32, String)>,
    /// Нажать импульс на такой секунде прогона (`--press сек импульс`).
    press: Vec<(f32, String)>,
    /// Мышь в окне интерфейса на такой секунде (`--mouse сек x y действие`; координаты 1920×1080).
    mouse: Vec<(f32, f32, f32, String)>,
    /// Строки Lua, которые выполнить после загрузки скриптов (`--lua`): для проверок.
    lua: Vec<String>,
    /// Строки Lua на такой секунде прогона (`--lua-at сек 'код'`).
    lua_at: Vec<(f32, String)>,
    /// Катсцены первой секунды карты кончаются сразу (`--skip-intro`).
    skip_intro: bool,
    /// Проверка ролика: `--video файл` — снимок его кадра на секунде `--drive` (по умолчанию 1).
    video: Option<String>,
    /// Записать сейв в папку на такой секунде (`--save-to сек папка`).
    save_to: Vec<(f32, PathBuf)>,
    /// Загрузить сейв из папки при старте (`--load папка`).
    load: Option<PathBuf>,
    /// Консоль открывается клавишей `~` (`-console`, `m_isConsoleAllowed`).
    console: bool,
    /// Строки консоли на такой секунде прогона (`--con сек 'строка'`): консоль открыта, строка набрана.
    con: Vec<(f32, String)>,
    /// Опции графики прогона поверх настроек (`--gfx 'lighting=1,sun=1,brightness=0.6'`, `graphics.rs`).
    gfx: Option<String>,
    /// Сеть: порт хоста (`--host`) или адрес хоста (`--join`), пароль, ник, свой идентификатор, сколько ждать подключения.
    host: Option<u16>,
    join: Option<String>,
    password: Option<String>,
    nick: Option<String>,
    net_id: Option<String>,
    net_wait: f32,
    avatar: String,
}

fn parse_args() -> Result<Args> {
    let mut args = Args { map: String::new(), menu: true, size_set: false, game: None, cam: None, shot: None, size: (1600, 900), fog: (render::FOG_START, render::FOG_END), info: false, drive: None, car: None, throttle: 1.0, brake: None, look: None, fire: false, steer: 0.0, outfit: drive::Outfit::default(), scripts: false, fire_from: 1.0, turn: None, aim_at: None, press: Vec::new(), mouse: Vec::new(), lua: Vec::new(), lua_at: Vec::new(), skip_intro: false, save_to: Vec::new(), load: None, video: None, console: false, con: Vec::new(), gfx: None, host: None, join: None, password: None, nick: None, net_id: None, net_wait: 0.0, avatar: String::new() };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = |name: &str| it.next().with_context(|| format!("после {name} нужно значение"));
        match a.as_str() {
            "--help" | "-h" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "--game" => args.game = Some(value("--game")?.into()),
            "--shot" => args.shot = Some(value("--shot")?.into()),
            "--info" => args.info = true,
            "--scripts" => args.scripts = true,
            "--skip-intro" => args.skip_intro = true,
            "-console" | "--console" => args.console = true,
            "--con" => {
                let at = value("--con")?.parse().context("--con ждёт секунды и строку")?;
                args.con.push((at, value("--con")?));
            }
            "--video" => args.video = Some(value("--video")?),
            "--save-to" => {
                let at = value("--save-to")?.parse().context("--save-to ждёт секунды и папку")?;
                args.save_to.push((at, value("--save-to")?.into()));
            }
            "--load" => args.load = Some(value("--load")?.into()),
            "--lua" => args.lua.push(value("--lua")?),
            "--lua-at" => {
                let at = value("--lua-at")?.parse().context("--lua-at ждёт секунды и код")?;
                args.lua_at.push((at, value("--lua-at")?));
            }
            "--drive" => args.drive = Some(value("--drive")?.parse().context("--drive ждёт число секунд")?),
            "--car" => {
                let mut car = [0.0; 3];
                for c in &mut car {
                    *c = value("--car")?.parse().context("--car ждёт три числа")?;
                }
                args.car = Some(car);
            }
            "--throttle" => args.throttle = value("--throttle")?.parse().context("--throttle ждёт число")?,
            "--brake" => args.brake = Some(value("--brake")?.parse().context("--brake ждёт секунды")?),
            "--fire" => args.fire = true,
            "--fire-from" => args.fire_from = value("--fire-from")?.parse().context("--fire-from ждёт секунды")?,
            "--mouse" => {
                let at = value("--mouse")?.parse().context("--mouse ждёт секунды, x, y и действие")?;
                let x = value("--mouse")?.parse().context("--mouse ждёт x")?;
                let y = value("--mouse")?.parse().context("--mouse ждёт y")?;
                args.mouse.push((at, x, y, value("--mouse")?));
            }
            "--press" => {
                let at = value("--press")?.parse().context("--press ждёт секунды и импульс")?;
                args.press.push((at, value("--press")?));
            }
            "--turn" => {
                let mut v = [0.0f32; 3];
                for c in &mut v {
                    *c = value("--turn")?.parse().context("--turn ждёт секунду, рыск и тангаж")?;
                }
                args.turn = Some((v[0], v[1], v[2]));
            }
            "--aim-at" => {
                let at = value("--aim-at")?.parse().context("--aim-at ждёт секунду и имя объекта")?;
                args.aim_at = Some((at, value("--aim-at")?));
            }
            "--vehicle" => args.outfit.vehicle = Some(value("--vehicle")?),
            "--trailer" => args.outfit.trailer = Some(value("--trailer")?),
            "--part" => {
                let slot = value("--part")?;
                let proto = value("--part")?;
                args.outfit.parts.push((slot, proto));
            }
            "--look" => {
                let yaw = value("--look")?.parse().context("--look ждёт рыск и тангаж")?;
                let pitch = value("--look")?.parse().context("--look ждёт рыск и тангаж")?;
                args.look = Some((yaw, pitch));
            }
            "--steer" => args.steer = value("--steer")?.parse().context("--steer ждёт число")?,
            "--gfx" => args.gfx = Some(value("--gfx")?),
            "--host" => args.host = Some(value("--host")?.parse().context("--host ждёт номер порта")?),
            "--join" => args.join = Some(value("--join")?),
            "--password" => args.password = Some(value("--password")?),
            "--nick" => args.nick = Some(value("--nick")?),
            "--net-id" => args.net_id = Some(value("--net-id")?),
            "--avatar" => args.avatar = value("--avatar")?,
            "--net-wait" => args.net_wait = value("--net-wait")?.parse().context("--net-wait ждёт секунды")?,
            "--fog" => {
                let start: f32 = value("--fog")?.parse().context("--fog ждёт два числа")?;
                let end: f32 = value("--fog")?.parse().context("--fog ждёт два числа")?;
                args.fog = (start, end.max(start + 1.0));
            }
            "--size" => {
                let v = value("--size")?;
                let (w, h) = v.split_once(['x', 'X']).context("--size ждёт ШxВ")?;
                args.size = (w.parse()?, h.parse()?);
                args.size_set = true;
            }
            "--cam" => {
                let mut cam = [0.0; 5];
                for c in &mut cam {
                    *c = value("--cam")?.parse().context("--cam ждёт пять чисел")?;
                }
                args.cam = Some(cam);
            }
            other if other.starts_with("--") => bail!("неизвестный параметр {other}\n\n{USAGE}"),
            other => {
                args.map = other.to_string();
                args.menu = false;
            }
        }
    }
    if args.host.is_some() && args.join.is_some() {
        bail!("--host и --join вместе нельзя: либо хост, либо клиент");
    }
    if (args.host.is_some() || args.join.is_some()) && args.password.as_deref().is_none_or(str::is_empty) {
        bail!("для сети нужен пароль: --password <пароль> (у хоста он обязателен)");
    }
    Ok(args)
}

/// Сессия по аргументам: хост (`--host`), клиент (`--join`) или ничего. Хост называет карту сессии.
fn open_net(args: &Args) -> Result<Option<sim::Net>> {
    let password = args.password.clone().unwrap_or_default();
    let nick = args.nick.clone().unwrap_or_else(|| "Игрок".to_string());
    let id = match &args.net_id {
        Some(s) => net::NetId::parse(s).with_context(|| format!("--net-id {s}: нужны ровно 4 символа A-Z0-9"))?,
        None => net::NetId::random(),
    };
    let session = if let Some(port) = args.host {
        let mut s = net::Session::host(port, &password, &nick, id)?;
        s.set_map(&args.map);
        s.set_avatar(&args.avatar);
        println!("сеть: хост на порту {}, игрок {} ({id}), карта {}", s.local_port(), s.nick(), args.map);
        s
    } else if let Some(addr) = &args.join {
        let s = net::Session::join_as(addr, &password, &nick, id, &args.avatar)?;
        println!("сеть: подключаюсь к {addr} как {} ({id})", s.nick());
        s
    } else {
        return Ok(None);
    };
    Ok(Some(sim::Net::new(session)))
}

/// Кооператив из окна «Новая игра» (`Act::Coop`): хост открывает порт и начинает с первой карты; гость стучится к хосту
/// и ждёт `Welcome` до 5 с (окно на это время стоит), играет на карте хоста. Ошибка — текст для окна меню. Прежнюю
/// сессию вызывающий закрывает до этого (`close_net`): иначе порт хоста занят ею же.
fn open_coop(game: &Game, c: &ui::menu::CoopStart) -> std::result::Result<(sim::Net, String), String> {
    let id = net::NetId::parse(&c.id).ok_or_else(|| strings::trf("newgame.err_bad_id", &[("id", &c.id)]))?;
    if c.host {
        let map = first_level(game);
        let mut s = net::Session::host(c.port, &c.password, &c.nick, id).map_err(|e| strings::trf("newgame.err_host", &[("e", &format!("{e:#}"))]))?;
        s.set_map(&map);
        s.set_avatar(&c.avatar);
        println!("сеть: хост на порту {}, игрок {} ({id}), карта {map}", s.local_port(), s.nick());
        return Ok((sim::Net::new(s), map));
    }
    unreachable!("гость подключается через sim::Join")
}

/// Кооператив хоста: новая игра с первой карты или, с «продолжить», самое свежее сетевое сохранение (`exm_net/host` или
/// `exm_net/saves`, пароль — из `session.xml`). Что начать: карта или папка сейва.
enum CoopStartAt {
    Map(String),
    Save(std::path::PathBuf),
}

fn open_host(game: &Game, c: &ui::menu::CoopStart) -> std::result::Result<(sim::Net, CoopStartAt), String> {
    if !c.resume {
        let (n, map) = open_coop(game, c)?;
        return Ok((n, CoopStartAt::Map(map)));
    }
    let dir = netsave::latest(&game.root).ok_or("Сетевого сохранения нет.")?;
    // Сохранение хоста до первого входа гостя пишется без `session.xml`: тогда пароль и id — из окна.
    let session = netsave::Session::load(&game.root);
    let mut c = c.clone();
    c.resume = false;
    if let Some(s) = session.as_ref() {
        c.password = s.password.clone();
        if net::NetId::parse(&s.host_id).is_some() {
            c.id = s.host_id.clone();
        }
    }
    let (mut n, _) = open_coop(game, &c)?;
    n.campaign = netsave::read_campaign(&dir);
    n.known = session.map(|s| s.players).unwrap_or_default();
    if let Ok(saved) = save::read(&dir) {
        n.session.set_map(&saved.map);
    }
    Ok((n, CoopStartAt::Save(dir)))
}

/// Гость: подключиться без ожидания — дальше `sim::Join::tick` каждый кадр.
fn open_join(c: &ui::menu::CoopStart) -> std::result::Result<sim::Join, String> {
    let id = net::NetId::parse(&c.id).ok_or_else(|| strings::trf("newgame.err_bad_id", &[("id", &c.id)]))?;
    let addr = format!("{}:{}", c.addr, c.port);
    let s = net::Session::join_as(&addr, &c.password, &c.nick, id, &c.avatar).map_err(|e| strings::trf("newgame.err_join", &[("e", &format!("{e:#}"))]))?;
    println!("сеть: подключаюсь к {addr} как {} ({id})", s.nick());
    Ok(sim::Join::new(sim::Net::new(s)))
}

/// Идентификатор хоста сессии (слот 0).
fn host_id(net: &sim::Net) -> Option<String> {
    net.session.players().find(|p| p.slot == 0).map(|p| p.id.as_str().to_string())
}

/// Снимок мира хоста — в `exm_net/joined`, машина и деньги — свои (`netsave::personalize`). Папка сейва для загрузки.
fn guest_world(game: &Game, net: &mut sim::Net, blob: &[u8], fresh: bool, restore: bool, initial: bool) -> std::result::Result<std::path::PathBuf, String> {
    let dir = netsave::joined_dir(&game.root);
    netsave::unpack(blob, &dir).map_err(|e| format!("Мир хоста не распаковался: {e:#}."))?;
    // Возрождение (`fresh`, решение пользователя 18.11.2026): прошлая машина из своего сейва (его пишут перед этим)
    // без орудий, гаджетов и груза, 100 монет; место — у хоста.
    let campaign = netsave::read_campaign(&dir);
    let own = host_id(net).map(|h| netsave::guest_dir(&game.root, &h))
        .filter(|own| netsave::own_in_campaign(own, campaign, initial || restore));
    net.campaign = campaign;
    let me = net.session.id().as_str().to_string();
    let same_world = initial && own.as_deref().and_then(netsave::read_lineage) == Some(net.session.lineage());
    let start_node = netsave::start_car_node(game, &game.first_level());
    let start = start_node.as_ref().and_then(|car| car.attr("Prototype")).unwrap_or(netsave::GUEST_CAR);
    let placed = netsave::personalize_mode(&dir, own.as_deref(), (!fresh).then_some(me.as_str()), restore && !same_world && !fresh, start, start_node.as_ref(), fresh).map_err(|e| format!("Мир хоста не подошёл: {e:#}."))?;
    net.own_place = placed;
    println!(
        "сеть: мир хоста принят ({} байт), место — {}",
        blob.len(),
        if placed { "своё" } else { "у хоста" }
    );
    Ok(dir)
}

/// Сетевое сохранение: хост — мир в `exm_net/host` и `session.xml` (пароль, все игроки), гость — свой сейв в мире хоста
/// (`exm_net/guest/<хост>`: личное для следующего входа). Снимка экрана нет. Папка записанного.
fn net_save(game: &Game, drive: &Drive, renderer: &mut Renderer, camera: &Camera, net: &sim::Net) -> Result<std::path::PathBuf> {
    let started = Instant::now();
    let root = &game.root;
    let dir = if net.session.is_host() {
        netsave::host_dir(root)
    } else {
        netsave::guest_dir(root, &host_id(net).context("хост неизвестен")?)
    };
    let cam = (camera.pos, camera.yaw.to_radians(), camera.pitch.to_radians());
    let anims = drive.part_anims(renderer);
    // Погибший гость (№284): в сейв — уже то, с чем он возродится, иначе выход и вход за время ожидания сохраняли
    // деньги и груз и ставили остов с 0 HP.
    let dead = drive.net_strip_dead();
    drive.save_game(game, &dir, strings::tr("menu.net_save"), cam, None, &anims)?;
    if dead {
        netsave::respawn_save(&dir)?;
    }
    netsave::write_campaign(&dir, net.campaign)?;
    // Автосейв сессии не является согласованным сохранением всех игроков: их последние
    // согласованные данные могли устареть. После перезапуска брать личный сейв гостя.
    if net.session.is_host() {
        let personal = dir.join(netsave::PLAYERS_FILE);
        if personal.exists() { std::fs::remove_file(personal)?; }
    }
    netsave::write_lineage(&dir, net.session.lineage())?;
    if net.session.is_host() {
        let mut s = netsave::Session::load(root).unwrap_or_default();
        s.password = net.session.password().to_string();
        s.host_id = net.session.id().as_str().to_string();
        for p in net.session.players() {
            s.remember(p.id.as_str(), &p.nick, &p.avatar);
        }
        s.save(root)?;
    }
    println!("сеть: сохранено в {} за {} мс", dir.display(), started.elapsed().as_millis());
    Ok(dir)
}

/// Как часто сохраняться в сетевой игре без поводов.
const NET_AUTOSAVE: std::time::Duration = std::time::Duration::from_secs(300);
/// Не чаще стольких — свой сейв по перемене личного (№287); у хоста — вдвое реже.
const NET_PERSONAL_SAVE: std::time::Duration = std::time::Duration::from_secs(30);

/// Сетевые дела кадра (`MULTYPLAYER-TODO.md`, «Сохранения»): хост, когда игрок просит снимок мира, сохраняется и отдаёт
/// этот сейв снимком (вход игрока), сохраняется, когда игрок ушёл, и раз в `NET_AUTOSAVE`; гость — раз в `NET_AUTOSAVE`.
fn net_chores(game: &Game, level: &Level, drive: &mut Drive, renderer: &mut Renderer, camera: &Camera, net: &mut sim::Net, last: &mut Instant) {
    if net.session.is_host() { drive.apply_net_damage(game, level); }
    net_save_chores(game, drive, renderer, camera, net);
    if net.save_pending.is_some() || net.save_hold.is_some() { return; }
    let wanted = net.take_wanted();
    let left = net.take_left();
    // Гость погиб — сохраниться сразу (№284): иначе снятый процесс оставлял прежний живой сейв с деньгами и грузом.
    let dead_now = !net.session.is_host() && drive.game_over && !std::mem::replace(&mut net.dead_saved, drive.game_over);
    if !drive.game_over {
        net.dead_saved = false;
    }
    // Личное сменилось (деньги, машина, части, груз — №287) — сохраниться, не дожидаясь `NET_AUTOSAVE`, но не чаще
    // `NET_PERSONAL_SAVE` (сейв — десятки мс; у хоста это весь мир).
    let digest = drive.net_personal_digest();
    let personal = *net.personal_digest.get_or_insert(digest) != digest
        && last.elapsed() >= if net.session.is_host() { NET_PERSONAL_SAVE * 2 } else { NET_PERSONAL_SAVE };
    if wanted.is_empty() && !left && !dead_now && !personal && last.elapsed() < NET_AUTOSAVE {
        return;
    }
    *last = Instant::now();
    net.personal_digest = Some(digest);
    match net_save(game, drive, renderer, camera, net) {
        Ok(dir) if !wanted.is_empty() => match (|| -> Result<_> {
            // Для снимка после загрузки нужны данные именно загруженного сейва; на диске
            // автосейва они не остаются, чтобы не откатить гостя при новом запуске хоста.
            if let Some(players) = drive.net_players.as_ref() { players.save(&dir)?; }
            let packed = netsave::pack(&dir);
            let personal = dir.join(netsave::PLAYERS_FILE);
            if personal.exists() { std::fs::remove_file(personal)?; }
            packed
        })() {
            Ok(blob) => {
                for id in wanted {
                    println!("сеть: снимок мира для {id} — {} байт", blob.len());
                    net.session.offer_snapshot(id, blob.clone());
                }
            }
            Err(e) => eprintln!("сеть: снимок не собран: {e:#}"),
        },
        Ok(_) => {}
        Err(e) => eprintln!("сеть: не сохранено: {e:#}"),
    }
}

/// Согласовать личные данные до записи общего сохранения; сеть продолжает опрашиваться в паузе.
fn net_save_chores(game: &Game, drive: &mut Drive, renderer: &mut Renderer, camera: &Camera, net: &mut sim::Net) {
    for seq in std::mem::take(&mut net.save_releases) {
        if net.save_hold == Some(seq) { net.save_hold = None; }
    }
    if !net.session.is_host() {
        for seq in std::mem::take(&mut net.save_requests) {
            net.save_hold = Some(seq);
            net.save_sent = None;
        }
        if let Some(seq) = net.save_hold.filter(|seq| net.save_sent != Some(*seq) && !net.session.save_actions_pending()) {
            let result = net_save(game, drive, renderer, camera, net).and_then(|dir| netsave::pack_personal(&dir));
            match result {
                Ok(data) if net.session.send_save(seq, &data) => { net.save_sent = Some(seq); }
                Ok(_) => eprintln!("сеть: личное сохранение слишком велико"),
                Err(e) => eprintln!("сеть: не сохранить личные данные: {e:#}"),
            }
        }
        return;
    }
    if net.save_pending.is_none() && net.session.save_release_done() {
        let request = drive.script.as_ref().and_then(|sc| {
            let mut sh = sc.shared.borrow_mut();
            if sh.net_save_paths.is_empty() { None } else { Some(sh.net_save_paths.remove(0)) }
        });
        if let Some(request) = request {
            if let Some(sc) = drive.script.as_ref() { sc.shared.borrow_mut().net_save_busy = true; }
            net.save_seq = net.save_seq.wrapping_add(1);
            let seq = net.save_seq;
            let me = net.session.id();
            let waiting = net.session.players().filter(|p| p.id != me).map(|p| p.id).collect();
            let now = Instant::now();
            net.session.request_save(seq, request.for_load);
            net.save_pending = Some(sim::SavePending { seq, request, waiting, players: drive.net_players.clone().unwrap_or_default(), last_request: now, started: now });
        }
    }
    if let Some(pending) = net.save_pending.as_mut() {
        for (id, seq, data) in std::mem::take(&mut net.save_data) {
            if seq != pending.seq || !pending.waiting.contains(&id) { continue; }
            match netsave::unpack_personal(&data).and_then(|(map, player)| pending.players.set(id.as_str(), &map, player)) {
                Ok(()) => { pending.waiting.remove(&id); }
                Err(e) => eprintln!("сеть: неверные данные игрока {id}: {e:#}"),
            }
        }
        if pending.last_request.elapsed() >= std::time::Duration::from_secs(1) {
            net.session.request_save(pending.seq, pending.request.for_load);
            pending.last_request = Instant::now();
        }
    }
    let ready = net.save_pending.as_ref().is_some_and(|p| p.waiting.is_empty());
    let expired = net.save_pending.as_ref().is_some_and(|p| p.started.elapsed() > std::time::Duration::from_secs(20));
    if ready || expired {
        let pending = net.save_pending.take().unwrap();
        if let Some(sc) = drive.script.as_ref() { sc.shared.borrow_mut().net_save_busy = false; }
        if pending.request.for_load {
            net.load_preparing = false;
            net.load_ready = ready;
            net.load_failed = !ready;
        } else if ready {
            let old = drive.net_players.replace(pending.players);
            let r = &pending.request;
            let anims = drive.part_anims(renderer);
            if let Err(e) = drive.save_game(game, &r.dir, &r.name, r.camera, Some((&r.rgba, r.width, r.height)), &anims).and_then(|_| netsave::write_campaign(&r.dir, net.campaign)) {
                drive.net_players = old;
                eprintln!("сеть: сохранение не записано: {e:#}");
                if let Some(sc) = drive.script.as_ref() { sc.shared.borrow_mut().messages.push(script::Message { important: true, by_id: false, text: "Сетевое сохранение не записано".into(), params: Vec::new() }); }
            } else if let Some(sc) = drive.script.as_ref() {
                sc.shared.borrow_mut().messages.push(script::Message { important: true, by_id: true, text: "GameWasSaved".into(), params: vec![script::MsgParam::Str(r.name.clone())] });
            }
        } else {
            eprintln!("сеть: сохранение отменено — не ответили {:?}", pending.waiting);
            if let Some(sc) = drive.script.as_ref() { sc.shared.borrow_mut().messages.push(script::Message { important: true, by_id: false, text: "Сетевое сохранение отменено: игрок не ответил".into(), params: Vec::new() }); }
        }
        net.session.release_save(pending.seq);
    }
}

/// Закрыть сетевую сессию (`Bye` — у других игрок уходит сразу, без тайм-аута): выход в главное меню, новая игра.
/// Выход из окна без разборки (№203): всё нужное (настройки, сейвы, `Bye` сети) уже записано, а
/// разборка мира, устройства wgpu, потока звука cpal и выгрузка DLL драйверов при `ExitProcess`
/// иногда не возвращались — окно висело после «Выйти». Окно прячется сразу, процесс снимается
/// `TerminateProcess` (Windows сама вернёт режим экрана и освободит память и устройства).
fn quit_now(window: Option<&Window>) -> ! {
    use std::io::Write;
    if let Some(w) = window { w.set_visible(false); }
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        TerminateProcess(GetCurrentProcess(), 0);
    }
    std::process::exit(0)
}

fn close_net(net: &mut Option<sim::Net>) {
    if let Some(mut n) = net.take() {
        n.session.bye();
        println!("сеть: сессия закрыта");
    }
}

/// Показать машины сцены без физики, там, где они записаны: для кадра без езды и для карт без
/// машины игрока.
fn show_standing(game: &Game, level: &Level, renderer: &mut Renderer, with_player: bool) {
    let player = level.player.iter().filter(|_| with_player);
    for car in level.vehicles.iter().chain(player) {
        let spec = match vehicle::build(game, &car.prototype) {
            Ok(spec) => spec,
            Err(e) => {
                eprintln!("машина {}: {e:#}", car.prototype);
                continue;
            }
        };
        let base = Mat4::from_rotation_translation(car.rot, car.pos);
        let parts = spec.parts.iter().map(|p| (&p.model, p.local));
        let wheels = spec.wheels.iter().map(|w| (&w.model, w.mount));
        for (model, local) in parts.chain(wheels) {
            if let Some(handle) = renderer.add_dynamic(game, model) {
                renderer.set_dynamic(handle, base * local);
            }
        }
    }
}

fn start_camera(args: &Args, level: &Level) -> Camera {
    if let Some([x, y, z, yaw, pitch]) = args.cam {
        return Camera::new(Vec3::new(x, y, z), yaw, pitch);
    }
    // По умолчанию — над серединой карты, взгляд на север с наклоном.
    let c = level.terrain.world_size() / 2.0;
    let (x, z) = level.camera.map(|(p, _, _)| (p.x, p.z)).unwrap_or((c, c));
    Camera::new(Vec3::new(x, level.terrain.height(x, z) + 60.0, z), 0.0, -15.0)
}

fn print_info(level: &Level, renderer: Option<&Renderer>) {
    let t = &level.terrain;
    let (min, max) = t.heights.iter().fold((f32::MAX, f32::MIN), |(a, b), &h| (a.min(h), b.max(h)));
    println!("карта {}: {}x{} вершин, мир {} м, высоты {min:.1}..{max:.1}", level.name, t.n, t.n, t.world_size());
    println!("тайлов в палитре: {}, тайлов воды: {}", level.tiles.palette.len(), level.water.levels.iter().filter(|&&l| l != 0).count());
    // Самое глубокое место — чтобы было куда заехать, проверяя воду.
    let w = &level.water;
    let deepest = (0..w.levels.len())
        .filter(|&i| w.levels[i] != 0)
        .map(|i| {
            let (x, z) = (((i % w.side) as f32 + 0.5) * level::TILE, ((i / w.side) as f32 + 0.5) * level::TILE);
            (w.level_at(x, z) - t.height(x, z), x, z)
        })
        .max_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((depth, x, z)) = deepest {
        println!("самая глубокая вода: {depth:.1} м в точке {x:.0} {z:.0}");
    }
    println!("лайтмап: {}", level.lightmap.as_ref().map(|p| p.display().to_string()).unwrap_or("нет".into()));
    println!("расставлено моделей: {}", level.placements.len());
    if let Some(r) = renderer {
        let s = &r.stats;
        println!("загружено: {} моделей ({} экземпляров), {} текстур", s.models, s.instances, s.textures);
        println!("дороги: {} треугольников, трава: {} кустиков", s.road_triangles, s.grass);
        for (title, list) in [("не найдены текстуры", &s.missing_textures), ("не загружены модели", &s.failed_models)] {
            if !list.is_empty() {
                println!("{title}: {}", list.len());
                for item in list.iter().take(12) {
                    println!("  {item}");
                }
            }
        }
    }
}

fn main() -> Result<()> {
    let mut args = parse_args()?;
    // Игра в окне: `rand()` засевается временем, как в оригинале; прогон без окна повторяется.
    if args.shot.is_none() {
        combat::seed_with_time();
    }
    let started = Instant::now();
    let root = Game::locate(args.game.as_deref())?;
    // Записи движка до №321 (`exm_profile/`) — туда, где их держит оригинал; до чтения `config.cfg`.
    settings::migrate(&root);
    let game = Game::open(root)?;
    crash_log(&game.root);
    // Строки движка: `exm-rust_strings.xml` в корне игры (нет — выгрузить, есть — брать его).
    strings::init(&game.root);
    // Настройки игрока: сложность и прочее — сразу (`PP_DIFFICULTY_LEVEL` профиля).
    let settings = settings::Settings::load(&game);
    game.difficulty.set(settings.difficulty);
    game.set_gravity(settings.gravity);
    if args.menu {
        args.map = main_menu_level(&game);
        // Главное меню в прогоне живёт скриптами карты: без `--drive` — полсекунды.
        if args.shot.is_some() && args.drive.is_none() && !args.info {
            args.drive = Some(0.5);
        }
    }
    let mut level = Level::load(&game, &args.map).with_context(|| format!("карта {}", args.map))?;
    if args.drive.is_some() || args.shot.is_none() {
        prepare_level(&game, &mut level);
    }
    println!("уровень прочитан за {:.2} с", started.elapsed().as_secs_f32());

    if args.scripts {
        return scripts_report(&game, &level, args.drive.unwrap_or(10.0));
    }
    if args.info && args.shot.is_none() {
        print_info(&level, None);
        return Ok(());
    }
    let net = open_net(&args)?;
    if let Some(path) = &args.shot {
        return shot(&args, &game, level, path, settings, net);
    }

    let console = new_console(&game, args.console);
    let event_loop = EventLoop::new()?;
    let bindings = input::Bindings::load(&game);
    let mut frame_trace = frame_profile::Trace::open()?;
    if let Some(out) = frame_trace.as_mut() {
        out.meta("версия", RELEASE);
        out.meta("режим", "окно");
    }
    let perf_log = perf::Log::new(&game.root);
    let mut app = App { pacing: frame_pacer::FramePacer::default(), frame_trace, perf_log, net, join: None, net_autosave: Instant::now(), inventory_was_open: false, args, game, level, settings: Some(settings), menu: None, death_shown: false, buttons: [false; 3], frame_dt: 0.0, boot: None, state: None, keys: HashSet::new(), cursor: (0.0, 0.0), ui_tick: Instant::now(), release: false, imp: input::Impulses::new(&bindings), mouse_delta: (0.0, 0.0), bindings, looking: false, captured: false, ui_mouse: false, fire: false, speed: 80.0, last: Instant::now(), meter: (0, 0.0, 0.0, Instant::now()), worst_frame: 0.0, parts: [0.0; 5], draw_diag: ([0.0; render::RENDER_PARTS], 0), surface_diag: [0.0; 3], diag: (Instant::now(), [0.0; drive::PROF_PARTS], [0.0; drive::SYNC_PARTS]), audio: None, focused: true, started: Instant::now(), post_watch: PostWatch::default(), video: None, intro_num: 0, console, discard_input: false, held_input: Vec::new(), was_cinematic: false };
    event_loop.run_app(&mut app)?;
    Ok(())
}

/// Под Wine/Proton используем Vulkan: встроенный D3DCompile не компилирует шейдеры движка.
fn graphics_instance() -> wgpu::Instance {
    let mut desc = wgpu::InstanceDescriptor::default();
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        // wine_get_version существует в ntdll Wine, но отсутствует в Windows.
        let wine = unsafe {
            let ntdll = GetModuleHandleA(b"ntdll.dll\0".as_ptr());
            !ntdll.is_null() && GetProcAddress(ntdll, b"wine_get_version\0".as_ptr()).is_some()
        };
        if wine {
            desc.backends = wgpu::Backends::VULKAN;
        }
    }
    wgpu::Instance::new(&desc)
}

/// Один кадр в файл, без окна: проверка картинки, не отбирая у человека экран.
fn shot(args: &Args, game: &Game, mut level: Level, path: &std::path::Path, mut settings: settings::Settings, mut net: Option<sim::Net>) -> Result<()> {
    let (width, height) = args.size;
    ui::text::set_screen_height(height);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let instance = graphics_instance();
    let (adapter, device, queue) = pollster::block_on(render::create_device(&instance, None))?;
    let started = Instant::now();
    if let Some(g) = &args.gfx {
        settings.graphics.apply_str(g);
    }
    let mut renderer = Renderer::new(device, queue, format, (width, height), game, &level, args.fog, settings.graphics)?;
    // Кадры прогона (`EXM_FRAMES`) читают файлы фоном, как окно; кадр снимка ждёт их (`loader::set_async(false)` ниже).
    render::loader::set_async(std::env::var_os("EXM_FRAMES").is_some());
    println!("ресурсы загружены за {:.2} с", started.elapsed().as_secs_f32());
    println!("сглаживание: выборок {} (видеокарта умеет {:?})", settings.graphics.samples(), graphics::supported_samples());
    print_info(&level, Some(&renderer));

    let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shot"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut camera = start_camera(args, &level);
    if let Some(seconds) = args.drive {
        match Drive::new(game, &level, &mut renderer, args.car, &args.outfit) {
            Some(mut drive) => {
                drive.skip_intro = args.skip_intro.then_some(args.car);
                drive.start_scripts(game, &level);
                drive.run_lua(&args.lua);
                if let Some(net) = &mut net {
                    net.wait(&level.name, args.net_wait);
                }
                // Консоль прогона (`--con`): открывается на секунде строки, вывод — в конце прогона.
                let mut console = new_console(game, true);
                let mut hud = ui::hud::Hud::new(game, &level.name);
                // Меню: без карты — главное меню, иначе игра уже идёт.
                let mut menu = ui::menu::Menu::new(game, settings, input::Bindings::load(game));
                menu.modes = vec![(1280, 720), (1600, 900), (1920, 1080), (2560, 1440)];
                if args.menu {
                    menu.open_main(game);
                } else {
                    menu.start_game();
                }
                let mut death_shown = false;
                let mut join: Option<sim::Join> = None;
                // Проверка: гость прогона берёт мир хоста снимком, как из окна «Новая игра» (`EXM_NET_SNAPSHOT=1`).
                if std::env::var("EXM_NET_SNAPSHOT").is_ok_and(|v| v == "1") && net.as_ref().is_some_and(|n| !n.session.is_host()) {
                    join = net.take().map(sim::Join::new);
                }
                let mut net_autosave = Instant::now();
                let mut post_watch = PostWatch::default();
                let mut quit = false;
                if let Some(dir) = &args.load {
                    (level, drive) = load_game(game, &mut renderer, dir, args.fog)?;
                    if let Some(n) = net.as_mut().filter(|n| n.session.is_host()) { n.campaign = netsave::read_campaign(dir); }
                    hud = ui::hud::Hud::new(game, &level.name);
                    menu.start_game();
                } else if net.as_ref().is_some_and(|n| n.session.is_host()) {
                    drive.net_players = Some(netsave::PlayerStates::default());
                }
                if render::loader::is_async() {
                    preload_interface(game, &mut renderer, Some(&menu), Some((&hud, &drive)));
                }
                let mut input = physics::Input { throttle: args.throttle, steer: args.steer, handbrake: false, auto_brake: false };
                // Импульсы раскладки (`GameImpulse`): `--press` нажимает их так же, как клавиши в окне.
                let mut imp = input::Impulses::new(&input::Bindings::load(game));
                let steps = (seconds / physics::STEP) as usize;
                // Где камера погони была на прошлом шаге: от неё `--aim-at` наводит взгляд.
                let mut chase_cam = camera.pos;
                let (mut step_time, mut sync_time) = (0.0f64, 0.0f64);
                // Время шага за последний промежуток лога: видно, тяжелеет ли игра со временем.
                let (mut lap_time, mut lap_steps) = (0.0f64, 0usize);
                let (mut lap_prof, mut lap_phys) = (drive.prof, drive.physics.prof);
                // EXM_LOG_STEPS — печатать чаще (по умолчанию раз в секунду).
                let every = std::env::var("EXM_LOG_STEPS").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(60).max(1);
                for i in 0..=steps {
                    if let Some(net) = &mut net {
                        net.pace(i);
                    }
                    if i % every == 0 {
                        let place = drive.physics.car_transform(&drive.player.car);
                        let p = place.w_axis;
                        let (fwd, right) = (place.z_axis.truncate(), place.x_axis.truncate());
                        let angles = (fwd.x.atan2(fwd.z).to_degrees(), fwd.y.asin().to_degrees(), right.y.asin().to_degrees());
                        // Высота опоры под машиной: рельеф, дорога или настил моста.
                        let support = drive.physics.ray_distance(&drive.player.car, p.truncate() + Vec3::Y * 3.0, -Vec3::Y, 50.0).map(|d| p.y + 3.0 - d);
                        println!(
                            "t={:>4.1} с  x={:.1} y={:.2} z={:.1} (опора {:.2})  скорость {:.1} км/ч  колёс на земле {}  передача {} обороты {:.0} топливо {:.1}  курс {:.0} тангаж {:.1} крен {:.1}  шаг {:.2} мс",
                            i as f32 * physics::STEP,
                            p.x,
                            p.y,
                            p.z,
                            support.unwrap_or(f32::NAN),
                            drive.physics.car_speed(&drive.player.car) * 3.6,
                            drive.physics.wheels_on_ground(&drive.player.car),
                            drive.player.car.gear + 1,
                            drive.player.car.rpm,
                            drive.player.car.fuel,
                            angles.0,
                            angles.1,
                            angles.2,
                            lap_time / lap_steps.max(1) as f64 * 1000.0
                        );
                        // С EXM_PROFILE — раз в 10 с части шага за эти 10 с.
                        if std::env::var_os("EXM_PROFILE").is_some() && i > 0 && i % (every * 10) == 0 {
                            let parts: Vec<String> = drive::PROF_NAMES.iter().zip(drive.prof.iter().zip(lap_prof)).map(|(name, (t, was))| format!("{name} {:.2}", (t - was) / (every * 10) as f64 * 1000.0)).collect();
                            let wheels: Vec<String> = drive.physics.prof.iter().zip(lap_phys).map(|(t, was)| format!("{:.2}", (t - was) / (every * 10) as f64 * 1000.0)).collect();
                            println!("    за 10 с, мс: {}; внутри физики {}; {}", parts.join(", "), wheels.join(" / "), drive.physics.counters());
                            (lap_prof, lap_phys) = (drive.prof, drive.physics.prof);
                        }
                        (lap_time, lap_steps) = (0.0, 0);
                        if std::env::var_os("EXM_DEBUG_CAR").is_some() {
                            println!("      колёса {}", drive.physics.wheel_debug(&drive.player.car));
                        }
                    }
                    if args.brake.is_some_and(|t| i as f32 * physics::STEP >= t) {
                        input.throttle = -args.throttle;
                    }
                    let now = i as f32 * physics::STEP;
                    let look = match args.turn {
                        Some((at, yaw, pitch)) if now >= at => Some((yaw, pitch)),
                        _ => args.look,
                    };
                    if let Some((yaw, pitch)) = look {
                        drive.orbit_yaw = yaw;
                        drive.orbit_pitch = pitch;
                    }
                    // `EXM_LOOK_SPIN=град/с`: камера плавно поворачивается по рыску, как мышью (кадры подряд при повороте).
                    if let Some(spin) = std::env::var("EXM_LOOK_SPIN").ok().and_then(|v| v.parse::<f32>().ok()) {
                        drive.orbit_yaw = (look.map_or(0.0, |l| l.0) + spin * now).rem_euclid(360.0);
                    }
                    if let Some((_, name)) = args.aim_at.as_ref().filter(|(at, _)| now >= *at) {
                        if let Some(target) = drive.entity_center(&game, name) {
                            let d = target - chase_cam;
                            drive.orbit_yaw = d.x.atan2(d.z).to_degrees();
                            drive.orbit_pitch = d.y.atan2((d.x * d.x + d.z * d.z).sqrt()).to_degrees();
                        }
                    }
                    let (cp, ct) = drive.chase(physics::STEP, &level);
                    chase_cam = cp;
                    // Камера снимков сейва — за машиной.
                    if args.cam.is_none() {
                        camera.pos = cp;
                        camera.look_at(ct);
                    }
                    // Как в окне: в катсцене (и на её затемнении входа) гашетка не действует.
                    drive.input.firing = args.fire && now >= args.fire_from && !drive.in_cinematic();
                    // `--fire` — как `IM_CAR_FIRE_ALL`: стреляют все группы.
                    drive.input.fire_groups = [drive.input.firing; crate::weapongroups::GROUPS];
                    let mode = if !menu.in_game { 2 } else { usize::from(drive.in_cinematic()) };
                    // `EXM_FRAMES`: сколько заняли нажатия, щелчки и окна шага (в окне это часть «игры» кадра).
                    let events_t = Instant::now();
                    for (_, name) in args.press.iter().filter(|(at, _)| (now - at).abs() < physics::STEP * 0.5) {
                        println!("t={now:.1} с: нажат {name}");
                        // Клавиша `KEY_…`: сначала окну, которое её ждёт (меню, справка, окно сообщения, панель), иначе —
                        // как с клавиатуры: нажатие и отпускание по раскладке. Имя импульса — `RaiseOneTimeImpulse`.
                        let mut keys: Vec<(i32, bool)> = Vec::new();
                        // `TEXT:строка` — набрать в поле ввода открытого меню (окно «Новая игра», профиль, сейв).
                        if let Some(t) = name.strip_prefix("TEXT:") {
                            if menu.open() {
                                menu.text(t);
                            }
                            continue;
                        }
                        if name.starts_with("KEY_") {
                            if !hud.msgbox_open() && menu.open() && matches!(name.as_str(), "KEY_ESCAPE" | "KEY_ENTER") {
                                menu.key(game, if name == "KEY_ENTER" { KeyCode::Enter } else { KeyCode::Escape }, true);
                                continue;
                            }
                            if name == "KEY_ESCAPE" && hud.help_escape(&drive) {
                                continue;
                            }
                            if hud.msgbox_open() && matches!(name.as_str(), "KEY_ESCAPE" | "KEY_ENTER") {
                                hud.msgbox_key(name == "KEY_ENTER");
                                hud.poll_ask(&mut drive, game);
                                continue;
                            }
                            if name == "KEY_ESCAPE" && hud.inventory_open() {
                                hud.close_inventory(&drive);
                                continue;
                            }
                            let Some(k) = input::key_id(name) else { continue };
                            keys = vec![(k, true), (k, false)];
                        } else {
                            imp.raise_once(name, mode);
                        }
                        let polled = POLLED_IMPULSES.contains(&name.as_str());
                        for round in 0..2 {
                            if let Some(&(k, down)) = keys.get(round) {
                                // `KEY_MWHEEL` — шаг колеса на себя (камера ближе на 2 м).
                                imp.key(k, down, mode, if k == input::KEY_MWHEEL { 1.0 } else { 0.0 });
                            } else if round == 1 && keys.is_empty() && !polled {
                                // Разовый импульс окна отпускается сразу (окна читают только нажатие).
                                imp.state_and_reset(name);
                            }
                            for ev in imp.take_events() {
                                let menu_open = menu.open() || !menu.in_game;
                                let guest = net.as_ref().is_some_and(|n| !n.session.is_host());
                                match handle_impulse(ev, &mut imp, game, &level, &mut drive, &mut hud, menu_open) {
                                    ImpulseAsk::QuickSave | ImpulseAsk::QuickLoad if guest => println!("t={now:.1} с: сохраняет только хост"),
                                    ImpulseAsk::QuickSave => {
                                        let (profile, root) = (menu.profile.clone(), game.root.clone());
                                        slot_save(game, &root, profile.as_deref(), net.is_some(), &drive, &mut renderer, &camera, None);
                                    }
                                    ImpulseAsk::QuickLoad => {
                                        if net.as_ref().is_some_and(|n| n.save_pending.is_some() || n.save_hold.is_some()) || drive.script.as_ref().is_some_and(|sc| !sc.shared.borrow().net_save_paths.is_empty()) { continue; }
                                        let (profile, root) = (menu.profile.clone(), game.root.clone());
                                        if let Some(si) = profile.as_deref().and_then(|p| save::last(&save::list(game, &root, p, net.is_some()), "quick_")) {
                                            (level, drive) = load_game(game, &mut renderer, &si.dir, args.fog)?;
                                            if let Some(n) = net.as_mut().filter(|n| n.session.is_host()) { n.campaign = netsave::read_campaign(&si.dir); }
                                            hud = ui::hud::Hud::new(game, &level.name);
                                            announce_world(&mut net, &level.name, true);
                                        }
                                    }
                                    ImpulseAsk::GameMenu => {
                                        prepare_menu_save(game, &mut menu, &drive, &mut renderer, &camera);
                                        menu.open_game_menu(game, "main");
                                        println!("t={now:.1} с: меню игры");
                                    }
                                    ImpulseAsk::None => {}
                                }
                            }
                        }
                    }
                    // Опрос импульсов езды (гудок, фары, «выбраться», переворот, пауза).
                    if let Some(bindings) = take_script_bindings(&drive, &mut imp) { imp.rebind(&bindings); menu.bindings = bindings; }
                    poll_impulses(&mut imp, game, &mut drive, menu.in_game && !menu.pauses(), mode);
                    // Справка профиля — скриптам из настроек (прогон профиль не пишет).
                    if let Some(sc) = drive.script.as_ref() {
                        let mut sh = sc.shared.borrow_mut();
                        if !sh.help.inited {
                            (sh.help.autohelp, sh.help.shown, sh.help.inited) = (menu.settings.autohelp, menu.settings.help_shown.clone(), true);
                            sh.help.ware_full = menu.settings.ware_full;
                        }
                        sh.help.dirty = false;
                    }
                    if std::mem::take(&mut drive.town_entered) {
                        if let Some(t) = drive.in_town {
                            hud.show_town(&drive, game, t);
                        }
                    }
                    if let Some(quick) = hud.take_leave_town() {
                        drive.leave_town(game, &level, quick);
                    }
                    for (_, code) in args.lua_at.iter().filter(|(at, _)| (now - at).abs() < physics::STEP * 0.5) {
                        println!("t={now:.1} с: lua {code}");
                        drive.run_lua(std::slice::from_ref(code));
                    }
                    for (_, line) in args.con.iter().filter(|(at, _)| (now - at).abs() < physics::STEP * 0.5) {
                        println!("t={now:.1} с: консоль {line}");
                        console.set_open(true);
                        console.input_line(line);
                    }
                    console_script_io(&mut console, Some(&drive));
                    loop {
                        let lines = console.take_lines();
                        if lines.is_empty() {
                            break;
                        }
                        for l in lines {
                            match console_run(&mut console, &l, None, Some(&mut drive)) {
                                Some(ConsoleAct::Post(cmd)) => post_console(&mut console, &mut renderer, (now * 1000.0) as u32, cmd),
                                Some(ConsoleAct::Map(name)) if console_map_exists(game, &mut console, &name) => {
                                    match start_level(game, &mut renderer, &name, args.fog) {
                                        Ok((next_level, next_drive)) => {
                                            (level, drive) = (next_level, next_drive);
                                            hud = ui::hud::Hud::new(game, &level.name);
                                            menu.start_game();
                                            console.set_open(false);
                                            death_shown = false;
                                            post_watch = PostWatch::default();
                                            begin_network_campaign(&mut net);
                                            announce_world(&mut net, &level.name, true);
                                        }
                                        Err(e) => console.print(&format!("загрузка карты {name}: {e:#}\n")),
                                    }
                                }
                                Some(ConsoleAct::Map(_)) => {}
                                Some(act) => println!("консоль: {act:?} — в прогоне не делается"),
                                None => {}
                            }
                            console_script_io(&mut console, Some(&drive));
                        }
                    }
                    hud.animate(physics::STEP);
                    // Открытый наладонник живёт каждый шаг, как в окне каждый кадр (журнал, подсказки кнопок).
                    // Просьба разговора от мира (`TalkWithNpcDlg:Show`, локация с людьми) открывает панель и в пути.
                    let talk_asked = drive.script.as_ref().is_some_and(|s| {
                        let sh = s.shared.borrow();
                        sh.talk.show.is_some() || sh.talk.location.is_some()
                    });
                    if hud.inventory_open() || talk_asked {
                        hud.update(&drive, game, &level);
                    }
                    // Подсказки окон идут за последней точкой мыши прогона.
                    if let Some(&(_, x, y, _)) = args.mouse.iter().filter(|(at, ..)| *at <= now).last() {
                        let ui = if menu.open() || !menu.in_game { &mut menu.ui } else { &mut hud.ui };
                        ui.tick_tooltip((x, y), physics::STEP * 1000.0);
                    }
                    for (_, x, y, action) in args.mouse.iter().filter(|(at, ..)| (now - at).abs() < physics::STEP * 0.5) {
                        println!("t={now:.1} с: мышь {action} {x} {y}");
                        if menu.open() {
                            menu.mouse(game, *x, *y, action, -1.0);
                        } else {
                            hud.inventory_mouse(&drive, game, *x, *y, action, -1.0);
                        }
                    }
                    if std::env::var_os("EXM_FRAMES").is_some() {
                        let ms = events_t.elapsed().as_secs_f64() * 1000.0;
                        let long = std::env::var("EXM_LONG_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(8.0);
                        if ms > long {
                            let (disk_ms, disk) = perf::take();
                            println!("t={now:.2} с: долгие события и окна {ms:.1} мс (с диска {disk_ms:.1} мс: {disk})");
                        }
                    }
                    for (_, dir) in args.save_to.iter().filter(|(at, _)| (now - at).abs() < physics::STEP * 0.5) {
                        let (pos, target) = drive.chase(0.0, &level);
                        let d = target - pos;
                        let cam = (pos, d.x.atan2(d.z), (d.y / d.length().max(1e-3)).asin());
                        let anims = drive.part_anims(&renderer);
                        match drive.save_game(&game, dir, "Проверка", cam, None, &anims) {
                            Ok(()) => println!("t={now:.1} с: сейв записан в {}", dir.display()),
                            Err(e) => println!("t={now:.1} с: сейв не записан: {e:#}"),
                        }
                    }
                    // Гость подключается: ход — в окне меню, мир хоста — загрузкой его снимка.
                    if let Some(j) = join.as_mut() {
                        // Подключение идёт в настоящем времени: шаг прогона его ждёт, иначе ответ хоста не успевает.
                        std::thread::sleep(std::time::Duration::from_secs_f32(physics::STEP));
                        match j.tick() {
                            sim::JoinStep::Wait(t) => {
                                if menu.coop_status() != Some(t.as_str()) {
                                    println!("t={now:.1} с: кооператив: {t}");
                                }
                                menu.coop_progress(game, &t);
                            }
                            sim::JoinStep::Failed(e) => {
                                println!("t={now:.1} с: кооператив: {e}");
                                join = None;
                                menu.coop_failed(game, &e);
                            }
                            sim::JoinStep::Done(blob) => {
                                let mut j = join.take().unwrap();
                                match guest_world(game, &mut j.net, &blob, j.fresh, j.restore, j.initial) {
                                    Ok(dir) => {
                                        (level, drive) = load_game(game, &mut renderer, &dir, args.fog)?;
                                        hud = ui::hud::Hud::new(game, &level.name);
                                        death_shown = false;
                                        menu.start_game();
                                        net = Some(j.net);
                                        net_autosave = Instant::now() - NET_AUTOSAVE;
                                    }
                                    Err(e) => menu.coop_failed(game, &e),
                                }
                            }
                        }
                    }
                    menu.net_guest = net.as_ref().is_some_and(|n| !n.session.is_host());
                    menu.net_host = net.as_ref().is_some_and(|n| n.session.is_host());
                    menu.set_net_players(game, net.as_mut().map(|n| n.roster()).unwrap_or_default());
                    if net.as_mut().is_some_and(|n| n.take_reset()) {
                        if let Some(n) = net.as_ref() {
                            match net_save(game, &drive, &mut renderer, &camera, n).and_then(|dir| netsave::write_lineage(&dir, n.session.previous_lineage())) {
                                Ok(()) => {}
                                Err(e) => eprintln!("сеть: не сохранено: {e:#}"),
                            }
                        }
                        join = net.take().map(sim::Join::reload);
                    }
                    // Просьбы меню: новая игра, выход, настройки.
                    menu.frame(game, physics::STEP);
                    for act in menu.take_acts() {
                        println!("t={now:.1} с: меню: {act:?}");
                        match act {
                            ui::menu::Act::Coop(c) => {
                                close_net(&mut net);
                                let opened = if c.host { open_host(game, &c).map(Some) } else { open_join(&c).map(|j| {
                                    join = Some(j);
                                    None
                                }) };
                                match opened {
                                    Ok(Some((n, at))) => {
                                        net = Some(n);
                                        (level, drive) = match at {
                                            CoopStartAt::Map(map) => start_level(game, &mut renderer, &map, args.fog)?,
                                            CoopStartAt::Save(dir) => load_game(game, &mut renderer, &dir, args.fog)?,
                                        };
                                        hud = ui::hud::Hud::new(game, &level.name);
                                        death_shown = false;
                                        menu.start_game();
                                        print_difficulty(game);
                                    }
                                    Ok(None) => {}
                                    Err(e) => {
                                        println!("t={now:.1} с: кооператив: {e}");
                                        menu.coop_failed(game, &e);
                                    }
                                }
                            }
                            ui::menu::Act::CoopCancel => join = None,
                            ui::menu::Act::KickGuest(id) => {
                                if let Some(n) = net.as_mut() {
                                    n.kick_guest(id);
                                }
                            }
                            ui::menu::Act::Respawn => {
                                if let Some(n) = net.take().filter(|n| !n.session.is_host()) {
                                    // Прошлая машина — из своего сейва (№284): записать его, как он есть сейчас.
                                    if let Err(e) = net_save(game, &drive, &mut renderer, &camera, &n) {
                                        println!("сеть: не сохранено перед возрождением: {e:#}");
                                    }
                                    join = Some(sim::Join::respawn(n));
                                }
                            }
                            ui::menu::Act::NewGame | ui::menu::Act::StartFromBegin | ui::menu::Act::QuitToMainMenu => {
                                if act != ui::menu::Act::StartFromBegin {
                                    close_net(&mut net);
                                }
                                let to_main = act == ui::menu::Act::QuitToMainMenu;
                                let name = if to_main { main_menu_level(game) } else { first_level(game) };
                                (level, drive) = start_level(game, &mut renderer, &name, args.fog)?;
                                if !to_main { begin_network_campaign(&mut net); }
                                hud = ui::hud::Hud::new(game, &level.name);
                                death_shown = false;
                                if to_main {
                                    menu.open_main(game);
                                } else {
                                    menu.start_game();
                                    announce_world(&mut net, &level.name, true);
                                }
                                print_difficulty(game);
                            }
                            ui::menu::Act::Quit => quit = true,
                            ui::menu::Act::Settings => {
                                game.difficulty.set(menu.settings.difficulty);
                                game.set_gravity(menu.settings.gravity);
                            }
                            ui::menu::Act::Save { folder, name } => {
                                let root = game.root.clone();
                                if let Err(e) = save_now(game, &root, menu.profile.as_deref(), net.is_some(), &drive, &mut renderer, &camera, &folder, &name) {
                                    println!("t={now:.1} с: сейв не записан: {e:#}");
                                }
                            }
                            ui::menu::Act::Load(dir) => {
                                (level, drive) = load_game(game, &mut renderer, &dir, args.fog)?;
                                if let Some(n) = net.as_mut().filter(|n| n.session.is_host()) { n.campaign = netsave::read_campaign(&dir); }
                                hud = ui::hud::Hud::new(game, &level.name);
                                death_shown = false;
                                menu.start_game();
                                announce_world(&mut net, &level.name, true);
                            }
                            _ => {}
                        }
                    }
                    if quit {
                        println!("t={now:.1} с: выход из игры");
                        break;
                    }
                    // Автосохранение по просьбе скрипта (`SavesManager:AutoSave`).
                    let auto = drive.script.as_ref().and_then(|sc| sc.shared.borrow_mut().autosave.take());
                    // У гостя сетевой игры автосохранения скриптов нет: сохраняет только хост.
                    if let Some(name) = auto.filter(|_| net.as_ref().is_none_or(|n| n.session.is_host())) {
                        let root = game.root.clone();
                        slot_save(game, &root, menu.profile.as_deref(), net.is_some(), &drive, &mut renderer, &camera, Some(&name));
                    }
                    // Меню гибели по просьбе скрипта (`ShowDeathMenu`): окна сообщений закрываются отменой.
                    if drive.take_death_menu() {
                        hud.cancel_modal();
                        if !menu.open() {
                            menu.open_game_menu(game, "DeathMenu");
                        }
                    }
                    // Гибель игрока — меню гибели (`ShowDeathMenu`), когда облёт остова кончился.
                    if drive.death_menu_due() && !death_shown && !menu.open() {
                        menu.open_game_menu(game, "DeathMenu");
                        death_shown = true;
                    }
                    // События квестов — журналу (в окне это делает кадр интерфейса).
                    if let Some(sc) = drive.script.as_ref() {
                        sc.pump_journal();
                    }
                    // Окно сообщения триггера: показать или отдать ответ.
                    hud.poll_ask(&mut drive, game);
                    // Первую секунду машина просто садится на подвеску.
                    let t0 = Instant::now();
                    let prof_before = drive.prof;
                    // Окно снаряжения и город ставят игру на паузу; катсцена идёт и в городе
                    // (`HandleCinematic` с настоящим временем кадра), а в паузе вне его — стоит. Окно
                    // сообщения триггера держит мир (`DoModal` с паузой), но выходное затемнение заканчивается:
                    // иначе сообщение концовки r4m2 остаётся под чёрным экраном (issue #55).
                    // Меню игры ставит на паузу всё (`SetGameMenuMode`, модальное окно).
                    // Справка — модальное окно, как окно сообщения.
                    // В сети — как в окне (`net_live` в `App::update`): меню, пауза, справка, снаряжение и город мир не держат.
                    let net_live = net.is_some();
                    let modal = drive.modal() || (!net_live && (menu.pauses() || drive.paused || hud.help_open()));
                    let held = hud.inventory_open() && !net_live;
                    let paused = (held && drive.in_town.is_none()) || modal;
                    drive.cinematic_frame(if paused && !drive.cinematic_exit_fade() { 0.0 } else { physics::STEP }, false);
                    if let Some(net) = &mut net {
                        net.frame(&mut drive, &level.name, game);
                        net_chores(game, &level, &mut drive, &mut renderer, &camera, net, &mut net_autosave);
                    }
                    drive.talk_stop = hud.talking();
                    drive.day_cycle = menu.settings.day_cycle;
                    drive.day_smooth = menu.settings.day_smooth;
                    drive.weather_change = menu.settings.weather_change;
                    drive.fov = menu.settings.fov;
                    drive.deform = deform_power(&menu.settings);
                    (drive.coop_teleport, drive.coop_triggers) = (menu.settings.coop_teleport, menu.settings.coop_triggers);
                    let saving = net.as_ref().is_some_and(|n| n.save_pending.is_some() || n.save_hold.is_some());
                    if !held && !modal && !saving {
                        sim::step(&mut drive, net.as_mut(), if i < 60 || !menu.in_game { physics::Input::default() } else { input }, game, &level);
                    } else if held && !modal {
                        drive.paused_tick(game, &level);
                    }
                    drive.cinematic_frame(if modal { 0.0 } else { physics::STEP }, true);
                    // `EXM_DEBUG_RADIO=1`: сообщения радио (группировка, вид, реплика) — в лог.
                    if std::env::var("EXM_DEBUG_RADIO").is_ok() {
                        drive.collect_effects = true;
                        drive.take_effects();
                        for (b, k, m) in std::mem::take(&mut drive.radio) {
                            println!("t={:.1} с: радио — группировка {b}, вид {k}, {m}", i as f32 * physics::STEP);
                        }
                    }
                    // Смены боя игрока (музыка: езда, тревога, бой) — в лог.
                    for e in std::mem::take(&mut drive.fight_events) {
                        println!("t={:.1} с: музыка боя — {}", i as f32 * physics::STEP, ["езда", "тревога", "бой"].get(e as usize).unwrap_or(&"?"));
                    }
                    // Щелчки передач (№135): звука в прогоне нет — `EXM_DEBUG_GEAR=1` печатает их.
                    for (name, at) in drive.gear_sounds() {
                        if std::env::var_os("EXM_DEBUG_GEAR").is_some() {
                            println!("t={:.2} с: передача — {name} в {:.0} {:.0} {:.0}", i as f32 * physics::STEP, at.x, at.y, at.z);
                        }
                    }
                    hud.close_modals(&drive);
                    let t1 = Instant::now();
                    // Камера шага — и для лучей через экран (дождь, молнии).
                    let step_camera = match args.cam {
                        Some([x, y, z, yaw, pitch]) => Camera::new(Vec3::new(x, y, z), yaw, pitch),
                        None => {
                            let (pos, target) = drive.chase(0.0, &level);
                            let mut c = Camera::new(pos, 0.0, 0.0);
                            c.look_at(target);
                            c
                        }
                    };
                    renderer.remember_camera(&step_camera);
                    // Сбитые объекты доезжают до покоя между снимками, поэтому двигаем их каждый шаг.
                    drive.sync(game, &mut level, &mut renderer);
                    // Постэффекты идут каждый шаг (кадр рисуется только в конце), часы — время прогона.
                    renderer.graphics = menu.settings.graphics;
                    post_frame(&mut renderer, &step_camera, Some(&mut drive), menu.film(), !paused && args.cam.is_none(), &mut post_watch, (now * 1000.0) as u32);
                    // Анимации моделей и частицы идут временем игры и в паузе стоят. Панель города модальная
                    // (`ShowWindow(IW_DLG_MOTHER_PANEL, …, pause)` → `Pause()`, масштаб времени 0): в городе стоят
                    // и они; идут только под катсценой города.
                    let frozen = modal || (held && !(drive.in_town.is_some() && drive.cinematic_mode()));
                    renderer.animate(if frozen { 0 } else { (physics::STEP * 1000.0).round() as u32 });
                    // Кадров между снимками не рисуется, а записи в буферы (`write_buffer`) копятся в очереди до
                    // отправки: пустая отправка с опросом их отпускает (в окне это делает каждый кадр).
                    renderer.queue.submit([]);
                    let _ = renderer.device.poll(wgpu::Maintain::Poll);
                    // Экран отемнел перед другой картой — переезд (`/nextmap`): новая карта, её рендер,
                    // бой и интерфейс, игрок со всем, что при нём.
                    // Затемнение идёт по настоящему времени и под окном сообщения, а переезд — когда оно закрыто.
                    if drive.passage_frame(physics::STEP) && !drive.modal() {
                        print_player_state(&drive, &level, "до переезда");
                        if let Some(n) = net.as_mut() {
                            n.leave_map(&drive);
                        }
                        if let Some(carry) = drive.take_carry(game, &renderer) {
                            let (l, d) = next_map(game, &mut renderer, carry, args.fog)?;
                            (level, drive) = (l, d);
                            hud = ui::hud::Hud::new(game, &level.name);
                            println!("t={now:.1} с: карта {}", level.name);
                            // Сеть: гости берут мир хоста на новой карте.
                            announce_world(&mut net, &level.name, false);
                        }
                    }
                    step_time += (t1 - t0).as_secs_f64();
                    lap_time += (t1 - t0).as_secs_f64();
                    lap_steps += 1;
                    sync_time += t1.elapsed().as_secs_f64();
                    // Долгий шаг (фриз в окне): из чего он и сколько в нём чтения с диска.
                    let (disk_ms, disk) = perf::take();
                    let whole = t0.elapsed().as_secs_f64() * 1000.0;
                    let long = std::env::var("EXM_LONG_MS").ok().and_then(|v| v.parse().ok());
                    if whole > long.unwrap_or(LONG_FRAME_MS) || (long.is_some() && disk_ms > 0.0) {
                        // Части игры этого шага (`EXM_PROFILE`), самые долгие.
                        let mut parts: Vec<(f64, &str)> = drive.prof.iter().zip(&prof_before).zip(drive::PROF_NAMES).map(|((a, b), n)| ((a - b) * 1000.0, n)).filter(|p| p.0 > 0.5).collect();
                        parts.sort_by(|a, b| b.0.total_cmp(&a.0));
                        let parts: Vec<String> = parts.iter().map(|(ms, n)| format!("{n} {ms:.1}")).collect();
                        println!("t={now:.2} с: долгий шаг {whole:.1} мс (игра {:.1} [{}], синхронизация {:.1}; с диска {disk_ms:.1} мс: {disk})", (t1 - t0).as_secs_f64() * 1000.0, parts.join(", "), t1.elapsed().as_secs_f64() * 1000.0);
                    }
                    // `EXM_FRAMES=1`: после каждого шага — кадр, как в окне (интерфейс, подсказка, окна с моделью, отрисовка);
                    // долгий кадр (дольше `EXM_LONG_MS`, по умолчанию 8 мс) — строка по частям. Так ловятся первые загрузки
                    // интерфейса (вкладка, окно, наведение), которых прогон без кадров не видит.
                    if std::env::var_os("EXM_FRAMES").is_some() {
                        let t = Instant::now();
                        if args.cam.is_none() {
                            let (pos, target_at) = drive.chase(0.0, &level);
                            camera.pos = pos;
                            camera.look_at(target_at);
                            // Как окно: угол обзора, крен и увеличение — от боя (иначе кадры шли с углом по умолчанию, а снимок — с углом
                            // игрока: кадры подряд с последним не сходились).
                            (camera.up, camera.zoom, camera.fov) = (drive.camera_up, drive.camera_zoom, drive.camera_fov(renderer.aspect()));
                        }
                        hud.update(&drive, game, &level);
                        let t_update = t.elapsed().as_secs_f64() * 1000.0;
                        renderer.ui.sprites = ui_sprites(&menu, Some(&hud), Some(&drive));
                        let t_sprites = t.elapsed().as_secs_f64() * 1000.0;
                        let ui = if menu.open() || !menu.in_game { &menu.ui } else { &hud.ui };
                        let mouse = args.mouse.iter().filter(|(at, ..)| *at <= now).last().map(|&(_, x, y, _)| (x, y));
                        ui.overlay(mouse, args.size.0 as f32, &mut renderer.ui.sprites);
                        let views = ui.model_views(&renderer.ui.sprites);
                        let t_views = t.elapsed().as_secs_f64() * 1000.0;
                        renderer.set_model_views(game, views);
                        renderer.graphics = menu.settings.graphics;
                        let t_ui = t.elapsed().as_secs_f64() * 1000.0;
                        renderer.render(&target.create_view(&Default::default()), &camera);
                        let t_draw = t.elapsed().as_secs_f64() * 1000.0;
                        let _ = renderer.device.poll(wgpu::Maintain::Wait);
                        let (disk_ms, disk) = perf::take();
                        let long = std::env::var("EXM_LONG_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(8.0);
                        if t_draw > long {
                            println!("t={now:.2} с: долгий кадр {t_draw:.1} мс (окна {t_update:.1}, спрайты {:.1}, курсор и подсказка {:.1}, модели окон {:.1}, отрисовка {:.1}, видеокарта {:.1}; с диска {disk_ms:.1} мс: {disk})", t_sprites - t_update, t_views - t_sprites, t_ui - t_views, t_draw - t_ui, t.elapsed().as_secs_f64() * 1000.0 - t_draw);
                        }
                    }
                }
                let n = (steps + 1) as f64;
                println!("шаг: физика и игра {:.2} мс, синхронизация с рендером {:.2} мс", step_time / n * 1000.0, sync_time / n * 1000.0);
                if std::env::var_os("EXM_PROFILE").is_some() {
                    for (name, t) in drive::PROF_NAMES.iter().zip(drive.prof) {
                        println!("  {name}: {:.2} мс", t / n * 1000.0);
                    }
                    for (name, t) in drive::AI_NAMES.iter().zip(drive.ai_prof) {
                        println!("    {name}: {:.3} мс", t / n * 1000.0);
                    }
                    for (name, t) in ["части: действия", "части: матрицы", "части: повреждения/декали", "части: колёса", "части: корпуса"].iter().zip(drive.unit_sync_prof) {
                        println!("    {name}: {:.3} мс", t / n * 1000.0);
                    }
                    for (name, t) in ["колёса и управление", "шаг мира rapier", "разбор ударов"].iter().zip(drive.physics.prof) {
                        println!("    {name}: {:.2} мс", t / n * 1000.0);
                    }
                    println!("{}", drive.physics.counters());
                    println!("  синхронизация с рендером:");
                    for (name, t) in drive::SYNC_NAMES.iter().zip(drive.sync_prof) {
                        println!("    {name}: {:.3} мс", t / n * 1000.0);
                    }
                }
                println!("сбито объектов: {}", drive.physics.broken_count());
                if std::env::var_os("EXM_DEBUG_CAR").is_some() {
                    for u in &drive.others {
                        let place = drive.physics.car_transform(&u.car);
                        let (fwd, right) = (place.z_axis.truncate(), place.x_axis.truncate());
                        println!(
                            "  чужая {} у {:.0} {:.0}: тангаж {:.1} крен {:.1}, колёс на земле {}, скорость {:.1} км/ч",
                            u.prototype,
                            place.w_axis.x,
                            place.w_axis.z,
                            fwd.y.asin().to_degrees(),
                            right.y.asin().to_degrees(),
                            drive.physics.wheels_on_ground(&u.car),
                            drive.physics.car_speed(&u.car) * 3.6
                        );
                    }
                }
                println!(
                    "здоровье игрока {:.0} из {:.0}, прочность {:.1}; по нему стреляли {} раз, попали {}; от ударов потеряно {:.0}, от воды {:.0}",
                    drive.player.health,
                    drive.player.max_health,
                    drive.player.durability().0,
                    drive.enemy_shots,
                    drive.enemy_hits,
                    drive.crash_damage,
                    drive.water_damage
                );
                // `EXM_DEBUG_AI=1`: кто сколько раз стрелял (машины ИИ и турели).
                if let (true, Some(sc)) = (std::env::var_os("EXM_DEBUG_AI").is_some(), drive.script.as_ref()) {
                    let sh = sc.shared.borrow();
                    let mut by: Vec<(String, u32)> = drive.shots_by.iter().map(|(&id, &n)| (sh.world.get(id).map_or(id.to_string(), |e| e.name.clone()), n)).collect();
                    by.sort_by(|a, b| b.1.cmp(&a.1));
                    for (name, n) in by {
                        println!("  стрелял {name}: {n}");
                    }
                }
                print_scripts(&drive);
                print_player_state(&drive, &level, "итог");
                if let Some(net) = &net {
                    net.report(&drive);
                    // Уход из игры в конце прогона — как из окна: сетевое сохранение.
                    if menu.in_game {
                        if let Err(e) = net_save(game, &drive, &mut renderer, &camera, net) {
                            eprintln!("сеть: не сохранено: {e:#}");
                        }
                    }
                }
                close_net(&mut net);
                print_difficulty(game);
                if drive.game_over {
                    println!("игра окончена: машина игрока уничтожена");
                }
                let cargo = drive.cargo();
                if !cargo.is_empty() {
                    println!("груз машин ({}): {}", cargo.len(), cargo.iter().take(8).map(|(n, c)| format!("{n}: {}", c.join(" "))).collect::<Vec<_>>().join("; "));
                }
                if drive.wave_count > 0 || !drive.chests.is_empty() {
                    let contents = drive.chest_contents();
                    let full: Vec<String> = contents.iter().filter(|c| !c.is_empty()).map(|c| c.join(" ")).collect();
                    println!("взрывных волн: {}, ящиков: {} (не пустых {}: {})", drive.wave_count, contents.len(), full.len(), full.iter().take(12).cloned().collect::<Vec<_>>().join("; "));
                }
                if args.fire {
                    for g in drive.player_gun_summary() {
                        println!("орудие игрока {g}");
                    }
                    println!("выстрелов: {}, попаданий: {}", drive.shots, drive.hits);
                    println!("уничтожено: турелей {}, машин {}, объектов {}", drive.destroyed[0], drive.destroyed[1], drive.destroyed[2]);
                    let k = drive.hit_kinds;
                    println!("попадания: мир {}, обстановка {}, ломаемые {}, машины {}", k[0], k[1], k[2], k[3]);
                    for (i, unit) in drive.others.iter().enumerate() {
                        let ((now, max), at) = (unit.durability(), drive.physics.car_transform(&unit.car).w_axis.truncate());
                        let state = if unit.dead { "остов" } else { "цела" };
                        println!("  чужая машина {i} ({state}): здоровье {:.0}, прочность {:.1} из {:.1}, место {:.1} {:.1} {:.1}", unit.health, now, max, at.x, at.y, at.z);
                    }
                }
                drive.sync(game, &mut level, &mut renderer);
                if args.cam.is_none() {
                    let (pos, target) = drive.chase(0.0, &level);
                    camera.pos = pos;
                    camera.look_at(target);
                    (camera.up, camera.zoom, camera.fov) = (drive.camera_up, drive.camera_zoom, drive.camera_fov(renderer.aspect()));
                }
                render::loader::set_async(false);
                // Интерфейс езды поверх кадра.
                hud.update(&drive, game, &level);
                drive.sync_contours(game, &level, &mut renderer);
                print_journal(&drive, &hud);
                renderer.ui.sprites = ui_sprites(&menu, Some(&hud), Some(&drive));
                let ui = if menu.open() || !menu.in_game { &menu.ui } else { &hud.ui };
                let mouse = args.mouse.iter().last().map(|&(_, x, y, _)| (x, y));
                ui.overlay(mouse, args.size.0 as f32, &mut renderer.ui.sprites);
                let views = ui.model_views(&renderer.ui.sprites);
                renderer.set_model_views(game, views);
                renderer.graphics = menu.settings.graphics;
                let blur_view = args.cam.is_none() && !hud.inventory_open() && !hud.help_open();
                post_frame(&mut renderer, &camera, Some(&mut drive), menu.film(), blur_view, &mut post_watch, ((steps + 1) as f32 * physics::STEP * 1000.0) as u32);
                // `EXM_BENCH=сек`: фиксированная шкала симуляции, кадры без поверхности и синхронизации с монитором.
                if let Some(bench) = std::env::var("EXM_BENCH").ok().and_then(|v| v.parse::<f32>().ok()) {
                    let view = target.create_view(&Default::default());
                    let mut trace = frame_profile::Trace::open()?;
                    let pipelined = (trace.is_some() || std::env::var_os("EXM_BENCH_PIPELINE").is_some())
                        && std::env::var_os("EXM_BENCH_DUMP").is_none() && renderer.overdraw.is_none();
                    let hz = std::env::var("EXM_BENCH_HZ").ok().and_then(|v| v.parse::<u32>().ok()).filter(|&v| (30..=1000).contains(&v)).unwrap_or(144);
                    let dt = 1.0 / hz as f32;
                    let warmup = std::env::var("EXM_BENCH_WARMUP").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(if pipelined { 2.0 } else { 0.0 });
                    anyhow::ensure!(bench.is_finite() && bench > 0.0 && warmup.is_finite() && warmup >= 0.0, "некорректная длительность стенда или прогрева");
                    let warm_frames = (warmup * hz as f32).round() as usize;
                    let measured_frames = (bench * hz as f32).round() as usize;
                    anyhow::ensure!(measured_frames > 0, "стенд короче одного кадра");
                    let total_frames = warm_frames.checked_add(measured_frames).context("слишком длинный стенд")?;
                    let mut submissions = std::collections::VecDeque::new();
                    let mut gpu_samples = Vec::new();
                    let mut measured_at = Instant::now();
                    let look_spin = std::env::var("EXM_LOOK_SPIN").ok().and_then(|v| v.parse::<f32>().ok());
                    if let Some(trace) = trace.as_mut() {
                        trace.meta("версия", RELEASE);
                        trace.meta("адаптер", &format!("{:?}", adapter.get_info()));
                        trace.meta("режим", if pipelined { "стенд, до 3 кадров в полёте" } else { "стенд, ожидание каждого кадра" });
                        trace.meta("шкала симуляции, Гц", &hz.to_string());
                        trace.meta("кадров прогрева", &warm_frames.to_string());
                        trace.gpu_features(renderer.device.features());
                    }
                    if render::gputime::GpuTimer::requested() && renderer.gpu_timer.is_none() {
                        println!("стенд: адаптер не поддерживает требуемые метки GPU");
                    }
                    let mut pending = 0.0f32;
                    // Части: шаги, синхронизация, анимации, интерфейс, отрисовка (процессор), видеокарта.
                    // Седьмая часть — время шагов и отрисовки вместе: с шагами в другом потоке (№266) — сколько шли
                    // одновременно, по-старому (`EXM_SERIAL=1`, сетевая игра) — их сумма.
                    let mut frames: Vec<[f64; 7]> = Vec::new();
                    let overlap = overlap_sim() && net.is_none();
                    let input = physics::Input { throttle: args.throttle, steer: args.steer, handbrake: false, auto_brake: false };
                    let (mut render_before, mut sync_before) = (renderer.prof, drive.sync_prof);
                    let mut prof_mark = drive.prof;
                    let mut shadow_draws_before = renderer.shadow_draws;
                    let mut bundles_before = (renderer.shadow_bundle_builds, renderer.shadow_bundle_hits);
                    let mut scene_bundles_before = renderer.scene_bundle_stats();
                    let mut packing_before = renderer.shadow_packing_prof;
                    let mut cascades_before = renderer.cascade_prof;
                    let mut anim_before = renderer.anim_prof;
                    let mut ai_before = drive.ai_prof;
                    let mut phys_mark = drive.physics.prof;
                    let mut render_mark = renderer.prof;
                    let _ = perf::take();
                    let bench_clock = (steps + 1) as f32 * physics::STEP;
                    for k in 0..total_frames {
                        if k == warm_frames {
                            if warm_frames > 0 {
                                let _ = renderer.device.poll(wgpu::Maintain::Wait);
                                submissions.clear();
                            }
                            (render_before, sync_before) = (renderer.prof, drive.sync_prof);
                            shadow_draws_before = renderer.shadow_draws;
                            bundles_before = (renderer.shadow_bundle_builds, renderer.shadow_bundle_hits);
                            scene_bundles_before = renderer.scene_bundle_stats();
                            packing_before = renderer.shadow_packing_prof;
                            cascades_before = renderer.cascade_prof;
                            anim_before = renderer.anim_prof;
                            ai_before = drive.ai_prof;
                            measured_at = Instant::now();
                        }
                        let measuring = k >= warm_frames;
                        let frame_id = (k.saturating_sub(warm_frames) + 1) as u64;
                        let cpu_before = trace.as_mut().filter(|_| measuring).map(|out| {
                            out.begin(&level.name, (width, height), renderer.graphics);
                            frame_profile::CpuParts::snapshot(&renderer, Some(&drive))
                        });
                        let gpu_marked = measuring && renderer.gpu_timer.as_mut().is_some_and(|t| t.begin_frame(frame_id));
                        let mut f = [0.0f64; 7];
                        let mut t = Instant::now();
                        let mut lap = |slot: usize, f: &mut [f64; 7]| {
                            let now = Instant::now();
                            f[slot] += (now - t).as_secs_f64() * 1000.0;
                            t = now;
                        };
                        pending += dt;
                        if !overlap {
                            renderer.stepped = sim::advance(&mut drive, net.as_mut(), &mut pending, input, game, &level) > 0;
                            drive.physics.render_alpha = Some(pending / physics::STEP);
                        }
                        lap(0, &mut f);
                        drive.sync(game, &mut level, &mut renderer);
                        lap(1, &mut f);
                        let time_ms = |frame: usize| (frame as u64 * 1000) / u64::from(hz);
                        renderer.animate((time_ms(k + 1) - time_ms(k)) as u32);
                        lap(2, &mut f);
                        if let Some(spin) = look_spin {
                            drive.orbit_yaw = (drive.orbit_yaw + spin * dt).rem_euclid(360.0);
                        }
                        let (pos, target_at) = drive.chase(dt, &level);
                        camera.pos = pos;
                        camera.look_at(target_at);
                        hud.update(&drive, game, &level);
                        renderer.ui.sprites = hud.sprites();
                        let blur_view = !hud.inventory_open() && !hud.help_open();
                        post_frame(&mut renderer, &camera, Some(&mut drive), menu.film(), blur_view, &mut post_watch, ((bench_clock + (k + 1) as f32 * dt) * 1000.0) as u32);
                        lap(3, &mut f);
                        let submission = if overlap {
                            // Как в окне (`render_with_sim`): кадр — в другом потоке, шаги мира — здесь же.
                            renderer.stepped = pending >= physics::STEP;
                            let (drive, pending, renderer, camera) = (&mut drive, &mut pending, &mut renderer, &camera);
                            let ((submission, draw_ms), sim_ms) = worker::run(
                                || {
                                    let t = Instant::now();
                                    let submission = renderer.render_frame(&view, camera);
                                    (submission, t.elapsed().as_secs_f64() * 1000.0)
                                },
                                || {
                                    let t = Instant::now();
                                    sim::advance(drive, None, pending, input, game, &level);
                                    drive.physics.render_alpha = Some(*pending / physics::STEP);
                                    t.elapsed().as_secs_f64() * 1000.0
                                },
                            );
                            f[0] = sim_ms;
                            f[4] = draw_ms;
                            lap(6, &mut f);
                            submission
                        } else {
                            renderer.render_frame(&view, &camera)
                        };
                        if !overlap { lap(4, &mut f); }
                        // `EXM_BENCH_DUMP=папка`: каждый кадр стенда — в PNG (кадры подряд как в окне: мерцание, №158).
                        if let Ok(dir) = std::env::var("EXM_BENCH_DUMP") {
                            save_target(&renderer, &target, width, height, &std::path::Path::new(&dir).join(format!("{k:04}.png")))?;
                        }
                        let wait_started = Instant::now();
                        if pipelined {
                            submissions.push_back(submission);
                            if submissions.len() == 3 {
                                let done = submissions.pop_front().unwrap();
                                let _ = renderer.device.poll(wgpu::Maintain::WaitForSubmissionIndex(done));
                            }
                        } else {
                            let _ = renderer.device.poll(wgpu::Maintain::Wait);
                        }
                        f[5] = wait_started.elapsed().as_secs_f64() * 1000.0;
                        if let Some(t) = renderer.gpu_timer.as_mut() {
                            t.collect(|sample| {
                                if let Some(out) = trace.as_mut() { out.gpu(&sample); }
                                gpu_samples.push(sample);
                            });
                        }
                        if let Some(mut o) = renderer.overdraw.take() {
                            o.collect(&renderer.device);
                            renderer.overdraw = Some(o);
                        }
                        if !overlap {
                            f[6] = f[0] + f[4];
                        }
                        let (disk_ms, disk) = perf::take();
                        let work: f64 = f[1] + f[2] + f[3] + f[6];
                        if let (Some(out), Some(before)) = (trace.as_mut(), cpu_before) {
                            before.record(out, frame_id, &renderer, Some(&drive));
                            out.values(frame_id, "frame_ms", [("работа CPU", work), ("шаги мира", f[0]), ("синхронизация", f[1]), ("анимации", f[2]),
                                ("камера и интерфейс", f[3]), ("отрисовка CPU", f[4]), ("ожидание очереди GPU", f[5]), ("чтение с диска", disk_ms)]);
                            out.values(frame_id, "count", [("GPU-метки запрошены", gpu_marked as u8 as f64)]);
                        }
                        if measuring && !pipelined && work > 8.0 {
                            let parts: Vec<String> = drive.prof.iter().zip(&prof_mark).zip(drive::PROF_NAMES).map(|((a, b), n)| ((a - b) * 1000.0, n)).filter(|p| p.0 > 0.5).map(|(ms, n)| format!("{n} {ms:.1}")).collect();
                            let phys: Vec<String> = drive.physics.prof.iter().zip(&phys_mark).map(|(a, b)| format!("{:.1}", (a - b) * 1000.0)).collect();
                            let rparts: Vec<String> = renderer.prof.iter().zip(&render_mark).zip(render::RENDER_NAMES).map(|((a, b), n)| (a - b, n)).filter(|p| p.0 > 0.5).map(|(ms, n)| format!("{n} {ms:.1}")).collect();
                            println!("стенд: кадр {} — отрисовка по частям: {}", frames.len(), rparts.join(", "));
                            println!("стенд: кадр {} — {work:.1} мс (шаги {:.1} [{}; физика: колёса/rapier/удары {}], синхронизация {:.1}, отрисовка {:.1}; с диска {disk_ms:.1}: {disk}) {}", frames.len(), f[0], parts.join(", "), phys.join("/"), f[1], f[4], drive.physics.counters());
                        }
                        prof_mark = drive.prof;
                        phys_mark = drive.physics.prof;
                        render_mark = renderer.prof;
                        if measuring { frames.push(f); }
                    }
                    let _ = renderer.device.poll(wgpu::Maintain::Wait);
                    let throughput = frames.len() as f64 / measured_at.elapsed().as_secs_f64();
                    if let Some(t) = renderer.gpu_timer.as_mut() {
                        t.collect(|sample| {
                            if let Some(out) = trace.as_mut() { out.gpu(&sample); }
                            gpu_samples.push(sample);
                        });
                    }
                    if let Some(out) = trace.as_mut() { out.flush()?; }
                    let names = ["шаги мира", "синхронизация", "анимации", "камера и интерфейс", "отрисовка (процессор)", "ожидание очереди GPU"];
                    let work = |f: &[f64; 7]| f[1] + f[2] + f[3] + f[6];
                    println!("стенд: шаги мира {}", if overlap { "одновременно с отрисовкой (№266)" } else { "до отрисовки" });
                    let n = frames.len();
                    println!("стенд: {n} кадров, прогрев {warm_frames}, шкала симуляции {hz} Гц; обработано {throughput:.1} кадр/с вне окна");
                    frame_profile::report("работа CPU по критическому пути", frames.iter().map(work).collect());
                    for (k, name) in names.iter().enumerate() {
                        frame_profile::report(name, frames.iter().map(|f| f[k]).collect());
                    }
                    println!("  вызовов отрисовки в тенях за кадр: {:.0}; каскады, мс: {:?}", (renderer.shadow_draws - shadow_draws_before) as f64 / n as f64, renderer.cascade_prof.iter().zip(&cascades_before).map(|(a, b)| format!("{:.3}", (a - b) / n as f64)).collect::<Vec<_>>());
                    println!("  команды теней: пересобрано {}, использовано повторно {}", renderer.shadow_bundle_builds - bundles_before.0, renderer.shadow_bundle_hits - bundles_before.1);
                    for ((name, now), was) in ["сцены", "зеркала воды"].iter().zip(renderer.scene_bundle_stats()).zip(scene_bundles_before) {
                        println!("  команды {name}: пересобрано {}, использовано повторно {}", now.0 - was.0, now.1 - was.1);
                    }
                    println!("  упаковка подвижных теней: {:.3} мс/кадр", (renderer.shadow_packing_prof - packing_before) / n as f64);
                    println!("  анимации: частицы {:.3}, модели {:.3}", (renderer.anim_prof[0] - anim_before[0]) / n as f64, (renderer.anim_prof[1] - anim_before[1]) / n as f64);
                    if renderer.gpu_timer.is_some() {
                        println!("  покрытие GPU: {}/{n} кадров; переставленных меток: {}", gpu_samples.len(), gpu_samples.iter().map(|s| s.reordered).sum::<usize>());
                        frame_profile::report("GPU по меткам кадра", gpu_samples.iter().map(|s| s.total).collect());
                        let mut by_pass = std::collections::BTreeMap::<_, Vec<f64>>::new();
                        for sample in &gpu_samples {
                            for &(label, ms) in &sample.parts {
                                by_pass.entry(label).or_default().push(ms);
                            }
                        }
                        println!("  проходы GPU, статистика по кадрам с данным проходом:");
                        for (name, samples) in by_pass { frame_profile::report(name, samples); }
                    }
                    if let Some(o) = renderer.overdraw.as_ref() {
                        let pixels = (width * height) as f64;
                        let parts: Vec<String> = o.report().iter().map(|(g, tris, frags)| format!("{g}: треугольников {:.0} тыс., точек шейдера {:.2} на точку экрана", tris / 1e3, frags / pixels)).collect();
                        println!("  перерисовка ({} кадров): {}", o.frames, parts.join("; "));
                    }
                    println!("  отрисовка по частям (среднее):");
                    for (k, name) in render::RENDER_NAMES.iter().enumerate() {
                        println!("    {name}: {:.3}", (renderer.prof[k] - render_before[k]) / n as f64);
                    }
                    println!("  скрипты и ИИ по частям (среднее за кадр):");
                    for (k, name) in drive::AI_NAMES.iter().enumerate() {
                        println!("    {name}: {:.3}", (drive.ai_prof[k] - ai_before[k]) * 1000.0 / n as f64);
                    }
                    println!("  синхронизация по частям (среднее):");
                    for (k, name) in drive::SYNC_NAMES.iter().enumerate() {
                        println!("    {name}: {:.3}", (drive.sync_prof[k] - sync_before[k]) * 1000.0 / n as f64);
                    }
                }
                // Консоль поверх всего; курсор виден.
                { let (uw, uh) = crate::ui::layout::space(); console.sprites(uw, uh, 0x100, &mut renderer.ui.sprites); }
                if !args.con.is_empty() {
                    println!("консоль:\n{}", console.dump());
                }
            }
            None => {
                println!("на карте нет машины игрока");
                show_standing(game, &level, &mut renderer, false);
            }
        }
    } else {
        show_standing(game, &level, &mut renderer, true);
    }
    // Отражениям SSR нужен прошлый кадр (`render/ssr.rs`): снимок — второй кадр с той же камеры.
    // Затенению окружения (№307) — тоже: карта снимается кадром раньше.
    if matches!(renderer.graphics.reflections, graphics::Reflections::Ssr | graphics::Reflections::Dynamic)
        || renderer.graphics.ray_traced() || renderer.ao_power() > 0.0
    {
        renderer.render(&target.create_view(&Default::default()), &camera);
    }
    // Куб окружения (№208) снимается по граням, BLAS лучей (№209) — по мере надобности: кадры до готовности.
    for _ in 0..60 {
        if !renderer.scene_lighting_building() {
            break;
        }
        renderer.render(&target.create_view(&Default::default()), &camera);
    }
    // Тени фонарей («Улучшенные» источники света) набирают кэш граней за несколько кадров (`render/lights.rs`).
    if renderer.graphics.lights != graphics::Lights::Original {
        for _ in 0..40 {
            renderer.render(&target.create_view(&Default::default()), &camera);
            if !renderer.lights.building() {
                break;
            }
        }
    }
    renderer.render(&target.create_view(&Default::default()), &camera);
    // EXM_PROFILE: сколько стоит кадр отрисовки — подготовка на процессоре и кадр целиком с
    // ожиданием видеокарты (среднее по 20 кадрам).
    if std::env::var_os("EXM_PROFILE").is_some() {
        let view = target.create_view(&Default::default());
        let (mut cpu, mut all) = (0.0f64, 0.0f64);
        for _ in 0..20 {
            let t0 = Instant::now();
            renderer.render(&view, &camera);
            cpu += t0.elapsed().as_secs_f64();
            let _ = renderer.device.poll(wgpu::Maintain::Wait);
            all += t0.elapsed().as_secs_f64();
        }
        println!("кадр отрисовки: процессор {:.2} мс, с видеокартой {:.2} мс", cpu / 20.0 * 1000.0, all / 20.0 * 1000.0);
    }

    let (pn, pp) = renderer.particles.count();
    println!("частицы: узлов эффектов {pn}, частиц {pp}");
    println!("{}", renderer.particle_diag());
    // `--video`: кадр ролика поверх всего, как его рисует проигрыватель.
    if let Some(file) = &args.video {
        let mut v = video::Video::open(&game.resolve(file))?;
        let until = args.drive.unwrap_or(1.0);
        let mut t = 0.0;
        while t < until && v.advance(0.1) {
            v.samples.clear();
            t += 0.1;
        }
        println!("ролик {file}: {}x{}, звук {:?}, {t:.1} с", v.width, v.height, v.audio);
        if let Some(f) = v.frame.take() {
            renderer.video_frame(v.width, v.height, &f);
        }
        renderer.video_sprites();
        renderer.render(&target.create_view(&Default::default()), &camera);
    }
    save_target(&renderer, &target, width, height, path)?;
    println!("снимок: {}", path.display());
    Ok(())
}

/// Цель кадра в PNG (снимок `--shot`, кадры стенда `EXM_BENCH_DUMP`).
fn save_target(renderer: &render::Renderer, target: &wgpu::Texture, width: u32, height: u32, path: &std::path::Path) -> Result<()> {
    // Строки в буфере выровнены на 256 байт.
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = renderer.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("shot"),
        size: (row * height) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = renderer.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: &target, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(height) },
        },
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
    );
    renderer.queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.expect("чтение кадра"));
    renderer.device.poll(wgpu::Maintain::Wait);
    let data = slice.get_mapped_range();
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for line in data.chunks_exact(row as usize) {
        pixels.extend_from_slice(&line[..(width * 4) as usize]);
    }
    image::save_buffer(path, &pixels, width, height, image::ColorType::Rgba8)?;
    Ok(())
}

struct State {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    camera: Camera,
    drive: Option<Drive>,
    /// Интерфейс езды (есть, когда есть машина игрока).
    hud: Option<ui::hud::Hud>,
    /// Свободная камера вместо вождения.
    free: bool,
    /// Непрожитое физикой время кадра.
    pending: f32,
    /// Дробные миллисекунды анимаций, не отданные рендеру (шаг анимации — целые мс).
    anim_ms: f32,
    /// Экран отемнел перед другой картой: следующий кадр — заставка и переезд.
    loading: Option<drive::Carry>,
    /// Меню велело загрузить карту заново (новая игра, главное меню): следующий кадр — заставка и карта.
    restart: Option<Restart>,
    /// Меню или быстрая загрузка велели загрузить сейв: следующий кадр — заставка и игра из сейва.
    load_save: Option<std::path::PathBuf>,
    /// №266: шаги мира этого кадра, отложенные до отрисовки — они идут в главном потоке, пока кадр рисуется в другом.
    sim_job: Option<SimJob>,
    /// Доля шага для рисования тел (`Physics::render_alpha`) от отложенных шагов: ставится перед синхронизацией
    /// следующего кадра, чтобы всё до неё (ввод, сеть) видело тела как прежде — без доли.
    sim_alpha: Option<f32>,
}

struct Restart {
    name: String,
    from_console: bool,
}

/// Что нужно шагам мира кадра (`run_sim`): педали, время кадра, держит ли мир модальное окно, открыто ли снаряжение.
#[derive(Clone, Copy)]
struct SimJob {
    input: physics::Input,
    dt: f32,
    waits: bool,
    inventory: bool,
    net_live: bool,
}

/// Шаги мира кадра и то, что сразу за ними (`App::update`): шаги по накопленному времени, тик скриптов под панелью
/// снаряжения, доля шага для рисования тел, катсцена после шага. Возвращает, был ли шаг, и время самих шагов, с.
fn run_sim(drive: &mut Drive, net: Option<&mut sim::Net>, pending: &mut f32, job: &SimJob, game: &Game, level: &Level) -> (bool, f64) {
    let t = Instant::now();
    let stepped = sim::advance(drive, net, pending, job.input, game, level) > 0;
    let world = t.elapsed().as_secs_f64();
    // Под панелью мир стоит, но скрипты получают события (`Update` с нулевым временем).
    if job.inventory && !job.waits && !drive.paused && !job.net_live {
        drive.paused_tick(game, level);
    }
    // Кадр рисует тела между последними двумя шагами: на доле накопленного времени. Катсцена после шага
    // наводит камеру уже на них.
    drive.physics.render_alpha = Some(*pending / physics::STEP);
    drive.cinematic_frame(if job.waits { 0.0 } else { job.dt }, true);
    (stepped, world)
}

/// №266: шаги мира одновременно с отрисовкой (`EXM_SERIAL=1` — по-старому, шаги до отрисовки: для сравнения A/B).
fn overlap_sim() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("EXM_SERIAL").is_none())
}

/// Отрисовать кадр в другом потоке, пока главный делает шаги мира `job` (Lua и всё, что не `Send`, — в главном).
/// Кадр рисует то, что синхронизация уже отдала рендеру, шаги меняют только мир — общего у них нет. Возвращает время
/// шагов, с, и долю шага для рисования тел следующего кадра.
/// Сетевая сессия (`net`) — в шагах, как в последовательном пути: она живёт в главном потоке (№288).
#[allow(clippy::too_many_arguments)]
fn render_with_sim(renderer: &mut Renderer, view: &wgpu::TextureView, camera: &Camera, drive: &mut Drive, net: Option<&mut sim::Net>, pending: &mut f32, job: &SimJob, game: &Game, level: &Level) -> (f64, Option<f32>) {
    renderer.stepped = *pending >= physics::STEP;
    let ((), out) = worker::run(
        || renderer.render(view, camera),
        || {
            let (_, world) = run_sim(drive, net, pending, job, game, level);
            (world, drive.physics.render_alpha.take())
        },
    );
    out
}

struct App {
    /// Сетевая сессия (`--host`/`--join`): машины других игроков — призраки боя (`drive/ghosts.rs`).
    net: Option<sim::Net>,
    /// Гость подключается из меню (снимок мира ещё идёт).
    join: Option<sim::Join>,
    /// Когда было последнее сетевое сохранение (`net_chores`).
    net_autosave: Instant,
    /// Окно снаряжения было открыто в прошлом кадре.
    inventory_was_open: bool,
    args: Args,
    game: Game,
    level: Level,
    /// Настройки до создания меню (дальше они живут в меню).
    settings: Option<settings::Settings>,
    /// Меню игры (главное, в игре, настройки); есть, когда есть окно.
    menu: Option<ui::menu::Menu>,
    /// Меню гибели уже показано.
    death_shown: bool,
    /// Нажатые кнопки мыши (левая, правая, средняя), пока мышь у камеры.
    buttons: [bool; 3],
    /// Настоящее время последнего кадра (для меню).
    frame_dt: f32,
    /// Окно до мира главного меню: ролики запуска (№314).
    boot: Option<Boot>,
    state: Option<State>,
    keys: HashSet<KeyCode>,
    /// Где курсор в окне, точки.
    cursor: (f32, f32),
    /// Когда интерфейс в последний раз отсчитал время подсказок.
    ui_tick: Instant,
    /// Отпустить мышь (открылась панель города) — после кадра.
    release: bool,
    /// Раскладка клавиш профиля игрока (`keybindings.lua`) и ход импульсов по ней (`GameImpulse`).
    bindings: input::Bindings,
    imp: input::Impulses,
    /// Сдвиг мыши, ждущий импульса `IM_GAME_MS_MOVE` (`OnGameMouse`).
    mouse_delta: (f32, f32),
    looking: bool,
    fire: bool,
    /// Катсцена шла на прошлом кадре: её начало отпускает импульсы (`CinematicInit`).
    was_cinematic: bool,
    /// Мышь захвачена окном: её движение вращает камеру без зажатой кнопки.
    captured: bool,
    /// Мышь была у модального окна на прошлом кадре (меню, снаряжение, разговор, сообщение, справка).
    ui_mouse: bool,
    speed: f32,
    last: Instant,
    pacing: frame_pacer::FramePacer,
    /// Замер для заголовка окна: кадры, время игры (физика, скрипты) и подготовки отрисовки
    /// на процессоре с прошлого обновления заголовка.
    meter: (u32, f64, f64, Instant),
    /// Худшая работа кадра (игра и отрисовка, без ожидания монитора) за интервал журнала, мс.
    worst_frame: f64,
    /// Разбивка «игры» кадра за интервал журнала: сеть, ход мира, синхронизация с
    /// рендером, звук, меню и консоль (с); раз в `DIAG_EVERY` — части шага и счётчики (`diag_line`).
    parts: [f64; 5],
    diag: (Instant, [f64; drive::PROF_PARTS], [f64; drive::SYNC_PARTS]),
    draw_diag: ([f64; render::RENDER_PARTS], u64),
    frame_trace: Option<frame_profile::Trace>,
    perf_log: perf::Log,
    /// Сумма ожидания поверхности, максимум ожидания и сумма времени показа за интервал журнала, в мс.
    surface_diag: [f64; 3],
    /// Звук и музыка (только в окне).
    audio: Option<audio::Audio>,
    /// Окно в фокусе (`PauseAllSounds`, когда нет).
    focused: bool,
    /// Запуск — время в `exm_perf.log`.
    started: Instant,
    post_watch: PostWatch,
    /// Идущий ролик (`m_playingVideo`): проигрыватель, поток звука, что делать по концу.
    video: Option<Playing>,
    /// Ролики запуска (`video00…video03` при `autoPlayVideo`): следующий номер (`videoNum`).
    intro_num: usize,
    /// Консоль (`~` с `-console`).
    console: console::Console,
    /// Клавиши и мышь из очереди окна выбрасываются до следующего кадра: только что грузилась карта.
    discard_input: bool,
    /// Клавиши и мышь, пришедшие за сетевое сохранение: разбираются после него (#118).
    held_input: Vec<WindowEvent>,
}

/// Окно до мира главного меню (№314): ролики запуска и заставка рисуются своим проходом интерфейса, рендера
/// карты ещё нет (`InitMedia` → ролики → `StartMainMenu`).
struct Boot {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    ui: render::ui::UiPass,
}

impl Boot {
    /// Показать спрайты прохода (без спрайтов — чёрный кадр).
    fn present_ui(&mut self) {
        // Ветка роликов `Resized` не разбирает: устаревшую поверхность (полный экран встал после создания) — заново.
        let size = self.window.inner_size();
        if size.width > 0 && size.height > 0 && (size.width, size.height) != (self.config.width, self.config.height) {
            (self.config.width, self.config.height) = (size.width, size.height);
            self.surface.configure(&self.device, &self.config);
        }
        let Ok(frame) = self.surface.get_current_texture() else { return };
        let view = frame.texture.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("boot"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
                ..Default::default()
            });
        }
        self.ui.draw(&self.device, &self.queue, &mut encoder, &view);
        self.queue.submit([encoder.finish()]);
        frame.present();
    }
}

/// Идущий ролик.
struct Playing {
    video: video::Video,
    feed: Option<(u64, std::sync::Arc<std::sync::Mutex<sound::Feed>>)>,
    /// Ролик запуска (`OnFinishIntroVideoPlaying`: следующий) или по просьбе (`OnFinishVideoPlaying`).
    intro: bool,
}

/// Полный экран на разрешении `w`×`h` (`/r_videomode` оригинала — смена режима экрана): свой режим монитора с
/// наибольшей частотой; разрешение монитора или режима нет — без рамки (переключение окон без смены режима).
fn fullscreen_mode(window: &Window, w: u32, h: u32) -> winit::window::Fullscreen {
    let Some(monitor) = window.current_monitor() else { return winit::window::Fullscreen::Borderless(None) };
    let native = monitor.size();
    let mode = monitor.video_modes().filter(|m| (m.size().width, m.size().height) == (w, h)).max_by_key(|m| (m.refresh_rate_millihertz(), m.bit_depth()));
    match mode {
        Some(m) if (native.width, native.height) != (w, h) => winit::window::Fullscreen::Exclusive(m),
        _ => winit::window::Fullscreen::Borderless(Some(monitor)),
    }
}

impl App {
    /// `InitMedia`: окно, устройство, меню и звук. Мир меню — потом: ролики запуска (`OnFinishIntroVideoPlaying`),
    /// по их концу `boot_world` (`StartMainMenu`).
    fn init(&mut self, event_loop: &ActiveEventLoop) -> Result<Boot> {
        // Окно — по настройкам (`r_width`, `r_height`, `r_fullScreen`; полный экран — без рамки на
        // своём мониторе), а `--size` задаёт окно явно.
        let settings = self.settings.take().unwrap_or_else(|| settings::Settings::load(&self.game));
        let (width, height) = if self.args.size_set { self.args.size } else { (settings.width, settings.height) };
        let mut attrs = Window::default_attributes().with_title(format!("exm — {}", self.level.name)).with_inner_size(winit::dpi::PhysicalSize::new(width, height));
        let window = Arc::new(event_loop.create_window(attrs)?);
        if settings.fullscreen && !self.args.size_set {
            window.set_fullscreen(Some(fullscreen_mode(&window, width, height)));
        }
        // Курсор — интерфейса (`default.cursor`), системный спрятан.
        window.set_cursor_visible(false);
        // Шрифты Windows — растром под экран (#96), до сборки меню и интерфейса езды.
        ui::text::set_screen_height(height);
        let mut menu = ui::menu::Menu::new(&self.game, settings, input::Bindings::load(&self.game));
        let mut modes: Vec<(u32, u32)> = window.current_monitor().map(|m| m.video_modes().map(|v| (v.size().width, v.size().height)).collect()).unwrap_or_default();
        modes.sort();
        modes.dedup();
        menu.modes = modes;
        // Частота монитора — предел ползунков ограничителя кадров (issue #26).
        if let Some(mhz) = window.current_monitor().and_then(|m| m.refresh_rate_millihertz()) {
            menu.set_refresh_rate((mhz + 500) / 1000);
        }
        if self.args.menu {
            menu.open_main(&self.game);
        } else {
            menu.start_game();
        }
        self.audio = Some(audio::Audio::new(&self.game, &menu.settings));
        self.menu = Some(menu);
        let instance = graphics_instance();
        let surface = instance.create_surface(window.clone())?;
        let (adapter, device, queue) = pollster::block_on(render::create_device(&instance, Some(&surface)))?;
        let info = adapter.get_info();
        if let Some(out) = self.frame_trace.as_mut() {
            out.meta("адаптер", &format!("{info:?}"));
            out.gpu_features(device.features());
        }
        self.perf_log.write(format!("{RELEASE}, видеоадаптер {} ({:?}), драйвер {} {}", info.name, info.backend, info.driver, info.driver_info));
        let caps = surface.get_capabilities(&adapter);
        // Цвет считается в гамма-пространстве, поэтому нужна поверхность без sRGB-преобразования.
        let format = caps.formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(caps.formats[0]);
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: self.menu.as_ref().map_or(wgpu::PresentMode::AutoVsync, |m| m.settings.graphics.present_mode()),
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);
        // Окно сразу чёрное: до первого показанного кадра Windows рисует его белым (№314).
        let ui = render::ui::UiPass::new(&device, &queue, format);
        let mut boot = Boot { window, surface, config, device, queue, ui };
        boot.present_ui();
        Ok(boot)
    }

    /// `StartMainMenu` (по концу роликов запуска): мир карты под её заставкой, как `splash_load` при выходе в меню.
    /// До №314 мир строился в `init` до первого кадра окна, и всё время загрузки на экране был белый прямоугольник.
    #[inline(never)] // Сборка State занимает большой кадр стека, держим его отдельно от обработчиков окна и роликов.
    fn boot_world(&mut self) {
        let Some(boot) = self.boot.take() else { return };
        match self.build_state(boot) {
            Ok(state) => {
                state.window.request_redraw();
                self.last = Instant::now();
                self.state = Some(state);
            }
            Err(e) => {
                // Цикла окна здесь нет (зовётся из конца ролика): выход сразу, как ошибка `init`.
                eprintln!("запуск окна: {e:#}");
                std::process::exit(1);
            }
        }
    }

    fn build_state(&mut self, boot: Boot) -> Result<State> {
        let Boot { window, surface, mut config, device, queue, ui: _ } = boot;
        // За ролики окно могло сменить размер (полный экран встаёт не сразу).
        let size = window.inner_size();
        if (size.width.max(1), size.height.max(1)) != (config.width, config.height) {
            (config.width, config.height) = (size.width.max(1), size.height.max(1));
            surface.configure(&device, &config);
        }
        render::loader::set_async(false);
        let main_menu = self.level.name.eq_ignore_ascii_case(&main_menu_level(&self.game));
        let mut screen = ui::splash::Splash::new(&self.game, &self.level.name, LOAD_STAGES, main_menu).map(|s| ui::splash::Screen::new(s, &device, &queue, config.format));
        if let Some(s) = screen.as_mut() {
            s.present(&surface);
        }
        let graphics = self.menu.as_ref().map_or_else(graphics::Graphics::default, |m| m.settings.graphics);
        let (game, level, args, net) = (&self.game, &self.level, &self.args, &self.net);
        let built = loading::scope(
            &mut |p, s| {
                if let Some(screen) = screen.as_mut() {
                    screen.put(&surface, p, s);
                }
            },
            || -> Result<_> {
                let mut renderer = Renderer::new(device, queue, config.format, (config.width, config.height), game, level, args.fog, graphics)?;
                print_info(level, Some(&renderer));
                stage_world();
                let mut drive = Drive::new(game, level, &mut renderer, args.car, &args.outfit);
                let mut camera = start_camera(args, level);
                stage_init();
                if let Some(drive) = &mut drive {
                    if args.load.is_none() && net.as_ref().is_some_and(|n| n.session.is_host()) {
                        drive.net_players = Some(netsave::PlayerStates::default());
                    }
                    drive.skip_intro = args.skip_intro.then_some(args.car);
                    drive.start_scripts(game, level);
                    drive.run_lua(&args.lua);
                    let (pos, target) = drive.chase(0.0, level);
                    camera.pos = pos;
                    camera.look_at(target);
                    (camera.up, camera.zoom, camera.fov) = (drive.camera_up, drive.camera_zoom, drive.camera_fov(renderer.aspect()));
                }
                if drive.is_none() {
                    show_standing(game, level, &mut renderer, false);
                }
                let hud = drive.as_ref().map(|_| ui::hud::Hud::new(game, &level.name));
                preload_interface(game, &mut renderer, self.menu.as_ref(), hud.as_ref().zip(drive.as_ref()));
                loading::put(100, "InitWorld");
                Ok((renderer, drive, camera, hud))
            },
        );
        let (renderer, drive, camera, hud) = built?;
        let free = drive.is_none() || self.args.cam.is_some();
        Ok(State { window, surface, config, renderer, camera, drive, hud, free, pending: 0.0, anim_ms: 0.0, loading: None, restart: None, load_save: None, sim_job: None, sim_alpha: None })
    }

    /// Окно: мира ещё нет — окно запуска.
    fn window(&self) -> Option<&Window> {
        self.state.as_ref().map(|s| &*s.window).or(self.boot.as_ref().map(|b| &*b.window))
    }

    /// Режим игры для раскладки (`GetCurGameMode`, номер в `input::MODES`): главное меню, катсцена, игра.
    fn game_mode(&self) -> usize {
        if self.menu.as_ref().is_some_and(|m| !m.in_game) {
            return 2;
        }
        usize::from(self.state.as_ref().and_then(|s| s.drive.as_ref()).is_some_and(|d| d.in_cinematic()))
    }

    /// Модальное окно на экране (`GUI_IsModalEqualWndRunning`): меню, окно сообщения, панель снаряжения и города.
    fn modal_running(&self) -> bool {
        self.menu.as_ref().is_some_and(|m| m.open() || !m.in_game) || self.inventory_open() || self.state.as_ref().and_then(|s| s.drive.as_ref()).is_some_and(|d| d.modal())
    }

    /// Всё нажатое отпускается молча и забывается (`ResetAllImpulses(true)`): модальное окно, потеря фокуса.
    fn release_input(&mut self) {
        self.held_input.clear();
        self.imp.reset_all(true);
        self.keys.clear();
        self.fire = false;
        self.buttons = [false; 3];
        if let Some(drive) = self.state.as_mut().and_then(|s| s.drive.as_mut()) {
            drive.clear_camera_turn();
        }
    }

    /// Карта загружена (`CleanLevel`: `DiscardAllEvents`, `ResetAllImpulses(true)`): нажатое забывается, а ввод,
    /// накопленный в очереди окна за загрузку, выбрасывается до следующего кадра. Оригинал читает клавиатуру
    /// DirectInput, и нажатия за загрузку до игры не доходят; без этого `Esc` за заставкой новой игры открывал меню
    /// раньше, чем первый шаг скриптов (`trFirstRolik`) начнёт катсцену, и катсцена ждала под меню.
    fn forget_input_after_load(&mut self) {
        self.release_input();
        self.imp.events.clear();
        self.discard_input = true;
    }

    /// Смены импульсов по порядку (`GameImpulse::SetImpulseState` → `HandleImpulse`).
    fn dispatch_impulses(&mut self) {
        for ev in self.imp.take_events() {
            let menu_open = self.menu.as_ref().is_some_and(|m| m.open() || !m.in_game);
            let Some(state) = self.state.as_mut() else { continue };
            let (Some(drive), Some(hud)) = (state.drive.as_mut(), state.hud.as_mut()) else { continue };
            if state.free {
                continue;
            }
            let was_open = hud.inventory_open() || hud.help_open();
            let ask = handle_impulse(ev, &mut self.imp, &self.game, &self.level, drive, hud, menu_open);
            let moved = ev.name() == "IM_GAME_MS_MOVE" && ev.state && (self.imp.peek("IM_GAME_DRAG_CAMERA") || !menu_open && !hud.inventory_open() && !drive.modal());
            // `OnGameMouse`: сдвиг мыши вращает камеру — по движению мыши, когда нет модального окна, или с зажатым
            // `IM_GAME_DRAG_CAMERA`.
            if moved {
                let (dx, dy) = std::mem::take(&mut self.mouse_delta);
                drive.turn_camera(dx, dy);
            }
            // Открылась панель или справка (модальное окно, `HelpManager::ShowHelp` → `ShowWindow(…, modal)`): нажатое
            // сбрасывается, мышь — окну (`GUI_BeginModalDlg`).
            let opened = !was_open && (hud.inventory_open() || hud.help_open());
            match ask {
                // Сохраняет и загружает в сетевой игре только хост.
                ImpulseAsk::QuickSave | ImpulseAsk::QuickLoad if self.net.as_ref().is_some_and(|n| !n.session.is_host()) => {}
                ImpulseAsk::QuickSave | ImpulseAsk::QuickLoad => {
                    let profile = self.menu.as_ref().and_then(|m| m.profile.clone());
                    let net = self.net.is_some();
                    if matches!(ask, ImpulseAsk::QuickSave) {
                        slot_save(&self.game, &self.game.root, profile.as_deref(), net, drive, &mut state.renderer, &state.camera, None);
                    } else if let Some(si) = profile.as_deref().and_then(|p| save::last(&save::list(&self.game, &self.game.root, p, net), "quick_")) {
                        state.load_save = Some(si.dir);
                    }
                }
                ImpulseAsk::GameMenu => {
                    // `IM_MODE_GAME_MENU` → `OnChangeMode(0)` → `UM_SHOWGAMEMENU`: игра стоит, мышь — меню.
                    if let Some(menu) = self.menu.as_mut() {
                        prepare_menu_save(&self.game, menu, drive, &mut state.renderer, &state.camera);
                        menu.open_game_menu(&self.game, "main");
                    }
                }
                ImpulseAsk::None => {}
            }
            if opened || matches!(ask, ImpulseAsk::GameMenu) {
                self.release_input();
                self.capture(false);
            }
        }
    }

    /// Окно снаряжения, окно сообщения или справка открыты (мышь — им).
    fn inventory_open(&self) -> bool {
        self.state.as_ref().and_then(|s| s.hud.as_ref()).is_some_and(|h| h.inventory_open() || h.msgbox_open() || h.help_open())
    }

    /// Идёт разговор с человеком.
    fn talking(&self) -> bool {
        self.state.as_ref().and_then(|s| s.hud.as_ref()).is_some_and(|h| h.talking())
    }

    /// Мышь — окну снаряжения, если оно открыто.
    fn inventory_mouse(&mut self, action: &str, steps: f32) -> bool {
        if !self.inventory_open() {
            return false;
        }
        let (x, y) = self.cursor;
        let Some(state) = &mut self.state else { return false };
        let (w, h) = (state.config.width.max(1) as f32, state.config.height.max(1) as f32);
        if let (Some(hud), Some(drive)) = (state.hud.as_mut(), state.drive.as_ref()) {
            hud.inventory_mouse(drive, &self.game, x * crate::ui::layout::space().0 / w, y * crate::ui::layout::space().1 / h, action, steps);
        }
        true
    }

    /// Открыто ли меню (главное меню — всегда).
    fn menu_open(&self) -> bool {
        self.menu.as_ref().is_some_and(|m| m.open() || !m.in_game)
    }

    /// Мышь — меню, если оно открыто (координаты интерфейса 1920×1080).
    fn menu_mouse(&mut self, action: &str, steps: f32) -> bool {
        if !self.menu_open() {
            return false;
        }
        let (x, y) = self.cursor;
        let Some(state) = &self.state else { return false };
        let (w, h) = (state.config.width.max(1) as f32, state.config.height.max(1) as f32);
        if let Some(menu) = self.menu.as_mut() {
            menu.mouse(&self.game, x * crate::ui::layout::space().0 / w, y * crate::ui::layout::space().1 / h, action, steps);
        }
        true
    }

    /// Кадр меню: просьбы к игре (`UM_…`) и меню гибели.
    /// Консоль за кадр: просьбы скриптов, введённые строки и то, что они просят у игры (выход, карта, переезд, сейвы).
    fn console_frame(&mut self, event_loop: &ActiveEventLoop) {
        console_script_io(&mut self.console, self.state.as_ref().and_then(|s| s.drive.as_ref()));
        let mut acts = Vec::new();
        loop {
            let lines = self.console.take_lines();
            if lines.is_empty() {
                break;
            }
            for l in lines {
                let drive = self.state.as_mut().and_then(|s| s.drive.as_mut());
                if let Some(act) = console_run(&mut self.console, &l, Some(&mut self.game), drive) {
                    acts.push(act);
                }
                console_script_io(&mut self.console, self.state.as_ref().and_then(|s| s.drive.as_ref()));
            }
        }
        for act in acts {
            println!("консоль: {act:?}");
            match act {
                ConsoleAct::Quit => event_loop.exit(),
                ConsoleAct::Post(cmd) => {
                    let now = self.started.elapsed().as_millis() as u32;
                    if let Some(st) = self.state.as_mut() {
                        post_console(&mut self.console, &mut st.renderer, now, cmd);
                    }
                }
                // `LoadMapFromConsole`: карта заново, скрипты заново.
                ConsoleAct::Map(name) => {
                    if let Some(s) = self.state.as_mut().filter(|_| console_map_exists(&self.game, &mut self.console, &name)) {
                        s.restart = Some(Restart { name, from_console: true });
                    }
                }
                // `LoadMap(…, isContinuousMap)`: переезд с машиной и делами, без локации — на старт карты.
                ConsoleAct::NextMap(name) => {
                    if !self.game.root.join("data/maps").join(&name).is_dir() {
                        self.console.print(&format!("{}\n", strings::trf("console.no_map", &[("name", &name)])));
                        continue;
                    }
                    match self.state.as_ref().and_then(|s| s.drive.as_ref()).and_then(|d| d.script.as_ref()) {
                        Some(script) => script.shared.borrow_mut().passage = Some(script::Passage { map: name, location: String::new(), angle: -1, immediate: true, fading: 0.0, initiator: None }),
                        None => self.console.print(&format!("{}\n", strings::tr("console.no_scripts"))),
                    }
                }
                // `LoadSavedGame`: папка сейва — путь или имя папки в сейвах профиля.
                ConsoleAct::Load(name) => {
                    let profile = self.menu.as_ref().and_then(|m| m.profile.clone()).unwrap_or_else(|| "default".into());
                    let dir = if std::path::Path::new(&name).is_dir() { PathBuf::from(&name) } else { save::own_dir(&self.game.root, &profile, self.net.is_some()).join(&name) };
                    if !dir.is_dir() {
                        self.console.print(&format!("{}\n", strings::trf("console.no_save", &[("path", &dir.display())])));
                        continue;
                    }
                    if let Some(m) = self.menu.as_mut() {
                        m.start_game();
                    }
                    if let Some(s) = self.state.as_mut() {
                        s.load_save = Some(dir);
                    }
                }
                // `SaveGame(name, true)`.
                ConsoleAct::Save(name) => {
                    let profile = self.menu.as_ref().and_then(|m| m.profile.clone());
                    let net = self.net.is_some();
                    if let Some(st) = self.state.as_mut() {
                        if let Some(d) = st.drive.as_ref() {
                            match save_now(&self.game, &self.game.root, profile.as_deref(), net, d, &mut st.renderer, &st.camera, &name, &name) {
                                Ok(dir) => self.console.print(&format!("{}\n", strings::trf("console.saved", &[("path", &dir.display())]))),
                                Err(e) => self.console.print(&format!("Сейв не записан: {e:#}\n")),
                            }
                        }
                    }
                }
            }
        }
    }

    fn menu_frame(&mut self, event_loop: &ActiveEventLoop) {
        let Some(menu) = self.menu.as_mut() else { return };
        menu.frame(&self.game, self.frame_dt);
        // Гость подключается: ход — в окне меню, готовый мир хоста — загрузкой его снимка в следующем кадре.
        if let Some(j) = self.join.as_mut() {
            match j.tick() {
                sim::JoinStep::Wait(t) => menu.coop_progress(&self.game, &t),
                sim::JoinStep::Failed(e) => {
                    println!("кооператив: {e}");
                    self.join = None;
                    menu.coop_failed(&self.game, &e);
                }
                sim::JoinStep::Done(blob) => {
                    let mut j = self.join.take().unwrap();
                    match guest_world(&self.game, &mut j.net, &blob, j.fresh, j.restore, j.initial) {
                        Ok(dir) => {
                            menu.start_game();
                            self.net = Some(j.net);
                            self.net_autosave = Instant::now() - NET_AUTOSAVE;
                            if let Some(s) = self.state.as_mut() {
                                s.load_save = Some(dir);
                            }
                        }
                        Err(e) => menu.coop_failed(&self.game, &e),
                    }
                }
            }
        }
        let Some(menu) = self.menu.as_mut() else { return };
        let roster = self.net.as_mut().map(|n| n.roster()).unwrap_or_default();
        menu.net_guest = self.net.as_ref().is_some_and(|n| !n.session.is_host());
        menu.net_host = self.net.as_ref().is_some_and(|n| n.session.is_host());
        menu.set_net_players(&self.game, roster);
        // Гость: хост сменил мир — своё в сетевое сохранение, мир хоста — заново (`Join::reload`).
        if self.net.as_mut().is_some_and(|n| n.take_reset()) {
            if let (Some(n), Some(st)) = (self.net.as_ref(), self.state.as_mut()) {
                if let Some(d) = st.drive.as_ref() {
                    match net_save(&self.game, d, &mut st.renderer, &st.camera, n).and_then(|dir| netsave::write_lineage(&dir, n.session.previous_lineage())) {
                        Ok(()) => {}
                        Err(e) => eprintln!("сеть: не сохранено: {e:#}"),
                    }
                }
            }
            self.join = self.net.take().map(sim::Join::reload);
        }
        let acts = menu.take_acts();
        // Автосохранение по просьбе скрипта (`SavesManager:AutoSave`).
        let profile = menu.profile.clone();
        if let Some(st) = self.state.as_mut() {
            let auto = st.drive.as_ref().and_then(|d| d.script.as_ref()).and_then(|sc| sc.shared.borrow_mut().autosave.take());
            // У гостя сетевой игры автосохранения скриптов нет: сохраняет только хост.
            let auto = auto.filter(|_| self.net.as_ref().is_none_or(|n| n.session.is_host()));
            if let (Some(name), Some(d)) = (auto, st.drive.as_ref()) {
                slot_save(&self.game, &self.game.root, profile.as_deref(), self.net.is_some(), d, &mut st.renderer, &st.camera, Some(&name));
            }
        }
        let Some(menu) = self.menu.as_mut() else { return };
        // Меню гибели по просьбе скрипта (`ShowDeathMenu`): окна сообщений закрываются отменой.
        if let Some(st) = self.state.as_mut() {
            if st.drive.as_ref().is_some_and(|d| d.take_death_menu()) {
                if let Some(h) = st.hud.as_mut() {
                    h.cancel_modal();
                }
                if menu.in_game && !menu.open() {
                    menu.open_game_menu(&self.game, "DeathMenu");
                }
            }
        }
        // Гибель игрока — меню гибели, когда облёт остова кончился (`OnGameModeChanged`).
        let dead = self.state.as_ref().and_then(|s| s.drive.as_ref()).is_some_and(|d| d.death_menu_due());
        if dead && !self.death_shown && menu.in_game && !menu.open() {
            menu.open_game_menu(&self.game, "DeathMenu");
            self.death_shown = true;
        }
        for act in acts {
            println!("меню: {act:?}");
            match act {
                ui::menu::Act::NewGame | ui::menu::Act::StartFromBegin => {
                    // «Начать сначала» в меню гибели сессию не рвёт: игроки остаются вместе.
                    if act == ui::menu::Act::NewGame {
                        self.net_leave();
                    }
                    if let Some(m) = self.menu.as_mut() {
                        m.start_game();
                    }
                    if let Some(s) = self.state.as_mut() {
                        s.restart = Some(Restart { name: first_level(&self.game), from_console: false });
                    }
                }
                ui::menu::Act::Coop(c) => {
                    self.net_leave();
                    let opened = if c.host {
                        open_host(&self.game, &c).map(Some)
                    } else {
                        open_join(&c).map(|j| {
                            self.join = Some(j);
                            None
                        })
                    };
                    match opened {
                        Ok(Some((n, at))) => {
                            self.net = Some(n);
                            self.net_autosave = Instant::now();
                            if let Some(m) = self.menu.as_mut() {
                                m.start_game();
                            }
                            if let Some(s) = self.state.as_mut() {
                                match at {
                                    CoopStartAt::Map(name) => s.restart = Some(Restart { name, from_console: false }),
                                    CoopStartAt::Save(dir) => s.load_save = Some(dir),
                                }
                            }
                        }
                        Ok(None) => {}
                        Err(e) => {
                            println!("кооператив: {e}");
                            if let Some(m) = self.menu.as_mut() {
                                m.coop_failed(&self.game, &e);
                            }
                        }
                    }
                }
                ui::menu::Act::CoopCancel => self.join = None,
                ui::menu::Act::KickGuest(id) => {
                    if let Some(n) = self.net.as_mut() {
                        n.kick_guest(id);
                    }
                }
                ui::menu::Act::Respawn => {
                    if let Some(n) = self.net.take().filter(|n| !n.session.is_host()) {
                        // Прошлая машина — из своего сейва (№284): записать его, как он есть сейчас.
                        if let Some(st) = self.state.as_mut() {
                            if let Some(d) = st.drive.as_ref() {
                                if let Err(e) = net_save(&self.game, d, &mut st.renderer, &st.camera, &n) {
                                    eprintln!("сеть: не сохранено перед возрождением: {e:#}");
                                }
                            }
                        }
                        self.join = Some(sim::Join::respawn(n));
                    }
                }
                ui::menu::Act::QuitToMainMenu => {
                    self.net_leave();
                    if let Some(m) = self.menu.as_mut() {
                        m.open_main(&self.game);
                    }
                    if let Some(s) = self.state.as_mut() {
                        s.restart = Some(Restart { name: main_menu_level(&self.game), from_console: false });
                    }
                }
                ui::menu::Act::Quit => event_loop.exit(),
                ui::menu::Act::Settings => {
                    if let Some(m) = self.menu.as_ref() {
                        self.game.difficulty.set(m.settings.difficulty);
                        self.game.set_gravity(m.settings.gravity);
                        if let Some(a) = self.audio.as_mut() {
                            a.apply_volumes(&self.game, &m.settings);
                        }
                    }
                }
                ui::menu::Act::Video => {
                    let (Some(m), Some(st)) = (self.menu.as_ref(), self.state.as_ref()) else { continue };
                    let s = &m.settings;
                    if s.fullscreen {
                        st.window.set_fullscreen(Some(fullscreen_mode(&st.window, s.width, s.height)));
                    } else {
                        st.window.set_fullscreen(None);
                        let _ = st.window.request_inner_size(winit::dpi::PhysicalSize::new(s.width, s.height));
                    }
                }
                ui::menu::Act::Bindings => {
                    self.bindings = input::Bindings::load(&self.game);
                    self.imp.rebind(&self.bindings);
                    if let Some(sh) = self.state.as_ref().and_then(|st| st.drive.as_ref()).and_then(|d| d.script.as_ref()).map(|s| s.shared.clone()) {
                        let mut sh = sh.borrow_mut();
                        sh.bindings = self.bindings.clone();
                        sh.bindings_changed = false;
                        sh.binding_resets.clear();
                    }
                }
                // `MainMenuUI` (кнопка 600104): ролик `intro` из `config.cfg`.
                ui::menu::Act::Intro => {
                    let file = self.game.config_str("intro").unwrap_or("").to_string();
                    self.start_video(&file, false);
                }
                ui::menu::Act::Save { folder, name } => {
                    let profile = self.menu.as_ref().and_then(|m| m.profile.clone());
                    let net = self.net.is_some();
                    if let Some(st) = self.state.as_mut() {
                        if let Some(d) = st.drive.as_ref() {
                            if let Err(e) = save_now(&self.game, &self.game.root, profile.as_deref(), net, d, &mut st.renderer, &st.camera, &folder, &name) {
                                eprintln!("сейв не записан: {e:#}");
                            }
                        }
                    }
                }
                ui::menu::Act::Load(dir) => {
                    if let Some(m) = self.menu.as_mut() {
                        m.start_game();
                    }
                    if let Some(s) = self.state.as_mut() {
                        s.load_save = Some(dir);
                    }
                }
                // Игра дальше — мышь снова у камеры, как после модального окна.
                ui::menu::Act::Resume => {
                    self.keys.clear();
                    self.capture(true);
                }
            }
        }
        // Меню забирает мышь у камеры.
        if self.menu_open() {
            self.capture(false);
        }
    }

    /// Забрать мышь под камеру или вернуть её системе.
    /// Звук за кадр: просьбы интерфейса и меню, музыка карты (новая карта, бой игрока, город, скрипты, титры), шум
    /// зданий, пауза, слушатель — камера.
    fn audio_frame(&mut self, dt: f32) {
        let mut video_request = None;
        self.audio_frame_inner(dt, &mut video_request);
        // Lua `PlayVideo(файл)` (`OnFinishVideoPlaying` по концу).
        if let Some(file) = video_request {
            self.start_video(&file, false);
        }
    }

    fn audio_frame_inner(&mut self, dt: f32, video_request: &mut Option<String>) {
        let net_live = self.net.is_some();
        let Some(audio) = self.audio.as_mut() else { return };
        let mut paused = false;
        if let Some(menu) = self.menu.as_mut() {
            audio.ui(&self.game, audio::FROM_MENU, std::mem::take(&mut menu.ui.sounds));
            audio.credits(&self.game, std::mem::take(&mut menu.credits_music));
            paused |= menu.pauses();
        }
        let Some(state) = self.state.as_mut() else { return };
        if let (Some(hud), Some(drive)) = (state.hud.as_mut(), state.drive.as_mut()) {
            if std::mem::take(&mut hud.fresh) {
                let blocks = drive.script.as_ref().and_then(|s| {
                    let sh = s.shared.borrow();
                    sh.levels.info(&sh.world.level_name).map(|i| i.music_blocks.clone())
                });
                audio.level_started(blocks.unwrap_or_default(), self.level.name.eq_ignore_ascii_case(&main_menu_level(&self.game)));
            }
            audio.ui(&self.game, audio::FROM_HUD, std::mem::take(&mut hud.ui.sounds));
            audio.ambient(hud.take_ambient());
            // Панель — модальное окно с паузой и в городе (`GUI_BeginModalDlg(forcePause)` → `CMiracle3d::Pause` →
            // `PauseGroup(2)`): звуки мира молчат, шум зданий и музыка города — в других группах. Раньше в городе были
            // слышны выстрелы и эффекты окружения.
            // Сеть: под снаряжением в пути мир идёт, и звуки мира с ним (issue #21, решение пользователя 27.10.2026);
            // панель города глушит их, как в одиночной.
            let held = hud.inventory_open() && !(net_live && drive.in_town.is_none());
            paused |= held || hud.help_open() || drive.modal();
            audio.fight(std::mem::take(&mut drive.fight_events));
            let requests = drive.script.as_ref().map(|s| std::mem::take(&mut s.shared.borrow_mut().music)).unwrap_or_default();
            audio.script_music(requests);
            if drive.script.as_ref().is_some_and(|s| std::mem::take(&mut s.shared.borrow_mut().dump_sound)) { audio.sound.dump_info(); }

            let music = drive.in_town.and_then(|t| self.game.prototype_attr(&drive.towns[t].prototype, "MusicName")).map(|m| m.trim().to_string());
            audio.town(drive.in_town, music);
            // Звуки мира: эффекты точек моделей (выстрелы), разовые эффекты боя (попадания, взрывы, удары), моторы.
            drive.collect_effects = true;
            state.renderer.collect_effects = true;
            audio.effect_events(std::mem::take(&mut state.renderer.effect_events));
            if let Some(script) = &drive.script {
                for n in script.shared.borrow_mut().graph.nodes.values_mut() {
                    n.sound_live = Some(n.sound_keys.iter().any(|&k| audio.node_is_playing(k)));
                }
            }
            audio.once(drive.take_effects().into_iter().map(|(n, m)| (n, m.w_axis.truncate())));
            audio.script_effects(std::mem::take(&mut drive.script_effects));
            audio.engines(drive.engine_sounds());
            // Щелчки передач — опцией (№135, у оригинала молчат); забираются всегда.
            let gears = drive.gear_sounds();
            if let Some(s) = self.menu.as_ref().map(|m| &m.settings).filter(|s| s.gear_sound) {
                audio.gear_shifts(gears, s.gear_sound_volume);
            }
            let in_menu = self.menu.as_ref().is_some_and(|m| !m.in_game || m.pauses());
            if state.free || in_menu {
                drive.horn_held = false;
            }
            audio.horn(drive.horn_sound(&self.game));
            audio.ghost_horns(drive.ghost_horns(&self.game));
            if std::mem::take(&mut drive.recharge_sound) {
                audio.recharge();
            }
            // Голос сообщений катсцены: панель ждёт его конца.
            if let Some(s) = drive.script.as_ref() {
                let mut sh = s.shared.borrow_mut();
                let p = &mut sh.cine.panel;
                p.collect_voice = true;
                let playing = audio.voice(&self.game, std::mem::take(&mut p.voice_events));
                if p.showing.is_some() {
                    p.voice_playing = playing;
                }
                *video_request = sh.video.take();
                // Радио: реплика звучит в обычном режиме игры (не катсцена, не город), текст — в сообщения.
                let normal = sh.cine.mode == crate::cinematic::Mode::Game && drive.in_town.is_none();
                let coeff = self.menu.as_ref().map_or(1.0, |m| m.settings.replies);
                if let Some(text) = audio.radio(std::mem::take(&mut drive.radio), dt, normal, coeff) {
                    sh.messages.push(crate::script::Message { important: false, by_id: false, text, params: Vec::new() });
                }
            }
        }
        let cam = &state.camera;
        let hidden = state.drive.as_ref().and_then(|d| d.script.as_ref()).map(|s| s.shared.borrow().graph.hidden_sounds.clone()).unwrap_or_default();
        audio.world_sounds(&self.level.sounds, cam.pos, &hidden);
        audio.frame(dt, (cam.pos, cam.forward(), cam.up), paused, !self.focused);
    }

    /// `StartPlayingVideo`: возвращает, удалось ли начать воспроизведение.
    fn start_video(&mut self, file: &str, intro: bool) -> bool {
        let file = file.trim();
        let opened = (!file.is_empty()).then(|| video::Video::open(&self.game.resolve(file)));
        match opened {
            Some(Ok(v)) => {
                let feed = match (v.audio, self.audio.as_mut()) {
                    (Some((rate, ch)), Some(a)) => a.sound.play_feed(rate, ch),
                    _ => None,
                };
                if let Some(a) = self.audio.as_mut() {
                    a.video = true;
                    a.sound.pause_all(true);
                }
                self.keys.clear();
                self.video = Some(Playing { video: v, feed, intro });
                return true;
            }
            Some(Err(e)) => eprintln!("ролик {file}: {e:#}"),
            None => {}
        }
        self.video_finished();
        false
    }

    /// Ролик кончился: ролики запуска — следующий (`OnFinishIntroVideoPlaying`), прочие — `OnFinishVideoPlaying`
    /// (звук снова идёт).
    fn video_finished(&mut self) {
        if let Some(a) = self.audio.as_mut() {
            a.video = false;
            a.sound.pause_all(!self.focused);
        }
    }

    /// `OnFinishIntroVideoPlaying`: при `autoPlayVideo` — `video00…video03` по очереди, потом главное меню.
    fn next_intro_video(&mut self) {
        let auto = self.game.config_str("autoPlayVideo").is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1"));
        // Пустые и недоступные ролики пропускаются без повторного входа в обработчик до загрузки мира.
        while auto && self.intro_num < 4 {
            let file = self.game.config_str(&format!("video{:02}", self.intro_num)).unwrap_or("").to_string();
            self.intro_num += 1;
            if self.start_video(&file, true) {
                return;
            }
        }
        // `StartMainMenu`.
        self.boot_world();
    }

    /// Кадр ролика (`Application::OneFrame` → `mVideoPlayer::Update`): игра стоит, кадр — во весь экран.
    fn video_frame(&mut self, dt: f32) -> bool {
        let Some(p) = self.video.as_mut() else { return false };
        let going = p.video.advance(dt);
        if let Some((_, feed)) = &p.feed {
            let mut f = feed.lock().unwrap();
            f.data.extend(p.video.samples.drain(..));
            f.ended = p.video.audio_done();
        } else {
            p.video.samples.clear();
        }
        let frame = p.video.frame.take().map(|f| (p.video.width, p.video.height, f));
        if let Some(state) = self.state.as_mut() {
            if let Some((w, h, f)) = frame {
                state.renderer.video_frame(w, h, &f);
            }
            state.renderer.video_sprites();
            if let Ok(out) = state.surface.get_current_texture() {
                let view = out.texture.create_view(&Default::default());
                state.renderer.render(&view, &state.camera);
                out.present();
            }
        } else if let Some(boot) = self.boot.as_mut() {
            // Ролики запуска: мира и рендера карты ещё нет.
            if let Some((w, h, f)) = frame {
                boot.ui.video_frame(&boot.device, &boot.queue, w, h, &f);
            }
            boot.ui.video_sprites();
            boot.present_ui();
        }
        if !going {
            self.stop_video();
        }
        true
    }

    /// Ролик прерван (`Esc`, при отпускании) или доиграл.
    fn stop_video(&mut self) {
        let Some(p) = self.video.take() else { return };
        if let (Some((ch, _)), Some(a)) = (p.feed, self.audio.as_mut()) {
            a.sound.stop(ch);
        }
        self.video_finished();
        if p.intro {
            self.next_intro_video();
        }
    }

    fn focus_changed(&mut self, focused: bool) {
        self.focused = focused;
        if focused {
            return;
        }
        self.release_input();
        self.looking = false;
        self.capture(false);
        if let Some(w) = self.window() {
            // №174: winit на Windows делает Exclusive окном поверх остальных. Alt+Tab
            // передаёт фокус, но без сворачивания другое окно остаётся за игрой.
            // Режим сохраняем: при возврате Windows восстановит то же полное окно.
            if matches!(w.fullscreen(), Some(winit::window::Fullscreen::Exclusive(_))) {
                w.set_minimized(true);
            }
        }
    }

    fn capture(&mut self, on: bool) {
        let Some(state) = &mut self.state else { return };
        if on == self.captured {
            return;
        }
        if on {
            use winit::window::CursorGrabMode;
            let grabbed = state.window.set_cursor_grab(CursorGrabMode::Confined).or_else(|_| state.window.set_cursor_grab(CursorGrabMode::Locked));
            if grabbed.is_err() {
                return;
            }
        } else {
            let _ = state.window.set_cursor_grab(winit::window::CursorGrabMode::None);
            if let Some(drive) = &mut state.drive {
                drive.clear_camera_turn();
            }
        }
        // Курсор рисует интерфейс сам (`default.cursor`), системный не нужен ни в каком режиме.
        state.window.set_cursor_visible(false);
        self.captured = on;
    }

    fn update(&mut self, dt: f32) {
        let Some(state) = &mut self.state else { return };
        if let Some(drive) = &mut state.drive {
            // Справка профиля (`PP_AUTOHELP_ENABLED`, `PP_HELP_ID_*`): скриптам — из настроек, изменённое — в профиль.
            if let (Some(sc), Some(menu)) = (drive.script.as_ref(), self.menu.as_mut()) {
                let mut sh = sc.shared.borrow_mut();
                if !sh.help.inited {
                    (sh.help.autohelp, sh.help.shown, sh.help.inited) = (menu.settings.autohelp, menu.settings.help_shown.clone(), true);
                    sh.help.ware_full = menu.settings.ware_full;
                }
                if std::mem::take(&mut sh.help.dirty) {
                    (menu.settings.autohelp, menu.settings.help_shown) = (sh.help.autohelp, sh.help.shown.clone());
                    menu.settings.ware_full = sh.help.ware_full;
                    if let Some(p) = menu.profile.clone() {
                        if let Err(e) = menu.settings.save_profile(&self.game.root, &p) {
                            eprintln!("профиль {p}: {e}");
                        }
                    }
                }
            }
            // Окно сообщения триггера (`DoModal`): игра стоит, мышь — системе, нажатое сбрасывается.
            if let Some(hud) = state.hud.as_mut() {
                let had = hud.msgbox_open();
                hud.poll_ask(drive, &self.game);
                if !had && hud.msgbox_open() {
                    self.imp.reset_all(true);
                    self.keys.clear();
                    self.fire = false;
                    self.buttons = [false; 3];
                    self.release = true;
                }
            }
            // Физика идёт своим ровным шагом, сколько бы ни длился кадр. Педали и руль — по
            // импульсам раскладки, как `View32`: газ важнее тормоза, влево важнее вправо.
            let in_menu = self.menu.as_ref().is_some_and(|m| !m.in_game || m.pauses());
            // Опрос импульсов езды (`CMiracle3d`, каждый кадр): гудок, переворот, фары, «выбраться», пауза.
            let mode = usize::from(drive.in_cinematic());
            // Начало катсцены отпускает все импульсы, нажатые клавиши помнятся (`CinematicInit`:
            // `ResetAllImpulses(false)`): иначе отпускание клавиши в катсцене (в её раскладке газа нет) терялось, и после
            // неё машина ехала и стреляла сама.
            if mode == 1 && !self.was_cinematic {
                self.imp.reset_all(false);
                self.fire = false;
            }
            self.was_cinematic = mode == 1;
            if let Some(bindings) = take_script_bindings(drive, &mut self.imp) {
                self.imp.rebind(&bindings);
                self.bindings = bindings.clone();
                if let Some(menu) = self.menu.as_mut() { menu.bindings = bindings; }
            }
            poll_impulses(&mut self.imp, &self.game, drive, !state.free && !in_menu, mode);
            let imp = &mut self.imp;
            let input = if state.free || in_menu || drive.player_on_ext_path() {
                physics::Input::default()
            } else {
                let (acc, brk, left, right) = (imp.state("IM_CAR_ACC"), imp.state("IM_CAR_BREAK"), imp.state("IM_CAR_LEFT"), imp.state("IM_CAR_RIGHT"));
                physics::Input {
                    throttle: if acc { 1.0 } else if brk { -1.0 } else { 0.0 },
                    steer: if left { -1.0 } else if right { 1.0 } else { 0.0 },
                    handbrake: imp.state("IM_CAR_HAND_BREAK"),
                    auto_brake: false,
                }
            };
            // Не больше `MAX_STEPS_PER_FRAME` шагов за кадр: отставшее время отбрасывается, иначе
            // после долгого кадра (окно свернули) каждый кадр догоняет время многими шагами,
            // сам становится долгим, и игра застревает на низкой частоте кадров.
            // Время игры идёт в масштабе `SetGameSpeed` (`Timer::SetTimeScale`).
            let scaled = dt * drive.time_scale();
            state.pending = (state.pending + scaled).min(physics::STEP * MAX_STEPS_PER_FRAME);
            // Огонь — любой импульс огня по раскладке, клавишами или кнопками мыши (`KEY_LBUTTON` у
            // `IM_CAR_FIRE_0`); группа стреляет своим импульсом или `IM_CAR_FIRE_ALL` (`WeaponGroup::CanFire`).
            let all = self.imp.state("IM_CAR_FIRE_ALL");
            for (g, name) in crate::weapongroups::IMPULSES.iter().enumerate() {
                drive.input.fire_groups[g] = self.imp.state(name) || all;
            }
            let fire = drive.input.fire_groups.iter().any(|&f| f);
            drive.input.firing = fire && !state.free && !drive.in_cinematic() && !in_menu;
            // Свободную камеру ведут стрелки (`IM_FWD`, `IM_BK`, `IM_LEFT`, `IM_RIGHT`).
            let mut held = |name: &str| self.imp.state(name) as u8 as f32;
            drive.fly_move = Vec3::new(held("IM_RIGHT") - held("IM_LEFT"), 0.0, held("IM_FWD") - held("IM_BK"));
            // Окно снаряжения ставит игру на паузу, окно сообщения триггера — тоже, и катсцену с ней.
            // Меню игры держит всё, как окно сообщения триггера (`SetGameMenuMode`, модальное окно).
            // В сетевой игре меню, снаряжение, справка и пауза мир не держат (`MULTYPLAYER-TODO.md`, «Меню паузы»): иначе
            // у остальных замирают противники и машина этого игрока. Ввод под ними и так нулевой. Окно триггера (ход
            // сюжета) держит по-прежнему.
            let net_live = self.net.is_some();
            let waits = drive.modal() || (!net_live && self.menu.as_ref().is_some_and(|m| m.pauses()));
            // Справка — модальное окно: в одиночной игре мир стоит.
            let modal = waits || (!net_live && state.hud.as_ref().is_some_and(|h| h.inventory_open() || h.help_open()));
            // Пауза (`IM_PAUSE` → `CServer::SetPause`): мир не идёт, как под модальным окном.
            let game_paused = drive.paused && !net_live;
            if modal || game_paused {
                state.pending = 0.0;
            }
            // Первый кадр карты, на который не пришлось шага мира: скрипты — с нулевым временем до отрисовки.
            if drive.first_frame && !modal && !drive.paused {
                drive.first_frame = false;
                if state.pending < physics::STEP {
                    drive.paused_tick(&self.game, &self.level);
                }
            }
            // Катсцена — до хода мира и после него (`FrameMove`); в паузе вне города стоит, кроме
            // выходного затемнения: сообщение из `GE_END_CINEMATIC` не должно держать чёрный экран (issue #55).
            drive.cinematic_frame(if modal && (drive.in_town.is_none() || waits) && !drive.cinematic_exit_fade() { 0.0 } else { dt }, false);
            let t = Instant::now();
            if let Some(net) = &mut self.net {
                net.frame(drive, &self.level.name, &self.game);
                net_chores(&self.game, &self.level, drive, &mut state.renderer, &state.camera, net, &mut self.net_autosave);
                if net.save_pending.is_some() || net.save_hold.is_some() { state.pending = 0.0; }
            }
            self.parts[0] += t.elapsed().as_secs_f64();
            drive.talk_stop = state.hud.as_ref().is_some_and(|h| h.talking());
            drive.day_cycle = self.menu.as_ref().is_none_or(|m| m.settings.day_cycle);
            drive.day_smooth = self.menu.as_ref().is_some_and(|m| m.settings.day_smooth);
            drive.weather_change = self.menu.as_ref().is_some_and(|m| m.settings.weather_change);
            if let Some(m) = self.menu.as_ref() {
                drive.fov = m.settings.fov;
                drive.deform = deform_power(&m.settings);
                (drive.coop_teleport, drive.coop_triggers) = (m.settings.coop_teleport, m.settings.coop_triggers);
            }
            let job = SimJob { input, dt, waits, inventory: state.hud.as_ref().is_some_and(|h| h.inventory_open()), net_live };
            // №266: шаги мира — в главном потоке одновременно с отрисовкой кадра в другом (`render_with_sim`): кадр
            // стоит не суммой шагов и отрисовки, а большим из них. Кадр показывает шаги прошлого кадра (+1 кадр к
            // отклику). Катсцена — по-старому, шаги до отрисовки: у неё свой порядок «до шага, шаг, после шага» с камерой.
            // Сетевая игра с №288 — тоже одновременно: сессия шагов живёт в главном потоке, пакеты идут по шагам так же;
            // до того кадр в сети стоил суммой шагов и отрисовки.
            state.sim_job = None;
            if overlap_sim() && !drive.in_cinematic() {
                state.sim_job = Some(job);
                drive.physics.render_alpha = state.sim_alpha.take();
            } else {
                state.sim_alpha = None;
                let (stepped, world) = run_sim(drive, self.net.as_mut(), &mut state.pending, &job, &self.game, &self.level);
                state.renderer.stepped = stepped;
                self.parts[1] += world;
            }
            let t = Instant::now();
            drive.sync(&self.game, &mut self.level, &mut state.renderer);
            self.parts[2] += t.elapsed().as_secs_f64();
            // Анимации моделей (`SgAnimatedModelNode::Think`) и частицы: в паузе стоят, в городе тоже — панель города
            // модальная и держит таймер (`MotherPanel` → `Pause()`); идут только под катсценой города.
            let town_cine = drive.in_town.is_some() && drive.cinematic_mode() && !waits;
            if !game_paused && (!modal || town_cine) {
                state.anim_ms += dt * 1000.0;
            }
            let whole = state.anim_ms.floor();
            state.anim_ms -= whole;
            state.renderer.animate(whole as u32);
            // Экран темнеет перед другой картой (по настоящему времени); стемнел — переезд следующим кадром.
            if drive.passage_frame(dt) && !drive.modal() {
                if let Some(n) = self.net.as_mut() {
                    n.leave_map(drive);
                }
                state.loading = drive.take_carry(&self.game, &state.renderer);
            }
            // Въехал в город — панель города; панель велела выехать — выезд.
            if let Some(hud) = state.hud.as_mut() {
                if std::mem::take(&mut drive.town_entered) {
                    if let Some(t) = drive.in_town {
                        hud.show_town(drive, &self.game, t);
                        self.imp.reset_all(true);
                        self.keys.clear();
                        self.fire = false;
                        self.buttons = [false; 3];
                        self.release = true;
                    }
                }
                if let Some(quick) = hud.take_leave_town() {
                    drive.leave_town(&self.game, &self.level, quick);
                }
            }
            if !state.free {
                let (pos, target) = drive.chase(dt, &self.level);
                drive.physics.render_alpha = None;
                state.camera.pos = pos;
                state.camera.look_at(target);
                (state.camera.up, state.camera.zoom, state.camera.fov) = (drive.camera_up, drive.camera_zoom, drive.camera_fov(state.renderer.aspect()));
                return;
            }
            drive.physics.render_alpha = None;
        }
        let cam = &mut state.camera;
        let (forward, right) = (cam.forward(), cam.right());
        let mut dir = Vec3::ZERO;
        for (key, v) in [
            (KeyCode::KeyW, forward),
            (KeyCode::KeyS, -forward),
            (KeyCode::KeyD, right),
            (KeyCode::KeyA, -right),
            (KeyCode::KeyE, Vec3::Y),
            (KeyCode::KeyQ, -Vec3::Y),
        ] {
            if self.keys.contains(&key) {
                dir += v;
            }
        }
        let boost = if self.keys.contains(&KeyCode::ShiftLeft) { 5.0 } else { 1.0 };
        cam.pos += dir.normalize_or_zero() * self.speed * boost * dt;
    }
}

/// Хост собрал новый мир (загрузил сейв, начал сначала): гостям — `WorldReset`, они возьмут снимок заново. Своё начало
/// сетевой игры (гостей ещё нет) — то же, без последствий.
fn announce_world(net: &mut Option<sim::Net>, map: &str, restore: bool) {
    if let Some(n) = net.as_mut().filter(|n| n.session.is_host()) {
        n.load_ready = false;
        n.reset_world(map, restore);
        println!("сеть: мир сменился, карта {map}");
    }
}

/// «Начать сначала» создаёт новую кампанию даже в уже открытой сетевой сессии.
fn begin_network_campaign(net: &mut Option<sim::Net>) {
    if let Some(n) = net.as_mut().filter(|n| n.session.is_host()) {
        let (run, epoch) = n.session.lineage();
        n.campaign = Some(run ^ (u64::from(epoch).wrapping_add(1)).rotate_left(32));
    }
}

impl App {
    /// Уйти из сетевой игры: сохраниться (хост — мир, гость — своё) и `Bye`. Выход в главное меню, новая игра, закрытие.
    fn net_leave(&mut self) {
        self.join = None;
        if let (Some(net), Some(state)) = (self.net.as_ref(), self.state.as_mut()) {
            if let Some(drive) = state.drive.as_ref().filter(|_| self.menu.as_ref().is_none_or(|m| m.in_game)) {
                if let Err(e) = net_save(&self.game, drive, &mut state.renderer, &state.camera, net) {
                    eprintln!("сеть: не сохранено: {e:#}");
                }
            }
        }
        close_net(&mut self.net);
    }
}

impl ApplicationHandler for App {
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Цикл окна ждёт срока кадра и может принимать мышь и клавиши в это время.
        if let Some(state) = self.state.as_ref().filter(|_| self.video.is_none()) {
            if let Some(at) = self.pacing.wake_at(self.frame_cap()).filter(|&at| Instant::now() < at) {
                event_loop.set_control_flow(ControlFlow::WaitUntil(at));
                return;
            }
            state.window.request_redraw();
        }
        event_loop.set_control_flow(ControlFlow::Wait);
    }

    /// Окно закрывается — уйти из сессии сразу (`Bye`), а не тайм-аутом у других игроков.
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(out) = self.frame_trace.as_mut() {
            if let Some(state) = self.state.as_mut() {
                let _ = state.renderer.device.poll(wgpu::Maintain::Wait);
                if let Some(t) = state.renderer.gpu_timer.as_mut() {
                    t.collect(|sample| out.gpu(&sample));
                }
            }
            if let Err(e) = out.flush() {
                self.perf_log.write(format!("EXM_FRAME_TRACE: {e}"));
            }
        }
        self.net_leave();
        self.perf_log.finish();
        quit_now(self.state.as_ref().map(|s| &*s.window));
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_none() && self.boot.is_none() {
            match self.init(event_loop) {
                Ok(boot) => {
                    self.boot = Some(boot);
                    self.last = Instant::now();
                    // Ролики запуска (`OnFinishIntroVideoPlaying` после `Init`), по их концу — мир меню.
                    self.next_intro_video();
                }
                Err(e) => {
                    eprintln!("запуск окна: {e:#}");
                    event_loop.exit();
                }
            }
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: winit::event::DeviceId, event: DeviceEvent) {
        let DeviceEvent::MouseMotion { delta } = event else { return };
        let (mut dx, mut dy) = (delta.0 as f32, delta.1 as f32);
        // `OnFlyMouse`: поворот — 0,003 рад × `PP_MOUSE_SENSITIVITY`, оси переворачиваются флажками.
        if let Some(s) = self.menu.as_ref().map(|m| &m.settings) {
            dx *= s.mouse_sensitivity * if s.flip_x { -1.0 } else { 1.0 };
            dy *= s.mouse_sensitivity * if s.flip_y { -1.0 } else { 1.0 };
        }
        let Some(state) = &mut self.state else { return };
        if state.drive.is_none() || state.free {
            if self.looking || self.captured {
                state.camera.turn(dx * drive::MOUSE_SENSITIVITY, -dy * drive::MOUSE_SENSITIVITY);
            }
            return;
        }
        // Езда: движение мыши — `KEY_MOUSE_MOVE` (`IM_GAME_MS_MOVE` → `OnGameMouse`), пока мышь у камеры или зажат
        // `IM_GAME_DRAG_CAMERA`.
        if self.captured || self.imp.peek("IM_GAME_DRAG_CAMERA") {
            self.mouse_delta = (self.mouse_delta.0 + dx, self.mouse_delta.1 + dy);
            let mode = self.game_mode();
            self.imp.key(input::KEY_MOUSE_MOVE, true, mode, 0.0);
            self.dispatch_impulses();
            self.mouse_delta = (0.0, 0.0);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        // Окно снаряжения закрылось (клавишей, `Esc`, крестиком) — мышь снова у камеры, как после
        // модального окна в оригинале.
        let was_open = self.inventory_open();
        self.handle_window_event(event_loop, id, event);
        if was_open && !self.inventory_open() {
            self.release_input();
            self.capture(true);
        }
    }
}

impl App {
    fn frame_cap(&self) -> Option<u32> {
        self.menu.as_ref().and_then(|m| m.settings.graphics.frame_cap(self.focused))
    }

    /// Идёт сетевое сохранение (хост собирает сейвы гостей, мир стоит у всех).
    fn net_saving(&self) -> bool {
        self.net.as_ref().is_some_and(|n| n.save_pending.is_some() || n.save_hold.is_some())
            || self.state.as_ref().and_then(|s| s.drive.as_ref()).and_then(|d| d.script.as_ref()).is_some_and(|sc| !sc.shared.borrow().net_save_paths.is_empty())
    }

    fn handle_window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        // Пока идёт ролик, ввод — только ему: `Esc` при отпускании прерывает его (`EV_KEY_UP` → `M3dVideoPlayer->Stop`).
        if self.video.is_some() {
            match event {
                WindowEvent::CloseRequested => event_loop.exit(),
                WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Released && event.physical_key == PhysicalKey::Code(KeyCode::Escape) => self.stop_video(),
                WindowEvent::KeyboardInput { .. } | WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } => {}
                WindowEvent::RedrawRequested => {
                    let now = Instant::now();
                    let dt = (now - self.last).as_secs_f32().min(0.1);
                    self.last = now;
                    self.video_frame(dt);
                    if let Some(w) = self.window() {
                        w.request_redraw();
                    }
                }
                WindowEvent::Focused(f) => self.focus_changed(f),
                _ => {}
            }
            return;
        }
        // Нажатия, пришедшие за загрузку карты (`forget_input_after_load`), окну и игре не достаются; первый кадр
        // после загрузки снимает запрет — Windows отдаёт кадр, только когда очередь ввода разобрана.
        if self.discard_input {
            match &event {
                WindowEvent::KeyboardInput { .. } | WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } => return,
                WindowEvent::RedrawRequested => self.discard_input = false,
                _ => {}
            }
        }
        // Сетевое сохранение держит мир у всех: клавиши и мышь за это время откладываются и разбираются после
        // него по порядку (#118). Раньше они отпускали всё нажатое, и автоповтор зажатого газа у гостя на сейве хоста
        // отпускал газ, хотя клавиша держалась.
        let input = matches!(&event, WindowEvent::KeyboardInput { .. } | WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. });
        if input && self.net_saving() {
            if self.held_input.len() < HELD_INPUT_MAX && !matches!(&event, WindowEvent::KeyboardInput { event, .. } if event.repeat) {
                self.held_input.push(event);
            }
            return;
        }
        if !self.held_input.is_empty() && !self.net_saving() {
            for e in std::mem::take(&mut self.held_input) {
                self.handle_window_event(event_loop, id, e);
            }
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    let pressed = event.state == ElementState::Pressed;
                    // Клавиша консоли (`KEY_GRAVE`, `Application::HandleEvent`): открытую закрывает, закрытую открывает,
                    // если игра запущена с `-console`; игре она не идёт.
                    if code == KeyCode::Backquote {
                        if pressed && !event.repeat {
                            if self.console.is_open() {
                                self.console.set_open(false);
                            } else if self.console.allowed {
                                self.console.set_open(true);
                                self.release_input();
                            }
                        }
                        return;
                    }
                    // Открытая консоль забирает клавиатуру (`SetKeyboardFocus`).
                    if self.console.is_open() {
                        if pressed {
                            self.keys.insert(code);
                        } else {
                            self.keys.remove(&code);
                        }
                        if pressed {
                            let ctrl = self.keys.contains(&KeyCode::ControlLeft) || self.keys.contains(&KeyCode::ControlRight);
                            let shift = self.keys.contains(&KeyCode::ShiftLeft) || self.keys.contains(&KeyCode::ShiftRight);
                            let script = self.state.as_ref().and_then(|s| s.drive.as_ref()).and_then(|d| d.script.as_ref());
                            let mut complete = |p: &str| script.and_then(|s| s.complete_global(p));
                            match console_key(code, ctrl, shift) {
                                Some(k) => self.console.key(k, &mut complete),
                                None if !ctrl => {
                                    for ch in event.text.as_deref().unwrap_or("").chars() {
                                        self.console.key(console::Key::Char(ch), &mut complete);
                                    }
                                }
                                None => {}
                            }
                        }
                        return;
                    }
                    // Клавиша — сначала импульсам (`GameImpulse::HandleKeyboardMouseEvent` видит каждое нажатие, а
                    // открытые окна гасят импульсы сами, `TruxxUiManager::HandleImpulse`), потом окну, которое было
                    // открыто до неё (`OnKey` меню, окна сообщения, разговора, панели).
                    let modal_before = self.modal_running() || self.talking();
                    let mode = self.game_mode();
                    self.imp.keyboard(code, pressed, mode);
                    if pressed {
                        self.keys.insert(code);
                    } else {
                        self.keys.remove(&code);
                    }
                    self.dispatch_impulses();
                    let modifier = matches!(code, KeyCode::ControlLeft | KeyCode::ControlRight | KeyCode::ShiftLeft | KeyCode::ShiftRight | KeyCode::AltLeft | KeyCode::AltRight);
                    if !modal_before {
                        // Модификаторы меню (наборы раскладки) знают и при закрытом меню.
                        if let (true, Some(menu)) = (modifier, self.menu.as_mut()) {
                            menu.key(&self.game, code, pressed);
                        }
                        return;
                    }
                    let msgbox = self.state.as_ref().and_then(|s| s.hud.as_ref()).is_some_and(|h| h.msgbox_open());
                    // Открытое меню (и главное меню целиком) забирает клавиши, буквы — в поле ввода.
                    if let (false, Some(menu), Some(t), ElementState::Pressed) = (msgbox, self.menu.as_mut(), event.text.as_ref(), event.state) {
                        if menu.open() || !menu.in_game {
                            menu.text(t);
                        }
                    }
                    if !msgbox && (!event.repeat || code == KeyCode::Backspace) {
                        if let Some(menu) = self.menu.as_mut() {
                            if menu.key(&self.game, code, event.state == ElementState::Pressed) {
                                self.release_input();
                                return;
                            }
                        }
                    }
                    if self.menu.as_ref().is_some_and(|m| m.open() || !m.in_game) {
                        return;
                    }
                    if msgbox && matches!(code, KeyCode::Escape | KeyCode::Enter | KeyCode::NumpadEnter) {
                        // Окно сообщения: `Enter` — первая кнопка, `Esc` — отмена.
                        if event.state == ElementState::Pressed {
                            if let Some(hud) = self.state.as_mut().and_then(|s| s.hud.as_mut()) {
                                hud.msgbox_key(code != KeyCode::Escape);
                            }
                        }
                    } else if msgbox {
                        // Пока открыто окно сообщения, клавиши игре не идут.
                    } else if let Some(idx) = digit(code).filter(|_| self.talking()) {
                        // Разговор: 1…0 выбирают ответ при отпускании клавиши.
                        if event.state == ElementState::Released {
                            if let Some(state) = &mut self.state {
                                if let (Some(hud), Some(drive)) = (state.hud.as_mut(), state.drive.as_ref()) {
                                    hud.talk_digit(drive, idx);
                                }
                            }
                        }
                    } else if code == KeyCode::Escape && pressed && self.state.as_ref().and_then(|s| s.hud.as_ref()).is_some_and(|h| h.help_open()) {
                        // Справка (`ModalWnd::OnKey`): `Esc` закрывает её.
                        if let Some(st) = self.state.as_mut() {
                            if let (Some(hud), Some(drive)) = (st.hud.as_mut(), st.drive.as_ref()) {
                                hud.help_escape(drive);
                            }
                        }
                    } else if code == KeyCode::Escape && self.inventory_open() {
                        if event.state == ElementState::Pressed {
                            if let Some(state) = &mut self.state {
                                if let (Some(hud), Some(drive)) = (state.hud.as_mut(), state.drive.as_ref()) {
                                    hud.close_inventory(drive);
                                }
                            }
                        }
                    }
                }
            }
            WindowEvent::Focused(f) => self.focus_changed(f),
            // Щелчок в окне забирает мышь под управление камерой, как в игре; Tab отпускает.
            // Пока мышь захвачена, левая кнопка — гашетка.
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x as f32, position.y as f32);
                if !self.menu_mouse("move", 0.0) {
                    self.inventory_mouse("move", 0.0);
                }
            }
            // Кнопки мыши — импульсам (`KEY_LBUTTON`…): нажатие, пока мышь у камеры (первый щелчок только забирает
            // её), отпускание — всегда; окнам — как прежде.
            WindowEvent::MouseInput { button, state: st, .. } if self.state.as_ref().is_some_and(|s| s.drive.is_some() && !s.free) && {
                let key = match button {
                    MouseButton::Left => Some(input::KEY_LBUTTON),
                    MouseButton::Right => Some(input::KEY_RBUTTON),
                    MouseButton::Middle => Some(input::KEY_MBUTTON),
                    _ => None,
                };
                if let Some(k) = key.filter(|_| st == ElementState::Released || self.captured) {
                    let mode = self.game_mode();
                    self.imp.key(k, st == ElementState::Pressed, mode, 0.0);
                    self.dispatch_impulses();
                }
                false
            } => {}
            WindowEvent::MouseInput { button: MouseButton::Left, state, .. } if self.menu_open() => {
                self.menu_mouse(if state == ElementState::Pressed { "down" } else { "up" }, 0.0);
            }
            WindowEvent::MouseInput { button: b @ (MouseButton::Right | MouseButton::Middle), state: ElementState::Pressed, .. } if self.menu_open() => {
                self.menu_mouse(if b == MouseButton::Right { "right" } else { "middle" }, 0.0);
            }
            WindowEvent::MouseInput { .. } if self.menu_open() => {}
            WindowEvent::MouseInput { button: MouseButton::Left, state, .. } if self.inventory_open() => {
                let action = if state == ElementState::Pressed { "down" } else { "up" };
                self.inventory_mouse(action, 0.0);
            }
            WindowEvent::MouseInput { button: MouseButton::Right, state: ElementState::Pressed, .. } if self.inventory_open() => {
                self.inventory_mouse("right", 0.0);
            }
            WindowEvent::MouseInput { button: MouseButton::Left, state, .. } => {
                let pressed = state == ElementState::Pressed;
                self.fire = pressed && self.captured;
                self.buttons[0] = self.fire;
                if pressed {
                    self.capture(true);
                }
            }
            WindowEvent::MouseInput { button: MouseButton::Middle, state, .. } => {
                self.buttons[2] = state == ElementState::Pressed && self.captured;
            }
            WindowEvent::MouseInput { button: MouseButton::Right, state, .. } => {
                self.buttons[1] = state == ElementState::Pressed && self.captured;
                self.looking = state == ElementState::Pressed;
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let steps = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 60.0,
                };
                // Открытая консоль листает свой текст (`EV_MOUSE_WHEEL`: от себя — назад).
                if self.console.is_open() {
                    self.console.scroll(-(steps.round() as i64));
                    return;
                }
                // Колесо — `KEY_MWHEEL` (`IM_GAME_ZOOM_CAMERA` → `OnGameZoom`); открытые окна гасят импульс и крутят своё.
                if self.state.as_ref().is_some_and(|s| s.drive.is_some() && !s.free) {
                    let mode = self.game_mode();
                    self.imp.key(input::KEY_MWHEEL, true, mode, steps);
                    self.dispatch_impulses();
                }
                if self.menu_mouse("wheel", steps) || self.inventory_mouse("wheel", steps) {
                    return;
                }
                if self.state.as_ref().is_some_and(|s| s.free || s.drive.is_none()) {
                    self.speed = (self.speed * 1.25f32.powf(steps)).clamp(5.0, 2000.0);
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(state) = &mut self.state {
                    if size.width > 0 && size.height > 0 {
                        state.config.width = size.width;
                        state.config.height = size.height;
                        state.surface.configure(&state.renderer.device, &state.config);
                        state.renderer.resize(size.width, size.height);
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                let frame_cap = self.frame_cap();
                let Some(now) = self.pacing.begin_frame(frame_cap) else { return };
                // Части кадра до него — долгий кадр в `exm_perf.log` пишет, что в нём выросло (№146).
                let parts_before = self.parts;
                let prof_before = self.state.as_ref().and_then(|s| s.drive.as_ref()).map(|d| d.prof);
                let trace_before = self.frame_trace.as_ref().and_then(|_| self.state.as_ref()).map(|s| {
                    frame_profile::CpuParts::snapshot(&s.renderer, s.drive.as_ref())
                });
                let mut trace_frame = None;
                let interval = now - self.last;
                let dt = interval.as_secs_f32().min(0.1);
                self.last = now;
                if self.video_frame(dt) {
                    if let Some(s) = self.state.as_ref() {
                        s.window.request_redraw();
                    }
                    return;
                }
                self.update(dt);
                // Окно снаряжения открылось: курсор — туда, где он сейчас. Закрытое окно движений мыши не получает, и
                // подсветка ячейки и сведения о предмете иначе встали бы по последней точке до закрытия.
                let open = self.inventory_open();
                if open && !self.inventory_was_open {
                    self.inventory_mouse("move", 0.0);
                }
                self.inventory_was_open = open;
                self.frame_dt = dt;
                let t = Instant::now();
                self.menu_frame(event_loop);
                self.console_frame(event_loop);
                self.parts[4] += t.elapsed().as_secs_f64();
                let t = Instant::now();
                self.audio_frame(dt);
                self.parts[3] += t.elapsed().as_secs_f64();
                if std::mem::take(&mut self.release) {
                    self.capture(false);
                }
                // Модальное окно забирает мышь у камеры, кто бы его ни открыл — клавиша или скрипт (разговор после
                // катсцены, `GUI_BeginModalDlg`); закрылось — мышь снова у камеры.
                let ui_mouse = self.modal_running();
                if ui_mouse != self.ui_mouse {
                    self.ui_mouse = ui_mouse;
                    self.release_input();
                    if self.focused {
                        self.capture(!ui_mouse);
                    }
                }
                let updated = Instant::now();
                let Some(state) = &mut self.state else { return };
                // Загрузка сейва (`LoadSavedGame`): кадр заставки карты сейва, игра из сейва.
                if let Some(n) = self.net.as_mut().filter(|n| n.session.is_host()) {
                    if n.load_failed {
                        n.load_failed = false;
                        state.load_save = None;
                        if let Some(sc) = state.drive.as_ref().and_then(|d| d.script.as_ref()) {
                            sc.shared.borrow_mut().messages.push(script::Message { important: true, by_id: false, text: "Загрузка отменена: игрок не ответил".into(), params: Vec::new() });
                        }
                    }
                    if state.load_save.is_some() && n.session.connected() && !n.load_preparing && !n.load_ready && n.save_pending.is_none() {
                        if let Some(sc) = state.drive.as_ref().and_then(|d| d.script.as_ref()) {
                            let mut sh = sc.shared.borrow_mut();
                            if sh.net_save_paths.is_empty() {
                                sh.net_save_paths.push(sim::SaveRequest { dir: PathBuf::new(), name: String::new(), rgba: Vec::new(), width: 0, height: 0, camera: (Vec3::ZERO, 0.0, 0.0), for_load: true });
                                n.load_preparing = true;
                            }
                        }
                    }
                }
                let saving = self.net.as_ref().is_some_and(|n| n.save_pending.is_some() || n.save_hold.is_some() || n.load_preparing)
                    || state.drive.as_ref().and_then(|d| d.script.as_ref()).is_some_and(|sc| !sc.shared.borrow().net_save_paths.is_empty());
                if let Some(dir) = if saving { None } else { state.load_save.take() } {
                    if let Some(n) = self.net.as_mut().filter(|n| n.session.is_host()) { n.load_ready = false; }
                    let map = save::read(&dir).map(|l| l.map).unwrap_or_default();
                    let fog = self.args.fog;
                    match splash_load(&self.game, state, self.menu.as_ref(), &map, LOAD_STAGES + 1, |r| load_game(&self.game, r, &dir, fog)) {
                        Ok((level, drive, hud)) => {
                            self.level = level;
                            if let Some(n) = self.net.as_mut().filter(|n| n.session.is_host()) { n.campaign = netsave::read_campaign(&dir); }
                            state.hud = Some(hud);
                            if let Some(sc) = drive.script.as_ref() {
                                let name = save::read(&dir).ok().map(|_| dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()).unwrap_or_default();
                                let shown = save::list(&self.game, &self.game.root, self.menu.as_ref().and_then(|m| m.profile.as_deref()).unwrap_or("default"), self.net.is_some()).into_iter().find(|s| s.dir == dir).map_or(name, |s| s.name);
                                sc.shared.borrow_mut().messages.push(script::Message { important: true, by_id: true, text: "GameWasLoaded".into(), params: vec![script::MsgParam::Str(shown)] });
                            }
                            state.drive = Some(drive);
                            state.free = false;
                            self.death_shown = false;
                            announce_world(&mut self.net, &self.level.name, true);
                        }
                        Err(e) => eprintln!("загрузка сейва: {e:#}"),
                    }
                    self.last = Instant::now();
                    state.window.request_redraw();
                    self.forget_input_after_load();
                    return;
                }
                // Новая игра или главное меню (`/map`): кадр заставки, карта, скрипты заново.
                if let Some(Restart { name, from_console }) = state.restart.take() {
                    let fog = self.args.fog;
                    match splash_load(&self.game, state, self.menu.as_ref(), &name, LOAD_STAGES, |r| start_level(&self.game, r, &name, fog)) {
                        Ok((level, drive, hud)) => {
                            self.level = level;
                            state.hud = Some(hud);
                            state.drive = Some(drive);
                            state.free = false;
                            state.loading = None;
                            state.pending = 0.0;
                            state.anim_ms = 0.0;
                            state.sim_job = None;
                            state.sim_alpha = None;
                            self.post_watch = PostWatch::default();
                            self.death_shown = false;
                            self.was_cinematic = false;
                            if from_console {
                                if let Some(menu) = self.menu.as_mut() { menu.start_game(); }
                                self.console.set_open(false);
                            }
                            begin_network_campaign(&mut self.net);
                            announce_world(&mut self.net, &self.level.name, true);
                        }
                        Err(e) => {
                            eprintln!("загрузка карты: {e:#}");
                            if from_console { self.console.print(&format!("загрузка карты {name}: {e:#}\n")); }
                        }
                    }
                    self.last = Instant::now();
                    state.window.request_redraw();
                    self.forget_input_after_load();
                    return;
                }
                // Переезд (`/nextmap`): кадр заставки новой карты (`SplashWnd`), пока она грузится.
                if let Some(carry) = state.loading.take() {
                    let fog = self.args.fog;
                    let map = carry.passage.map.clone();
                    match splash_load(&self.game, state, self.menu.as_ref(), &map, LOAD_STAGES, |r| next_map(&self.game, r, carry, fog)) {
                        Ok((level, drive, hud)) => {
                            self.level = level;
                            state.hud = Some(hud);
                            state.drive = Some(drive);
                            // Сеть: гости берут мир хоста на новой карте.
                            announce_world(&mut self.net, &self.level.name, false);
                        }
                        Err(e) => eprintln!("переезд: {e:#}"),
                    }
                    self.last = Instant::now();
                    state.window.request_redraw();
                    self.forget_input_after_load();
                    return;
                }
                // Вертикальная синхронизация (№146) меняется сразу: поверхность — с новым режимом показа.
                if let Some(mode) = self.menu.as_ref().map(|m| m.settings.graphics.present_mode()).filter(|&m| m != state.config.present_mode) {
                    state.config.present_mode = mode;
                    state.surface.configure(&state.renderer.device, &state.config);
                }
                let acquire_started = Instant::now();
                let frame = state.surface.get_current_texture();
                let acquire_ms = acquire_started.elapsed().as_secs_f64() * 1000.0;
                self.surface_diag[0] += acquire_ms;
                self.surface_diag[1] = self.surface_diag[1].max(acquire_ms);
                match frame {
                    Ok(frame) => {
                        let view = frame.texture.create_view(&Default::default());
                        let drawing = Instant::now();
                        if let (Some(hud), Some(drive)) = (state.hud.as_mut(), state.drive.as_ref()) {
                            hud.animate(self.frame_dt);
                            hud.update(drive, &self.game, &self.level);
                        }
                        let hud = state.hud.as_ref().filter(|_| state.drive.is_some());
                        match self.menu.as_ref() {
                            Some(menu) if hud.is_some() || menu.open() || !menu.in_game => state.renderer.ui.sprites = ui_sprites(menu, hud, state.drive.as_ref()),
                            None if hud.is_some() => state.renderer.ui.sprites = hud.map(|h| h.sprites()).unwrap_or_default(),
                            _ => {}
                        }
                        // Подсказка под курсором и курсор интерфейса (системный спрятан), пока мышь не у камеры.
                        let (w, h) = (state.config.width.max(1) as f32, state.config.height.max(1) as f32);
                        let mouse = (self.cursor.0 * crate::ui::layout::space().0 / w, self.cursor.1 * crate::ui::layout::space().1 / h);
                        let dt_ms = self.ui_tick.elapsed().as_secs_f32() * 1000.0;
                        self.ui_tick = Instant::now();
                        // Спрятанный игроком интерфейс прячет и курсор (`SetCursorShow(false)`), пока не откроется окно или меню.
                        let window_open = state.hud.as_ref().is_some_and(|h| h.inventory_open() || h.msgbox_open() || h.help_open());
                        let menu_shown = self.menu.as_ref().is_some_and(|m| m.open() || !m.in_game);
                        let hidden = state.hud.as_ref().is_some_and(|h| h.interface_hidden()) && !window_open && !menu_shown;
                        // Катсцена прячет курсор (`CinemaPanel`, `CinemaFadePanel`: `SetCursorShow(false)`), если поверх
                        // неё не открыто окно или меню.
                        let hidden = hidden || state.drive.as_ref().is_some_and(|d| d.in_cinematic()) && !window_open && !menu_shown;
                        let menu_ui = self.menu.as_mut().filter(|m| m.open() || !m.in_game).map(|m| &mut m.ui);
                        let ui = match menu_ui {
                            Some(u) => Some(u),
                            None => state.hud.as_mut().map(|h| &mut h.ui),
                        };
                        if let Some(ui) = ui {
                            if !self.captured {
                                ui.tick_tooltip(mouse, dt_ms);
                            }
                            ui.overlay((!self.captured && !hidden).then_some(mouse), w, &mut state.renderer.ui.sprites);
                            let views = ui.model_views(&state.renderer.ui.sprites);
                            state.renderer.set_model_views(&self.game, views);
                        }
                        // Консоль — поверх всего (`Application::Render`: после интерфейса).
                        self.console.sprites(crate::ui::layout::space().0, crate::ui::layout::space().1, self.started.elapsed().as_millis() as u64, &mut state.renderer.ui.sprites);
                        if let Some(m) = self.menu.as_ref() {
                            state.renderer.graphics = m.settings.graphics;
                        }
                        let menu_film = self.menu.as_ref().is_some_and(|m| m.film());
                        let blur_view = !state.free && !state.hud.as_ref().is_some_and(|h| h.inventory_open() || h.help_open());
                        post_frame(&mut state.renderer, &state.camera, state.drive.as_mut(), menu_film, blur_view, &mut self.post_watch, self.started.elapsed().as_millis() as u32);
                        let before_draw = state.renderer.prof;
                        trace_frame = self.frame_trace.as_mut().map(|out| {
                            out.begin(&self.level.name, (state.config.width, state.config.height), state.renderer.graphics)
                        });
                        let gpu_marked = trace_frame.is_some_and(|id| state.renderer.gpu_timer.as_mut().is_some_and(|t| t.begin_frame(id)));
                        match (state.sim_job.take(), state.drive.as_mut()) {
                            (Some(job), Some(drive)) => {
                                let (world, alpha) = render_with_sim(&mut state.renderer, &view, &state.camera, drive, self.net.as_mut(), &mut state.pending, &job, &self.game, &self.level);
                                self.parts[1] += world;
                                state.sim_alpha = alpha;
                            }
                            _ => state.renderer.render(&view, &state.camera),
                        }
                        for (sum, (now, before)) in self.draw_diag.0.iter_mut().zip(state.renderer.prof.iter().zip(before_draw)) {
                            *sum += now - before;
                        }
                        self.draw_diag.1 += 1;
                        // Динамические картинки и модели окон после загрузки карты читаются фоном.
                        render::loader::set_async(true);
                        let draw = drawing.elapsed().as_secs_f64();
                        self.meter.2 += draw;
                        // Работа кадра без ожидания монитора; долгий кадр — строка в `exm_perf.log` с разбивкой.
                        let game_ms = (updated - now).as_secs_f64() * 1000.0;
                        let work = game_ms + draw * 1000.0;
                        let (disk_ms, disk) = perf::take();
                        self.worst_frame = self.worst_frame.max(work);
                        if work > LONG_FRAME_MS {
                            // Части игры этого кадра и шаги мира по частям (`PROF_NAMES`) — то, что больше 1 мс.
                            let p: Vec<String> = ["сеть", "мир", "синхронизация", "звук", "меню"].iter().zip(self.parts.iter().zip(parts_before)).map(|(n, (a, b))| format!("{n} {:.1}", (a - b) * 1000.0)).collect();
                            let steps: Vec<String> = match (state.drive.as_ref(), prof_before) {
                                (Some(d), Some(was)) => drive::PROF_NAMES.iter().zip(d.prof.iter().zip(was)).map(|(n, (a, b))| (n, (a - b) * 1000.0)).filter(|(_, ms)| *ms >= 1.0).map(|(n, ms)| format!("{n} {ms:.1}")).collect(),
                                _ => Vec::new(),
                            };
                            self.perf_log.write(format!("{:8.1} с   долгий кадр {work:.1} мс (игра {game_ms:.1} [{}; шаги: {}], отрисовка {:.1}; с диска {disk_ms:.1} мс: {disk})", self.started.elapsed().as_secs_f64(), p.join(", "), steps.join(", "), draw * 1000.0));
                        }
                        let present_started = Instant::now();
                        frame.present();
                        let present_ms = present_started.elapsed().as_secs_f64() * 1000.0;
                        self.surface_diag[2] += present_ms;
                        if let (Some(out), Some(id)) = (self.frame_trace.as_mut(), trace_frame) {
                            if let Some(before) = trace_before {
                                before.record(out, id, &state.renderer, state.drive.as_ref());
                            }
                            out.values(id, "frame_ms", [("интервал от предыдущего кадра", interval.as_secs_f64() * 1000.0),
                                ("работа CPU", work), ("обновление", game_ms), ("отрисовка с перекрытием", draw * 1000.0),
                                ("получение поверхности", acquire_ms), ("показ", present_ms), ("чтение с диска", disk_ms)]);
                            out.values(id, "cpu_update_ms", ["сеть", "шаги мира", "синхронизация", "звук", "меню и консоль"]
                                .into_iter().zip(self.parts.into_iter().zip(parts_before).map(|(a, b)| (a - b) * 1000.0)));
                            out.values(id, "count", [("GPU-метки запрошены", gpu_marked as u8 as f64), ("окно в фокусе", self.focused as u8 as f64)]);
                            if let Some(t) = state.renderer.gpu_timer.as_mut() {
                                let _ = state.renderer.device.poll(wgpu::Maintain::Poll);
                                t.collect(|sample| out.gpu(&sample));
                            }
                        }
                    }
                    // Поверхность устарела (свёрнутое окно, смена режима) — пересоздать.
                    Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                        state.surface.configure(&state.renderer.device, &state.config);
                        state.renderer.flush();
                    }
                    Err(e) => {
                        eprintln!("кадр: {e}");
                        state.renderer.flush();
                    }
                }
                // Кадр не нарисован, а шаги отложены до отрисовки (№266) — мир идёт и без кадра, как раньше.
                if let (Some(job), Some(drive)) = (state.sim_job.take(), state.drive.as_mut()) {
                    let (stepped, world) = run_sim(drive, None, &mut state.pending, &job, &self.game, &self.level);
                    state.renderer.stepped = stepped;
                    self.parts[1] += world;
                    state.sim_alpha = drive.physics.render_alpha.take();
                }
                // Раз в секунду — частота кадров и куда уходит кадр, в журнал и в видимый заголовок.
                self.meter.0 += 1;
                self.meter.1 += (updated - now).as_secs_f64();
                let since = self.meter.3.elapsed().as_secs_f64();
                if since >= 1.0 {
                    let (frames, game, draw, _) = self.meter;
                    let n = frames.max(1) as f64;
                    let line = format!(
                        "exm — {}: {:.0} к/с, кадр {:.1} мс (игра {:.1}, отрисовка {:.1} мс; худший {:.1} мс)",
                        self.level.name,
                        n / since,
                        since / n * 1000.0,
                        game / n * 1000.0,
                        draw / n * 1000.0,
                        self.worst_frame
                    );
                    self.worst_frame = 0.0;
                    let title_started = Instant::now();
                    let title_ms = if state.window.fullscreen().is_none() {
                        state.window.set_title(&line);
                        title_started.elapsed().as_secs_f64() * 1000.0
                    } else {
                        0.0
                    };
                    let log_started = Instant::now();
                    let p = self.parts.map(|t| t / n * 1000.0);
                    let [acquire, acquire_max, present] = std::mem::take(&mut self.surface_diag);
                    let cap = frame_cap.map_or_else(|| "выкл".into(), |fps| fps.to_string());
                    self.perf_log.write(format!("{:8.1} с {} {line} [сеть {:.1}, мир {:.1}, синхронизация {:.1}, звук {:.1}, меню {:.1}] [поверхность {:.2} мс, максимум {acquire_max:.2}, показ {:.2} мс; {}×{}, {:?}, лимит {cap}]", self.started.elapsed().as_secs_f64(), if self.focused { "в фокусе" } else { "в фоне" }, p[0], p[1], p[2], p[3], p[4], acquire / n, present / n, state.config.width, state.config.height, state.config.present_mode));
                    self.meter = (0, 0.0, 0.0, Instant::now());
                    self.parts = [0.0; 5];
                    if self.diag.0.elapsed() >= DIAG_EVERY {
                        if let Some(d) = state.drive.as_ref() {
                            let line = diag_line(&mut self.diag, d, self.audio.as_ref());
                            self.perf_log.write(format!("{:8.1} с   {line}", self.started.elapsed().as_secs_f64()));
                            let n = self.draw_diag.1.max(1) as f64;
                            let parts = render::RENDER_NAMES.iter().zip(self.draw_diag.0).map(|(name, ms)| format!("{name} {:.3}", ms / n)).collect::<Vec<_>>().join(", ");
                            let (nodes, particles) = state.renderer.particles.count();
                            self.perf_log.write(format!("{:8.1} с   отрисовка, мс/кадр ({n:.0} кадров): {parts}; частицы: узлов {nodes}, частиц {particles}; камера {:?}, взгляд {:?}", self.started.elapsed().as_secs_f64(), state.camera.pos, state.camera.forward()));
                            self.perf_log.write(format!("{:8.1} с   {}", self.started.elapsed().as_secs_f64(), state.renderer.particle_diag()));
                            self.draw_diag = ([0.0; render::RENDER_PARTS], 0);
                        }
                    }
                    if let (Some(out), Some(id)) = (self.frame_trace.as_mut(), trace_frame) {
                        out.values(id, "window_ms", [("заголовок окна", title_ms),
                            ("подготовка журнала", log_started.elapsed().as_secs_f64() * 1000.0)]);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Падение — в `exm_crash.log` в корне игры: окно без консоли теряет текст паники. Пишется текст, место, поток и
/// стек (сборка с отладочной информацией — с именами функций); файл дописывается, старые падения остаются.
fn crash_log(root: &std::path::Path) {
    let path = root.join("exm_crash.log");
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let stack = std::backtrace::Backtrace::force_capture();
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "=== {RELEASE}, unix {when}, поток {thread}
{info}
{stack}
");
        }
        previous(info);
    }));
}

/// Как часто `exm_perf.log` получает части шага мира и счётчики (`diag_line`).
const DIAG_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// Части шага мира и синхронизации с рендером с прошлой строки (мс на шаг) и счётчики того, что может копиться: машины,
/// призраки, ящики, тела физики, узлы и голоса звука. Долгий кадр у игрока виден по ним, без отладчика.
fn diag_line(diag: &mut (Instant, [f64; drive::PROF_PARTS], [f64; drive::SYNC_PARTS]), drive: &Drive, audio: Option<&audio::Audio>) -> String {
    let secs = diag.0.elapsed().as_secs_f64().max(0.001);
    let steps = secs / physics::STEP as f64;
    // Загрузка сейва и переезд дают новый бой со счётчиками с нуля: убывший счётчик — весь с начала нового боя,
    // а не разность с прежним (в журнале выходили отрицательные «физика −83,74», №195).
    let since = |t: f64, was: f64| if t < was { t } else { t - was };
    let parts: Vec<String> = drive::PROF_NAMES.iter().zip(drive.prof.iter().zip(diag.1)).map(|(name, (&t, was))| format!("{name} {:.2}", since(t, was) / steps * 1000.0)).filter(|s| !s.ends_with(" 0.00")).collect();
    let sync: Vec<String> = drive::SYNC_NAMES.iter().zip(drive.sync_prof.iter().zip(diag.2)).map(|(name, (&t, was))| format!("{name} {:.2}", since(t, was) / steps * 1000.0)).filter(|s| !s.ends_with(" 0.00")).collect();
    *diag = (Instant::now(), drive.prof, drive.sync_prof);
    format!("шаг, мс: {}; синхронизация: {}; {}; {}; звук: {}", parts.join(", "), sync.join(", "), drive.diag_counts(), drive.physics.counters(), audio.map_or(String::new(), |a| a.diag()))
}

/// Сводка по скриптам: что загрузилось, где ошибки, каких функций движка не хватает. Скрипты
/// идут `seconds` секунд игрового времени, машина игрока стоит на месте старта.
fn scripts_report(game: &Game, level: &Level, seconds: f32) -> Result<()> {
    let map_dir = game.root.join("data/maps").join(&level.name);
    let mut world = world::World::load(game, &map_dir, &level.name, level.terrain.world_size());
    world.pass_cell = level.keys.get("PASSMAPCELLSIZE").and_then(|v| v.trim().parse().ok()).unwrap_or(16.0);
    if let Some(v) = world.player_vehicle().and_then(|v| world.get_mut(v)) {
        v.kind = world::Kind::Vehicle(Some(0));
    }
    let objects = world.entities.len();
    let mut script = script::Script::new(&game.root, world, &map_dir)?;
    let mut inside = std::collections::HashSet::new();
    for _ in 0..(seconds / physics::STEP) as usize {
        script.cinematic(physics::STEP);
        script.update(physics::STEP, &[], &mut inside);
        script.cinematic_after(physics::STEP);
    }
    let sh = script.shared.borrow();
    let r = &sh.report;
    println!("объектов сцены: {objects}, скриптов загружено: {}", r.files.len());
    let on = sh.triggers.iter().filter(|t| t.state != script::State::Off).count();
    println!("триггеров: {}, со скриптом: {}, включены после {seconds} с: {on}", sh.triggers.len(), sh.triggers.iter().filter(|t| t.has_script).count());
    let fired: Vec<String> = r.fired.iter().map(|(n, c)| format!("{n}×{c}")).collect();
    println!("сработали: {}", fired.join(", "));
    println!("ошибок: {}", r.errors.len());
    for e in r.errors.iter().take(40) {
        println!("  {e}");
    }
    for (title, map) in [("не хватает функций", &r.missing), ("не хватает методов", &r.missing_methods)] {
        let mut list: Vec<_> = map.iter().collect();
        list.sort_by(|a, b| b.1.cmp(a.1));
        println!("{title}: {}", list.len());
        for (name, n) in list.iter().take(60) {
            println!("  {name} ×{n}");
        }
    }
    print!("{}", sh.levels.dump(&sh.world.level_name));
    Ok(())
}

/// Спрайты интерфейса кадра: в главном меню и в меню игры интерфейса езды нет (`OnChangeGameMenuMode`) — рисуется меню.
/// Затемнение катсцены и тогда над всем: у оригинала `MainMenuUI` и `CinemaFadePanel` — окна одной станции, и затемнение
/// встаёт первым ребёнком (`AttachToScreenCinematicRelated`). Скрипт главного меню начинает облёт с чёрного (`Fly` с
/// затемнением и `UpdateCinematic(1)`) — без этого был виден кадр камеры за машиной и резкая смена камеры (#92).
/// Пока главное меню ждёт облёта (`Drive::menu_intro_pending`), экран чёрный целиком.
fn ui_sprites(menu: &ui::menu::Menu, hud: Option<&ui::hud::Hud>, drive: Option<&Drive>) -> Vec<ui::Sprite> {
    if !(menu.open() || !menu.in_game) {
        return hud.map(|h| h.sprites()).unwrap_or_default();
    }
    let mut out = menu.sprites();
    out.extend(hud.and_then(|h| h.cinema_fade()));
    if !menu.in_game && drive.is_some_and(|d| d.menu_intro_pending()) {
        out.push(ui::Sprite { texture: None, rect: ui::Rect::new(0.0, 0.0, menu.ui.width, menu.ui.height), uv: [0.0, 0.0, 1.0, 1.0], color: 0xFF00_0000, quad: None });
    }
    out
}

/// Карта главного меню (`mainMenuLevelName`: `data\\maps\\mainmenu.ssl`).
fn main_menu_level(game: &Game) -> String {
    let path = game.config_str("mainMenuLevelName").unwrap_or("data\\maps\\mainmenu.ssl");
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
    file.rsplit_once('.').map_or(file, |(n, _)| n).to_string()
}

/// Первая карта новой игры (`firstLevel`).
fn first_level(game: &Game) -> String {
    game.first_level()
}

/// Стадии загрузки карты на заставке (смены надписи): «ЗАГРУЗКА ...», статические объекты, частицы, уровень,
/// инициализация уровня; у сейва ещё «Загрузка сохранённой игры».
const LOAD_STAGES: i32 = 5;

fn preload_interface(game: &Game, renderer: &mut Renderer, menu: Option<&ui::menu::Menu>, hud: Option<(&ui::hud::Hud, &Drive)>) {
    let (device, queue) = (&renderer.device, &renderer.queue);
    if let Some(menu) = menu {
        renderer.ui.preload(device, queue, &menu.ui, menu.texture_paths(game));
    }
    if let Some((hud, drive)) = hud {
        let chart = drive.script.as_ref().and_then(|script| {
            let sh = script.shared.borrow();
            sh.levels.info(&sh.world.level_name).and_then(|level| level.image0.clone())
        });
        let icons = hud.ui.icons.values().flatten().flatten().cloned();
        renderer.ui.preload(device, queue, &hud.ui, hud.ui.texture_paths(game).chain(icons).chain(chart));
    }
    // Отправить копирование текстур на GPU, пока на экране ещё заставка.
    queue.submit([]);
}

/// Загрузка под заставкой карты `map` (`StartSplashing(num)`, ход — `loading::put` → `ShowSplash`): `load` грузит
/// карту рендером окна, а заставка рисуется своим проходом мимо него.
fn splash_load(game: &Game, state: &mut State, menu: Option<&ui::menu::Menu>, map: &str, num: i32, load: impl FnOnce(&mut Renderer) -> Result<(Level, Drive)>) -> Result<(Level, Drive, ui::hud::Hud)> {
    // Заставку рисуют редко и между долгими стадиями загрузки: её картинки ждём, а не читаем фоном. Первый кадр после
    // загрузки тоже ждёт (интерфейс карты целиком), фоновое чтение кадр окна включает после себя.
    render::loader::set_async(false);
    let load = |renderer: &mut Renderer| {
        let (level, drive) = load(renderer)?;
        let hud = ui::hud::Hud::new(game, &level.name);
        preload_interface(game, renderer, menu, Some((&hud, &drive)));
        Ok((level, drive, hud))
    };
    let main_menu = map.eq_ignore_ascii_case(&main_menu_level(game));
    let Some(splash) = ui::splash::Splash::new(game, map, num, main_menu) else { return load(&mut state.renderer) };
    let (device, queue) = (state.renderer.device.clone(), state.renderer.queue.clone());
    let mut screen = ui::splash::Screen::new(splash, &device, &queue, state.config.format);
    screen.present(&state.surface);
    let surface = &state.surface;
    let renderer = &mut state.renderer;
    loading::scope(&mut |p, s| screen.put(surface, p, s), || load(renderer))
}

/// Бой и скрипты новой карты под заставкой: «ЗАГРУЗКА УРОВНЯ» (`LoadWorld`) и «ИНИЦИАЛИЗАЦИЯ УРОВНЯ» (`InitWorld`).
fn stage_world() {
    loading::put(0, "LoadWorld");
}

fn stage_init() {
    loading::put(100, "LoadWorld");
    loading::put(0, "InitWorld");
}

/// Загрузить карту заново, с новыми скриптами (`/map` из меню: новая игра, выход в главное меню):
/// карта, её рендер на том же устройстве, бой.
fn start_level(game: &Game, renderer: &mut Renderer, name: &str, fog: (f32, f32)) -> Result<(Level, Drive)> {
    let started = Instant::now();
    let mut level = Level::load(game, name).with_context(|| format!("карта {name}"))?;
    prepare_level(game, &mut level);
    let mut next_renderer = renderer.for_level(game, &level, fog)?;
    stage_world();
    let mut drive = Drive::new(game, &level, &mut next_renderer, None, &drive::Outfit::default()).ok_or_else(|| anyhow::anyhow!("не удалось собрать машину игрока на карте {name}"))?;
    // Пустой список означает новую кампанию: локальный сейв гостя от прежней игры не подходит.
    // Отсутствующий список зарезервирован для совместимости со старыми сохранениями.
    drive.net_players = Some(netsave::PlayerStates::default());
    stage_init();
    drive.start_scripts(game, &level);
    drive.sync(game, &mut level, &mut next_renderer);
    *renderer = next_renderer;
    loading::put(100, "InitWorld");
    println!("карта {name} загружена за {:.2} с", started.elapsed().as_secs_f32());
    Ok((level, drive))
}

/// `LoadMap` проверяет файл карты. У миссий ARMADA каталог может быть общим.
fn console_map_exists(game: &Game, console: &mut console::Console, name: &str) -> bool {
    let exists = game.root.join("data/maps").join(format!("{name}.ssl")).is_file();
    if !exists {
        console.print(&format!("{}\n", strings::trf("console.no_map", &[("name", &name)])));
    }
    exists
}

/// Загрузить игру из сейва (`LoadSavedGame`): карта сейва со сценой из `currentmap.xml` вместо своей
/// (`LoadMap` со сценой), машина игрока — с частями из сейва, скрипты новые, поверх — квесты, интерфейс,
/// время, отношения, ход триггеров и погода сейва.
fn load_game(game: &Game, renderer: &mut Renderer, dir: &std::path::Path, fog: (f32, f32)) -> Result<(Level, Drive)> {
    let started = Instant::now();
    let saved = save::read(dir).with_context(|| format!("сейв {}", dir.display()))?;
    let map_dir = game.root.join("data/maps").join(&saved.map);
    // Части машины игрока — по сейву (`Vehicle::LoadFromXML`).
    let mut outfit = drive::Outfit::default();
    let player = saved.scene.children_named("Object").find(|o| o.attr("Prototype").is_some_and(|p| p.eq_ignore_ascii_case("player")));
    if let Some(parts) = player.and_then(|p| p.children_named("Object").find(|c| c.attr("Pos").is_some())).and_then(|car| car.child("Parts")) {
        for p in &parts.children {
            if let (Some(proto), true) = (p.attr("Prototype"), p.attr("present").is_some_and(|v| matches!(v.trim(), "1" | "yes" | "true"))) {
                outfit.parts.push((p.name.clone(), proto.to_string()));
            }
        }
    }
    level::set_scene(&map_dir, Some(saved.scene.clone()));
    let built = (|| -> Result<(Level, Drive)> {
        let level = Level::load(game, &saved.map).with_context(|| format!("карта {}", saved.map))?;
        *renderer = renderer.for_level(game, &level, fog)?;
        stage_world();
        let mut drive = Drive::new(game, &level, renderer, None, &outfit).ok_or_else(|| anyhow::anyhow!("в сейве нет машины игрока"))?;
        drive.forget_outfit();
        stage_init();
        drive.start_scripts(game, &level);
        loading::put(100, "InitWorld");
        Ok((level, drive))
    })();
    level::set_scene(&map_dir, None);
    let (mut level, mut drive) = built?;
    loading::put(0, "SavedGameLoading");
    if let Some(sc) = drive.script.as_mut() {
        sc.apply_save(&saved);
        sc.enc_start();
    }
    if let (Some(w), Some((name, dt))) = (drive.weather.as_mut(), &saved.weather) {
        w.load_state(name, *dt);
        // Мокрость луж (№319) — свой атрибут `ExmWetness`; нет его — по силе дождя (`step_wet`).
        w.set_wet(saved.wetness);
    }
    // Камера следования — с углами камеры сейва (`Application/Camera`).
    if let Some((yaw, pitch)) = saved.camera {
        drive.orbit_yaw = yaw.to_degrees().rem_euclid(360.0);
        drive.orbit_pitch = pitch.to_degrees();
    }
    if let Some(d) = saved.desired_distance {
        drive.set_desired_distance(d);
    }
    // Места машин игроков сети (сейв хоста): вернувшиеся встанут на свои (`netsave::personalize`).
    drive.net_places = netsave::Places::load(dir).filter(|p| p.map.eq_ignore_ascii_case(&saved.map)).unwrap_or_default();
    drive.net_players = netsave::PlayerStates::load(dir)?;
    drive.sync(game, &mut level, renderer);
    println!("сейв {} загружен за {:.2} с: карта {}", dir.display(), started.elapsed().as_secs_f32(), saved.map);
    Ok((level, drive))
}

/// Размер снимка сейва (`cp_saveScreenshotWidth`, `cp_saveScreenshotHeight`; по умолчанию 256×128).
fn screenshot_size(game: &Game) -> (u32, u32) {
    (game.config_f32("cp_saveScreenshotWidth", 256.0).max(1.0) as u32, game.config_f32("cp_saveScreenshotHeight", 128.0).max(1.0) as u32)
}

/// Игра перед меню (`MakeCurGameScreenshot` в `OnChangeMode`): снимок кадра и что подставить в новый сейв —
/// полное имя карты и игровое время.
fn prepare_menu_save(game: &Game, menu: &mut ui::menu::Menu, drive: &Drive, renderer: &mut Renderer, camera: &Camera) {
    let (w, h) = screenshot_size(game);
    let rgba = renderer.capture(camera, w, h);
    menu.set_screenshot(rgba, w, h);
    if let Some(sc) = drive.script.as_ref() {
        let sh = sc.shared.borrow();
        let level = sh.world.level_name.clone();
        let full = sh.levels.levels.iter().find(|l| l.name.eq_ignore_ascii_case(&level)).map_or(level.clone(), |l| l.full_name.clone());
        menu.place = (full, sh.world.time.ms);
        menu.save_allowed = sh.save_allowed;
    }
}

/// Записать игру в свою папку сейва профиля (`SavesManager::SaveGame`) со снимком кадра и сказать игроку
/// (`GameWasSaved`); `net` — хост сетевой игры, в список сетевых сохранений.
fn save_now(game: &Game, root: &std::path::Path, profile: Option<&str>, net: bool, drive: &Drive, renderer: &mut Renderer, camera: &Camera, folder: &str, name: &str) -> Result<std::path::PathBuf> {
    let profile = profile.unwrap_or("default");
    let dir = save::own_dir(root, profile, net).join(folder);
    if net && drive.net.as_ref().is_some_and(|role| role.host) && drive.script.as_ref().is_some_and(|sc| {
        let sh = sc.shared.borrow();
        sh.net_save_busy || !sh.net_save_paths.is_empty()
    }) { anyhow::bail!("сетевое сохранение ещё выполняется"); }
    let (w, h) = screenshot_size(game);
    let rgba = renderer.capture(camera, w, h);
    let cam = (camera.pos, camera.yaw.to_radians(), camera.pitch.to_radians());
    if net && drive.net.as_ref().is_some_and(|role| role.host) {
        if let Some(sc) = drive.script.as_ref() {
            let mut sh = sc.shared.borrow_mut();
            if sh.net_save_busy || !sh.net_save_paths.is_empty() { anyhow::bail!("сетевое сохранение ещё выполняется"); }
            sh.net_save_paths.push(sim::SaveRequest { dir: dir.clone(), name: name.to_string(), rgba, width: w, height: h, camera: cam, for_load: false });
            return Ok(dir);
        }
    }
    let anims = drive.part_anims(renderer);
    drive.save_game(game, &dir, name, cam, Some((&rgba, w, h)), &anims)?;
    if let Some(sc) = drive.script.as_ref() {
        sc.shared.borrow_mut().messages.push(script::Message { important: true, by_id: true, text: "GameWasSaved".into(), params: vec![script::MsgParam::Str(name.to_string())] });
    }
    println!("игра сохранена: «{name}» в {}", dir.display());
    Ok(dir)
}

/// Быстрое сохранение (`QuickSave`) и автосохранение (`AutoSave`): слот папки и имя по оригиналу.
fn slot_save(game: &Game, root: &std::path::Path, profile: Option<&str>, net: bool, drive: &Drive, renderer: &mut Renderer, camera: &Camera, auto: Option<&str>) {
    // Быстрое сохранение (`IE_IMP_IM_QUICK_SAVE`): только когда скрипты разрешают — иначе сообщение.
    if auto.is_none() {
        if let Some(sc) = drive.script.as_ref() {
            let mut sh = sc.shared.borrow_mut();
            let text = if sh.save_allowed { "GameSaving..." } else { "fm_save_is_not_allowed" };
            sh.messages.push(script::Message { important: true, by_id: true, text: text.into(), params: Vec::new() });
            if !sh.save_allowed {
                return;
            }
        }
    }
    let p = profile.unwrap_or("default");
    let (prefix, max, kind) = if auto.is_some() { ("auto_", 1, "AutoSave") } else { ("quick_", 5, "QuickSave") };
    let folder = save::slot_folder(root, p, prefix, max, net);
    let level = drive.script.as_ref().map(|sc| {
        let sh = sc.shared.borrow();
        let l = sh.world.level_name.clone();
        sh.levels.levels.iter().find(|x| x.name.eq_ignore_ascii_case(&l)).map_or(l.clone(), |x| x.full_name.clone())
    });
    let ui_word = ui::Ui::new(game, "mainmenu", 1.0, 1.0).string(kind);
    let base = match auto {
        Some(n) if !n.is_empty() => n.to_string(),
        _ => level.unwrap_or_default(),
    };
    // `GetQuickSaveName`: номер слота + 1; у автосохранения слот один — без номера.
    let name = if auto.is_some() { format!("{base} {ui_word} ") } else { format!("{base} {ui_word} {}", save::slot_number(&folder, prefix) + 1) };
    if let Err(e) = save_now(game, root, profile, net, drive, renderer, camera, &folder, &name) {
        eprintln!("сейв не записан: {e:#}");
    }
}

/// Числа выбранного уровня сложности — в итог прогона.
/// Импульсы, которые езда опрашивает каждый кадр (`GetImpulseState`): прогон держит их до опроса.
const POLLED_IMPULSES: [&str; 20] = [
    "IM_CAR_ACC",
    "IM_CAR_BREAK",
    "IM_CAR_HAND_BREAK",
    "IM_CAR_LEFT",
    "IM_CAR_RIGHT",
    "IM_CAR_HORN",
    "IM_CAR_TURNTOWHEELS",
    "IM_CAR_LIGHTS",
    "IM_CAR_GET_OUT_OF_DIFFICULT_PLACE",
    "IM_PAUSE",
    "IM_FWD",
    "IM_BK",
    "IM_LEFT",
    "IM_RIGHT",
    "IM_CAR_FIRE_ALL",
    "IM_CAR_FIRE_0",
    "IM_CAR_FIRE_1",
    "IM_CAR_FIRE_2",
    "IM_CAR_FIRE_3",
    "IM_CAR_FIRE_4",
];

/// Что смена импульса просит у окна или прогона.
enum ImpulseAsk {
    None,
    QuickSave,
    QuickLoad,
    GameMenu,
}

/// Смена импульса (`TruxxImpulse::HandleImpulse`): сначала окнам (`TruxxUiManager::HandleImpulse`), потом игре.
///
/// Окнам — только нажатие и только без модального окна, а при модальном — его верхнему окну: панели снаряжения и города
/// её импульсы (`MotherPanel::GameDataUpdate`), справка — всегда. При модальном окне импульс гасится молча
/// (`ResetImpulseWithoutNotification`), игра его не видит. В катсцене и пока видно её затемнение (`IsWindowVisible(19)`)
/// без модального окна окна пропускают импульс к игре: иначе Esc, второй раз пропускающий катсцену в затемнении выхода,
/// открывал меню игры (№140).
fn handle_impulse(ev: input::ImpulseEvent, imp: &mut input::Impulses, game: &Game, level: &Level, drive: &mut Drive, hud: &mut ui::hud::Hud, menu_open: bool) -> ImpulseAsk {
    let name = ev.name();
    let msgbox = hud.msgbox_open() || drive.modal() || hud.help_open();
    let panel = hud.inventory_open();
    let modal = menu_open || msgbox || panel;
    let mut ask = ImpulseAsk::None;
    if !((drive.in_cinematic() || drive.cinema_fade_shown()) && !modal) {
        if ev.state {
            // Верхнее модальное окно — панель (не окно сообщения и не меню поверх неё).
            let to_panel = !modal || (panel && !msgbox && !menu_open);
            match name {
                "IM_UI_INVENTORY" | "IM_UI_MENUBOOK" | "IM_UI_QUESTLOG" | "IM_UI_JOURNAL" | "IM_UI_MAP" | "IM_UI_VEHICLE_INFO" | "IM_UI_BAR" | "IM_UI_ADDITIONAL_BUILDING" | "IM_UI_PICKUP_ALL" if to_panel => {
                    hud.impulse(name, drive, game);
                }
                "IM_UI_HELP" if !menu_open => hud.help_impulse(drive, game),
                "IM_UI_TOGGLE_INTERFACE" if !modal => hud.toggle_interface(),
                "IM_QUICK_SAVE" if !modal => ask = ImpulseAsk::QuickSave,
                "IM_QUICK_LOAD" if !modal => ask = ImpulseAsk::QuickLoad,
                "IM_RELOAD_WEAPON" if !modal => drive.reload_weapons(),
                // Сеть: хост ждёт игроков у выезда — Esc отменяет переезд, а не открывает меню (`drive/netpass.rs`).
                "IM_MODE_GAME_MENU" if !modal && drive.net_pass_cancel() => {}
                "IM_MODE_GAME_MENU" if !modal => ask = ImpulseAsk::GameMenu,
                _ => {}
            }
        }
        if modal {
            imp.reset(name);
            return ask;
        }
    }
    // Игре (`causeWnd == M3D_APP`).
    match name {
        "IM_GAME_ZOOM_CAMERA" if ev.state => drive.zoom_camera(ev.wheel),
        "IM_CAR_SWITCHCAMERA" if ev.state => drive.switch_camera(game),
        "IM_CINEMATIC_SKIP" if ev.state => drive.skip_cinematic(false),
        // `OnSkipCinematicMessage`: следующее сообщение — при отпускании.
        "IM_CINEMATIC_SKIP_MSG" if !ev.state => drive.skip_cinematic(true),
        // Въезд в город по гудку (`Town`: гудок у ворот).
        "IM_CAR_HORN" if ev.state => drive.horn(level),
        _ => {}
    }
    ask
}

/// Опрос импульсов езды каждый кадр (`CMiracle3d`, `view32.cpp`): гудок, переворот (`ai_turntowheels_allowed`), фары и
/// «выбраться» (разовые: импульс гасится), пауза в `GS_GAME`. Машину на внешнем пути и в катсцене клавиши не ведут.
fn take_script_bindings(drive: &Drive, imp: &mut input::Impulses) -> Option<input::Bindings> {
    let script = drive.script.as_ref()?;
    let mut sh = script.shared.borrow_mut();
    if !std::mem::take(&mut sh.bindings_changed) { return None }
    for reset in std::mem::take(&mut sh.binding_resets) {
        match reset { Some(name) => imp.unbind_reset(&name), None => imp.reset_all(true) }
    }
    Some(sh.bindings.clone())
}

fn poll_impulses(imp: &mut input::Impulses, game: &Game, drive: &mut Drive, active: bool, mode: usize) {
    if active && mode == 0 && !drive.player_on_ext_path() {
        drive.horn_held = imp.state("IM_CAR_HORN");
        let allowed = game.config_str("ai_turntowheels_allowed").is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "yes" | "1" | "true"));
        drive.turn_to_wheels = imp.state("IM_CAR_TURNTOWHEELS") && allowed;
        if imp.state("IM_CAR_LIGHTS") {
            imp.reset("IM_CAR_LIGHTS");
            drive.toggle_headlights();
        }
        if imp.state("IM_CAR_GET_OUT_OF_DIFFICULT_PLACE") {
            imp.reset("IM_CAR_GET_OUT_OF_DIFFICULT_PLACE");
            drive.request_unstuck();
        }
    } else {
        drive.horn_held = false;
        drive.turn_to_wheels = false;
    }
    if active && mode == 0 && imp.state_and_reset("IM_PAUSE") {
        drive.paused = !drive.paused;
        println!("пауза: {}", if drive.paused { "да" } else { "нет" });
    }
}

fn print_difficulty(game: &Game) {
    let d = &game.difficulty;
    let c = d.coeffs();
    println!("сложность: {} ({}), урон врагов по игроку ×{}, задержка прицела врагов {} с", c.name, d.current(), c.enemy_weapon_coeff, c.enemy_shooting_delay);
}

/// В сцене карты есть игрок, но нет его машины (`mainmenu`): машину заводит стартовый триггер карты
/// (`CreateVehicleEx` + `g_Player:AddChild`). Пробный прогон первого шага скриптов узнаёт, какую и где, —
/// с неё бой и начинается, а когда настоящие скрипты заведут её снова, бой возьмёт её себе
/// (`Drive::spawn_scripted`). Случайности скриптов повторяются от запуска к запуску, поэтому машина та же.
fn script_player(game: &Game, level: &Level) -> Option<level::PlayerStart> {
    let map_dir = game.root.join("data/maps").join(&level.name);
    let world = world::World::load(game, &map_dir, &level.name, level.terrain.world_size());
    world.player?;
    let mut script = script::Script::new(&game.root, world, &map_dir).ok()?;
    let mut inside = std::collections::HashSet::new();
    script.cinematic(physics::STEP);
    script.update(physics::STEP, &[], &mut inside);
    let sh = script.shared.borrow();
    let e = sh.world.player_vehicle().and_then(|v| sh.world.get(v))?;
    println!("машина игрока — от скрипта карты: {} у {:.0} {:.0}", e.prototype, e.pos.x, e.pos.z);
    Some(level::PlayerStart { headlights: false, prototype: e.prototype.clone(), pos: e.pos, rot: e.rot, belong: e.belong, name: e.name.clone(), parts: Vec::new(), health: None, wreck: None, absent: Vec::new(), absent_wheels: Vec::new(), id: Some(e.id), anims: Vec::new(), actions: Default::default(), groups: Vec::new(), durability: Vec::new(), path: None, motion: None })
}

/// Карта к бою: без машины игрока в сцене она берётся у скриптов карты (`script_player`).
fn prepare_level(game: &Game, level: &mut Level) {
    if level.player.is_none() {
        level.player = script_player(game, level);
    }
}

/// Итог скриптов после прогона: что сработало, ошибки, чего не хватило.
/// Переезд (`/nextmap` после затемнения, `LoadMap` связанной карты): заставка карты, новая карта, её
/// рендер на том же устройстве и бой, в который `carry` приносит скрипты и игрока.
fn next_map(game: &Game, renderer: &mut Renderer, carry: drive::Carry, fog: (f32, f32)) -> Result<(Level, Drive)> {
    let started = Instant::now();
    let name = carry.passage.map.clone();
    if let Some(s) = ui::splash::image(game, &name) {
        println!("заставка: {s}");
    }
    // Посещённая карта (в этой игре или в загруженном сейве): её сцена — записанная при отъезде (`LoadVisitedMap`).
    let map_dir = game.root.join("data/maps").join(&name);
    let mut carry = carry;
    let saved_scene = carry.script.take_saved_map(&name);
    let revisit = saved_scene.is_some();
    carry.revisit = revisit;
    if let Some(scene) = saved_scene {
        level::set_scene(&map_dir, Some(level::visited_scene(game, &map_dir, scene)));
    }
    let loaded = Level::load(game, &name).with_context(|| format!("карта {name}"));
    if revisit && loaded.is_err() {
        level::set_scene(&map_dir, None);
    }
    let mut level = loaded?;
    // В сцене карты нет игрока (`r3m1`): его заводит сцена (`CreateNewObject("player")`), а машина —
    // та, что приехала.
    if level.player.is_none() {
        if let Some(p) = carry.passed.as_ref() {
            let car = p.entities.iter().find(|e| matches!(e.kind, world::Kind::Vehicle(_)) && e.parent == Some(p.player));
            level.player = car.map(|e| level::PlayerStart { headlights: false, prototype: e.prototype.clone(), pos: e.pos, rot: e.rot, belong: e.belong, name: e.name.clone(), parts: Vec::new(), health: None, wreck: None, absent: Vec::new(), absent_wheels: Vec::new(), id: Some(e.id), anims: Vec::new(), actions: Default::default(), groups: Vec::new(), durability: Vec::new(), path: None, motion: None });
        }
    }
    *renderer = renderer.for_level(game, &level, fog)?;
    stage_world();
    let mut drive = Drive::new(game, &level, renderer, None, &drive::Outfit::default()).ok_or_else(|| anyhow::anyhow!("на карте {name} нет машины игрока"))?;
    stage_init();
    drive.start_scripts_with(game, &level, Some(carry));
    if revisit {
        level::set_scene(&map_dir, None);
    }
    // Машина игрока — сразу та, что приехала (до первого шага: по ней считаются сила для поручений
    // городов и вид машины в интерфейсе).
    drive.sync(game, &mut level, renderer);
    println!("карта {name} загружена за {:.2} с", started.elapsed().as_secs_f32());
    Ok((level, drive))
}

/// Состояние игрока для проверки переезда: карта, место и курс, деньги, машина, груз, квестовые
/// предметы, взятые квесты, игровое время.
/// Сила вмятин боя по настройкам «Деформации машин» (`Drive::deform`): 0 — выключена.
fn deform_power(s: &settings::Settings) -> f32 {
    if s.deform { s.deform_power as f32 / 100.0 } else { 0.0 }
}

fn print_player_state(drive: &Drive, level: &Level, what: &str) {
    let place = drive.physics.car_transform(&drive.player.car);
    let (p, f) = (place.w_axis, place.z_axis);
    println!("{what}: карта {}, место {:.1} {:.1} {:.1}, курс {:.0}", level.name, p.x, p.y, p.z, f.x.atan2(f.z).to_degrees().rem_euclid(360.0));
    let Some(script) = drive.script.as_ref() else { return };
    let sh = script.shared.borrow();
    let w = &sh.world;
    let player = w.player.and_then(|p| w.get(p));
    let vehicle = w.player_vehicle();
    println!(
        "  деньги {}, машина {} (номер {}), здоровье {:.0} из {:.0}, топливо {:.1}, фары {}",
        player.map_or(0, |p| p.money),
        vehicle.and_then(|v| w.get(v)).map_or("—", |e| e.prototype.as_str()),
        vehicle.unwrap_or(-1),
        drive.player.health,
        drive.player.max_health,
        drive.player.car.fuel,
        if drive.player.headlights() { "вкл" } else { "выкл" }
    );
    let parts = vehicle.map(|v| w.parts_of(v)).unwrap_or_default();
    let mut slots: Vec<String> = parts.iter().filter_map(|(slot, &o)| Some(format!("{slot}={}", w.get(o)?.prototype))).collect();
    slots.sort();
    println!("  части: {}", slots.join(" "));
    let cargo: Vec<String> = vehicle.and_then(|v| w.repos.get(&v)).map_or(Vec::new(), |r| r.items.iter().filter_map(|it| w.get(it.obj).map(|e| e.prototype.clone())).collect());
    println!("  груз ({}): {}", cargo.len(), cargo.join(" "));
    println!("  квестовые предметы: {}", w.quest_items.join(" "));
    let [h, m, d, mo, y] = w.time.list();
    println!("  игровое время {h:02}:{m:02} {d}.{mo}.{y}");
    for l in sh.levels.dump(&w.level_name).lines() {
        println!("  {l}");
    }
    drop(sh);
    let q = &script.quests;
    let n = q.quests.list.len() as i32;
    let name = |i: i32| q.quests.list.get(i as usize).map_or(String::new(), |x| x.name.clone());
    let taken: Vec<String> = (0..n).filter(|&i| q.state(i).is_some_and(|s| s.taken && s.status == quests::Status::NotComplete)).map(name).collect();
    let failed: Vec<String> = (0..n).filter(|&i| q.state(i).is_some_and(|s| s.status == quests::Status::Failed)).map(name).collect();
    println!("  взятые квесты ({}): {}", taken.len(), taken.join(" "));
    if !failed.is_empty() {
        println!("  проваленные квесты ({}): {}", failed.len(), failed.join(" "));
    }
}

fn print_scripts(drive: &Drive) {
    let Some(script) = &drive.script else { return };
    let sh = script.shared.borrow();
    let r = &sh.report;
    let fired: Vec<String> = r.fired.iter().map(|(n, c)| format!("{n}×{c}")).collect();
    println!("триггеры сработали: {}", fired.join(", "));
    println!("скрипты поставили: построек {}, машин {}", drive.placed, drive.spawned_cars);
    for e in r.errors.iter().take(10) {
        println!("  ошибка скрипта: {e}");
    }
    let mut missing: Vec<String> = r.missing.iter().map(|(n, c)| format!("{n}×{c}")).collect();
    missing.extend(r.missing_methods.iter().map(|(n, c)| format!("{n}×{c}")));
    if !missing.is_empty() {
        println!("скриптам не хватило ({}): {}", missing.len(), missing.iter().take(20).cloned().collect::<Vec<_>>().join(", "));
    }
}

/// Журнал после прогона: взятые квесты, точки маршрута, история, книги; открытые окна журнала.
fn print_journal(drive: &Drive, hud: &ui::hud::Hud) {
    let Some(script) = &drive.script else { return };
    script.with_journal(|j, ctx| {
        let name = |id: i32| {
            if journal::is_dynamic(id) {
                return ctx.world.dynamic.quests.get(&(id - journal::DYNAMIC)).map_or(String::new(), |q| format!("поручение {} ({})", q.id, q.kind.suffix()));
            }
            ctx.quests.quests.list.get(id as usize).map_or(String::new(), |q| q.name.clone())
        };
        let taken: Vec<String> = j.taken.iter().map(|&id| format!("{}{}", name(id), match journal::unify(ctx.quests, id) {
            Some(journal::Unify::Complete) => " (выполнен)",
            Some(journal::Unify::Failed) => " (провален)",
            _ => "",
        })).collect();
        println!("журнал: взято {}: {}", taken.len(), taken.join(", "));
        // Динамические квесты (поручения городов): вид, наниматель, цель, награда, состояние.
        for q in ctx.world.dynamic.quests.values() {
            let hunt = if q.kind == dynquests::Type::Hunt && q.time_passed >= 0.0 { format!(", охота {:.0} с, убито {}", q.time_passed, q.frags) } else { String::new() };
            let info = if q.status == dynquests::Status::Processing { if j.dynamic.contains_key(&q.id) { ", в журнале" } else { ", НЕТ в журнале" } } else { "" };
            println!("  поручение {} {}: {} -> {}, награда {}, {:?}{hunt}{info}", q.id, q.kind.suffix(), q.hirer_name, q.target_name, q.reward, q.status);
        }
        for np in j.points.values() {
            let at = j.point_coordinate(ctx, np).map_or("нет места".to_string(), |p| format!("{:.0} {:.0} {:.0}", p.x, p.y, p.z));
            println!("  метка {:?} на {}: {} — {at}", np.kind, np.level, np.quest.map_or("своя".to_string(), name));
        }
        if !j.history.is_empty() || !j.books.is_empty() {
            println!("  история: {:?}; книги: {:?}", j.history.iter().map(|h| h.0.as_str()).collect::<Vec<_>>(), j.books.iter().map(|b| b.0.as_str()).collect::<Vec<_>>());
        }
    });
    if let Some(d) = hud.inventory.as_ref().map(|i| i.journal_dump()).filter(|_| hud.inventory_open()) {
        print!("{d}");
    }
    if let Some(d) = hud.inventory.as_ref().map(|i| i.map_dump(&hud.ui)).filter(|_| hud.inventory_open()) {
        print!("{d}");
    }
}

/// Номер ответа по клавише ряда цифр (`OnKey`: сканкоды 2…11 — клавиши 1…9 и 0).
fn digit(code: KeyCode) -> Option<usize> {
    let keys = [KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3, KeyCode::Digit4, KeyCode::Digit5, KeyCode::Digit6, KeyCode::Digit7, KeyCode::Digit8, KeyCode::Digit9, KeyCode::Digit0];
    keys.iter().position(|&k| k == code)
}


/// Команды консоли, которые есть в движке: свои консоли (`ConsoleImp::conCommands`) и игры (`Application`,
/// `CMiracle3d`: выход, карта, переезд, сейвы, постэффект).
const CONSOLE_COMMANDS: [&str; 17] = ["conClear", "conDump", "conCVarList", "conCmdList", "conDebug", "conExec", "conScript", "quit", "exit", "map", "nextmap", "load", "save", "g_postEffectReload", "g_postEffect", "g_postEffectSetParam", "g_postEffectKill"];

/// Консоль игры: команды, переменные — строки `config.cfg` (имена как в файле, по порядку `strcmp`, как
/// `RegisterCVar`), их значения при запуске, доля экрана `consoleScreenSize`.
fn new_console(game: &Game, allowed: bool) -> console::Console {
    let mut c = console::Console::new(allowed, game.config_f32("consoleScreenSize", 0.5));
    c.commands = CONSOLE_COMMANDS.iter().map(|s| s.to_string()).collect();
    if let Ok(bytes) = std::fs::read(game.root.join("data/config.cfg")) {
        for line in encoding_rs::WINDOWS_1251.decode(&bytes).0.lines() {
            if let Some((name, value)) = line.split_once('=') {
                let name = name.trim();
                if !name.is_empty() && !name.starts_with(['<', '/']) && !c.cvars.iter().any(|v| v == name) {
                    c.cvars.push(name.to_string());
                    c.defaults.insert(name.to_string(), value.trim().trim_matches('"').to_string());
                }
            }
        }
    }
    c.cvars.sort();
    c
}

/// Что консоль просит у игры (то, что делает не она): выход, карта заново, переезд, сейв.
#[derive(Debug)]
enum ConsoleAct {
    Quit,
    Map(String),
    NextMap(String),
    Load(String),
    Save(String),
    /// Команды постэффектов (`g_postEffect…`, `CMiracle3d::HandleConsoleCommand` 4128–4131): их исполняет рендер.
    Post(PostCmd),
}

#[derive(Debug)]
enum PostCmd {
    Ask(posteffects::Ask),
    /// `g_postEffectSetParam имя` без значения — показать.
    Get(String),
}

/// Что постэффекты помнят между кадрами: окно урона (`IgrokaMochatWnd`) и было ли меню игры с плёнкой.
#[derive(Default)]
struct PostWatch {
    damage: posteffects::DamageWatch,
    menu_film: bool,
    /// Экран гибели (`Dead`) уже запущен, игрок всё ещё мёртв.
    dead_screen: bool,
}

/// Постэффекты кадра: просьбы боя (погода, город, гибель — в порядке вызовов), окна урона и меню игры
/// (`OnChangeGameMenuMode`: `BWFadeIn`/`BWFadeOut`, после гибели — нет) — менеджеру, потом ход моделей к часам `now`, мс.
fn post_frame(renderer: &mut Renderer, camera: &Camera, drive: Option<&mut Drive>, menu_film: bool, blur_view: bool, watch: &mut PostWatch, now: u32) {
    renderer.shake.camera_origin = camera.pos;
    renderer.driving_velocity = Vec3::ZERO;
    let mut asks = Vec::new();
    let mut dead = false;
    if let Some(d) = drive {
        for (at, radius, damage) in d.shake_events.drain(..) {
            renderer.shake.touch(at, radius, damage, now);
        }
        dead = d.game_over;
        if blur_view && !menu_film && !dead && !d.paused && d.camera_mode != drive::CameraMode::Fly
            && !d.in_cinematic() && d.in_town.is_none() && !d.modal()
        {
            renderer.driving_velocity = d.physics.car_velocity(&d.player.car);
        }
        asks.append(&mut d.post_asks);
        watch.damage.frame(d.player_hits.iter().map(|h| (h.seq, h.kind, h.damage, h.from.is_some())), &mut asks);
    }
    // Экран гибели держится, пока игрок мёртв: в одиночной игре меню гибели останавливает мир и новых просьб нет, а в
    // сетевой мир идёт, и погода по времени суток (`Reload` и своя последовательность) ложилась поверх `Dead` — кадр
    // выбеливался, съехавшая плёнка уезжала дальше (26.10.2026).
    if !dead {
        watch.dead_screen = false;
    } else if watch.dead_screen {
        asks.clear();
    } else if asks.iter().any(|a| matches!(a, posteffects::Ask::Add(n, _) if n == "Dead")) {
        watch.dead_screen = true;
        asks.push(posteffects::Ask::Set("FilmShift".into(), 0.0));
    }
    if menu_film != watch.menu_film {
        watch.menu_film = menu_film;
        if !dead {
            asks.extend(if menu_film { posteffects::fade_in() } else { posteffects::fade_out() });
        }
    }
    // `EXM_DEBUG_POST=1`: каждая просьба с ответом и что идёт после неё.
    let debug = std::env::var_os("EXM_DEBUG_POST").is_some() && !asks.is_empty();
    let shown = debug.then(|| format!("{asks:?}"));
    let done = renderer.post_ask(now, asks);
    renderer.post_tick(now, watch.dead_screen);
    renderer.shake.update(now);
    if let Some(s) = shown {
        println!("постэффекты {:.2} с: {s} → {done:?}, идут {:?}", now as f32 / 1000.0, renderer.post.running());
    }
}

/// Команда постэффектов консоли — рендеру, ответ — в консоль словами оригинала.
fn post_console(c: &mut console::Console, renderer: &mut Renderer, now: u32, cmd: PostCmd) {
    match cmd {
        PostCmd::Get(name) => match renderer.post.get(&name) {
            Some(v) => c.print(&format!("{name} = {v}\n")),
            None => c.print(&format!("Param {name} not exist\n")),
        },
        PostCmd::Ask(ask) => {
            let done = renderer.post_ask(now, [ask.clone()]).first().copied().unwrap_or(false);
            match ask {
                posteffects::Ask::Add(name, _) if !done => c.print(&format!("there is no effect with name '{name}'\n")),
                posteffects::Ask::Kill(name) if !done => c.print(&format!("there is no effect with name '{name}' or effect not running\n")),
                posteffects::Ask::Set(name, v) => c.print(&if done { format!("{name} set to {v}\n") } else { format!("Param {name} not exist\n") }),
                _ => {}
            }
        }
    }
}

/// Просьбы скриптов к консоли (`g_Console`): вывод, строки как набранные, команды, открыть, очистить, размер.
fn console_script_io(console: &mut console::Console, drive: Option<&Drive>) {
    let Some(script) = drive.and_then(|d| d.script.as_ref()) else { return };
    let io = std::mem::take(&mut script.shared.borrow_mut().console);
    if io.clear {
        console.clear();
    }
    if let Some(s) = io.screen {
        console.set_screen(s);
    }
    if let Some(open) = io.toggle {
        console.set_open(open);
    }
    for s in io.out {
        console.print(&s);
    }
    for l in io.input {
        console.input_line(&l);
    }
    for c in io.commands {
        console.input_line(&c);
    }
}

/// Строка консоли (`ProcessInputChar` по `Enter`): с `/` или `\` — команда или переменная (`executeCommand`), иначе —
/// Lua (`executeScriptCommand`, ошибка — в вывод). `game` — `None` в прогоне: переменные там только смотрятся.
fn console_run(c: &mut console::Console, line: &str, game: Option<&mut Game>, drive: Option<&mut Drive>) -> Option<ConsoleAct> {
    let script = drive.as_ref().and_then(|d| d.script.as_ref());
    if !line.starts_with(['\\', '/']) {
        match script {
            Some(script) => {
                if let Err(e) = script.exec_console(line) {
                    c.print(&format!("{e}\n"));
                }
            }
            None => c.print(&format!("{}\n", strings::tr("console.no_scripts"))),
        }
        return None;
    }
    let tokens: Vec<&str> = line[1..].split(' ').filter(|t| !t.is_empty()).collect();
    let Some(&name) = tokens.first() else {
        c.print("No command or variable found\n");
        return None;
    };
    // Одно слово после команды (`NumOfTokens == 2`).
    let arg = tokens.get(1).copied().filter(|_| tokens.len() == 2);
    let root = game.as_ref().map(|g| g.root.clone());
    let at_root = |file: &str| root.as_ref().map_or_else(|| PathBuf::from(file), |r| r.join(file.replace('\\', "/")));
    match name {
        "conClear" => c.clear(),
        "conDump" => match arg {
            Some(file) => {
                if std::fs::write(at_root(file), c.dump()).is_ok() {
                    c.print(&format!("Dumped console text to file {file}\n"));
                } else {
                    c.print(&format!("Failed write file {file}\n"));
                }
            }
            None => c.print("Usage: /conDump <file_name>\n"),
        },
        "conCVarList" => {
            for v in c.cvars.clone() {
                c.print(&format!("{v}\n"));
            }
        }
        "conCmdList" => {
            for v in c.commands.clone() {
                c.print(&format!("{v}\n"));
            }
        }
        "conDebug" => match arg.map(str::to_ascii_lowercase).as_deref() {
            Some("on") => c.notify = true,
            Some("off") => c.notify = false,
            _ => c.print("Usage: /conDebug on|off\n"),
        },
        // Строки файла — как набранные; ведущие пробелы пропускаются, `#` — примечание. Файл — в кодировке
        // windows-1251, если не начат меткой UTF-8.
        "conExec" => match arg {
            Some(file) => match std::fs::read(at_root(file)) {
                Ok(bytes) => {
                    let text = match bytes.strip_prefix(b"\xEF\xBB\xBF") {
                        Some(b) => String::from_utf8_lossy(b).into_owned(),
                        None => encoding_rs::WINDOWS_1251.decode(&bytes).0.into_owned(),
                    };
                    for l in text.lines() {
                        let l = l.trim_start_matches([' ', '\t']);
                        if l.starts_with('#') {
                            continue;
                        }
                        for ch in l.chars() {
                            c.key(console::Key::Char(ch), &mut |_| None);
                        }
                        c.key(console::Key::Enter, &mut |_| None);
                    }
                }
                Err(_) => c.print(&format!("Could not run file {file}\n")),
            },
            None => c.print("Usage: /conExec <filename>\n"),
        },
        "conScript" => match (arg, script) {
            (Some(file), Some(script)) => {
                if let Err(e) = script.exec_console_file(file) {
                    c.print(&format!("{e}\n"));
                }
            }
            (Some(_), None) => c.print(&format!("{}\n", strings::tr("console.no_scripts"))),
            _ => c.print("Usage: /conScript <filename>\n"),
        },
        "quit" | "exit" => return Some(ConsoleAct::Quit),
        // NOTE: у оригинала подсказки `/map` и `/nextmap` перепутаны местами.
        "map" => match arg {
            Some(m) => return Some(ConsoleAct::Map(m.to_string())),
            None => c.print("Usage: /nextmap <map_name>\n"),
        },
        "nextmap" => match arg {
            Some(m) => return Some(ConsoleAct::NextMap(m.to_string())),
            None => c.print("Usage: /map <map_name>\n"),
        },
        "load" => match arg {
            Some(f) => return Some(ConsoleAct::Load(f.to_string())),
            None => c.print("Usage: /load <file_name>\n"),
        },
        "save" => match arg {
            Some(f) => return Some(ConsoleAct::Save(f.to_string())),
            None => c.print("Usage: /save <file_name>\n"),
        },
        "g_postEffectReload" => return Some(ConsoleAct::Post(PostCmd::Ask(posteffects::Ask::Reload))),
        "g_postEffect" => match tokens.get(1) {
            Some(e) => return Some(ConsoleAct::Post(PostCmd::Ask(posteffects::Ask::Add(e.to_string(), tokens.get(2).and_then(|v| v.parse().ok()).unwrap_or(0.0))))),
            None => c.print("input name of effect\n"),
        },
        "g_postEffectSetParam" => match (tokens.get(1), tokens.get(2), tokens.len()) {
            (None, ..) => c.print("input name of param\n"),
            (Some(n), None, _) => return Some(ConsoleAct::Post(PostCmd::Get(n.to_string()))),
            (Some(n), Some(v), 3) => return Some(ConsoleAct::Post(PostCmd::Ask(posteffects::Ask::Set(n.to_string(), v.parse().unwrap_or(0.0))))),
            _ => c.print("too many parameters\n"),
        },
        "g_postEffectKill" => match tokens.get(1) {
            Some(e) => return Some(ConsoleAct::Post(PostCmd::Ask(posteffects::Ask::Kill(e.to_string())))),
            None => c.print("input name of effect\n"),
        },
        _ => {
            let Some(cvar) = c.cvars.iter().find(|v| v.as_str() == name).cloned() else {
                c.print("No command or variable found\n");
                return None;
            };
            let default = c.defaults.get(&cvar).cloned().unwrap_or_default();
            if tokens.len() > 1 {
                // Значение — остаток строки (строковые и цветовые переменные берут его целиком).
                let value = tokens[1..].join(" ");
                match game {
                    Some(g) => {
                        g.set_config(&cvar, &value);
                        // Пружину камеры катсцены катсцена держит у себя (`cinematic_spring_coeff`).
                        if let (Some(script), Ok(v)) = (script, value.parse::<f32>()) {
                            if cvar.eq_ignore_ascii_case("cinematic_spring_coeff") {
                                script.shared.borrow_mut().cine.spring = v;
                            }
                        }
                        // Скорость свободной камеры бой держит у себя (`m_cameraSpeed`).
                        if let (Some(d), Ok(v)) = (drive, value.parse::<f32>()) {
                            if cvar.eq_ignore_ascii_case("camSpeed") {
                                d.fly_speed = v;
                            }
                        }
                        c.print(&format!("{cvar} changed to \"{value}\"\n"));
                    }
                    None => c.print(&format!("{cvar}: в прогоне переменные не меняются\n")),
                }
                return None;
            }
            let value = game.as_ref().and_then(|g| g.config_str(&cvar).map(str::to_string)).unwrap_or_else(|| default.clone());
            c.print(&format!("\"{cvar}\" = \"{value}\" default: \"{default}\"\n"));
        }
    }
    None
}

/// Клавиша — строке ввода консоли (коды клавиш `ProcessInputChar`: `Ctrl` — слово, копирование, вставка, `Ctrl+Tab`).
fn console_key(code: KeyCode, ctrl: bool, shift: bool) -> Option<console::Key> {
    use console::Key;
    Some(match code {
        KeyCode::Enter | KeyCode::NumpadEnter => Key::Enter,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Delete => Key::Delete,
        KeyCode::ArrowLeft if ctrl => Key::WordLeft,
        KeyCode::ArrowRight if ctrl => Key::WordRight,
        KeyCode::ArrowLeft => Key::Left,
        KeyCode::ArrowRight => Key::Right,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::ArrowUp => Key::Up,
        KeyCode::ArrowDown => Key::Down,
        KeyCode::Escape => Key::Clear,
        KeyCode::Tab if ctrl => Key::CtrlTab,
        KeyCode::Tab => Key::Tab,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::KeyC if ctrl => Key::Copy,
        KeyCode::Insert if ctrl => Key::Copy,
        KeyCode::KeyV if ctrl => Key::Paste,
        KeyCode::Insert if shift => Key::Paste,
        _ => return None,
    })
}
