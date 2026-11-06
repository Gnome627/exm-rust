//! Старые PP_MOTION_BLUR / PP_MOTION_BLUR_ALPHA / PP_BLOOM: это параметры профиля,
//! не переменные нашего менеджера постэффектов (и оригинал меняет только Profile::SetParam).
use super::*;

#[derive(Clone)]
struct Values { blur: String, alpha: String, bloom: String }
impl Default for Values {
    fn default() -> Self { Self { blur: "no".into(), alpha: "0".into(), bloom: "no".into() } }
}

pub(super) fn profile(root: &Path) -> Option<(PathBuf, PathBuf)> {
    let config = crate::game::read_config(root);
    let data = root.join(config.get("pathtoprofiles").map(String::as_str).unwrap_or("data/profiles").replace('\\', "/"));
    let own = root.join("exm_profile");
    let selected = std::fs::read_to_string(own.join("profile.txt")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        .or_else(|| config.get("profile").cloned());
    let file = config.get("profilefilename").map(String::as_str).unwrap_or("profile.xml");
    let mut all = Vec::new();
    for (dir, marker) in [(data.clone(), file), (own.join("profiles"), "settings.xml")] {
        all.extend(std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.path().join(marker).is_file()).filter_map(|e| e.file_name().into_string().ok()));
    }
    all.sort(); all.dedup();
    // ProfileManager::Init: исчезнувший последний профиль заменяется первым, как у меню движка.
    let selected = selected.filter(|p| all.contains(p)).or_else(|| all.into_iter().next())?;
    let source = data.join(&selected).join(file);
    let folder = own.join("profiles").join(selected);
    (source.is_file() || folder.join("settings.xml").is_file()).then(|| (source, folder.join("legacy_lua.xml")))
}

fn load(source: &Path, own: &Path) -> Values {
    let mut v = Values::default();
    if let Ok(doc) = xml::load(source) {
        if let Some(params) = doc.child("Params") {
            for p in params.children_named("Param") {
                let Some(text) = p.child("Value").and_then(|p| p.attr("GAIParam_Value")) else { continue };
                match p.attr("Id").unwrap_or("") {
                    "PP_MOTION_BLUR" | "11" => v.blur = text.into(),
                    "PP_MOTION_BLUR_ALPHA" | "12" => v.alpha = text.into(),
                    "PP_BLOOM" | "13" => v.bloom = text.into(),
                    _ => {}
                }
            }
        }
    }
    if let Some(doc) = crate::settings::load_own(own) {
        if let Some(s) = doc.attr("PP_MOTION_BLUR") { v.blur = s.into() }
        if let Some(s) = doc.attr("PP_MOTION_BLUR_ALPHA") { v.alpha = s.into() }
        if let Some(s) = doc.attr("PP_BLOOM") { v.bloom = s.into() }
    }
    v
}

pub(super) fn install(lua: &Lua, globals: &Table) -> mlua::Result<()> {
    let cache = Rc::new(RefCell::new(HashMap::<PathBuf, Values>::new()));
    for (name, index, set) in [
        ("GetProfileMotionBlur", 0, false), ("SetProfileMotionBlur", 0, true),
        ("GetProfileMotionBlurAlpha", 1, false), ("SetProfileMotionBlurAlpha", 1, true),
        ("GetProfileBloom", 2, false), ("SetProfileBloom", 2, true),
    ] {
        let cache = cache.clone();
        globals.set(name, lua.create_function(move |lua, args: Variadic<Value>| {
            if args.len() != set as usize { return Ok(Value::Nil) }
            let root = shared(lua).borrow().cine_root.clone();
            let Some((source, own)) = profile(&root) else { return Ok(Value::Nil) };
            let mut cache = cache.borrow_mut();
            let values = cache.entry(own.clone()).or_insert_with(|| load(&source, &own));
            let slot = match index { 0 => &mut values.blur, 1 => &mut values.alpha, _ => &mut values.bloom };
            if !set {
                return Ok(if index == 1 { Value::Number(slot.parse::<f64>().unwrap_or(0.0)) } else { flag(slot == "yes") });
            }
            // В том числе Alpha: n_SetProfileMotionBlurAlpha проверяет ARGTYPE_BOOL, а не float.
            let Value::Boolean(on) = args[0] else { return Ok(Value::Nil) };
            *slot = if on { "yes" } else { "no" }.into();
            let mut node = xml::Element::new("profile");
            node.set("PP_MOTION_BLUR", &values.blur).set("PP_MOTION_BLUR_ALPHA", &values.alpha).set("PP_BLOOM", &values.bloom);
            // Свой файл UTF-8, как settings.xml; data/profiles остаётся нетронутым.
            if let Some(parent) = own.parent() { std::fs::create_dir_all(parent).map_err(mlua::Error::external)?; }
            let text = xml::write(&node).replace("windows-1251", "utf-8");
            std::fs::write(&own, text).map_err(mlua::Error::external)?;
            Ok(Value::Nil)
        })?)?;
    }
    Ok(())
}
