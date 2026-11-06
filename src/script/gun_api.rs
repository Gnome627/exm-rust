//! Экспорты Gun: возвращают состояние самого орудия, а не ёмкость запаса из свойств.
use super::*;
use crate::world::{GunProperty, GunRuntime};

pub(super) fn method(lua: &Lua, handle: &Handle, key: &str) -> mlua::Result<Option<Function>> {
    let (set, property) = match key {
        "GetShellsInCurrentCharge" => (false, GunProperty::Charge),
        "SetShellsInCurrentCharge" => (true, GunProperty::Charge),
        "GetShellsInPool" => (false, GunProperty::Pool),
        "SetShellsInPool" => (true, GunProperty::Pool),
        "GetChargeState" => (false, GunProperty::State),
        "SetChargeState" => (true, GunProperty::State),
        _ => return Ok(None),
    };
    let handle = handle.clone();
    lua.create_function(move |lua, (_, value): (Value, Value)| {
        let s = shared(lua);
        let mut sh = s.borrow_mut();
        let w = &mut sh.world;
        let (obj, mounted, proto, class) = match &handle {
            Handle::Entity(id) => {
                let Some(e) = w.get(*id) else { return Ok(Value::Nil) };
                (Some(*id), e.parent.zip(e.slot.clone()), e.prototype.clone(), e.class.clone())
            }
            Handle::Part(vehicle, slot) => {
                let proto = part_proto(w, *vehicle, slot);
                let class = w.class_of(&proto).0;
                (None, Some((*vehicle, slot.clone())), proto, class)
            }
            _ => return Ok(Value::Nil),
        };
        if !crate::affix::GUN_CLASSES.contains(&class.as_str()) { return Ok(Value::Nil) }
        let default = |id| crate::affix::default(w, &proto, id).map_or(0.0, |v| v.0).max(0.0) as u32;
        let capacity = obj.map_or_else(|| default(crate::affix::CHARGE_SIZE), |o| crate::affix::get(w, o, crate::affix::CHARGE_SIZE).max(0.0) as u32);
        let mut state = GunRuntime { charge: capacity, pool: default(crate::affix::SHELLS_IN_POOL), ..Default::default() };
        if let Some(props) = obj.and_then(|o| w.props.get(&o)) {
            if let Some((pool, charge)) = props.shells { state.pool = pool; state.charge = charge; }
            if let Some((raw, elapsed)) = props.gun_state { state.state = raw; state.elapsed = elapsed; }
            else if let Some(time) = props.charging { state.state = 1; state.elapsed = time; }
        }
        if let Some(live) = mounted.as_ref().and_then(|m| w.gun_runtime.get(m)) { state = *live; }
        if !set {
            return Ok(Value::Integer(match property {
                GunProperty::Charge => state.charge as i32,
                GunProperty::Pool => state.pool as i32,
                GunProperty::State => state.state,
            } as i64));
        }
        let value = num(&value) as i32;
        match property {
            GunProperty::Charge => state.charge = (value as u32).min(capacity),
            GunProperty::Pool => state.pool = value as u32,
            GunProperty::State => state.state = value,
        }
        if let Some(obj) = obj {
            let props = w.props.entry(obj).or_default();
            props.shells = Some((state.pool, state.charge));
            props.charging = (state.state == 1).then_some(state.elapsed);
            props.gun_state = Some((state.state, state.elapsed));
        }
        if let Some((vehicle, slot)) = mounted {
            w.gun_runtime.insert((vehicle, slot.clone()), state);
            w.commands.push(Command::GunState(vehicle, slot, property, value));
        }
        Ok(Value::Nil)
    }).map(Some)
}
