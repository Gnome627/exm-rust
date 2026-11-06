//! Экспорты редактора путей камеры оригинала.
use super::*;

pub(super) fn install(lua: &Lua, globals: &Table) -> mlua::Result<()> {
    globals.set("EnableCinematicDebug", lua.create_function(|lua, args: Variadic<Value>| {
        if let [Value::String(name)] = args.as_slice() {
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let root = sh.cine_root.clone();
            if sh.cine.load("camera_paths.xml", &root) && sh.cine.set_path(&text(&name.as_bytes())) { sh.cine.set_debug(true); }
        }
        Ok(())
    })?)?;
    globals.set("DisableCinematicDebug", lua.create_function(|lua, args: Variadic<Value>| {
        if args.is_empty() { shared(lua).borrow_mut().cine.set_debug(false); }
        Ok(())
    })?)?;
    globals.set("SetCinematicPoint", lua.create_function(|lua, args: Variadic<Value>| {
        if args.len() == 1 && matches!(args[0], Value::Number(_) | Value::Integer(_)) {
            shared(lua).borrow_mut().cine.set_debug_point(num(&args[0]) as i32);
        }
        Ok(())
    })?)?;
    for (name, operation) in [("AddCurrentPointToCinematicPath", 0), ("InsertCurrentPointToCinematicPath", 1), ("MoveCurrentCinematicPointToCamera", 2), ("RemoveCurrentCinematicPoint", 3)] {
        globals.set(name, lua.create_function(move |lua, args: Variadic<Value>| {
            if !args.is_empty() { return Ok(Value::Nil) }
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let pos = sh.cine.cam.pos;
            sh.cine.edit_debug_point(operation);
            if operation == 3 { Ok(Value::Nil) } else { vector(lua, pos) }
        })?)?;
    }
    globals.set("CinematicPathDump", lua.create_function(|lua, args: Variadic<Value>| {
        if let [Value::String(file)] = args.as_slice() {
            let s = shared(lua);
            let sh = s.borrow();
            let path = sh.cine_root.join(text(&file.as_bytes()).replace('\\', "/"));
            if let Err(e) = sh.cine.dump_current_path(&path) { println!("CinematicPathDump: {e}"); }
        }
        Ok(())
    })?)?;
    Ok(())
}
