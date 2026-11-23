//! Сетевые сохранения и снимок мира для подключения (`MULTYPLAYER-TODO.md`, «Сохранения», «Технические заметки»: снимок —
//! по формату сейва). Всё лежит в своей папке в корне игры `exm_net/`, а не среди сейвов профиля:
//! - `host/` — сетевое сохранение хоста: обычный сейв движка (`save::write`) и `session.xml` (пароль сессии и известные
//!   игроки). Пишется, когда игрок входит (тем же сейвом собирается его снимок) и выходит, и когда хост уходит из игры;
//!   «Продолжить» в окне «Новая игра» загружает его.
//! - `joined/` — снимок мира хоста, принятый гостем; гость загружает его вместо новой игры.
//! - `guest/<id хоста>/` — свой сейв гостя в мире этого хоста: из него при следующем входе берётся личное — машина с
//!   частями и грузом, деньги (`personalize`).
//! - `saves/` — сохранения хоста посреди сетевой игры (быстрые, «Сохранить», автосохранения скриптов): свой список окна
//!   загрузки, которого не видно в одиночной игре (`save::own_dir`); «Продолжить» берёт самое свежее (`latest`).
//!
//! Снимок по сети — папка сейва без снимка экрана, сложенная в один блок (`pack`: имя и байты каждого файла) и сжатая
//! deflate (XML сжимается раз в 8–10).

use crate::formats::xml::{self, Element};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 4] = b"EXNS";
/// Машина и деньги гостя при первом входе (`MULTYPLAYER-TODO.md`, «Появление игроков»; 100 монет — решение пользователя
/// 26.10.2026).
pub const GUEST_CAR: &str = "Bug01";
pub const GUEST_MONEY: i64 = 100;

/// Машина нового игрока целиком — узел машины игрока в сцене первой карты (части, гаджеты, груз), как у новой игры:
/// у мода nekto двигатель, КПП и бак — гаджеты-дети машины, и без них она не едет (№343, #123). Номера объектов
/// убраны — у хоста они заняты его машиной; ход и место не берутся.
pub fn start_car_node(game: &crate::game::Game, first_level: &str) -> Option<Element> {
    let scene = crate::level::map_file(&game.root.join("data").join("maps").join(first_level), "dynamicscene.xml");
    let doc = xml::load(&scene).ok()?;
    let player = doc.children_named("Object").find(|o| o.attr("Prototype").is_some_and(|p| p.eq_ignore_ascii_case("player")))?;
    let mut car = player.children_named("Object").find(|o| o.attr("Pos").is_some())?.clone();
    let defaults = crate::generator::default_parts(game, car.attr("Prototype")?);
    complete_start_parts(&mut car, defaults);
    fn strip_ids(e: &mut Element) {
        e.attrs.retain(|(k, _)| !k.eq_ignore_ascii_case("ObjectId"));
        for c in &mut e.children {
            strip_ids(c);
        }
    }
    strip_ids(&mut car);
    car.children.retain(|c| c.name != "Runtime" && c.name != "Trailer");
    // Гаджеты сцены ещё не наложены на части (их накладывает постановка новой игры, №325), а снимок грузится как сейв.
    for g in car.children.iter_mut().filter(|c| c.name == "Object") {
        g.set(FRESH_START, 1);
    }
    Some(car)
}

/// В сцене пропуск гнезда означает часть прототипа, в полном сейве — пустое гнездо (№353, #125).
fn complete_start_parts(car: &mut Element, defaults: impl IntoIterator<Item = (String, String)>) {
    let parts = match car.children.iter().position(|node| node.name.eq_ignore_ascii_case("Parts")) {
        Some(index) => &mut car.children[index],
        None => car.add(Element::new("Parts")),
    };
    let mut defaults: Vec<_> = defaults.into_iter().collect();
    defaults.sort();
    for (slot, prototype) in defaults {
        if !prototype.is_empty() && !parts.children.iter().any(|part| part.name.eq_ignore_ascii_case(&slot)) {
            parts.add(Element::new(&slot)).set("present", "yes").set("Prototype", prototype);
        }
    }
}

/// Метка стартовой машины и её гаджетов в снимке. Реестр применяет гаджеты и заправляет машину после их установки.
/// В последующие сейвы метка не попадает: в них уже записаны свойства частей и остаток топлива.
pub const FRESH_START: &str = "ExmFresh";

/// Части машины, что остаются при возрождении гостя (решение пользователя 18.11.2026): кабина, кузов, шасси.
const RESPAWN_PARTS: [&str; 3] = ["CABIN", "BASKET", "CHASSIS"];

/// Возрождение гостя (решение пользователя 18.11.2026): прошлая машина с её кабиной, кузовом и шасси (аффиксы целы),
/// целая — без остова, повреждений мешей, вмятин и оторванных колёс; орудия всех гнёзд, гаджеты, прицеп и груз
/// пропадают, денег `GUEST_MONEY`. Гаджеты правят свойства частей — снимать их надо в реестре до записи
/// (`Drive::net_strip_dead`), здесь убираются их узлы. `player` — объект игрока (`Prototype="player"`).
pub fn respawn_player(player: &mut Element) {
    player.attrs.retain(|(k, _)| k != "Money");
    player.set("Money", GUEST_MONEY);
    let Some(car) = player.children.iter_mut().find(|c| c.name == "Object") else { return };
    without_motion(car);
    car.children.retain(|c| c.name != "Object" && c.name != "Trailer");
    if let Some(rt) = car.children.iter_mut().find(|c| c.name == "Runtime") {
        rt.attrs.retain(|(k, _)| !matches!(k.as_str(), "TimeAfterDeath" | "DeathDamage" | "NumBlownParts"));
    }
    if let Some(repo) = car.children.iter_mut().find(|c| c.name == "Repository") {
        repo.children.clear();
    }
    if let Some(parts) = car.children.iter_mut().find(|c| c.name == "Parts") {
        parts.children.retain(|p| RESPAWN_PARTS.iter().any(|s| p.name.eq_ignore_ascii_case(s)));
        for p in &mut parts.children {
            let max = p.attr("MaxDurability").map(str::to_string);
            p.attrs.retain(|(k, _)| k != "Durability");
            if let Some(m) = max {
                p.set("Durability", m);
            }
            // Ход части: меши, дым, декали, вмятины — прочь; у шасси бак остаётся, здоровье — полное.
            let chassis = p.name.eq_ignore_ascii_case("CHASSIS");
            let fuel = p.child("Runtime").and_then(|r| r.attr("Fuel")).map(str::to_string);
            let health = p.attr("MaxHealth").map(str::to_string);
            p.children.retain(|c| c.name != "Runtime");
            if chassis && (fuel.is_some() || health.is_some()) {
                let rt = p.add(Element::new("Runtime"));
                if let Some(h) = health {
                    rt.set("Health", h);
                }
                if let Some(f) = fuel {
                    rt.set("Fuel", f);
                }
            }
        }
    }
}

/// Свой сейв гостя (`exm_net/guest/<хост>`), записанный, пока он мёртв: личное — как после возрождения
/// (`respawn_player`), чтобы выход и вход за время ожидания не сохраняли деньги и груз и не ставили остов.
pub fn respawn_save(dir: &Path) -> Result<()> {
    let path = dir.join("maps").join("currentmap.xml");
    let mut doc = xml::load(&path)?;
    respawn_player(player_mut(&mut doc).context("в сохранении нет игрока")?);
    xml::save(&doc, &path)
}

pub fn dir(root: &Path) -> PathBuf {
    root.join("exm_net")
}

pub fn host_dir(root: &Path) -> PathBuf {
    dir(root).join("host")
}

pub fn joined_dir(root: &Path) -> PathBuf {
    dir(root).join("joined")
}

pub fn guest_dir(root: &Path, host: &str) -> PathBuf {
    dir(root).join("guest").join(host)
}

pub fn saves_dir(root: &Path) -> PathBuf {
    dir(root).join("saves")
}

/// Есть ли сейв в папке (`maps/currentmap.xml`).
pub fn has_save(dir: &Path) -> bool {
    dir.join("maps").join("currentmap.xml").is_file()
}

/// Самое свежее сетевое сохранение хоста: `host/` или одно из `saves/`.
pub fn latest(root: &Path) -> Option<PathBuf> {
    let saves = std::fs::read_dir(saves_dir(root)).into_iter().flatten().flatten().map(|e| e.path());
    let when = |d: &PathBuf| std::fs::metadata(d.join("maps").join("currentmap.xml")).and_then(|m| m.modified()).ok();
    std::iter::once(host_dir(root)).chain(saves).filter(|d| has_save(d)).max_by_key(when)
}

/// Папку сейва — в один сжатый блок; снимок экрана не нужен.
pub fn pack(dir: &Path) -> Result<Vec<u8>> {
    let mut files = Vec::new();
    collect(dir, dir, &mut files)?;
    let mut raw = MAGIC.to_vec();
    raw.extend_from_slice(&(files.len() as u32).to_le_bytes());
    for (rel, data) in &files {
        raw.extend_from_slice(&(rel.len() as u16).to_le_bytes());
        raw.extend_from_slice(rel.as_bytes());
        raw.extend_from_slice(&(data.len() as u32).to_le_bytes());
        raw.extend_from_slice(data);
    }
    Ok(miniz_oxide::deflate::compress_to_vec(&raw, 6))
}

fn collect(root: &Path, at: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    for e in std::fs::read_dir(at).with_context(|| format!("папка {}", at.display()))? {
        let p = e?.path();
        if p.is_dir() {
            collect(root, &p, out)?;
        } else if !p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("screenshot.tga")) {
            let rel = p.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
            out.push((rel, std::fs::read(&p)?));
        }
    }
    Ok(())
}

/// Блок `pack` — в папку (прежнее содержимое убирается). Пути только внутри папки: блок пришёл по сети.
pub fn unpack(data: &[u8], dir: &Path) -> Result<()> {
    let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(data, crate::net::SNAP_MAX * 16).map_err(|e| anyhow::anyhow!("снимок не распаковался: {e:?}"))?;
    let mut i = 0usize;
    let mut take = |n: usize| -> Result<&[u8]> {
        let s = raw.get(i..i + n).context("снимок обрезан")?;
        i += n;
        Ok(s)
    };
    if take(4)? != MAGIC {
        bail!("это не снимок мира");
    }
    let count = u32::from_le_bytes(take(4)?.try_into()?) as usize;
    let mut files = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        let n = u16::from_le_bytes(take(2)?.try_into()?) as usize;
        let rel = String::from_utf8(take(n)?.to_vec())?;
        let len = u32::from_le_bytes(take(4)?.try_into()?) as usize;
        let body = take(len)?.to_vec();
        let ok = !rel.is_empty() && !rel.starts_with('/') && !rel.contains(':') && rel.split('/').all(|c| !c.is_empty() && c != "..");
        if !ok {
            bail!("недопустимый путь в снимке: {rel}");
        }
        files.push((rel, body));
    }
    if dir.exists() {
        std::fs::remove_dir_all(dir).with_context(|| format!("не очистить {}", dir.display()))?;
    }
    for (rel, body) in files {
        let p = dir.join(&rel);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&p, body)?;
    }
    Ok(())
}

/// Объект игрока сцены (`Prototype="player"`) и его машина (первый ребёнок `Object`).
fn player_mut(doc: &mut Element) -> Option<&mut Element> {
    scene_mut(doc)?.children.iter_mut().find(|o| o.name == "Object" && o.attr("Prototype").is_some_and(|p| p.eq_ignore_ascii_case("player")))
}

fn scene_mut(doc: &mut Element) -> Option<&mut Element> {
    let general = if doc.name.eq_ignore_ascii_case("General") { doc } else { doc.children.iter_mut().find(|c| c.name.eq_ignore_ascii_case("General"))? };
    general.children.iter_mut().find(|c| c.name.eq_ignore_ascii_case("DynamicScene"))
}

fn player_of(doc: &Element) -> Option<&Element> {
    let general = if doc.name.eq_ignore_ascii_case("General") { doc } else { doc.child("General")? };
    general.child("DynamicScene")?.children_named("Object").find(|o| o.attr("Prototype").is_some_and(|p| p.eq_ignore_ascii_case("player")))
}

/// Личные данные участников, сохранённые вместе с конкретным миром хоста.
/// Отдельный файл попадает в снимок через `pack` и не зависит от последнего входа гостя.
pub const PLAYERS_FILE: &str = "netpersonal.xml";
const LINEAGE_FILE: &str = "net-lineage";
const CAMPAIGN_FILE: &str = "net-campaign";

/// Идентификатор кампании отличает новый мир от продолжения после перезапуска хоста.
pub fn write_campaign(dir: &Path, campaign: Option<u64>) -> Result<()> {
    let path = dir.join(CAMPAIGN_FILE);
    if let Some(id) = campaign { std::fs::write(path, id.to_string())?; }
    else if path.exists() { std::fs::remove_file(path)?; }
    Ok(())
}

pub fn read_campaign(dir: &Path) -> Option<u64> {
    std::fs::read_to_string(dir.join(CAMPAIGN_FILE)).ok()?.trim().parse().ok()
}

/// Старые сохранения без идентификатора остаются совместимыми; новая кампания — отдельная от прошлой.
pub fn own_in_campaign(own: &Path, campaign: Option<u64>, require_match: bool) -> bool {
    !require_match || campaign.is_none() || read_campaign(own) == campaign
}

pub fn write_lineage(dir: &Path, lineage: (u64, u32)) -> Result<()> {
    std::fs::write(dir.join(LINEAGE_FILE), format!("{} {}", lineage.0, lineage.1))?;
    Ok(())
}

pub fn read_lineage(dir: &Path) -> Option<(u64, u32)> {
    let text = std::fs::read_to_string(dir.join(LINEAGE_FILE)).ok()?;
    let mut parts = text.split_whitespace();
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

#[derive(Clone, Default)]
pub struct PlayerStates {
    players: Vec<(String, String, Element)>,
}

impl PlayerStates {
    pub fn load(dir: &Path) -> Result<Option<Self>> {
        let path = dir.join(PLAYERS_FILE);
        if !path.exists() { return Ok(None); }
        let doc = xml::load(&path)?;
        if doc.name != "NetPersonal" { bail!("неверный файл личных данных игроков"); }
        let mut result = Self::default();
        for entry in doc.children_named("Player") {
            let id = entry.attr("Id").context("нет идентификатора игрока")?;
            let map = entry.attr("Map").context("нет карты игрока")?;
            let player = entry.child("Object").context("нет данных игрока")?;
            result.set(id, map, player.clone())?;
        }
        Ok(Some(result))
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let mut doc = Element::new("NetPersonal");
        for (id, map, player) in &self.players {
            doc.add(Element::new("Player")).set("Id", id).set("Map", map).children.push(player.clone());
        }
        xml::save(&doc, &dir.join(PLAYERS_FILE))
    }

    pub fn set(&mut self, id: &str, map: &str, player: Element) -> Result<()> {
        if crate::net::NetId::parse(id).is_none() || map.is_empty() || !player.attr("Prototype").is_some_and(|p| p.eq_ignore_ascii_case("player")) || player.child("Object").is_none() {
            bail!("неверные личные данные игрока");
        }
        self.players.retain(|(old, _, _)| old != id);
        self.players.push((id.to_string(), map.to_string(), player));
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Element> {
        self.players.iter().find(|(key, _, _)| key == id).map(|(_, _, p)| p)
    }

    pub fn on_map(&self, id: &str, map: &str) -> bool {
        self.players.iter().any(|(key, m, _)| key == id && m.eq_ignore_ascii_case(map))
    }
}

/// Личные узлы `GUI` сейва (не игрока, поэтому в снимке хоста — хостовы): группы оружия — привязки орудий к клавишам
/// (#119), личные отклонения отношений гостя (`NetRelations`, #115). Личное игрока везёт свои дочерними узлами объекта
/// игрока, `personalize` кладёт их в `GUI` снимка.
const PERSONAL_GUI: [&str; 2] = ["WeaponGroupManager", "NetRelations"];

fn gui_mut(doc: &mut Element) -> Option<&mut Element> {
    let general = if doc.name.eq_ignore_ascii_case("General") { doc } else { doc.children.iter_mut().find(|c| c.name.eq_ignore_ascii_case("General"))? };
    if !general.children.iter().any(|c| c.name == "GUI") {
        general.add(Element::new("GUI"));
    }
    general.children.iter_mut().find(|c| c.name == "GUI")
}

fn gui_of(doc: &Element) -> Option<&Element> {
    let general = if doc.name.eq_ignore_ascii_case("General") { doc } else { doc.child("General")? };
    general.child("GUI")
}

/// Игрок сейва с его личными узлами `GUI` (см. `PERSONAL_GUI`).
fn player_personal(doc: &Element) -> Option<Element> {
    let mut player = player_of(doc)?.clone();
    player.children.retain(|c| !PERSONAL_GUI.contains(&c.name.as_str()));
    if let Some(gui) = gui_of(doc) {
        player.children.extend(gui.children.iter().filter(|c| PERSONAL_GUI.contains(&c.name.as_str())).cloned());
    }
    Some(player)
}

/// Из личного сейва берётся только игрок (с личными узлами `GUI`), без чужого мира и путей.
pub fn personal_player(dir: &Path) -> Result<Element> {
    let doc = xml::load(&dir.join("maps").join("currentmap.xml"))?;
    player_personal(&doc).context("в личном сохранении нет игрока")
}

pub fn pack_personal(dir: &Path) -> Result<Vec<u8>> {
    let source = xml::load(&dir.join("maps").join("currentmap.xml"))?;
    let mut doc = Element::new("PersonalPlayer");
    doc.set("Map", map_of(&source).context("в сохранении нет карты")?);
    doc.children.push(player_personal(&source).context("в сохранении нет игрока")?);
    Ok(miniz_oxide::deflate::compress_to_vec(xml::write(&doc).as_bytes(), 6))
}

pub fn unpack_personal(data: &[u8]) -> Result<(String, Element)> {
    let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(data, 2 << 20).map_err(|e| anyhow::anyhow!("данные игрока не распаковались: {e:?}"))?;
    let doc = xml::parse(std::str::from_utf8(&raw)?)?;
    if doc.name != "PersonalPlayer" { bail!("неверный формат данных игрока"); }
    let map = doc.attr("Map").context("нет карты игрока")?.to_string();
    let player = doc.child("Object").cloned().context("нет объекта игрока")?;
    Ok((map, player))
}

/// Личное — в снимок хоста: машина хоста в нём заменяется машиной гостя. `own` — свой прошлый сейв в мире этого хоста
/// (машина с частями, грузом и состоянием, деньги); нет — `GUEST_CAR` с частями по умолчанию и `GUEST_MONEY`.
/// Номер, имя и группировка машины остаются хоста: на них ссылаются скрипты мира. Место — своё: `me` — свой
/// идентификатор (`None` — возрождение), по нему — место из мест хоста (`Places`: игрок вернулся или хост загрузил
/// сейв). Места из своего сейва не берутся: мир хоста мог смениться (начал сначала, загрузил старый сейв). Своего места
/// нет — машина стоит на месте хоста, и гость встанет к нему сам (`join_near_host`). Ответ — `true`, если место своё.
/// Ход машины из `Runtime` — прочь: скорости, передача, обороты и места колёс сняты там, где машина была (у гостя — в его
/// мире, у машины хоста — для её прототипа), а встаёт она на место машины хоста. Колёса оставались за сотни метров от
/// кузова: машина замирала, а гость ехал невидимым телом (issue #34). Прочее (`ImmortalMode`) — как было.
fn without_motion(car: &mut xml::Element) {
    if let Some(rt) = car.children.iter_mut().find(|c| c.name == "Runtime") {
        rt.attrs.retain(|(k, _)| !matches!(k.as_str(), "LinearVelocity" | "AngularVelocity" | "CurrentGear" | "EngineRPM"));
        rt.children.retain(|c| c.name != "Wheels");
    }
}

pub fn personalize(dir: &Path, own: Option<&Path>, me: Option<&str>) -> Result<bool> {
    personalize_mode(dir, own, me, true, GUEST_CAR, None, false)
}

/// `start` — прототип машины без своего сейва, `start_node` — она же из сцены целиком (`start_car_node`: части и
/// гаджеты новой игры); `respawn` — возрождение: личное чистится `respawn_player`, место — у хоста (`me` тогда `None`).
pub fn personalize_mode(dir: &Path, own: Option<&Path>, me: Option<&str>, restore: bool, start: &str, start_node: Option<&Element>, respawn: bool) -> Result<bool> {
    let path = dir.join("maps").join("currentmap.xml");
    let mut doc = xml::load(&path)?;
    let map = map_of(&doc).unwrap_or("").to_string();
    let states = if restore { PlayerStates::load(dir)? } else { None };
    let mine = if let Some(states) = &states {
        me.and_then(|id| states.get(id)).cloned()
    } else {
        // Старые сохранения не содержали личных данных: совместимость с прежним входом.
        match own.filter(|o| has_save(o)) {
            Some(o) => Some(personal_player(o)?),
            None => None,
        }
    };
    // Своё место — из мест хоста этой карты.
    let fmt = |v: &[f32]| v.iter().map(|x| format!("{x:.3}")).collect::<Vec<_>>().join(" ");
    let personal_place = states.as_ref().filter(|s| me.is_some_and(|id| s.on_map(id, &map))).and_then(|_| mine.as_ref())
        .and_then(|p| p.child("Object"))
        .and_then(|car| Some((car.attr("Pos")?.to_string(), car.attr("Rot")?.to_string())));
    let place = personal_place.or_else(|| me.and_then(|id| Places::load(dir).filter(|p| p.map.eq_ignore_ascii_case(&map))?.get(id)).map(|(p, r)| (fmt(&p), fmt(&r))));
    let player = player_mut(&mut doc).context("в снимке нет игрока")?;
    let Some(car) = player.children.iter_mut().find(|c| c.name == "Object") else { bail!("в снимке у игрока нет машины") };
    if let Some((pos, rot)) = &place {
        car.set("Pos", pos.as_str()).set("Rot", rot.as_str());
    }
    match mine.as_ref().and_then(|p| Some((p, p.children_named("Object").next()?))) {
        Some((p, my_car)) => {
            for a in ["Prototype", "SkinNumber"] {
                car.attrs.retain(|(k, _)| k != a);
                if let Some(v) = my_car.attr(a) {
                    car.set(a, v);
                }
            }
            car.children = my_car.children.clone();
            without_motion(car);
            player.attrs.retain(|(k, _)| k != "Money");
            if let Some(m) = p.attr("Money") {
                player.set("Money", m);
            }
        }
        None => {
            car.attrs.retain(|(k, _)| k != "Prototype" && k != "SkinNumber");
            car.set("Prototype", start);
            car.children.retain(|c| c.name != "Parts" && c.name != "Repository" && c.name != "Object" && c.name != "Trailer");
            // Части и гаджеты новой игры (№343): без них гость стоял без орудий, а с модом nekto — и без двигателя.
            if let Some(node) = start_node.filter(|n| n.attr("Prototype").is_some_and(|p| p.eq_ignore_ascii_case(start))) {
                if let Some(skin) = node.attr("SkinNumber") {
                    car.set("SkinNumber", skin);
                }
                car.children.retain(|c| c.name == "Runtime");
                car.children.extend(node.children.iter().cloned());
                if !respawn {
                    car.set(FRESH_START, 1);
                }
            }
            without_motion(car);
            player.attrs.retain(|(k, _)| k != "Money");
            player.set("Money", GUEST_MONEY);
        }
    }
    player.children.retain(|c| !PERSONAL_GUI.contains(&c.name.as_str()));
    if respawn {
        respawn_player(player);
    }
    // Личные узлы `GUI` — свои (`PERSONAL_GUI`): группы оружия у хоста свои, а снимок нёс их гостю, и после каждой
    // загрузки, переезда и перезапуска привязки гостя сбрасывались (#119). Своих нет (первый вход) — никаких: группы
    // встанут по типам орудий.
    let own: Vec<Element> = mine.iter().flat_map(|p| p.children.iter().filter(|c| PERSONAL_GUI.contains(&c.name.as_str())).cloned()).collect();
    if let Some(gui) = gui_mut(&mut doc) {
        gui.children.retain(|c| !PERSONAL_GUI.contains(&c.name.as_str()));
        gui.children.extend(own);
    }
    // Поручения барменов — личные (№220): у гостя только свои, их ведёт хост и шлёт зеркалом (`dynquests::apply_mirror`).
    if let Some(scene) = scene_mut(&mut doc) {
        scene.children.retain(|o| !(o.name == "Object" && o.attr("Prototype").is_some_and(|p| p.to_ascii_lowercase().starts_with("dynamicquest"))));
    }
    xml::save(&doc, &path)?;
    Ok(place.is_some())
}

/// Карта сейва (`General MapName`).
fn map_of(doc: &Element) -> Option<&str> {
    let general = if doc.name.eq_ignore_ascii_case("General") { doc } else { doc.child("General")? };
    general.attr("MapName")
}

/// Файл мест машин игроков сети в сейве хоста.
pub const PLACES_FILE: &str = "netplayers.xml";

/// Где стояли машины игроков сети в мире хоста (`netplayers.xml` рядом с `maps/` сейва хоста): игрок по идентификатору,
/// место и поворот (`x y z w`). Вернувшийся игрок и игрок после загрузки сейва хостом встают на своё место из этого
/// файла, а не к хосту (`personalize`; к хосту — только впервые вошедший и возродившийся). Места только одной карты —
/// `map`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places {
    pub map: String,
    pub cars: Vec<(String, [f32; 3], [f32; 4])>,
}

impl Places {
    pub fn load(dir: &Path) -> Option<Places> {
        let bytes = std::fs::read(dir.join(PLACES_FILE)).ok()?;
        let doc = xml::parse(&String::from_utf8_lossy(&bytes)).ok()?;
        let floats = |p: &Element, k: &str| -> Option<Vec<f32>> { p.attr(k)?.split_whitespace().map(|v| v.parse().ok()).collect() };
        let cars = doc
            .children_named("Player")
            .filter_map(|p| {
                let (pos, rot) = (floats(p, "Pos")?, floats(p, "Rot")?);
                Some((p.attr("Id")?.to_string(), <[f32; 3]>::try_from(pos).ok()?, <[f32; 4]>::try_from(rot).ok()?))
            })
            .collect();
        Some(Places { map: doc.attr("Map").unwrap_or("").to_string(), cars })
    }

    /// Записать в папку сейва; мест нет — убрать прежний файл (папка `host/` переписывается сейв за сейвом).
    pub fn save(&self, dir: &Path) -> Result<()> {
        let path = dir.join(PLACES_FILE);
        if self.cars.is_empty() {
            if path.exists() {
                std::fs::remove_file(&path)?;
            }
            return Ok(());
        }
        let esc = |v: &str| v.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
        let mut text = format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<NetPlayers Map=\"{}\">\n", esc(&self.map));
        for (id, p, r) in &self.cars {
            text += &format!("\t<Player Id=\"{}\" Pos=\"{:.3} {:.3} {:.3}\" Rot=\"{:.4} {:.4} {:.4} {:.4}\" />\n", esc(id), p[0], p[1], p[2], r[0], r[1], r[2], r[3]);
        }
        text += "</NetPlayers>\n";
        std::fs::create_dir_all(dir)?;
        std::fs::write(path, text)?;
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<([f32; 3], [f32; 4])> {
        self.cars.iter().find(|c| c.0 == id).map(|c| (c.1, c.2))
    }

    /// Запомнить место игрока (известного — заменить).
    pub fn set(&mut self, id: &str, pos: [f32; 3], rot: [f32; 4]) {
        match self.cars.iter_mut().find(|c| c.0 == id) {
            Some(c) => (c.1, c.2) = (pos, rot),
            None => self.cars.push((id.to_string(), pos, rot)),
        }
    }
}

/// Сессия хоста (`session.xml` сетевого сохранения): пароль — его меняют только руками в файле (`MULTYPLAYER-TODO.md`), —
/// идентификатор хоста (по нему гости хранят своё: `guest_dir`, поэтому продолженная игра идёт под тем же) и все игроки,
/// которые когда-либо заходили.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    pub password: String,
    pub host_id: String,
    /// Идентификатор, ник и аватар.
    pub players: Vec<(String, String, String)>,
}

impl Session {
    pub fn load(root: &Path) -> Option<Session> {
        let bytes = std::fs::read(host_dir(root).join("session.xml")).ok()?;
        let doc = xml::parse(&String::from_utf8_lossy(&bytes)).ok()?;
        let players = doc.children_named("Player").filter_map(|p| Some((p.attr("Id")?.to_string(), p.attr("Nick").unwrap_or("").to_string(), p.attr("Avatar").unwrap_or("").to_string()))).collect();
        Some(Session { password: doc.attr("Password").unwrap_or("").to_string(), host_id: doc.attr("HostId").unwrap_or("").to_string(), players })
    }

    /// Записать (UTF-8: ники по-русски).
    pub fn save(&self, root: &Path) -> Result<()> {
        let esc = |v: &str| v.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
        let mut text = format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<Session Password=\"{}\" HostId=\"{}\">\n", esc(&self.password), esc(&self.host_id));
        for (id, nick, avatar) in &self.players {
            text += &format!("\t<Player Id=\"{}\" Nick=\"{}\" Avatar=\"{}\" />\n", esc(id), esc(nick), esc(avatar));
        }
        text += "</Session>\n";
        let d = host_dir(root);
        std::fs::create_dir_all(&d)?;
        std::fs::write(d.join("session.xml"), text)?;
        Ok(())
    }

    /// Запомнить игрока (новый — в конец, известный — с новым ником и аватаром).
    pub fn remember(&mut self, id: &str, nick: &str, avatar: &str) {
        match self.players.iter_mut().find(|p| p.0 == id) {
            Some(p) => (p.1, p.2) = (nick.to_string(), avatar.to_string()),
            None => self.players.push((id.to_string(), nick.to_string(), avatar.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("exm_netsave_{name}_{}", std::process::id()))
    }

    const SCENE: &str = r#"<General MapName="r1m1"><DynamicScene>
        <Object ObjectId="1" Prototype="player" Money="439"><Object ObjectId="4377" Name="MyCar" Prototype="Kamaz" SkinNumber="3" Pos="1 2 3">
            <Runtime ImmortalMode="0"/><Parts><CABIN Prototype="cabin1"/></Parts><Repository><Item Prototype="beer"/></Repository></Object></Object>
        <Object ObjectId="2" Prototype="Barrel"/></DynamicScene></General>"#;

    #[test]
    fn pack_unpack_roundtrip_skips_screenshot() {
        let (a, b) = (tmp("a"), tmp("b"));
        let _ = std::fs::remove_dir_all(&a);
        std::fs::create_dir_all(a.join("maps")).unwrap();
        std::fs::write(a.join("maps/currentmap.xml"), SCENE.repeat(50)).unwrap();
        std::fs::write(a.join("saveinfo.xml"), "<SaveInfo Name=\"сеть\"/>").unwrap();
        std::fs::write(a.join("screenshot.tga"), vec![7u8; 1000]).unwrap();
        let blob = pack(&a).unwrap();
        assert!(blob.len() < SCENE.len() * 50 / 4, "сжатие: {}", blob.len());
        unpack(&blob, &b).unwrap();
        assert_eq!(std::fs::read_to_string(b.join("maps/currentmap.xml")).unwrap(), SCENE.repeat(50));
        assert!(b.join("saveinfo.xml").is_file() && !b.join("screenshot.tga").exists());
        assert!(unpack(b"junk", &b).is_err());
        let _ = (std::fs::remove_dir_all(&a), std::fs::remove_dir_all(&b));
    }

    /// Сохранения хоста посреди сетевой игры — в `exm_net/saves`, не в профиле; «Продолжить» берёт самое свежее из них и
    /// `host/`.
    #[test]
    fn net_saves_apart_and_latest_wins() {
        let root = tmp("latest");
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(latest(&root), None);
        assert_eq!(crate::save::own_dir(&root, "Игрок", true), saves_dir(&root));
        assert_ne!(crate::save::own_dir(&root, "Игрок", false), saves_dir(&root));
        let put = |d: &Path| {
            std::fs::create_dir_all(d.join("maps")).unwrap();
            std::fs::write(d.join("maps/currentmap.xml"), SCENE).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(30));
        };
        put(&host_dir(&root));
        assert_eq!(latest(&root), Some(host_dir(&root)));
        let quick = saves_dir(&root).join("quick_00000000");
        put(&quick);
        assert_eq!(latest(&root), Some(quick.clone()));
        // Папка без сейва не считается.
        std::fs::create_dir_all(saves_dir(&root).join("00000000")).unwrap();
        assert_eq!(latest(&root), Some(quick));
        put(&host_dir(&root));
        assert_eq!(latest(&root), Some(host_dir(&root)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn evil_paths_are_refused() {
        let mut raw = MAGIC.to_vec();
        raw.extend_from_slice(&1u32.to_le_bytes());
        let rel = b"../evil.txt";
        raw.extend_from_slice(&(rel.len() as u16).to_le_bytes());
        raw.extend_from_slice(rel);
        raw.extend_from_slice(&1u32.to_le_bytes());
        raw.push(b'x');
        let d = tmp("evil");
        assert!(unpack(&miniz_oxide::deflate::compress_to_vec(&raw, 6), &d).is_err());
        assert!(!d.exists());
    }

    #[test]
    fn guest_gets_own_car_or_bug01() {
        let (snap, own) = (tmp("snap"), tmp("own"));
        for d in [&snap, &own] {
            let _ = std::fs::remove_dir_all(d);
            std::fs::create_dir_all(d.join("maps")).unwrap();
        }
        // Первый вход: Bug01 без частей и груза, номер и имя машины — хоста.
        std::fs::write(snap.join("maps/currentmap.xml"), SCENE).unwrap();
        assert!(!personalize(&snap, None, None).unwrap());
        let doc = xml::load(&snap.join("maps/currentmap.xml")).unwrap();
        let car = player_of(&doc).unwrap().child("Object").unwrap();
        assert_eq!((car.attr("Prototype"), car.attr("ObjectId"), car.attr("Name"), car.attr("SkinNumber")), (Some(GUEST_CAR), Some("4377"), Some("MyCar"), None));
        assert!(car.child("Parts").is_none() && car.child("Repository").is_none() && car.child("Runtime").is_some());
        assert_eq!(player_of(&doc).unwrap().attr("Money"), Some("100"));
        // Повторный: своя машина и деньги из своего сейва.
        let mine = SCENE.replace("Money=\"439\"", "Money=\"5000\"").replace("ObjectId=\"4377\"", "ObjectId=\"99\"").replace("Kamaz", "Ural").replace("beer", "vodka");
        std::fs::write(own.join("maps/currentmap.xml"), mine).unwrap();
        std::fs::write(snap.join("maps/currentmap.xml"), SCENE).unwrap();
        // Мест хоста нет — машина на месте хоста (к нему гость встанет сам).
        assert!(!personalize(&snap, Some(&own), Some("GST1")).unwrap());
        let doc = xml::load(&snap.join("maps/currentmap.xml")).unwrap();
        let p = player_of(&doc).unwrap();
        let car = p.child("Object").unwrap();
        assert_eq!((p.attr("Money"), car.attr("Prototype"), car.attr("ObjectId"), car.attr("Pos")), (Some("5000"), Some("Ural"), Some("4377"), Some("1 2 3")));
        assert_eq!(car.child("Repository").unwrap().child("Item").unwrap().attr("Prototype"), Some("vodka"));
        let _ = (std::fs::remove_dir_all(&snap), std::fs::remove_dir_all(&own));
    }

    /// Группы оружия гостя (#119): снимок хоста несёт хостовы; после переноса — свои, из своего сейва и из личного,
    /// присланного хосту (`pack_personal` → `PlayerStates`); своих нет — никаких, не хостовы.
    #[test]
    fn guest_keeps_own_weapon_groups() {
        let (snap, own) = (tmp("wg_snap"), tmp("wg_own"));
        for d in [&snap, &own] {
            let _ = std::fs::remove_dir_all(d);
            std::fs::create_dir_all(d.join("maps")).unwrap();
        }
        let with = |slot: &str| SCENE.replace("</DynamicScene>", &format!("</DynamicScene><GUI><WeaponGroupManager><Group Slot=\"{slot}\"/></WeaponGroupManager></GUI>"));
        let groups = |dir: &Path| {
            let doc = xml::load(&dir.join("maps/currentmap.xml")).unwrap();
            let p = player_of(&doc).unwrap();
            assert!(p.child("WeaponGroupManager").is_none(), "группы не остаются в объекте игрока");
            gui_of(&doc).and_then(|g| g.child("WeaponGroupManager")).map(xml::write)
        };
        // Первый вход: хостовых групп нет.
        std::fs::write(snap.join("maps/currentmap.xml"), with("HOST")).unwrap();
        personalize(&snap, None, None).unwrap();
        assert_eq!(groups(&snap), None);
        // Свой сейв: свои.
        std::fs::write(own.join("maps/currentmap.xml"), with("GUEST")).unwrap();
        std::fs::write(snap.join("maps/currentmap.xml"), with("HOST")).unwrap();
        personalize(&snap, Some(&own), Some("GST1")).unwrap();
        assert!(groups(&snap).unwrap().contains("GUEST"));
        // Личное, присланное хосту при сохранении: тоже свои.
        let (map, player) = unpack_personal(&pack_personal(&own).unwrap()).unwrap();
        let mut states = PlayerStates::default();
        states.set("GST1", &map, player).unwrap();
        std::fs::write(snap.join("maps/currentmap.xml"), with("HOST")).unwrap();
        states.save(&snap).unwrap();
        personalize(&snap, None, Some("GST1")).unwrap();
        assert!(groups(&snap).unwrap().contains("GUEST"));
        let _ = (std::fs::remove_dir_all(&snap), std::fs::remove_dir_all(&own));
    }

    /// Возрождение (№284): прошлая машина с кабиной, кузовом и шасси (аффиксы целы), целая; орудия, гаджеты, прицеп,
    /// груз — прочь, 100 монет, место — у хоста. Свой сейв, записанный мёртвым, — уже такой (`respawn_save`).
    #[test]
    fn respawn_keeps_car_and_body_but_drops_guns_cargo_and_money() {
        let (snap, own) = (tmp("snap-respawn"), tmp("own-respawn"));
        for d in [&snap, &own] {
            let _ = std::fs::remove_dir_all(d);
            std::fs::create_dir_all(d.join("maps")).unwrap();
        }
        let dead = r#"<General MapName="r1m1"><DynamicScene>
            <Object ObjectId="1" Prototype="player" Money="5000"><Object ObjectId="99" Name="Mine" Prototype="Ural01" SkinNumber="2" Pos="9 9 9">
            <Runtime TimeAfterDeath="3.0" DeathDamage="1" NumBlownParts="2" CruisingSpeed="10"><Wheels><WheelInfo Id="0" present="0"/></Wheels></Runtime>
            <Parts><CABIN present="1" Prototype="uralCab03" Durability="0.000" MaxDurability="120.000"><Prefix name="armored" targetResource="CABIN"/><Runtime MpHealth0="0.000"/></CABIN>
            <CABIN_BIG_GUN_1 present="1" Prototype="vulcan01"/><BASKET present="1" Prototype="uralCargo01"/><BASKET_SPECIAL_WEAPON present="1" Prototype="minePusher"/>
            <CHASSIS present="1" Prototype="uralChassis" MaxHealth="2500"><Runtime Health="0.000" Fuel="40"/></CHASSIS></Parts>
            <Repository GeomSizeX="5"><Item Prototype="vodka"/></Repository><Object ObjectId="7" Prototype="gadget1" SlotNum="0"/><Trailer Prototype="t"/></Object></Object>
            </DynamicScene></General>"#;
        std::fs::write(own.join("maps/currentmap.xml"), dead).unwrap();
        respawn_save(&own).unwrap();
        std::fs::write(snap.join("maps/currentmap.xml"), SCENE).unwrap();
        assert!(!personalize_mode(&snap, Some(&own), None, false, "Bug01", None, true).unwrap());
        let doc = xml::load(&snap.join("maps/currentmap.xml")).unwrap();
        let p = player_of(&doc).unwrap();
        let car = p.child("Object").unwrap();
        assert_eq!((p.attr("Money"), car.attr("Prototype"), car.attr("SkinNumber"), car.attr("ObjectId"), car.attr("Pos")), (Some("100"), Some("Ural01"), Some("2"), Some("4377"), Some("1 2 3")));
        let parts: Vec<&str> = car.child("Parts").unwrap().children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(parts, ["CABIN", "BASKET", "CHASSIS"]);
        let cabin = car.child("Parts").unwrap().child("CABIN").unwrap();
        assert_eq!(cabin.attr("Durability"), Some("120.000"));
        assert!(cabin.child("Prefix").is_some() && cabin.child("Runtime").is_none());
        let chassis = car.child("Parts").unwrap().child("CHASSIS").unwrap().child("Runtime").unwrap();
        assert_eq!((chassis.attr("Health"), chassis.attr("Fuel")), (Some("2500"), Some("40")));
        let rt = car.child("Runtime").unwrap();
        assert!(rt.attr("TimeAfterDeath").is_none() && rt.child("Wheels").is_none() && rt.attr("CruisingSpeed").is_some());
        assert!(car.child("Repository").unwrap().children.is_empty() && car.child("Object").is_none() && car.child("Trailer").is_none());
        // Остов не встаёт: в сейве нет ни `TimeAfterDeath`, ни нулевого здоровья шасси.
        assert!(crate::level::wreck_of(car).is_none());
        // Своего сейва нет — стартовая машина первой карты, тоже без груза и со 100 монетами.
        std::fs::write(snap.join("maps/currentmap.xml"), SCENE).unwrap();
        personalize_mode(&snap, None, None, false, "Bug01", None, true).unwrap();
        let doc = xml::load(&snap.join("maps/currentmap.xml")).unwrap();
        let p = player_of(&doc).unwrap();
        assert_eq!((p.attr("Money"), p.child("Object").unwrap().attr("Prototype")), (Some("100"), Some("Bug01")));
        let _ = (std::fs::remove_dir_all(&snap), std::fs::remove_dir_all(&own));
    }

    #[test]
    fn start_car_is_first_level_player_car() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        if root.join("data/maps/r1m2/dynamicscene.xml").exists() {
            let game = crate::game::Game::open(root.to_path_buf()).unwrap();
            let car = start_car_node(&game, "r1m2").unwrap();
            assert_eq!(car.attr("Prototype"), Some("Ural01"));
            let parts = car.child("Parts").unwrap();
            for slot in ["CABIN", "BASKET", "CHASSIS"] {
                assert!(parts.child(slot).and_then(|part| part.attr("Prototype")).is_some(), "{slot}");
            }
            assert!(start_car_node(&game, "no_such_map").is_none());
        }
    }

    #[test]
    fn start_parts_keep_scene_overrides_and_empty_slots() {
        let mut car = xml::parse(r#"<Object><Parts>
            <CABIN_SMALL_GUN present="yes" Prototype="hornet01"/>
            <BASKET_BIG_GUN present="no"/>
        </Parts></Object>"#).unwrap();
        complete_start_parts(&mut car, [
            ("CABIN", "scoutCab01"),
            ("CABIN_SMALL_GUN", "storm01"),
            ("BASKET_BIG_GUN", "storm01"),
        ].map(|(slot, proto)| (slot.to_string(), proto.to_string())));
        let parts = car.child("Parts").unwrap();
        assert_eq!(parts.children.len(), 3);
        assert_eq!(parts.child("CABIN").unwrap().attr("Prototype"), Some("scoutCab01"));
        assert_eq!(parts.child("CABIN_SMALL_GUN").unwrap().attr("Prototype"), Some("hornet01"));
        assert_eq!(parts.child("BASKET_BIG_GUN").unwrap().attr("present"), Some("no"));
    }

    #[test]
    fn saved_player_state_belongs_to_that_save_and_player() {
        let (snap, own) = (tmp("personal_snap"), tmp("personal_own"));
        for d in [&snap, &own] {
            let _ = std::fs::remove_dir_all(d);
            std::fs::create_dir_all(d.join("maps")).unwrap();
        }
        std::fs::write(own.join("maps/currentmap.xml"), SCENE.replace("Money=\"439\"", "Money=\"5000\"").replace("Kamaz", "Ural").replace("Pos=\"1 2 3\"", "Pos=\"10 20 30\" Rot=\"0 0 0 1\"")).unwrap();
        let mut states = PlayerStates::default();
        states.set("GST1", "r1m1", personal_player(&own).unwrap()).unwrap();
        states.save(&snap).unwrap();
        write_lineage(&own, (123456789, 7)).unwrap();
        assert_eq!(read_lineage(&own), Some((123456789, 7)));
        write_campaign(&own, Some(42)).unwrap();
        assert!(own_in_campaign(&own, Some(42), true));
        assert!(!own_in_campaign(&own, Some(43), true));
        assert!(own_in_campaign(&own, Some(43), false));
        assert!(own_in_campaign(&own, None, true));
        // Локальное состояние успело уйти вперёд, но сейв должен восстановить своё.
        std::fs::write(own.join("maps/currentmap.xml"), SCENE.replace("Money=\"439\"", "Money=\"9000\"").replace("Kamaz", "LateCar")).unwrap();
        std::fs::write(snap.join("maps/currentmap.xml"), SCENE).unwrap();
        assert!(personalize(&snap, Some(&own), Some("GST1")).unwrap());
        let doc = xml::load(&snap.join("maps/currentmap.xml")).unwrap();
        let p = player_of(&doc).unwrap();
        assert_eq!(p.attr("Money"), Some("5000"));
        assert_eq!(p.child("Object").unwrap().attr("Prototype"), Some("Ural"));
        assert_eq!(p.child("Object").unwrap().attr("Pos"), Some("10 20 30"));
        // На сюжетном переезде берётся текущее личное состояние, а не старый контрольный пункт.
        std::fs::write(snap.join("maps/currentmap.xml"), SCENE).unwrap();
        personalize_mode(&snap, Some(&own), Some("GST1"), false, GUEST_CAR, None, false).unwrap();
        let doc = xml::load(&snap.join("maps/currentmap.xml")).unwrap();
        assert_eq!(player_of(&doc).unwrap().attr("Money"), Some("9000"));
        let mut other_map = PlayerStates::default();
        other_map.set("GST1", "r1m2", personal_player(&own).unwrap()).unwrap();
        other_map.save(&snap).unwrap();
        std::fs::write(snap.join("maps/currentmap.xml"), SCENE).unwrap();
        assert!(!personalize(&snap, Some(&own), Some("GST1")).unwrap());
        states.save(&snap).unwrap();
        // Новому игроку не выдаются ни чужие данные, ни локальный сейв из другого момента.
        std::fs::write(snap.join("maps/currentmap.xml"), SCENE).unwrap();
        personalize(&snap, Some(&own), Some("GST2")).unwrap();
        let doc = xml::load(&snap.join("maps/currentmap.xml")).unwrap();
        assert_eq!(player_of(&doc).unwrap().attr("Money"), Some("100"));
        // Новая игра хоста: даже тот же ID не получает локальный сейв прошлой кампании.
        PlayerStates::default().save(&snap).unwrap();
        std::fs::write(snap.join("maps/currentmap.xml"), SCENE).unwrap();
        personalize(&snap, Some(&own), Some("GST1")).unwrap();
        let doc = xml::load(&snap.join("maps/currentmap.xml")).unwrap();
        assert_eq!(player_of(&doc).unwrap().attr("Money"), Some("100"));
        assert_eq!(player_of(&doc).unwrap().child("Object").unwrap().attr("Prototype"), Some(GUEST_CAR));
        let _ = (std::fs::remove_dir_all(&snap), std::fs::remove_dir_all(&own));
    }

    /// Вернувшийся игрок и игрок после загрузки сейва хостом встают на своё место из мест хоста (`netplayers.xml`), а не
    /// к хосту; места другой карты, чужие и возрождение (`me` нет) — не в счёт.
    #[test]
    fn guest_keeps_own_place_from_host_world() {
        let snap = tmp("place");
        let put = |places: &Places| {
            let _ = std::fs::remove_dir_all(&snap);
            std::fs::create_dir_all(snap.join("maps")).unwrap();
            std::fs::write(snap.join("maps/currentmap.xml"), SCENE).unwrap();
            places.save(&snap).unwrap();
        };
        let car_at = || {
            let doc = xml::load(&snap.join("maps/currentmap.xml")).unwrap();
            let car = player_of(&doc).unwrap().child("Object").unwrap().clone();
            (car.attr("Pos").map(str::to_string), car.attr("Rot").map(str::to_string))
        };
        let mut places = Places { map: "r1m1".into(), cars: Vec::new() };
        places.set("GST1", [1300.0, 298.5, 2600.0], [0.0, 0.7071, 0.0, 0.7071]);
        places.set("GST2", [5.0, 6.0, 7.0], [0.0, 0.0, 0.0, 1.0]);
        places.set("GST1", [1301.0, 298.5, 2600.0], [0.0, 0.7071, 0.0, 0.7071]);
        put(&places);
        assert_eq!(Places::load(&snap).as_ref(), Some(&places));
        assert!(personalize(&snap, None, Some("GST1")).unwrap());
        assert_eq!(car_at(), (Some("1301.000 298.500 2600.000".into()), Some("0.000 0.707 0.000 0.707".into())));
        // Возрождение и незнакомый игрок — к хосту.
        put(&places);
        assert!(!personalize(&snap, None, None).unwrap());
        assert_eq!(car_at().0.as_deref(), Some("1 2 3"));
        put(&places);
        assert!(!personalize(&snap, None, Some("GST9")).unwrap());
        // Места другой карты (хост переехал) — не в счёт.
        put(&Places { map: "r1m2".into(), ..places.clone() });
        assert!(!personalize(&snap, None, Some("GST1")).unwrap());
        // Пустые места убирают прежний файл.
        Places::default().save(&snap).unwrap();
        assert_eq!(Places::load(&snap), None);
        let _ = std::fs::remove_dir_all(&snap);
    }

    #[test]
    fn session_file_roundtrip() {
        let root = tmp("sess");
        let mut s = Session { password: "па\"роль".into(), host_id: "HOST".into(), players: vec![] };
        s.remember("HOST", "Хост", "r1_man:0:3");
        s.remember("GST1", "Гость", "");
        s.remember("GST1", "Гость 2", "mask_lisa:1:0");
        s.save(&root).unwrap();
        assert_eq!(Session::load(&root), Some(s));
        let _ = std::fs::remove_dir_all(&root);
    }
}
