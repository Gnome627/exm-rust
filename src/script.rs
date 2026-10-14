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
    /// Чем вызван (`GetCallObjName`) и счётчик (`IncCount`).
    pub call_obj: String,
    pub count: i32,
}

/// Общие данные скриптов и движка: реестр объектов, триггеры, сводка.
pub struct Shared {
    pub world: World,
    pub triggers: Vec<Trigger>,
    pub report: Report,
    /// Скрипт запустил катсцену: её пока нет, поэтому она сразу «кончается».
    pub cinematic: bool,
}

type Rcs = Rc<RefCell<Shared>>;

/// Объект движка в Lua: объект сцены или глобальный объект (`GET_GLOBAL_OBJECT`).
#[derive(Clone)]
enum Handle {
    Entity(i32),
    Global(String),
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
    let s = shared(lua);
    macro_rules! f {
        ($body:expr) => {
            lua.create_function($body)
        };
    }
    match (&handle, key) {
        // Контейнер объектов (`ObjContainer`).
        (Handle::Global(g), "GetEntityByObjName") if g == "g_ObjContainer" => f!(move |lua, (_, name): (Value, mlua::String)| {
            let id = shared(lua).borrow().world.find(&text(&name.as_bytes()));
            object(lua, id)
        }),
        (Handle::Global(g), "GetEntityByObjId") if g == "g_ObjContainer" => f!(move |lua, (_, id): (Value, i32)| {
            let alive = shared(lua).borrow().world.get(id).is_some_and(|e| e.alive);
            object(lua, alive.then_some(id))
        }),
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
            });
            sh.world.created.push(id);
            Ok(id)
        }),
        (Handle::Global(g), "SetGameTime") if g == "g_ObjContainer" => f!(move |lua, (_, t): (Value, Variadic<f32>)| {
            shared(lua).borrow_mut().world.game_time = t.to_vec();
            Ok(())
        }),
        // Уровень.
        (Handle::Global(g), "GetLevelName") if g == "CurrentLevel" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.level_name.clone())),
        (Handle::Global(g), "GetLandSize") if g == "CurrentLevel" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.level_size / 32.0)),

        // Объект сцены.
        (Handle::Entity(id), _) => {
            let id = *id;
            let class = s.borrow().world.get(id).map(|e| e.class.clone()).unwrap_or_default();
            match key {
                "GetName" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).map(|e| e.name.clone()))),
                "GetId" => f!(move |_, _: Value| Ok(id)),
                "GetPrototypeName" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).map(|e| e.prototype.clone()))),
                "GetClassName" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).map(|e| e.class.clone()))),
                "GetBelong" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).map(|e| e.belong))),
                "SetBelong" => f!(move |lua, (_, b): (Value, i32)| {
                    if let Some(e) = shared(lua).borrow_mut().world.get_mut(id) {
                        e.belong = b;
                    }
                    Ok(())
                }),
                "GetPosition" => f!(move |lua, _: Value| {
                    let pos = shared(lua).borrow().world.get(id).map(|e| e.pos);
                    match pos {
                        Some(p) => vector(lua, p),
                        None => Ok(Value::Nil),
                    }
                }),
                "SetPosition" | "SetGamePositionOnGround" => f!(move |lua, (_, v): (Value, Value)| {
                    if let Some(p) = read_vector(&v) {
                        let s = shared(lua);
                        let mut sh = s.borrow_mut();
                        if let Some(e) = sh.world.get_mut(id) {
                            e.pos = p;
                        }
                        sh.world.commands.push(Command::SetPosition(id, p));
                    }
                    Ok(())
                }),
                "GetSize" => f!(move |lua, _: Value| {
                    let size = shared(lua).borrow().world.get(id).map_or(Vec3::ONE, |e| e.size);
                    vector(lua, size)
                }),
                "AddChild" => f!(move |lua, (_, child): (Value, AnyUserData)| {
                    if let Handle::Entity(c) = *child.borrow::<Handle>()? {
                        shared(lua).borrow_mut().world.adopt(id, c);
                    }
                    Ok(())
                }),
                "GetRotation" => f!(move |lua, _: Value| {
                    let r = shared(lua).borrow().world.get(id).map_or(Quat::IDENTITY, |e| e.rot);
                    let ctor: Function = lua.globals().get("Quaternion")?;
                    ctor.call::<Value>((r.x, r.y, r.z, r.w))
                }),
                "SetRotation" => f!(move |lua, (_, q): (Value, Value)| {
                    if let Value::Table(t) = q {
                        let get = |k: &str, i: i64| t.get::<f32>(k).or_else(|_| t.get::<f32>(i)).unwrap_or(0.0);
                        let r = Quat::from_xyzw(get("x", 1), get("y", 2), get("z", 3), get("w", 4));
                        // Скрипты передают и нулевой поворот — тогда остаётся прежний.
                        let Some(r) = (r.length() > 0.001 && r.is_finite()).then(|| r.normalize()) else { return Ok(()) };
                        let s = shared(lua);
                        let mut sh = s.borrow_mut();
                        if let Some(e) = sh.world.get_mut(id) {
                            e.rot = r;
                        }
                        sh.world.commands.push(Command::SetRotation(id, r));
                    }
                    Ok(())
                }),
                "SetModelName" | "SetSgNode" => f!(move |lua, (_, m): (Value, mlua::String)| {
                    if let Some(e) = shared(lua).borrow_mut().world.get_mut(id) {
                        e.model = Some(text(&m.as_bytes()).to_ascii_lowercase());
                    }
                    Ok(())
                }),
                "SetScale" => f!(move |lua, (_, k): (Value, f32)| {
                    if let Some(e) = shared(lua).borrow_mut().world.get_mut(id) {
                        e.scale = k;
                    }
                    Ok(())
                }),
                // Раскраски из сцены пока нет (долг `Skin`) — случайная тоже не выбирается.
                "SetRandomSkin" | "SetSkin" => f!(move |_, _: Variadic<Value>| Ok(())),
                "GetRadius" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).map(|e| e.radius))),
                "IsAlive" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).is_some_and(|e| e.alive))),
                "GetParent" => f!(move |lua, _: Value| {
                    let parent = shared(lua).borrow().world.get(id).and_then(|e| e.parent);
                    object(lua, parent)
                }),
                "GetHealth" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).and_then(|e| e.health).map(|h| h.0))),
                "GetMaxHealth" => f!(move |lua, _: Value| Ok(shared(lua).borrow().world.get(id).and_then(|e| e.health).map(|h| h.1))),
                "SetHealth" => f!(move |lua, (_, h): (Value, f32)| {
                    shared(lua).borrow_mut().world.commands.push(Command::SetHealth(id, h));
                    Ok(())
                }),
                "Remove" => f!(move |lua, _: Value| {
                    let s = shared(lua);
                    let mut sh = s.borrow_mut();
                    if let Some(e) = sh.world.get_mut(id) {
                        e.alive = false;
                    }
                    sh.world.commands.push(Command::Kill(id));
                    Ok(())
                }),
                // Игрок.
                "GetVehicle" => f!(move |lua, _: Value| {
                    let v = shared(lua).borrow().world.player_vehicle();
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
                    if let Some(e) = shared(lua).borrow_mut().world.get_mut(id) {
                        e.money += m;
                    }
                    Ok(())
                }),
                // Переменные триггера (`Trigger::SetVar`, `Var`): любое значение Lua по имени.
                "SetVar" => lua.load("return function(self, k, v) local t = __TriggerVars[self:GetId()] or {}; __TriggerVars[self:GetId()] = t; t[k] = v end").set_name("SetVar").eval(),
                "Var" => lua.load("return function(self, k) local t = __TriggerVars[self:GetId()]; return t and t[k] end").set_name("Var").eval(),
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
                        let t = &mut sh.triggers[i];
                        Ok(match key.as_str() {
                            "Activate" => {
                                activate(t, clock);
                                Value::Nil
                            }
                            "Deactivate" => {
                                t.state = State::Off;
                                t.count = 0;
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
                _ => missing(lua, &if class.is_empty() { "Obj".to_string() } else { class }, key),
            }
        }
        (Handle::Global(g), "PrintF" | "Print") if g == "console" => f!(move |_, (_, args): (Value, Variadic<Value>)| {
            let parts: Vec<String> = args
                .iter()
                .map(|v| match v {
                    Value::String(s) => text(&s.as_bytes()),
                    other => other.to_string().unwrap_or_default(),
                })
                .collect();
            println!("lua: {}", parts.join(" "));
            Ok(())
        }),
        (Handle::Global(g), _) => missing(lua, g, key),
    }
}

/// Метода нет: записать в сводку и вернуть пустую функцию.
fn missing(lua: &Lua, class: &str, key: &str) -> mlua::Result<Function> {
    *shared(lua).borrow_mut().report.missing_methods.entry(format!("{class}:{key}")).or_default() += 1;
    lua.create_function(|_, _: Variadic<Value>| Ok(Value::Nil))
}

/// Включить триггер (`Trigger::Activate`): ждёт событий, таймер отсчитывается заново.
fn activate(t: &mut Trigger, clock: f64) {
    if t.has_script {
        t.state = State::Wait;
        t.due = clock + t.period.unwrap_or(0.0) as f64;
    }
}

/// Векторы — таблицы с полями `x, y, z`, как их читают скрипты (`pos.x`).
const PRELUDE: &str = r#"
__TriggerVars = {}
function __iter(t) if type(t) == "table" then return next, t, nil end return t end
local VectorMeta = {}
VectorMeta.__index = VectorMeta
VectorMeta.__add = function(a, b) return CVector(a.x + b.x, a.y + b.y, a.z + b.z) end
VectorMeta.__sub = function(a, b) return CVector(a.x - b.x, a.y - b.y, a.z - b.z) end
VectorMeta.__mul = function(a, b)
    if type(a) == "number" then return CVector(b.x * a, b.y * a, b.z * a) end
    if type(b) == "number" then return CVector(a.x * b, a.y * b, a.z * b) end
    return a.x * b.x + a.y * b.y + a.z * b.z
end
VectorMeta.__unm = function(a) return CVector(-a.x, -a.y, -a.z) end
VectorMeta.__tostring = function(a) return "(" .. a.x .. ", " .. a.y .. ", " .. a.z .. ")" end
function VectorMeta:length() return math.sqrt(self.x * self.x + self.y * self.y + self.z * self.z) end
function Quaternion(x, y, z, w)
    if type(x) == "table" then x, y, z, w = x.x or x[1], x.y or x[2], x.z or x[3], x.w or x[4] end
    return { x = x or 0, y = y or 0, z = z or 0, w = w or 1 }
end
function CVector(x, y, z)
    if type(x) == "table" then x, y, z = x.x or x[1], x.y or x[2], x.z or x[3] end
    return setmetatable({ x = x or 0, y = y or 0, z = z or 0 }, VectorMeta)
end
"#;

pub struct Script {
    pub lua: Lua,
    root: PathBuf,
    pub shared: Rcs,
}

impl Script {
    /// Lua с загруженными скриптами игры (`core.lua`, затем `server.lua`) и триггерами карты.
    pub fn new(root: &Path, world: World, map_dir: &Path) -> Result<Self> {
        let lua = Lua::new();
        let shared = Rc::new(RefCell::new(Shared { world, triggers: Vec::new(), report: Report::default(), cinematic: false }));
        lua.set_app_data(shared.clone());
        let mut script = Script { lua, root: root.to_path_buf(), shared };
        script.install().map_err(|e| anyhow::anyhow!("{e}"))?;
        script.run_file("data\\scripts\\core.lua");
        // Окна интерфейса заводит менеджер интерфейса (`TruxxUIManager`).
        script.run_file("data\\scripts\\GuiObjects.lua");
        script.run_file("data\\scripts\\server.lua");
        script.load_triggers(map_dir);
        Ok(script)
    }

    /// Функции движка, которыми пользуются скрипты.
    fn install(&self) -> mlua::Result<()> {
        let lua = &self.lua;
        lua.load(PRELUDE).set_name("пролог").exec()?;
        let g = lua.globals();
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
            g.set(
                name,
                lua.create_function(|_, args: Variadic<Value>| {
                    let parts: Vec<String> = args
                        .iter()
                        .map(|v| match v {
                            Value::String(s) => text(&s.as_bytes()),
                            other => other.to_string().unwrap_or_else(|_| format!("{other:?}")),
                        })
                        .collect();
                    println!("lua: {}", parts.join("\t"));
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
                lua.create_userdata(Handle::Global(name)).map(Value::UserData)
            })?,
        )?;
        // Катсцена — глобальный объект; пока её нет, его методы только отмечаются в сводке.
        g.set("GetCinematic", lua.create_function(|lua, _: Variadic<Value>| lua.create_userdata(Handle::Global("Cinematic".into())))?)?;
        // Катсцен пока нет: запущенная катсцена сразу кончается (`GE_END_CINEMATIC`).
        for name in ["StartCinematic", "Fly", "FlyAround", "FlyLinked"] {
            g.set(
                name,
                lua.create_function(|lua, _: Variadic<Value>| {
                    shared(lua).borrow_mut().cinematic = true;
                    Ok(())
                })?,
            )?;
        }
        Ok(())
    }

    pub fn run_file(&self, path: &str) {
        run_file(&self.lua, &self.root, path);
    }

    /// Триггеры карты из `triggers.xml`: каждый скрипт становится функцией `trigger<Имя>`, сам
    /// триггер — объектом сцены с этим именем.
    fn load_triggers(&mut self, map_dir: &Path) {
        let Ok(doc) = xml::load(&map_dir.join("triggers.xml")) else { return };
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
                call_obj: String::new(),
                count: 0,
            };
            for e in t.children_named("event") {
                let id = e.attr("eventid").unwrap_or("").trim().to_string();
                if id == "GE_TIME_PERIOD" {
                    trigger.period = Some(e.attr_f32("timeout").unwrap_or(0.0));
                } else {
                    trigger.events.push((id, e.attr("ObjName").unwrap_or("").to_string()));
                }
            }
            if let Some(body) = t.child("script").map(|s| encoding_rs::WINDOWS_1251.encode(&s.text).0.into_owned()) {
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
            });
            sh.triggers.push(trigger);
        }
    }

    /// Шаг скриптов: время, события, срабатывание триггеров (`Trigger::OnEvent`, `Update`).
    /// `deaths` — имена объектов, погибших на этом шаге.
    pub fn update(&mut self, dt: f32, deaths: &[String], inside: &mut HashSet<(i32, i32)>) {
        let mut due = Vec::new();
        {
            let mut sh = self.shared.borrow_mut();
            let first = sh.world.clock == 0.0;
            sh.world.clock += dt as f64;
            let clock = sh.world.clock;
            let cinematic = std::mem::take(&mut sh.cinematic);
            // Кто где: машины в локациях (`GE_OBJECT_ENTERS_LOCATION` и соседние события).
            let movers: Vec<(i32, Vec3)> = sh.world.entities.iter().filter(|e| e.alive && matches!(e.kind, Kind::Vehicle(Some(_)))).map(|e| (e.id, e.pos)).collect();
            let mut location_events: HashMap<i32, Vec<(&'static str, i32)>> = HashMap::new();
            let locations: HashSet<i32> = sh.triggers.iter().flat_map(|t| t.events.iter()).filter(|(e, _)| e.contains("LOCATION")).filter_map(|(_, o)| sh.world.find(o)).collect();
            for &loc in &locations {
                let (center, radius) = sh.world.get(loc).map(|e| (e.pos, e.radius)).unwrap_or_default();
                for &(who, at) in &movers {
                    let now_in = at.distance(center) <= radius;
                    let was_in = inside.contains(&(loc, who));
                    let list = location_events.entry(loc).or_default();
                    if now_in && !was_in {
                        list.push(("GE_OBJECT_ENTERS_LOCATION", who));
                        inside.insert((loc, who));
                    } else if !now_in && was_in {
                        list.push(("GE_OBJECT_LEAVES_LOCATION", who));
                        inside.remove(&(loc, who));
                    }
                    if now_in {
                        list.push(("GE_OBJECT_IN_LOCATION", who));
                    }
                }
            }
            let sh = &mut *sh;
            for t in sh.triggers.iter_mut() {
                if t.state != State::Wait {
                    continue;
                }
                let mut fire: Option<String> = None;
                if t.period.is_some() && clock >= t.due {
                    t.due = clock + t.period.unwrap_or(0.0) as f64;
                    fire = Some(t.name.clone());
                }
                for (event, obj) in &t.events {
                    let hit = match event.as_str() {
                        "GE_GAME_START" => first,
                        "GE_END_CINEMATIC" | "GE_SKIP_CINEMATIC" => cinematic,
                        "GE_OBJECT_DIE" | "GE_VEHICLE_WITHOUT_HEALTH" | "GE_OBJECT_DIE_SENSE" => deaths.iter().any(|d| d.eq_ignore_ascii_case(obj)),
                        e if e.contains("LOCATION") => sh.world.find(obj).and_then(|loc| location_events.get(&loc)).is_some_and(|l| l.iter().any(|(k, _)| *k == e)),
                        _ => false,
                    };
                    if hit && fire.is_none() {
                        fire = Some(obj.clone());
                    }
                }
                if let Some(by) = fire {
                    t.state = State::Action;
                    t.call_obj = by;
                }
            }
            for (i, t) in sh.triggers.iter_mut().enumerate() {
                if t.state == State::Action && t.has_script {
                    t.state = State::Wait;
                    due.push((i, t.name.clone(), t.entity));
                }
            }
        }
        for (i, name, entity) in due {
            *self.shared.borrow_mut().report.fired.entry(name.clone()).or_default() += 1;
            let result = self.lua.globals().get::<Function>(format!("trigger{name}")).and_then(|f| {
                let this = self.lua.create_userdata(Handle::Entity(entity))?;
                f.call::<()>(this)
            });
            if let Err(e) = result {
                let mut sh = self.shared.borrow_mut();
                sh.report.error(&format!("триггер {name}"), &e);
                // Ошибка выключает скрипт триггера навсегда (`m_bScriptPresent = false`).
                sh.triggers[i].has_script = false;
            }
        }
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
pub fn compat50(code: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    static RE: std::sync::OnceLock<regex::bytes::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::bytes::Regex::new(r#"\bfor(\s+[\w\s,]+\s+in\s+)([\w.]+)(\s+do\b)"#).expect("регулярное выражение"));
    re.replace_all(code, &b"for${1}__iter(${2})${3}"[..])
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
