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
use glam::{Mat4, Vec2, Vec3};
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
    pub(crate) fn read(el: Option<&xml::Element>) -> Self {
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

/// Состояние ворот (`Town::GateState`).
pub const GATE_CLOSED: u8 = 0;
pub const GATE_OPENING: u8 = 1;
pub const GATE_OPEN: u8 = 2;
pub const GATE_CLOSING: u8 = 3;

/// Ворота города (`m_gateNode`): модель `GateModelFile` в точке `LP_GATE` модели города, время открытия и
/// закрытия — длина анимаций 15 и 14 модели ворот (`GetAnimationLength`), состояние и сколько ему осталось.
#[derive(Clone, Debug)]
pub struct Gate {
    pub model: String,
    /// Место ворот в осях города.
    pub local: Mat4,
    pub opening: f32,
    pub closing: f32,
    pub state: u8,
    pub time: f32,
    /// Состояние сменилось — рендеру поставить анимацию заново (`_SynchronizeGatesState`).
    pub dirty: bool,
}

impl Gate {
    /// Действие анимации и сколько её уже сыграно, мс (`_SynchronizeGatesState`).
    pub fn animation(&self) -> (usize, i32) {
        let (action, elapsed) = match self.state {
            GATE_OPENING => (crate::anim::RESERVED4, self.opening - self.time),
            GATE_OPEN => (crate::anim::RESERVED4, self.opening),
            GATE_CLOSING => (crate::anim::RESERVED3, self.closing - self.time),
            _ => (crate::anim::RESERVED3, self.closing),
        };
        (action, (elapsed * 1000.0) as i32)
    }

    /// Столкновения ворот включены, пока они не открыты до конца.
    pub fn solid(&self) -> bool {
        self.state != GATE_OPEN
    }

    /// `Town::Update`: время состояния идёт; кончилось — ворота закрыты или открыты. Возвращает, сменилось ли
    /// состояние.
    pub fn update(&mut self, dt: f32) -> bool {
        if self.time <= 0.0 {
            return false;
        }
        self.time = (self.time - dt).max(0.0);
        if self.time > 0.0 {
            return false;
        }
        match self.state {
            GATE_CLOSING => self.state = GATE_CLOSED,
            GATE_OPENING => self.state = GATE_OPEN,
            _ => return false,
        }
        true
    }

    /// `_OpenGates`.
    pub fn open(&mut self) {
        if matches!(self.state, GATE_OPENING | GATE_OPEN) {
            return;
        }
        self.state = GATE_OPENING;
        self.time = self.opening;
        self.dirty = true;
    }

    /// `_CloseGates`.
    pub fn close(&mut self) {
        if matches!(self.state, GATE_CLOSED | GATE_CLOSING) {
            return;
        }
        self.state = GATE_CLOSING;
        self.time = self.closing;
        self.dirty = true;
    }

    /// Пропуск въезда (`_OnSkipCinematic`): ворота сразу открыты.
    pub fn set_open(&mut self) {
        self.state = GATE_OPEN;
        self.time = 0.0;
        self.dirty = true;
    }
}

/// `TownPrototypeInfo::RefreshFromXml` и `Town::_InternalCreateVisualPart`: ворота прототипа города.
fn gate_of(game: &Game, proto: &str, runtime: Option<&xml::Element>) -> Option<Gate> {
    let model = game.prototype_attr(proto, "GateModelFile").map(str::trim).filter(|m| !m.is_empty())?.to_string();
    let gate = crate::formats::gam::Model::load(&game.model_file(&model)?).ok()?;
    let clips = crate::anim::Clips::new(&gate);
    // `PROP_SRV_ACTION_TIME`: кадров без последнего, умноженных на время кадра.
    let length = |action: usize| {
        let idx = clips.remap[action];
        usize::try_from(idx).ok().and_then(|i| gate.animations.get(i)).map_or(0.0, |a| (a.fps * (a.frames as i32 - 1).max(0)) as f32 * 0.001)
    };
    let town_model = game.prototype_model(proto).and_then(|m| game.model_file(m)).and_then(|f| crate::formats::gam::Model::load(&f).ok());
    let local = town_model.and_then(|m| m.load_point("LP_GATE")).unwrap_or(Mat4::IDENTITY);
    let state = runtime.and_then(|r| r.attr("GateState")).and_then(|v| v.trim().parse::<u8>().ok()).filter(|&s| s < 4).unwrap_or(GATE_CLOSED);
    let time = runtime.and_then(|r| r.attr_f32("GateTime")).unwrap_or(0.0).max(0.0);
    Some(Gate { model, local, opening: length(crate::anim::RESERVED4), closing: length(crate::anim::RESERVED3), state, time, dirty: true })
}

#[derive(Clone, Debug)]
pub struct Town {
    /// Объект реестра, имя, прототип, группировка, место.
    pub entity: i32,
    pub name: String,
    pub prototype: String,
    pub belong: i32,
    pub pos: Vec3,
    pub rot: glam::Quat,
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
    /// Сколько всего зданий (`Town::GetAllBuildings`): у заправки одно — мастерская.
    pub buildings: u32,
    /// Торговля из сейва (`ShouldInitializeWorkshops="0"` в `Runtime` города): товары не генерируются.
    pub stock: Option<crate::shop::Stock>,
    /// Ворота и счётчик въезда игрока (`m_playerEnteringTownCount`), номер пути машины игрока (`m_PlayerPathIndex`).
    pub gate: Option<Gate>,
    pub entering: i32,
    pub player_path: i32,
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
    let Ok(doc) = crate::level::read_scene(game, &crate::level::map_file(map_dir, "dynamicscene.xml")) else { return Vec::new() };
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
            rot: e.rot,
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
            buildings: 0,
            stock: None,
            gate: gate_of(game, proto, obj.child("Runtime")),
            entering: 0,
            player_path: -1,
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
            if matches!(game.prototype_attr(bp, "Class"), Some("Bar" | "Workshop")) {
                t.buildings += 1;
            }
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

    #[test]
    fn town_paths_require_two_distinct_points() {
        let short = xml::parse(r#"<Path><Point Pos="3 7"/><Point Pos="3.01 7"/><CameraPoint Pos="1 2 3"/></Path>"#).unwrap();
        let path = CinematicPath::read(Some(&short));
        assert!(path.vehicle.is_empty() && path.camera.is_empty());
        let valid = xml::parse(r#"<Path><Point Pos="3 7"/><Point Pos="8 9"/><CameraPoint Pos="1 2 3"/></Path>"#).unwrap();
        let path = CinematicPath::read(Some(&valid));
        assert_eq!(path.vehicle, [Vec2::new(3., 7.), Vec2::new(8., 9.)]);
        assert_eq!(path.camera, [Vec3::new(1., 2., 3.)]);
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn r1m1_towns() {
        let root = crate::test_snapshot();
        let game = Game::open(root).expect("игра");
        let dir = game.root.join("data/maps/r1m1");
        let mut world = World::load(&game, &dir, "r1m1", 4096.0);
        let towns = load(&game, &dir, &mut world, &mut crate::combat::Rand::new(1));
        let south = towns.iter().find(|t| t.name == "TheTown").expect("Южный");
        assert_eq!(south.entry.vehicle.len(), 2);
        assert_eq!(south.exit.camera.len(), 2);
        assert!(south.enter.is_some() && south.bar.is_some() && south.shop.is_some() && south.workshop.is_some());
    }
}
