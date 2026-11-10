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

/// Личное — в снимок хоста: машина хоста в нём заменяется машиной гостя. `own` — свой прошлый сейв в мире этого хоста
/// (машина с частями, грузом и состоянием, деньги); нет — `GUEST_CAR` с частями по умолчанию и `GUEST_MONEY`.
/// Номер, имя, группировка и место машины остаются хоста: на них ссылаются скрипты мира, а место гость сменит сам
/// (`join_near_host`).
/// Ход машины из `Runtime` — прочь: скорости, передача, обороты и места колёс сняты там, где машина была (у гостя — в его
/// мире, у машины хоста — для её прототипа), а встаёт она на место машины хоста. Колёса оставались за сотни метров от
/// кузова: машина замирала, а гость ехал невидимым телом (issue #34). Прочее (`ImmortalMode`) — как было.
fn without_motion(car: &mut xml::Element) {
    if let Some(rt) = car.children.iter_mut().find(|c| c.name == "Runtime") {
        rt.attrs.retain(|(k, _)| !matches!(k.as_str(), "LinearVelocity" | "AngularVelocity" | "CurrentGear" | "EngineRPM"));
        rt.children.retain(|c| c.name != "Wheels");
    }
}

pub fn personalize(dir: &Path, own: Option<&Path>) -> Result<()> {
    let path = dir.join("maps").join("currentmap.xml");
    let mut doc = xml::load(&path)?;
    let mine = match own.filter(|o| has_save(o)) {
        Some(o) => player_of(&xml::load(&o.join("maps").join("currentmap.xml"))?).cloned(),
        None => None,
    };
    let player = player_mut(&mut doc).context("в снимке нет игрока")?;
    let Some(car) = player.children.iter_mut().find(|c| c.name == "Object") else { bail!("в снимке у игрока нет машины") };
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
            car.set("Prototype", GUEST_CAR);
            car.children.retain(|c| c.name != "Parts" && c.name != "Repository");
            without_motion(car);
            player.attrs.retain(|(k, _)| k != "Money");
            player.set("Money", GUEST_MONEY);
        }
    }
    // Поручения барменов — личные (№220): у гостя только свои, их ведёт хост и шлёт зеркалом (`dynquests::apply_mirror`).
    if let Some(scene) = scene_mut(&mut doc) {
        scene.children.retain(|o| !(o.name == "Object" && o.attr("Prototype").is_some_and(|p| p.to_ascii_lowercase().starts_with("dynamicquest"))));
    }
    xml::save(&doc, &path)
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
        personalize(&snap, None).unwrap();
        let doc = xml::load(&snap.join("maps/currentmap.xml")).unwrap();
        let car = player_of(&doc).unwrap().child("Object").unwrap();
        assert_eq!((car.attr("Prototype"), car.attr("ObjectId"), car.attr("Name"), car.attr("SkinNumber")), (Some(GUEST_CAR), Some("4377"), Some("MyCar"), None));
        assert!(car.child("Parts").is_none() && car.child("Repository").is_none() && car.child("Runtime").is_some());
        assert_eq!(player_of(&doc).unwrap().attr("Money"), Some("100"));
        // Повторный: своя машина и деньги из своего сейва.
        let mine = SCENE.replace("Money=\"439\"", "Money=\"5000\"").replace("ObjectId=\"4377\"", "ObjectId=\"99\"").replace("Kamaz", "Ural").replace("beer", "vodka");
        std::fs::write(own.join("maps/currentmap.xml"), mine).unwrap();
        std::fs::write(snap.join("maps/currentmap.xml"), SCENE).unwrap();
        personalize(&snap, Some(&own)).unwrap();
        let doc = xml::load(&snap.join("maps/currentmap.xml")).unwrap();
        let p = player_of(&doc).unwrap();
        let car = p.child("Object").unwrap();
        assert_eq!((p.attr("Money"), car.attr("Prototype"), car.attr("ObjectId")), (Some("5000"), Some("Ural"), Some("4377")));
        assert_eq!(car.child("Repository").unwrap().child("Item").unwrap().attr("Prototype"), Some("vodka"));
        let _ = (std::fs::remove_dir_all(&snap), std::fs::remove_dir_all(&own));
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
