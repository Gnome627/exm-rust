//! Нативы PhysicObj и SimplePhysicObj: скорости, интеграция и масса физического тела.
use super::*;
use crate::world::BodyProperty;

pub(super) fn method(lua: &Lua, handle: &Handle, key: &str) -> mlua::Result<Option<Function>> {
    let Handle::Entity(id) = handle else { return Ok(None) };
    if !matches!(key, "GetAngularVelocity" | "SetAngularVelocity" | "GetLinearVelocity" | "SetLinearVelocity" | "SetUpdatingByODE" | "SetMass") { return Ok(None) }
    let id = *id;
    let class = shared(lua).borrow().world.get(id).map(|e| e.class.clone()).unwrap_or_default();
    if !super::api::is_kind_of(&class, if key == "SetMass" { "SimplePhysicObj" } else { "PhysicObj" }) { return Ok(None) }
    let key = key.to_string();
    lua.create_function(move |lua, (_, value): (Value, Value)| {
        let s = shared(lua);
        let mut sh = s.borrow_mut();
        let w = &mut sh.world;
        match key.as_str() {
            "GetAngularVelocity" => vector(lua, w.angular_velocities.get(&id).copied().unwrap_or(Vec3::ZERO)),
            "GetLinearVelocity" => vector(lua, w.velocities.get(&id).copied().unwrap_or(Vec3::ZERO)),
            "SetAngularVelocity" | "SetLinearVelocity" => {
                if let Some(v) = read_vector(&value).filter(|v| v.is_finite()) {
                    if key == "SetAngularVelocity" {
                        w.angular_velocities.insert(id, v);
                        w.commands.push(Command::Body(id, BodyProperty::AngularVelocity(v)));
                    } else {
                        w.velocities.insert(id, v);
                        w.commands.push(Command::Velocity(id, v));
                    }
                }
                Ok(Value::Nil)
            }
            "SetUpdatingByODE" => { w.commands.push(Command::Body(id, BodyProperty::Updating(truthy(&value)))); Ok(Value::Nil) }
            "SetMass" => { w.commands.push(Command::Body(id, BodyProperty::Mass(num(&value)))); Ok(Value::Nil) }
            _ => unreachable!(),
        }
    }).map(Some)
}
