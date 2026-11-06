//! Нечисловые и служебные свойства Obj; числовые свойства частей по-прежнему ведёт affix.
use super::*;

pub(super) fn method(lua: &Lua, handle: &Handle, key: &str) -> mlua::Result<Option<Function>> {
    let Handle::Entity(id) = handle else { return Ok(None) };
    if !matches!(key, "GetProperty" | "SetProperty") { return Ok(None) }
    let (id, set) = (*id, key == "SetProperty");
    lua.create_function(move |lua, (_, name, value): (Value, mlua::String, Value)| {
        let name = text(&name.as_bytes());
        let s = shared(lua);
        let (class, prop) = {
            let sh = s.borrow();
            let class = sh.world.get(id).map(|e| e.class.clone()).unwrap_or_default();
            let prop = api::property_id(&class, &name); (class, prop)
        };
        let extra = matches!(prop, Some(4 | 5 | 7 | 11 | 12 | 14..=16 | 41 | 44..=48 | 52 | 57..=60 | 64..=74 | 77));
        if !extra {
            let f = super::method_inherited(lua, Handle::Entity(id), if set { "SetProperty" } else { "GetProperty" })?;
            return if set { f.call((Value::Nil, name, value)) } else { f.call((Value::Nil, name)) }
        }
        let prop = prop.unwrap();
        let name = api::property_name(&class, prop).unwrap_or(&name).to_string();
        let value = unwrap_param(value);
        if set && matches!(prop, 4 | 5 | 7 | 45) && api::is_kind_of(&class, "PhysicObj") {
            let method = match prop { 4 => "SetPosition", 5 => "SetRotation", 7 => "SetScale", _ => "SetSkin" };
            let f = super::method_inherited(lua, Handle::Entity(id), method)?;
            f.call::<()>((Value::Nil, value.clone()))?;
        }
        let mut sh = s.borrow_mut();
        if set {
            let text = match &value {
                Value::String(v) => text(&v.as_bytes()), Value::Boolean(v) => (*v as i32).to_string(),
                Value::Integer(v) => v.to_string(), Value::Number(v) => v.to_string(),
                _ if prop == 4 => { let v = read_vector(&value).unwrap_or_default(); format!("{} {} {}", v.x, v.y, v.z) },
                _ if prop == 5 => { let q = read_quat(&value); format!("{} {} {} {}", q.x, q.y, q.z, q.w) },
                _ => String::new(),
            };
            sh.world.src.entry(id).or_insert_with(|| xml::Element::new("Object")).set(&name, &text);
            if matches!(prop, 12 | 14 | 70..=74) { sh.world.commands.push(Command::Property(id, prop)); }
            match prop {
                4 => { let p = read_vector(&value).unwrap_or_default(); if let Some(e) = sh.world.get_mut(id) { e.pos = p; } sh.world.commands.push(Command::SetPosition(id, p)); }
                5 => { let q = read_quat(&value); if let Some(e) = sh.world.get_mut(id) { e.rot = q; } sh.world.commands.push(Command::SetRotation(id, q)); }
                7 => { if let Some(e) = sh.world.get_mut(id) { e.scale = num(&value); } sh.world.model_changes.insert(id); }
                11 => { if let Some(e) = sh.world.get_mut(id) { e.money = num(&value) as i32 as i64; } }
                15 => sh.team_state(id).tactic_name = text.clone(),
                16 => sh.team_state(id).assign_tactic = truthy(&value),
                44 => {
                    if let Some(n) = sh.world.npcs.get_mut(&id) { n.model = text.clone(); }
                    if let Some(e) = sh.world.get_mut(id) { e.model = Some(text.to_ascii_lowercase()); }
                    if api::is_kind_of(&class, "PhysicObj") || class == "SgNodeObj" { sh.world.model_changes.insert(id); }
                }
                45 => { if let Some(n) = sh.world.npcs.get_mut(&id) { n.skin = num(&value) as u32; } }
                46 => { if let Some(n) = sh.world.npcs.get_mut(&id) { n.cfg = num(&value) as u32; } }
                47 => { if let Some(n) = sh.world.npcs.get_mut(&id) { n.hello = crate::generator::tokens(&text, "(), ;\t").map(str::to_string).collect(); } }
                48 => { if let Some(n) = sh.world.npcs.get_mut(&id) { n.barman = text == "BARMAN"; } }
                57..=60 => {
                    let target = sh.world.find_present(&text).unwrap_or(-1);
                    if let Some(q) = sh.world.dynamic.quests.get_mut(&id) {
                        match prop {
                            57 => { q.target_name = text; q.target = target; }
                            58 => { q.hirer_name = text; q.hirer = target; }
                            59 => q.status = match text.as_str() { "PROCESSING" => crate::dynquests::Status::Processing, "COMPLETE" => crate::dynquests::Status::Complete,
                                "FAILED" => crate::dynquests::Status::Failed, "FORGOTTEN" => crate::dynquests::Status::Forgotten, _ => crate::dynquests::Status::NotTaken },
                            _ => q.reward = num(&value) as i32,
                        }
                    }
                }
                65 => { if truthy(&value) { sh.world.closed_gates.remove(&id); } else { sh.world.closed_gates.insert(id); } }
                77 => {
                    let paths: Vec<_> = crate::generator::tokens(&text, "(), ;\t").map(str::to_string).collect();
                    let proto = sh.world.get(id).map(|e| e.prototype.to_ascii_lowercase()).unwrap_or_default();
                    let props = sh.world.walker_props.get(&proto).copied().unwrap_or_default();
                    let mut walker = crate::walkers::Walker::new(props);
                    for name in &paths { walker.add_path(name, sh.world.external_paths.get(name).map_or(&[], Vec::as_slice)); }
                    if !paths.is_empty() {
                        let pick = (sh.rand.next() as usize * paths.len()) >> 15;
                        let name = &paths[pick.min(paths.len()-1)];
                        walker.set_path(name, sh.world.external_paths.get(name).map_or(&[], Vec::as_slice));
                    }
                    sh.world.walkers.insert(id, walker);
                }
                _ => {}
            }
            return Ok(Value::Nil)
        }
        let w = &sh.world;
        let Some(e) = w.get(id) else { return Ok(Value::Nil) };
        let npc = w.npcs.get(&id);
        let string = |s: &str| lua.create_string(encoding_rs::WINDOWS_1251.encode(s).0.as_ref()).map(Value::String);
        let stored = || w.src.get(&id).and_then(|n| n.attr(&name)).or_else(|| w.property_defaults.get(&(e.prototype.to_ascii_lowercase(), prop)).map(String::as_str));
        let result = match prop {
            4 => vector(lua, e.pos)?,
            5 => { let ctor: Function = lua.globals().get("Quaternion")?; ctor.call((e.rot.x, e.rot.y, e.rot.z, e.rot.w))? }
            7 => Value::Number(e.scale as f64),
            11 => Value::Integer(w.money_of(id) as i64),
            14 => Value::Integer(stored().is_none_or(|s| !matches!(s, "0" | "false")) as i64),
            15 => string(sh.teams.get(&id).map(|t| t.tactic_name.as_str()).or_else(stored).unwrap_or(""))?,
            16 => Value::Integer(sh.teams.get(&id).map_or_else(|| stored().is_none_or(|s| !matches!(s, "0" | "false")), |t| t.assign_tactic) as i64),
            44 => string(npc.map(|n| n.model.as_str()).or(e.model.as_deref()).or_else(stored).unwrap_or(""))?,
            45 => Value::Integer(npc.map_or(e.skin as i64, |n| n.skin as i64)),
            46 => Value::Integer(npc.map_or_else(|| stored().and_then(|s| s.parse().ok()).unwrap_or(0), |n| n.cfg as i64)),
            47 => string(&npc.map_or_else(|| stored().unwrap_or("").into(), |n| n.hello.join(" ")))?,
            48 => string(if npc.is_some_and(|n| n.barman) { "BARMAN" } else { "CLIENT" })?,
            57..=60 if w.dynamic.quests.contains_key(&id) => {
                let q = &w.dynamic.quests[&id];
                match prop { 57 => string(&q.target_name)?, 58 => string(&q.hirer_name)?,
                    59 => string(match q.status { crate::dynquests::Status::NotTaken => "NOT_TAKEN", crate::dynquests::Status::Processing => "PROCESSING",
                        crate::dynquests::Status::Complete => "COMPLETE", crate::dynquests::Status::Failed => "FAILED", crate::dynquests::Status::Forgotten => "FORGOTTEN" })?,
                    _ => Value::Integer(q.reward as i64) }
            }
            65 => Value::Integer(!w.closed_gates.contains(&id) as i64),
            73 => string(stored().unwrap_or(""))?,
            77 => string(&w.walkers.get(&id).map(|w| w.paths.keys().cloned().collect::<Vec<_>>().join(" ")).unwrap_or_default())?,
            _ => Value::Number(stored().and_then(|s| s.parse().ok()).unwrap_or(if matches!(prop, 12 | 67) { 1.0 } else { 0.0 })),
        };
        drop(sh);
        let make: Function = lua.globals().get("__AIParam")?; make.call(result)
    }).map(Some)
}
