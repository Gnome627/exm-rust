//! GameImpulse из игрового Lua: живая раскладка, загрузка и запись в свою папку движка.
use super::*;

pub(super) fn method(lua: &Lua, handle: &Handle, key: &str) -> mlua::Result<Option<Function>> {
    if !matches!(handle, Handle::Global(n) if n == "IMPULSES") { return Ok(None) }
    let key = key.to_string();
    if !matches!(key.as_str(), "BindKey1" | "BindKey2" | "BindKey3" | "UnbindKey1" | "UnbindKey2" | "UnbindKey3" | "UnbindAll" | "LoadFromDefaults" | "LoadFromProfile" | "SaveToDefaults" | "SaveToProfile") { return Ok(None) }
    lua.create_function(move |lua, args: Variadic<Value>| {
        let s = shared(lua);
        let mut sh = s.borrow_mut();
        if key == "UnbindAll" { sh.bindings.list.clear(); sh.bindings_changed = true; sh.binding_resets.push(None); return Ok(Value::Nil) }
        if key.starts_with("BindKey") || key.starts_with("UnbindKey") {
            let n = key.as_bytes().last().copied().unwrap_or(b'0').saturating_sub(b'0') as usize;
            let values: Vec<_> = args.iter().skip(1).map(|v| if let Value::String(s) = v { text(&s.as_bytes()) } else { String::new() }).collect();
            if values.len() < n + 2 { return Ok(Value::Integer(0)) }
            let ok = sh.bindings.native_binding(&values[0], &values[1..1+n], &values[1+n], key.starts_with("Unbind"));
            sh.bindings_changed |= ok != 0;
            if ok != 0 && key.starts_with("Unbind") { sh.binding_resets.push(Some(values[1+n].clone())); }
            return Ok(Value::Integer(ok as i64));
        }
        let root = sh.cine_root.clone();
        let config = crate::game::read_config(&root);
        let original_default = root.join(config.get("pathtodefaultkeybindings").map(String::as_str).unwrap_or("data/scripts/defaultkeybindings.lua").replace('\\', "/"));
        let own_default = root.join("exm_profile/defaultkeybindings.lua");
        let defaults = || std::fs::read(&own_default).or_else(|_| std::fs::read(&original_default)).ok();
        let profile = profile_api::profile(&root).map(|(source, own)| (source.with_file_name("keybindings.lua"), own.with_file_name("keybindings.lua")));
        if key.starts_with("Save") {
            let file = if key == "SaveToDefaults" { own_default } else if let Some((_, own)) = profile { own } else { return Ok(Value::Integer(0)) };
            let ok = file.parent().is_some_and(|p| std::fs::create_dir_all(p).is_ok()) && std::fs::write(file, sh.bindings.to_lua()).is_ok();
            return Ok(Value::Integer(ok as i64));
        }
        let loaded = if key == "LoadFromDefaults" { defaults() } else {
            profile.and_then(|(source, own)| std::fs::read(own).or_else(|_| std::fs::read(source)).ok())
        };
        let ok = loaded.is_some();
        let loaded = loaded.or_else(|| if key == "LoadFromProfile" { defaults() } else { None });
        drop(sh);
        if let Some(bytes) = loaded {
            // Файл исполняется в игровом Lua, как у оригинала, с реальными IMPULSES и остальным API.
            if let Err(e) = lua.load(compat50(&bytes).as_ref()).set_name("keybindings").exec() {
                s.borrow_mut().report.error("GameImpulse:LoadFromFile", &e);
                return Ok(Value::Integer(0));
            }
        }
        Ok(Value::Integer(ok as i64))
    }).map(Some)
}
