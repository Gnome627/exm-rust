//! Города и деревни (`Town` оригинала, `town.cpp`): что о них знает въезд и интерфейс города.
//!
//! Город — объект сцены класса `Town`. Его дети: здания (`Bar`, `Workshop` с `BuildingType`
//! «Workshop» или «Shop»), локации (`<город>_enter` — въезд, `_defend` — оборона и прочие), пути
//! въезда и выезда (`EntryPath`, `ExitPath`: точки машины по земле и точки камеры относительно
//! города; путь меньше чем из двух точек считается пустым). `PointOfViewInInterface` — откуда
//! смотрит камера, пока игрок в городе. Деревни путей не имеют: сигнал у въезда сразу открывает
//! интерфейс города.

use crate::formats::xml;
use crate::game::Game;
use crate::world::World;
use glam::{Vec2, Vec3};
use std::path::Path;

/// Путь въезда или выезда (`CinematicPath`): точки машины и точки камеры (относительно города).
#[derive(Clone, Debug, Default)]
pub struct CinematicPath {
    pub vehicle: Vec<Vec2>,
    pub camera: Vec<Vec3>,
}

impl CinematicPath {
    /// `CinematicPath::LoadFromXml`: точка ближе 0,1 к прошлой пропускается; меньше двух точек
    /// машины — путь пуст (`Town::LoadFromXML`).
    fn read(el: Option<&xml::Element>) -> Self {
        let mut p = CinematicPath::default();
        let Some(el) = el else { return p };
        for pt in el.children_named("Point") {
            let Some(v) = pt.attr_floats("Pos").filter(|v| v.len() >= 2) else { continue };
            let pos = Vec2::new(v[0], v[1]);
            if p.vehicle.last().is_some_and(|l| l.distance(pos) <= 0.1) {
                continue;
            }
            p.vehicle.push(pos);
        }
        for pt in el.children_named("CameraPoint") {
            if let Some(v) = pt.attr_floats("Pos").filter(|v| v.len() >= 3) {
                p.camera.push(Vec3::new(v[0], v[1], v[2]));
            }
        }
        if p.vehicle.len() < 2 {
            return CinematicPath::default();
        }
        p
    }
}

#[derive(Clone, Debug)]
pub struct Town {
    /// Объект реестра, имя, прототип, группировка, место.
    pub entity: i32,
    pub name: String,
    pub prototype: String,
    pub belong: i32,
    pub pos: Vec3,
    /// Камера в интерфейсе города — относительно города.
    pub pov: Vec3,
    pub entry: CinematicPath,
    pub exit: CinematicPath,
    /// Локация въезда (`LOCATION_ENTER`): объект реестра.
    pub enter: Option<i32>,
    pub ruined: bool,
    /// Ворота открыты игроку (`m_bOpenGateToPlayer`, свойство 65; скрипты закрывают).
    pub open_gate: bool,
    /// Здания: бар с барменом и без (`Bar::bWithBarman`), магазин, мастерская.
    pub bar: Option<i32>,
    pub other_bar: Option<i32>,
    pub shop: Option<i32>,
    pub workshop: Option<i32>,
    /// Торговля из сейва (`ShouldInitializeWorkshops="0"` в `Runtime` города): товары не генерируются.
    pub stock: Option<crate::shop::Stock>,
}

/// Города карты из `dynamicscene.xml` (в реестре они уже есть — здесь их пути и здания) и
/// товары их зданий (`_InitializeWorkshops`; в оригинале — на первом шаге города).
pub fn load(game: &Game, map_dir: &Path, world: &mut World, rand: &mut crate::combat::Rand) -> Vec<Town> {
    let out = load_saved(game, map_dir, world);
    for t in &out {
        match &t.stock {
            Some(s) => crate::shop::restore_town(game, world, s),
            None => crate::shop::init_town(game, world, rand, &t.prototype, t.shop, t.workshop),
        }
    }
    out
}

/// Города посещённой карты: пути и здания, а товары у зданий уже есть (сохранены с картой).
pub fn load_saved(game: &Game, map_dir: &Path, world: &World) -> Vec<Town> {
    let Ok(doc) = crate::level::read_scene(&map_dir.join("dynamicscene.xml")) else { return Vec::new() };
    let mut out = Vec::new();
    collect(game, &doc, world, &mut out);
    out
}

fn collect(game: &Game, node: &xml::Element, world: &World, out: &mut Vec<Town>) {
    for obj in node.children_named("Object") {
        let proto = obj.attr("Prototype").unwrap_or("");
        if game.prototype_attr(proto, "Class") != Some("Town") {
            collect(game, obj, world, out);
            continue;
        }
        let name = obj.attr("Name").unwrap_or("").to_string();
        let Some(entity) = world.find(&name) else { continue };
        let e = world.get(entity).unwrap();
        let vec3 = |a: &str| obj.attr_floats(a).filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2]));
        let mut t = Town {
            entity,
            name: name.clone(),
            prototype: proto.to_string(),
            belong: e.belong,
            pos: e.pos,
            pov: vec3("PointOfViewInInterface").unwrap_or(Vec3::new(50.0, 50.0, 50.0)),
            entry: CinematicPath::read(obj.child("EntryPath")),
            exit: CinematicPath::read(obj.child("ExitPath")),
            enter: e.children.iter().copied().find(|&c| world.get(c).is_some_and(|l| l.kind == crate::world::Kind::Location && l.name.to_ascii_lowercase().ends_with("_enter"))),
            ruined: obj.attr("IsRuined").is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1")),
            open_gate: true,
            bar: None,
            other_bar: None,
            shop: None,
            workshop: None,
            stock: None,
        };
        let runtime = obj.child("Runtime");
        if runtime.and_then(|r| r.attr("ShouldInitializeWorkshops")).is_some_and(|v| v.trim() == "0") {
            let coeffs = runtime
                .into_iter()
                .flat_map(|r| r.children_named("ResourceCoeff"))
                .filter_map(|c| Some((c.attr("Resource")?.to_ascii_lowercase(), c.attr_f32("Coeff").unwrap_or(1.0))))
                .collect();
            t.stock = Some(crate::shop::Stock { articles: Vec::new(), coeffs });
        }
        for b in obj.children_named("Object") {
            let bp = b.attr("Prototype").unwrap_or("");
            let Some(id) = b.attr("Name").and_then(|n| world.find(n)) else { continue };
            let attr = |a: &str| b.attr(a).or_else(|| game.prototype_attr(bp, a)).map(|v| v.trim().to_ascii_lowercase());
            match game.prototype_attr(bp, "Class") {
                Some("Bar") => {
                    if attr("WithBarman").is_some_and(|v| v == "true" || v == "1") {
                        t.bar = t.bar.or(Some(id));
                    } else {
                        t.other_bar = t.other_bar.or(Some(id));
                    }
                }
                Some("Workshop") => {
                    match attr("BuildingType").as_deref() {
                        Some("shop") => t.shop = t.shop.or(Some(id)),
                        _ => t.workshop = t.workshop.or(Some(id)),
                    }
                    if let Some(s) = &mut t.stock {
                        let articles = b.child("Runtime").into_iter().flat_map(|r| r.children_named("Article")).filter_map(|a| crate::shop::Article::from_save(game, a)).collect();
                        s.articles.push((id, articles));
                    }
                }
                _ => {}
            }
        }
        out.push(t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// На `r1m1` у Южного (`TheTown`) есть пути въезда и выезда, у Ивановки — нет; у обоих есть
    /// локация въезда и бар с барменом.
    #[test]
    fn r1m1_towns() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let dir = game.root.join("data/maps/r1m1");
        let mut world = World::load(&game, &dir, "r1m1", 4096.0);
        let towns = load(&game, &dir, &mut world, &mut crate::combat::Rand::new(1));
        let south = towns.iter().find(|t| t.name == "TheTown").expect("Южный");
        assert_eq!(south.entry.vehicle.len(), 2);
        assert_eq!(south.exit.camera.len(), 2);
        assert!(south.enter.is_some() && south.bar.is_some() && south.shop.is_some() && south.workshop.is_some());
        let ivanovka = towns.iter().find(|t| t.name == "cr_ivanovka").expect("Ивановка");
        assert!(ivanovka.entry.vehicle.is_empty() && ivanovka.enter.is_some());
    }
}
