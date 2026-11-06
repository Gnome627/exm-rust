//! Диагностические нативы: реальные объекты и тела движка, без заглушек списков.
use super::*;

pub(super) fn dump_objects(lua: &Lua) {
    let s = shared(lua);
    let sh = s.borrow();
    println!("**************** Dumping all objects *************************************");
    for e in sh.world.entities.iter().filter(|e| e.alive && api::is_kind_of(&e.class, "Obj")) {
        println!("{}: id={} name={} prototype={} parent={:?} position={:?}", e.class, e.id, e.name, e.prototype, e.parent, e.pos);
    }
    println!("**************** End dumping all objects *********************************");
}

pub(super) fn dump_physics(lua: &Lua, file: &mlua::String) -> mlua::Result<()> {
    let s = shared(lua);
    let sh = s.borrow();
    let w = &sh.world;
    let mut root = xml::Element::new("Root");
    let vec = |v: Vec3| format!("{:.6} {:.6} {:.6}", v.x, v.y, v.z);
    for e in w.entities.iter().filter(|e| e.alive && api::is_kind_of(&e.class, "PhysicObj")) {
        let node = root.add(xml::Element::new("PhysicObj"));
        node.set("ClassName", &e.class).set("Id", e.id).set("Prototype", &e.prototype).set("Name", &e.name);
        if let Some(body) = w.body_debug.get(&e.id) {
            let (v, a) = (w.velocities.get(&e.id).copied().unwrap_or_default(), w.angular_velocities.get(&e.id).copied().unwrap_or_default());
            node.add(xml::Element::new("Body")).set("Mass", body.mass).set("Pos", vec(e.pos))
                .set("Rot", format!("{} {} {} {}", e.rot.x, e.rot.y, e.rot.z, e.rot.w))
                .set("LinearVelocity", vec(v)).set("AngularVelocity", vec(a))
                .set("LinearVelocityLengthSq", v.length_squared()).set("AngularVelocityLengthSq", a.length_squared())
                .set("BodyEnabled", body.enabled as i32).set("Updating", body.updating as i32);
        }
    }
    let path = sh.cine_root.join(text(&file.as_bytes()).replace('\\', "/"));
    if let Err(e) = xml::save(&root, &path) { println!("DumpPhysicInfo: {e}"); }
    Ok(())
}

pub(super) fn install(lua: &Lua, g: &Table) -> mlua::Result<()> {
    g.set("DumpPhysicInfo", lua.create_function(|lua, file: mlua::String| dump_physics(lua, &file))?)?;
    g.set("DumpSceneGraph", lua.create_function(|lua, file: mlua::String| {
        let s = shared(lua);
        let mut sh = s.borrow_mut();
        let file = sh.cine_root.join(text(&file.as_bytes()).replace('\\', "/"));
        sh.dump_scene.push(file); Ok(())
    })?)?;
    g.set("DumpSoundInfo", lua.create_function(|lua, _: ()| { shared(lua).borrow_mut().dump_sound = true; Ok(()) })?)?;
    g.set("DumpOpenFiles", lua.create_function(|_, _: ()| {
        // В отличие от FileServer оригинала, Rust-ресурсы читаются std::fs::read и сразу закрываются.
        // Потоков игровых файлов после чтения нет; устройства звука и GPU — не файлы FileServer.
        println!("********** DUMPING OPEN FILES ********************");
        println!("********** END DUMPING OPEN FILES ****************");
        Ok(())
    })?)?;
    Ok(())
}
