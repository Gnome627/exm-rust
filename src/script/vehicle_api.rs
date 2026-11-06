//! Редкие экспорты Vehicle: гудок, руль в радианах, видимость и огонь в точку.
use super::*;

pub(super) fn method(lua: &Lua, handle: &Handle, key: &str) -> mlua::Result<Option<Function>> {
    if !matches!(key, "GetThrottle" | "GetSteer" | "GetHorn" | "SetHorn" | "SetSteer" | "SetThrottle" | "SetVisible" | "SetInvisible" | "FireFromWeaponCustom") { return Ok(None) }
    let Handle::Entity(id) = handle else { return Ok(None) };
    let id = *id;
    if shared(lua).borrow().world.get(id).is_none_or(|e| !matches!(e.kind, Kind::Vehicle(_))) { return Ok(None) }
    let key = key.to_string();
    lua.create_function(move |lua, (_, value, target): (Value, Value, Value)| {
        let s = shared(lua);
        let w = &mut s.borrow_mut().world;
        let current = w.vehicle_controls.get(&id).copied().unwrap_or_default();
        match key.as_str() {
            "GetThrottle" => Ok(Value::Number(current.0 as f64)),
            "GetSteer" => Ok(Value::Number(current.1 as f64)),
            "GetHorn" => Ok(flag(current.2)),
            "SetThrottle" => {
                let v = num(&value);
                if v.abs() <= 1.1 {
                    w.vehicle_controls.entry(id).or_default().0 = v;
                    w.commands.push(Command::Throttle(id, v));
                }
                Ok(Value::Nil)
            }
            "SetSteer" => {
                let v = num(&value);
                w.vehicle_controls.entry(id).or_default().1 = v;
                w.commands.push(Command::Steer(id, v));
                Ok(Value::Nil)
            }
            "SetHorn" => {
                let on = truthy(&value);
                w.vehicle_controls.entry(id).or_default().2 = on;
                if current.2 && !on {
                    if let Some(player) = w.player { w.raise("GE_PLAYER_VEHICLE_HORN", player); }
                }
                w.commands.push(Command::Horn(id, on));
                Ok(Value::Nil)
            }
            "SetVisible" | "SetInvisible" => {
                let show = key == "SetVisible";
                let mut ids = vec![id];
                if let Some(&trailer) = w.trailers.get(&id) { ids.push(trailer) }
                for id in ids {
                    if show { w.invisible.remove(&id); } else { w.invisible.insert(id); }
                    w.commands.push(Command::Visible(id, show));
                }
                Ok(Value::Nil)
            }
            "FireFromWeaponCustom" => {
                if let Some(at) = read_vector(&target) { w.custom_fire.remove(&id); w.fire_points.insert(id, (truthy(&value), at)); }
                Ok(Value::Nil)
            }
            _ => unreachable!(),
        }
    }).map(Some)
}
