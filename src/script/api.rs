//! Дополнение Lua API по экспортам оригинала: редкие вызовы модов, не только сюжетных скриптов.
use super::*;

pub(super) fn method(lua: &Lua, handle: &Handle, key: &str) -> mlua::Result<Option<Function>> {
    if key == "GetClassName" {
        let handle = handle.clone();
        return lua.create_function(move |lua, _: Value| {
            let s = shared(lua); let sh = s.borrow();
            Ok(match &handle {
                Handle::Entity(id) => sh.world.get(*id).map(|e| e.class.clone()).unwrap_or_default(),
                Handle::Part(id, slot) => sh.world.class_of(&part_proto(&sh.world, *id, slot)).0,
                Handle::Global(name) => global_class(name).into(),
            })
        }).map(Some)
    }
    if key == "GetName" && matches!(handle, Handle::Global(_)) {
        // Kernel::RegisterGlobal хранит указатель в таблице, имя Object не меняет.
        return lua.create_function(|_, _: Value| Ok("")).map(Some)
    }
    // RefCountedBase начинается с 0; Lua, ObjContainer и родительские списки держат сырые указатели,
    // не IncRef. Наши игровые объекты также не используют intrusive ref_ptr.
    if key == "GetRefCount" { return lua.create_function(|_, _: Value| Ok(0)).map(Some) }
    if key == "IsKindOf" {
        let handle = handle.clone();
        return lua.create_function(move |lua, (_, name): (Value, mlua::String)| {
            let class = match &handle {
                Handle::Entity(id) => shared(lua).borrow().world.get(*id).map(|e| e.class.clone()).unwrap_or_default(),
                Handle::Global(name) => global_class(name).into(),
                Handle::Part(vehicle, slot) => {
                    let s = shared(lua);
                    let w = &s.borrow().world;
                    let proto = part_proto(w, *vehicle, slot);
                    w.class_of(&proto).0
                }
            };
            Ok(flag(is_kind_of(&class, &text(&name.as_bytes()))))
        }).map(Some);
    }
    if let Handle::Global(g) = handle {
        if g == "SavesManager" && key == "AutoSave" {
            return lua.create_function(|lua, (_, name): (Value, Option<mlua::String>)| {
                shared(lua).borrow_mut().autosave = Some(name.map(|n| text(&n.as_bytes())).unwrap_or_default());
                Ok(())
            }).map(Some);
        }
        if g == "g_ObjContainer" && key == "Dump" {
            return lua.create_function(|lua, _: Value| { diagnostic_api::dump_objects(lua); Ok(()) }).map(Some);
        }
        if g == "g_ObjContainer" && key == "DumpPhysicInfo" {
            return lua.create_function(|lua, (_, file): (Value, mlua::String)| diagnostic_api::dump_physics(lua, &file)).map(Some);
        }
        if g == "g_ObjContainer" && key == "MessageBox" {
            // view32.cpp, сообщение 66550: оригинал только пишет в лог, окно не открывает.
            return lua.create_function(|_, _: Variadic<Value>| { println!("MessageBox called"); Ok(()) }).map(Some);
        }
        if matches!(g.as_str(), "Radar" | "RadarWnd") && key == "SetTest" {
            // RadarWnd хранит поле m_test, но не читает его ни в одном проходе рисования.
            return lua.create_function(|lua, (_, test): (Value, i32)| { shared(lua).borrow_mut().radar.test = test; Ok(()) }).map(Some);
        }
        if g == "g_ObjContainer" && key == "size" {
            return lua.create_function(|lua, _: Value| Ok(shared(lua).borrow().world.entities.iter().filter(|e| e.alive && is_kind_of(&e.class, "Obj")).count())).map(Some);
        }
        if g == "Cinematic" && key == "GetFolder" {
            return lua.create_function(|lua, _: Value| {
                let s = shared(lua);
                let sh = s.borrow();
                let mut path = sh.cine.folder().strip_prefix(&sh.cine_root).unwrap_or(sh.cine.folder()).to_string_lossy().replace('\\', "/");
                if !path.is_empty() && !path.ends_with('/') { path.push('/') }
                lua.create_string(encoding_rs::WINDOWS_1251.encode(&path).0.as_ref())
            }).map(Some);
        }
    }
    let Handle::Entity(id) = handle else { return Ok(None) };
    let id = *id;
    let s = shared(lua);
    let class = s.borrow().world.get(id).map(|e| e.class.clone()).unwrap_or_default();
    let f = match key {
        "SpawnCaravanToLocation" if class == "Town" => lua.create_function(move |lua, (_, name): (Value, mlua::String)| {
            let s = shared(lua);
            let team = {
                let mut sh = s.borrow_mut();
                let name = text(&name.as_bytes());
                let Some(location) = sh.world.find(&name).filter(|l| sh.world.get(*l).is_some_and(|e| e.kind == Kind::Location)) else {
                    println!("Error: SpawnCaravanToLocation: location '{name}' doesn't exist.");
                    return Ok(Value::Nil);
                };
                crate::dynquests::spawn_caravan(&mut sh, id, location)
            };
            if let Some(team) = team { attach_ai(lua, team); }
            team.map_or(Ok(Value::Nil), |id| lua.create_userdata(Handle::Entity(id)).map(Value::UserData))
        })?,
        // Проверено и по hta.exe (VA 0x68B360, строка "0" и путь Server/Objects/Base/Obj.cpp):
        // это безусловный assert оригинала, а не поиск по индексу/ID ребёнка.
        "GetChild" => lua.create_function(|_, _: Variadic<Value>| Err::<Value, _>(mlua::Error::runtime("Obj::GetChild: assertion 0 (original VA 0x68B360)")))?,
        "GetSchwarz" => lua.create_function(move |lua, _: Value| {
            let s = shared(lua);
            let w = &s.borrow().world;
            let n = if w.player == Some(id) {
                let money = if w.schwarz_money { w.money_of(id) as u32 } else { 0 };
                money.wrapping_add(w.player_vehicle_of(id).and_then(|v| w.schwarz.get(&v).copied()).unwrap_or(0))
            } else { w.schwarz.get(&id).copied().unwrap_or_else(|| crate::affix::get(w, id, crate::affix::PRICE).max(0.0) as u32) };
            Ok(n as i32)
        })?,
        // В исходной PhysicObj::IsVisible (RVA 0x5FD680) всегда false.
        "IsVisible" if is_kind_of(&class, "PhysicObj") => lua.create_function(|_, _: Value| Ok(Value::Nil))?,
        "GetCustomControlWeapons" if api::is_kind_of(&class, "Vehicle") => lua.create_function(move |lua, _: Value| {
            Ok(shared(lua).borrow().world.custom_weapons.get(&id).map_or(0, |c| c.0))
        })?,
        "GetCustomControlWeaponsTarget" if api::is_kind_of(&class, "Vehicle") => lua.create_function(move |lua, _: Value| {
            vector(lua, shared(lua).borrow().world.custom_weapons.get(&id).map_or(Vec3::ZERO, |c| c.1))
        })?,
        "GetCustomControlWeaponsTargetObj" if api::is_kind_of(&class, "Vehicle") => lua.create_function(move |lua, _: Value| {
            Ok(shared(lua).borrow().world.custom_weapons.get(&id).map_or(-1, |c| c.2))
        })?,
        "GetRepositoryByType" | "GetRepositoryByTypename" if class == "Workshop" => {
            let by_name = key == "GetRepositoryByTypename";
            lua.create_function(move |lua, (_, kind): (Value, Value)| {
                let counter = if by_name {
                    let Value::String(name) = kind else { return Ok(Value::Nil) };
                    let name = text(&name.as_bytes());
                    crate::world::Counter::ALL.into_iter().find(|c| c.node() == name)
                } else {
                    usize::try_from(num(&kind) as i32).ok().and_then(|i| crate::world::Counter::ALL.get(i).copied())
                };
                let repo = counter.and_then(|c| shared(lua).borrow().world.counter(id, c));
                object(lua, repo)
            })?
        }
        "AddItems" | "RemoveItems" | "CanPlaceItems" | "HasAmountOfItems" if class == "GeomRepository" => {
            let op = key.to_string();
            lua.create_function(move |lua, (_, name, amount): (Value, mlua::String, i32)| {
                let name = text(&name.as_bytes());
                let s = shared(lua);
                let w = &mut s.borrow_mut().world;
                Ok(flag(match op.as_str() {
                    "AddItems" => w.repo_add_items(id, &name, amount),
                    "RemoveItems" => w.repo_remove_items(id, &name, amount),
                    "CanPlaceItems" => w.repo_can_place(id, &name, amount),
                    _ => w.repo_amount(id, &name) >= amount,
                }))
            })?
        }
        "GetPartByName" if api::is_kind_of(&class, "ComplexPhysicObj") => lua.create_function(move |lua, (_, slot): (Value, mlua::String)| {
            let slot = text(&slot.as_bytes());
            let s = shared(lua);
            let w = &s.borrow().world;
            if let Some(part) = w.part_in(id, &slot) { return object(lua, Some(part)) }
            let registry = w.player_vehicle() == Some(id) || w.left_vehicles.contains(&id) || w.get(id).is_some_and(|e| e.children.iter().any(|&c| w.get(c).is_some_and(|p| p.slot.is_some())));
            if registry { return Ok(Value::Nil) }
            let proto = w.get(id).map(|e| e.prototype.to_ascii_lowercase()).unwrap_or_default();
            let has = w.default_parts.get(&proto).is_some_and(|ps| ps.iter().any(|(s, _)| *s == slot));
            if has { lua.create_userdata(Handle::Part(id, slot)).map(Value::UserData) } else { Ok(Value::Nil) }
        })?,
        "SetPartByName" | "TakeOffPart" if api::is_kind_of(&class, "ComplexPhysicObj") => {
            let take = key == "TakeOffPart";
            lua.create_function(move |lua, (_, slot, part): (Value, mlua::String, Option<AnyUserData>)| {
                let part = part.and_then(|p| match &*p.borrow::<Handle>().ok()? { Handle::Entity(p) => Some(*p), _ => None });
                let slot = text(&slot.as_bytes());
                let s = shared(lua);
                let mut sh = s.borrow_mut();
                sh.world.ensure_default_parts(id);
                if part.is_some() && !can_part_be_attached(&sh.world, id, &slot) {
                    // ComplexPhysicObj::SetPartByName только предупреждает; SetNewPart проверяет строго.
                    println!("Warning: attaching a physic object part that can't be attached: {id}, {slot}");
                }
                let old = sh.world.set_part(id, &slot, if take { None } else { part });
                if take { object(lua, old) } else { Ok(Value::Nil) }
            })?
        }
        "GetPropertyId" => lua.create_function(move |lua, (_, name): (Value, mlua::String)| {
            let s = shared(lua);
            let w = &s.borrow().world;
            Ok(w.get(id).and_then(|e| property_id(&e.class, &text(&name.as_bytes()))).map_or(-1, i32::from))
        })?,
        "SetProperty" if !is_team(&class) && crate::world::kind_of_class(&class) != Kind::Location => lua.create_function(move |lua, (_, name, value): (Value, mlua::String, Value)| {
            let name = text(&name.as_bytes());
            let value = unwrap_param(value);
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let w = &mut sh.world;
            let Some(class) = w.get(id).map(|e| e.class.clone()) else { return Ok(()) };
            match property_id(&class, &name) {
                Some(0) => w.set_belong(id, num(&value) as i32),
                Some(3) => if let Value::String(v) = value { w.rename(id, &text(&v.as_bytes())); },
                Some(6) if is_kind_of(&class, "SimplePhysicObj") => {
                    let mass = num(&value);
                    if mass.is_finite() { w.body_masses.insert(id, mass); w.commands.push(Command::Body(id, crate::world::BodyProperty::Mass(mass))); }
                }
                Some(p) if crate::affix::property_id(&class, &name) == Some(p) => {
                    crate::affix::set(w, id, p, num(&value));
                    if let Some(vehicle) = w.get(id).and_then(|e| e.parent).filter(|&v| w.get(v).is_some_and(|e| matches!(e.kind, Kind::Vehicle(_)))) {
                        w.parts_changed.insert(vehicle);
                    }
                }
                Some(1 | 2) => {},
                _ => { *sh.report.missing_methods.entry(format!("{class}:SetProperty({name})")).or_default() += 1; }
            }
            Ok(())
        })?,
        "GetPropertyById" | "SetPropertyById" => {
            let set = key == "SetPropertyById";
            lua.create_function(move |lua, (_, prop, value): (Value, i32, Value)| {
                let s = shared(lua);
                let class = s.borrow().world.get(id).map(|e| e.class.clone()).unwrap_or_default();
                let name = (0..=u8::MAX).filter_map(|p| property_name(&class, p)).find(|n| property_id(&class, n) == u8::try_from(prop).ok());
                let Some(name) = name else {
                    let make: Function = lua.globals().get("__AIParam")?;
                    return if set { Ok(Value::Nil) } else { make.call(Value::Nil) };
                };
                let f = super::method(lua, Handle::Entity(id), if set { "SetProperty" } else { "GetProperty" })?;
                if set { f.call((Value::Nil, name, value)) } else { f.call((Value::Nil, name)) }
            })?
        }
        "DelEvent" | "DelEventObj" => {
            let all = key == "DelEvent";
            let Some(Kind::Trigger(i)) = s.borrow().world.get(id).map(|e| e.kind) else { return Ok(None) };
            lua.create_function(move |lua, (_, event, obj): (Value, mlua::String, Option<mlua::String>)| {
                let event = text(&event.as_bytes());
                let obj = obj.map(|o| text(&o.as_bytes())).unwrap_or_default();
                let s = shared(lua);
                let t = &mut s.borrow_mut().triggers[i];
                if event == "GE_TIME_PERIOD" { t.period = None }
                t.events.retain(|(e, o)| *e != event || (!all && *o != obj));
                Ok(())
            })?
        }
        "GetCallEvent" | "GetCallObjId" => {
            let event = key == "GetCallEvent";
            let Some(Kind::Trigger(i)) = s.borrow().world.get(id).map(|e| e.kind) else { return Ok(None) };
            lua.create_function(move |lua, _: Value| {
                let s = shared(lua);
                let sh = s.borrow();
                let t = &sh.triggers[i];
                if event { Ok(Value::String(lua.create_string(t.call_event.as_bytes())?)) }
                else { Ok(Value::Integer(t.call_obj_id as i64)) }
            })?
        }
        _ => return Ok(None),
    };
    Ok(Some(f))
}

pub(crate) fn is_kind_of(class: &str, base: &str) -> bool {
    static PARENTS: std::sync::OnceLock<HashMap<&'static str, &'static str>> = std::sync::OnceLock::new();
    let parents = PARENTS.get_or_init(|| include_str!("classes.tsv").lines().filter_map(|l| l.split_once('\t')).collect());
    let mut current = class;
    for _ in 0..64 {
        if current == base { return true }
        let Some(&parent) = parents.get(current) else { return false };
        if parent.is_empty() { return false }
        current = parent;
    }
    false
}

pub(crate) fn global_class(name: &str) -> &str {
    match name {
        "g_ObjContainer" => "ObjContainer", "g_AIManager" => "AIManager", "g_QuestStateManager" => "QuestStateManager",
        "CurrentLevel" => "Level", "g_CinemaPanel" => "CinemaPanel", "Radar" => "RadarWnd", "Journal" => "JournalWnd",
        "MainGameInterface" => "MainGameInterfaceWnd", "console" => "ConsoleImp", "IMPULSES" => "TruxxImpulse", _ => name,
    }
}

pub(crate) fn property_id(class: &str, name: &str) -> Option<u8> {
    let base = [("Belong", 0), ("Prototype", 1), ("PrototypeId", 2), ("Name", 3)];
    base.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, id)| *id)
        .or_else(|| (name.eq_ignore_ascii_case("Mass") && is_kind_of(class, "SimplePhysicObj")).then_some(6))
        .or_else(|| if class == "Submarine" { [("PlacePosition", 75), ("PortPosition", 76)].into_iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, id)| id) } else { None })
        .or_else(|| crate::affix::property_id(class, name))
        .or_else(|| if crate::world::kind_of_class(class) == Kind::Location {
            [("Radius", 49), ("Active", 53), ("PassageAddress", 54), ("ExitLocation", 55), ("PassageActive", 56)]
                .iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, id)| *id)
        } else { None })
        .or_else(|| property_entries(class).find(|(_, n)| n.eq_ignore_ascii_case(name)).map(|(id, _)| id))
}

pub(crate) fn property_name(class: &str, id: u8) -> Option<&'static str> {
    if let Some((_, name)) = property_entries(class).find(|(p, _)| *p == id) { return Some(name) }
    let name = match id {
        0 => "Belong", 1 => "Prototype", 2 => "PrototypeId", 3 => "Name", 6 => "Mass",
        49 => "Radius", 53 => "Active", 54 => "PassageAddress", 55 => "ExitLocation", 56 => "PassageActive",
        75 if class == "Submarine" => "PlacePosition", 76 if class == "Submarine" => "PortPosition",
        _ => crate::affix::property_name(id),
    };
    (property_id(class, name) == Some(id)).then_some(name)
}

pub(crate) fn property_entries(class: &str) -> impl Iterator<Item = (u8, &'static str)> {
    static PROPERTIES: std::sync::OnceLock<HashMap<&'static str, Vec<(u8, &'static str)>>> = std::sync::OnceLock::new();
    let properties = PROPERTIES.get_or_init(|| {
        let direct: Vec<_> = include_str!("properties.tsv").lines().filter_map(|line| {
            let mut v = line.split('\t'); Some((v.next()?, v.next()?.parse::<u8>().ok()?, v.next()?))
        }).collect();
        include_str!("classes.tsv").lines().filter_map(|l| l.split_once('\t')).map(|(class, _)| {
            let entries = direct.iter().filter(|(owner, _, _)| is_kind_of(class, owner)).map(|(_, id, name)| (*id, *name)).collect();
            (class, entries)
        }).collect()
    });
    properties.get(class).map(Vec::as_slice).unwrap_or(&[]).iter().copied()
}
