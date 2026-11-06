//! Конструируемые без прототипа Object и Static2DPath.
use super::*;

struct BareObject { class: String }
impl UserData for BareObject {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method("GetName", |_, _, ()| Ok(""));
        m.add_method("GetClassName", |_, o, ()| Ok(o.class.clone()));
        m.add_method("GetRefCount", |_, _, ()| Ok(0));
        m.add_method("IsKindOf", |_, o, name: String| Ok(flag(api::is_kind_of(&o.class, &name))));
        m.add_meta_method(MetaMethod::Index, |lua, o, key: String| {
            if key == "GetOrigin" && api::is_kind_of(&o.class, "SgNode") {
                return lua.create_function(|lua, _: Value| vector(lua, Vec3::ZERO)).map(Value::Function)
            }
            Ok(Value::Nil)
        });
    }
}

#[derive(Default)]
struct StaticPath { points: Vec<glam::Vec2> }
impl UserData for StaticPath {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method("GetName", |_, _, ()| Ok(""));
        m.add_method("GetClassName", |_, _, ()| Ok("Static2DPath"));
        m.add_method("GetRefCount", |_, _, ()| Ok(0));
        m.add_method("IsKindOf", |_, _, name: String| Ok(flag(api::is_kind_of("Static2DPath", &name))));
        m.add_method_mut("Push", |_, p, (x, y): (f32, f32)| { p.points.push(glam::Vec2::new(x, y)); Ok(()) });
        m.add_method("GetCount", |_, p, ()| Ok(p.points.len()));
        m.add_method("GetX", |_, p, index: i32| p.points.get(index as usize).map(|p| p.x).ok_or_else(|| mlua::Error::runtime("Static2DPath::GetX: invalid point index")));
        m.add_method("GetY", |_, p, index: i32| p.points.get(index as usize).map(|p| p.y).ok_or_else(|| mlua::Error::runtime("Static2DPath::GetY: invalid point index")));
        m.add_method_mut("Remove", |_, p, index: i32| {
            if index < 0 || index as usize >= p.points.len() { return Err(mlua::Error::runtime("Static2DPath::Remove: invalid point index")) }
            p.points.remove(index as usize); Ok(())
        });
    }
}

pub(super) fn install(lua: &Lua, g: &Table) -> mlua::Result<()> {
    g.set("CreateObjectByClassName", lua.create_function(|lua, args: Variadic<Value>| {
        let [Value::String(name)] = args.as_slice() else { return Ok(Value::Nil) };
        let requested = text(&name.as_bytes());
        let mut class = requested.clone();
        // RT_CLASS_DEFINE передаёт Class::CreateObject, в том числе унаследованную static-функцию.
        // Например, GameImpulse без собственной фабрики создаёт Object, а не обработчик ввода.
        for _ in 0..64 {
            let kind = include_str!("factories.tsv").lines().filter_map(|l| l.split_once('\t')).find(|(c, _)| *c == class).map(|(_, k)| k);
            if kind == Some("new") { break }
            if kind != Some("none") { return Ok(Value::Nil) }
            let Some(parent) = include_str!("classes.tsv").lines().filter_map(|l| l.split_once('\t')).find(|(c, _)| *c == class).map(|(_, p)| p) else { return Ok(Value::Nil) };
            if parent.is_empty() { return Ok(Value::Nil) }
            class = parent.into();
        }
        match class.as_str() {
            "Object" => lua.create_userdata(BareObject { class }).map(Value::UserData),
            "Static2DPath" => lua.create_userdata(StaticPath::default()).map(Value::UserData),
            "DecisionMatrix" => {
                let s = shared(lua);
                let mut sh = s.borrow_mut();
                let i = sh.matrices.len(); sh.matrices.push(Matrix::new());
                lua.create_userdata(MatrixHandle(i)).map(Value::UserData)
            }
            "BoxyBody" => Err(mlua::Error::runtime("BoxyBody: default constructor asserts in the original")),
            _ => {
                let constructor = include_str!("factories.tsv").lines().filter_map(|l| l.split_once('\t')).find(|(c, _)| *c == class).map(|(_, kind)| kind);
                if constructor != Some("new") { return Ok(Value::Nil) }
                let special = include_str!("exports.tsv").lines().filter_map(|l| l.strip_prefix("METHOD\t")?.split_once('\t').map(|(m, _)| m))
                    .filter_map(|m| m.split_once(':')).any(|(owner, _)| owner != "Object" && owner != "SgNode" && api::is_kind_of(&class, owner));
                if special {
                    super::factory::create(lua, class)
                } else { lua.create_userdata(BareObject { class }).map(Value::UserData) }
            }
        }
    })?)?;
    Ok(())
}
