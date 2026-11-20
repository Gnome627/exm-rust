//! Старые PP_MOTION_BLUR / PP_MOTION_BLUR_ALPHA / PP_BLOOM: это параметры профиля,
//! не переменные нашего менеджера постэффектов (и оригинал меняет только Profile::SetParam).
//! Лежат в `profile.xml` выбранного профиля, как у оригинала (№321).
use super::*;

pub(super) fn install(lua: &Lua, globals: &Table) -> mlua::Result<()> {
    for (name, id, set) in [
        ("GetProfileMotionBlur", "PP_MOTION_BLUR", false), ("SetProfileMotionBlur", "PP_MOTION_BLUR", true),
        ("GetProfileMotionBlurAlpha", "PP_MOTION_BLUR_ALPHA", false), ("SetProfileMotionBlurAlpha", "PP_MOTION_BLUR_ALPHA", true),
        ("GetProfileBloom", "PP_BLOOM", false), ("SetProfileBloom", "PP_BLOOM", true),
    ] {
        globals.set(name, lua.create_function(move |lua, args: Variadic<Value>| {
            if args.len() != set as usize { return Ok(Value::Nil) }
            let root = shared(lua).borrow().cine_root.clone();
            // ProfileManager::Init: исчезнувший последний профиль заменяется первым, как у меню движка.
            let Some(profile) = crate::settings::current_profile_in(&root) else { return Ok(Value::Nil) };
            if !set {
                let v = crate::settings::profile_param(&root, &profile, id).unwrap_or_default();
                return Ok(if id == "PP_MOTION_BLUR_ALPHA" { Value::Number(v.trim().parse::<f64>().unwrap_or(0.0)) } else { flag(v == "yes") });
            }
            // В том числе Alpha: n_SetProfileMotionBlurAlpha проверяет ARGTYPE_BOOL, а не float.
            let Value::Boolean(on) = args[0] else { return Ok(Value::Nil) };
            crate::settings::set_profile_param(&root, &profile, id, if on { "yes" } else { "no" }).map_err(mlua::Error::external)?;
            Ok(Value::Nil)
        })?)?;
    }
    Ok(())
}
