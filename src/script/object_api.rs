//! Конструируемые без прототипа Object и Static2DPath.
use super::*;

#[derive(Default)]
struct BareObject;
impl UserData for BareObject {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method("GetName", |_, _, ()| Ok(""));
        m.add_method("GetClassName", |_, _, ()| Ok("Object"));
        m.add_method("GetRefCount", |_, _, ()| Ok(0));
        m.add_method("IsKindOf", |_, _, name: String| Ok(flag(name == "Object")));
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
        let class = text(&name.as_bytes());
        match class.as_str() {
            "Object" => lua.create_userdata(BareObject).map(Value::UserData),
            "Static2DPath" => lua.create_userdata(StaticPath::default()).map(Value::UserData),
            "DecisionMatrix" => {
                let s = shared(lua);
                let mut sh = s.borrow_mut();
                let i = sh.matrices.len(); sh.matrices.push(Matrix::new());
                lua.create_userdata(MatrixHandle(i)).map(Value::UserData)
            }
            _ => {
                if api::is_kind_of(&class, "Object") {
                    *shared(lua).borrow_mut().report.missing.entry(format!("CreateObjectByClassName({class})")).or_default() += 1;
                }
                Ok(Value::Nil)
            }
        }
    })?)?;
    Ok(())
}
