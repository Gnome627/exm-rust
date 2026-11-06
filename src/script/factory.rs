//! Незарегистрированные экземпляры менеджеров из Kernel::New имеют собственное состояние.
//! Ссылки на объекты и матрицы, возвращённые таким экземпляром, сохраняют его контекст.
use super::*;
use mlua::ObjectLike;

struct Context {
    shared: Rcs,
    quests: Rc<crate::quests::QuestStates>,
    class: String,
    active_world: bool,
}

#[derive(Clone)]
enum Target { Global(String), Entity(Handle), Matrix(MatrixHandle) }

#[derive(Clone)]
struct Owned { context: Rc<Context>, target: Target }

fn alias(class: &str) -> String {
    for (base, name) in [("ObjContainer", "g_ObjContainer"), ("AIManager", "g_AIManager"),
        ("QuestStateManager", "g_QuestStateManager"), ("Level", "CurrentLevel"), ("RadarWnd", "Radar"),
        ("MainGameInterfaceWnd", "MainGameInterface"), ("JournalWnd", "Journal"), ("CinemaPanel", "g_CinemaPanel"),
        ("GameImpulse", "IMPULSES"), ("IConsole", "console")] {
        if api::is_kind_of(class, base) { return name.into() }
    }
    include_str!("exports.tsv").lines().filter_map(|l| l.strip_prefix("METHOD\t")?.split_once('\t')?.0.split_once(':').map(|(c, _)| c))
        .find(|owner| *owner != "Object" && api::is_kind_of(class, owner)).unwrap_or(class).into()
}

impl Owned {
    fn wrap(&self, lua: &Lua, value: Value) -> mlua::Result<Value> {
        let Value::UserData(u) = &value else { return Ok(value) };
        let target = if let Ok(h) = u.borrow::<Handle>() { Some(Target::Entity(h.clone())) }
            else if let Ok(h) = u.borrow::<MatrixHandle>() { Some(Target::Matrix(*h)) } else { None };
        match target { Some(target) => lua.create_userdata(Owned { context: self.context.clone(), target }).map(Value::UserData), None => Ok(value) }
    }

    fn call(&self, lua: &Lua, key: &str, args: Variadic<Value>) -> mlua::Result<mlua::MultiValue> {
        let main = shared(lua);
        let quests = quest_states(lua);
        let nested = Rc::ptr_eq(&main, &self.context.shared);
        if !self.context.active_world && !nested {
            let next = main.borrow().world.entities.len();
            self.context.shared.borrow_mut().world.pad_ids(next);
        }
        if self.context.active_world && !nested {
            std::mem::swap(&mut main.borrow_mut().world, &mut self.context.shared.borrow_mut().world);
            self.context.shared.borrow_mut().terrain = main.borrow().terrain.clone();
        }
        lua.set_app_data(self.context.shared.clone());
        lua.set_app_data(self.context.quests.clone());
        let result = (|| {
            let mut values = Vec::new();
            for v in args {
                if let Value::UserData(u) = &v {
                    if let Ok(h) = u.borrow::<Owned>() {
                        if !Rc::ptr_eq(&h.context, &self.context) { return Err(mlua::Error::runtime("Objects belong to different containers")) }
                        values.push(match &h.target {
                            Target::Entity(h) => Value::UserData(lua.create_userdata(h.clone())?),
                            Target::Matrix(h) => Value::UserData(lua.create_userdata(*h)?), _ => v.clone(),
                        });
                        continue;
                    }
                }
                values.push(v);
            }
            let f = match &self.target {
                Target::Global(name) => super::method(lua, Handle::Global(name.clone()), key)?,
                Target::Entity(handle) => super::method(lua, handle.clone(), key)?,
                Target::Matrix(handle) => {
                    let u = lua.create_userdata(*handle)?;
                    let f: Function = u.get(key)?;
                    if !values.is_empty() { values[0] = Value::UserData(u); }
                    f
                }
            };
            let values: mlua::MultiValue = f.call(mlua::MultiValue::from_vec(values))?;
            values.into_iter().map(|v| self.wrap(lua, v)).collect()
        })();
        lua.set_app_data(main.clone()); lua.set_app_data(quests);
        if !self.context.active_world && !nested {
            let next = self.context.shared.borrow().world.entities.len();
            main.borrow_mut().world.pad_ids(next);
        }
        if self.context.active_world && !nested {
            std::mem::swap(&mut main.borrow_mut().world, &mut self.context.shared.borrow_mut().world);
            // AutoSave/команды консоли — действия приложения, а не поля экземпляра менеджера.
            let mut own = self.context.shared.borrow_mut(); let mut main = main.borrow_mut();
            if own.autosave.is_some() { main.autosave = own.autosave.take(); }
            main.console.commands.append(&mut own.console.commands);
            main.messages.append(&mut own.messages);
        }
        result
    }
}

impl UserData for Owned {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_meta_method(MetaMethod::Index, |lua, h, key: String| {
            if key == "GetClassName" && matches!(h.target, Target::Global(_)) {
                let class = h.context.class.clone(); return lua.create_function(move |_, _: Value| Ok(class.clone())).map(Value::Function)
            }
            if api::is_kind_of(&h.context.class, "Level") {
                if key == "GetLevelName" { return lua.create_function(|_, _: Value| Ok("")).map(Value::Function) }
                if key == "GetLandSize" { return lua.create_function(|_, _: Value| Ok(0)).map(Value::Function) }
            }
            // Окна Kernel::New ещё не проходили GameDataSetup и не присоединены к станции окон.
            if matches!(h.target, Target::Global(_)) && matches!((h.context.class.as_str(), key.as_str()),
                ("MsgManager", "ShowMsgBox") | ("MainGameInterfaceWnd", "SetupForBoss") | ("TalkWithNpcDlg", "Show")) {
                return lua.create_function(|_, _: Variadic<Value>| Ok(0)).map(Value::Function)
            }
            let h = h.clone();
            lua.create_function(move |lua, args: Variadic<Value>| h.call(lua, &key, args)).map(Value::Function)
        });
        m.add_meta_method(MetaMethod::Eq, |_, h, other: AnyUserData| {
            let Ok(other) = other.borrow::<Owned>() else { return Ok(false) };
            let same = match (&h.target, &other.target) {
                (Target::Entity(Handle::Entity(a)), Target::Entity(Handle::Entity(b))) => a == b,
                (Target::Matrix(a), Target::Matrix(b)) => a.0 == b.0,
                (Target::Global(a), Target::Global(b)) => a == b, _ => false,
            };
            Ok(Rc::ptr_eq(&h.context, &other.context) && same)
        });
    }
}

pub(super) fn create(lua: &Lua, class: String) -> mlua::Result<Value> {
    let root = shared(lua).borrow().cine_root.clone();
    let game = crate::game::Game::open(root.clone()).map_err(mlua::Error::external)?;
    let empty = root.join("__lua_factory_unlinked__");
    let next = shared(lua).borrow().world.entities.len();
    let world = World::load_after(&game, &empty, "", 0.0, next);
    let script = Script::new(&root, world, &empty).map_err(mlua::Error::external)?;
    let context = Rc::new(Context { shared: script.shared.clone(), quests: script.quests.clone(),
        active_world: !matches!(class.as_str(), "ObjContainer" | "GeomRepository" | "IzvratRepository"), class: class.clone() });
    if class == "LevelInfoManager" { context.shared.borrow_mut().levels = Default::default(); }
    if api::is_kind_of(&class, "GameImpulse") { context.shared.borrow_mut().bindings = crate::input::Bindings::default(); }
    let target = if api::is_kind_of(&class, "GeomRepository") {
        let mut sh = context.shared.borrow_mut();
        let id = sh.world.add(Entity::new("".into(), "".into(), class.clone(), Kind::Other, -1, None));
        let repo = if class == "IzvratRepository" { crate::repository::Repository::izvrat((1, 1)) } else { crate::repository::Repository::plain((1, 1)) };
        sh.world.repos.insert(id, repo);
        Target::Entity(Handle::Entity(id))
    } else { Target::Global(alias(&class)) };
    lua.create_userdata(Owned { context, target }).map(Value::UserData)
}
