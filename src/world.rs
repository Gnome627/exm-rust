//! Объекты сцены как сущности (`ObjContainer` оригинала): у каждого номер, имя, прототип, класс,
//! группировка, место, родитель и дети. Через этот реестр к объектам обращаются скрипты; бой и
//! физика (`drive.rs`) отражают в нём положение и гибель машин, а просьбы скриптов к миру
//! (`commands`) забирают и исполняют.

use crate::formats::xml;
use crate::game::Game;
use glam::{Quat, Vec3};
use std::collections::HashMap;
use std::path::Path;

/// Чем объект является для движка.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// Игрок (`Player`): владелец машины игрока.
    Player,
    /// Машина: игрока или чужая (номер в `Drive::others`), пока не известно — `None`.
    Vehicle(Option<usize>),
    /// Локация (`Location`): шар, в который въезжают.
    Location,
    /// Триггер карты: номер в `Story::triggers`.
    Trigger(usize),
    Other,
}

pub struct Entity {
    pub id: i32,
    pub name: String,
    pub prototype: String,
    pub class: String,
    pub belong: i32,
    pub pos: Vec3,
    pub rot: Quat,
    pub radius: f32,
    pub parent: Option<i32>,
    pub children: Vec<i32>,
    pub kind: Kind,
    pub alive: bool,
    /// Здоровье, если объект его имеет (машины), и деньги игрока.
    pub health: Option<(f32, f32)>,
    pub money: i64,
    /// Габариты (у машин — корпуса), м.
    pub size: Vec3,
    /// Модель, которую объекту задал скрипт (`SetModelName`, `SetSgNode`), и масштаб.
    pub model: Option<String>,
    pub scale: f32,
    /// Куда ехать машине (`SetExternalDestination`): точка, направление строя и идёт ли строй.
    pub destination: Option<(Vec3, Vec3, bool)>,
    /// Машина едет (`GetMoveStatus`).
    pub moving: bool,
}

impl Entity {
    /// Новый объект без места и модели (место задаст тот, кто его создал).
    pub fn new(name: String, prototype: String, class: String, kind: Kind, belong: i32, parent: Option<i32>) -> Self {
        Entity {
            id: 0,
            name,
            prototype,
            class,
            belong,
            pos: Vec3::ZERO,
            rot: Quat::IDENTITY,
            radius: 0.0,
            parent,
            children: Vec::new(),
            kind,
            alive: true,
            health: None,
            money: 0,
            size: Vec3::new(2.5, 2.5, 6.0),
            model: None,
            scale: 1.0,
            destination: None,
            moving: false,
        }
    }
}

/// Просьба скрипта к миру, которую исполняет бой и физика.
#[derive(Debug, Clone)]
pub enum Command {
    SetPosition(i32, Vec3),
    SetRotation(i32, Quat),
    SetHealth(i32, f32),
    Kill(i32),
}

/// Игровое время оригинала (`GameTime`): миллисекунды; в году 12 месяцев по 31 дню (но
/// `SetGameTime` зажимает день в 1…30), год 372 дня.
#[derive(Clone, Copy, Default, Debug)]
pub struct GameTime {
    pub ms: i64,
}

impl GameTime {
    const YEAR: i64 = 32_140_800_000;
    const MONTH: i64 = 2_678_400_000;
    const DAY: i64 = 86_400_000;
    const HOUR: i64 = 3_600_000;
    const MINUTE: i64 = 60_000;

    /// `setExpanded`: поля зажимаются в свои пределы, год — нет.
    pub fn set(&mut self, hour: i32, minute: i32, day: i32, month: i32, year: i32) {
        let (mth, d, h, min) = (month.clamp(1, 12) as i64, day.clamp(1, 30) as i64, hour.clamp(0, 23) as i64, minute.clamp(0, 59) as i64);
        self.ms = 60_000 * (min + 60 * (h + 24 * (d + 31 * (mth + 12 * year as i64) - 32)));
    }

    /// `asAIParam`: час, минута, день, месяц, год.
    pub fn list(&self) -> [i32; 5] {
        let year = self.ms / Self::YEAR;
        let r = self.ms % Self::YEAR;
        let month = r / Self::MONTH + 1;
        let r = r % Self::MONTH;
        let day = r / Self::DAY + 1;
        let r = r % Self::DAY;
        [(r / Self::HOUR) as i32, (r % Self::HOUR / Self::MINUTE) as i32, day as i32, month as i32, year as i32]
    }

    /// `asAIParam24Hour`: час, минута, секунда.
    pub fn hms(&self) -> [i32; 3] {
        let r = self.ms % Self::YEAR % Self::MONTH % Self::DAY;
        [(r / Self::HOUR) as i32, (r % Self::HOUR / Self::MINUTE) as i32, (r % Self::HOUR % Self::MINUTE / 1000) as i32]
    }

    /// `operator+=`: игровые секунды.
    pub fn advance(&mut self, seconds: f32) {
        self.ms += (seconds * 1000.0) as i64;
    }
}

#[derive(Default)]
pub struct World {
    pub entities: Vec<Entity>,
    by_name: HashMap<String, i32>,
    /// Прототипы по номеру (`GetPrototypeId`).
    pub prototypes: Vec<String>,
    pub commands: Vec<Command>,
    /// Объекты, созданные скриптами (`CreateNewObject`): бою и физике их ещё предстоит поставить.
    pub created: Vec<i32>,
    pub player: Option<i32>,
    pub level_name: String,
    /// Сторона карты, м.
    pub level_size: f32,
    /// Игровое время (`ObjContainer::m_GameTime`) и стоит ли оно (`PauseGameTime`).
    pub time: GameTime,
    pub time_paused: bool,
    /// Секунд с начала карты.
    pub clock: f64,
    /// События, поднятые объектами (`CauseEvent`): имя события и объект.
    pub events: Vec<(String, i32)>,
    /// Класс каждого прототипа (с наследованием), по имени в нижнем регистре.
    pub classes: HashMap<String, String>,
    /// Матрица решений прототипа (`DecisionMatrix`), если она есть.
    pub matrices: HashMap<String, String>,
    /// Ломаная строя команды по умолчанию (`caravanFormation`) и строи, которые назначают прототипы
    /// команд (`<Formation Prototype="…">`), по имени прототипа команды в нижнем регистре.
    pub formation: Vec<glam::Vec2>,
    pub team_formations: HashMap<String, Vec<glam::Vec2>>,
    /// Ячейка карты проходимости, м (`PASSMAPCELLSIZE`).
    pub pass_cell: f32,
    /// Отношения группировок (`relationship.xml`): общая таблица с боем, её меняют и скрипты.
    pub relations: crate::game::SharedRelations,
}

impl World {
    /// Реестр из `dynamicscene.xml` карты.
    pub fn load(game: &Game, map_dir: &Path, level_name: &str, level_size: f32) -> Self {
        let mut w = World { level_name: level_name.to_string(), level_size, pass_cell: 16.0, relations: std::rc::Rc::new(std::cell::RefCell::new(game.relations().clone())), ..Default::default() };
        w.matrices = game.prototype_names().filter_map(|n| Some((n.to_ascii_lowercase(), game.prototype_attr(n, "DecisionMatrix")?.to_string()))).collect();
        let polyline = |name: &str| -> Option<Vec<glam::Vec2>> {
            game.prototype(name)
                .and_then(|p| p.child("Polyline"))
                .map(|pl| pl.children_named("Point").filter_map(|pt| pt.attr_floats("Coord").filter(|c| c.len() >= 2).map(|c| glam::Vec2::new(c[0], c[1]))).collect())
        };
        w.formation = polyline("caravanFormation").unwrap_or_else(|| vec![glam::Vec2::ZERO, glam::Vec2::new(0.0, -4.0)]);
        w.team_formations = game
            .prototype_names()
            .filter_map(|n| {
                let formation = game.prototype_chain(n).iter().find_map(|p| p.child("Formation"))?.attr("Prototype")?.to_string();
                Some((n.to_ascii_lowercase(), polyline(&formation)?))
            })
            .collect();
        w.classes = game.prototype_names().map(|n| (n.to_ascii_lowercase(), game.prototype_attr(n, "Class").unwrap_or("").to_string())).collect();
        if let Ok(doc) = xml::load(&map_dir.join("dynamicscene.xml")) {
            w.collect(game, &doc, None);
        }
        w
    }

    fn collect(&mut self, game: &Game, node: &xml::Element, parent: Option<i32>) {
        for obj in node.children_named("Object") {
            let prototype = obj.attr("Prototype").unwrap_or("").to_string();
            let class = game.prototype_attr(&prototype, "Class").unwrap_or("").to_string();
            let pos = obj.attr_floats("Pos").filter(|v| v.len() >= 3).map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], v[2]));
            let rot = obj.attr_floats("Rot").filter(|v| v.len() >= 4).map_or(Quat::IDENTITY, |v| Quat::from_xyzw(v[0], v[1], v[2], v[3]).normalize());
            let kind = match class.as_str() {
                "Player" => Kind::Player,
                "Vehicle" => Kind::Vehicle(None),
                c if c.contains("Location") => Kind::Location,
                _ => Kind::Other,
            };
            let id = self.add(Entity {
                id: 0,
                name: obj.attr("Name").unwrap_or("").to_string(),
                radius: obj.attr_f32("Radius").or_else(|| game.prototype_f32(&prototype, "Radius")).unwrap_or(0.0),
                prototype,
                class,
                belong: obj.attr("Belong").and_then(|b| b.trim().parse().ok()).unwrap_or(-1),
                pos,
                rot,
                parent,
                children: Vec::new(),
                kind,
                alive: true,
                health: None,
                money: obj.attr("Money").and_then(|m| m.trim().parse().ok()).unwrap_or(0),
                size: Vec3::splat(2.0),
                model: None,
                scale: 1.0,
                destination: None,
                moving: false,
            });
            if kind == Kind::Player && self.player.is_none() {
                self.player = Some(id);
            }
            self.collect(game, obj, Some(id));
        }
    }

    pub fn add(&mut self, mut e: Entity) -> i32 {
        let id = self.entities.len() as i32;
        e.id = id;
        if !e.name.is_empty() {
            self.by_name.entry(e.name.to_ascii_lowercase()).or_insert(id);
        }
        if let Some(p) = e.parent {
            self.entities[p as usize].children.push(id);
        }
        self.entities.push(e);
        id
    }

    pub fn find(&self, name: &str) -> Option<i32> {
        self.by_name.get(&name.to_ascii_lowercase()).copied().filter(|&id| self.entities[id as usize].alive)
    }

    pub fn get(&self, id: i32) -> Option<&Entity> {
        self.entities.get(usize::try_from(id).ok()?)
    }

    pub fn get_mut(&mut self, id: i32) -> Option<&mut Entity> {
        self.entities.get_mut(usize::try_from(id).ok()?)
    }

    /// Машина игрока — первая машина среди детей игрока.
    pub fn player_vehicle(&self) -> Option<i32> {
        let player = self.get(self.player?)?;
        player.children.iter().copied().find(|&c| matches!(self.entities[c as usize].kind, Kind::Vehicle(_)))
    }

    /// Класс прототипа и что он значит для движка.
    pub fn class_of(&self, prototype: &str) -> (String, Kind) {
        let class = self.classes.get(&prototype.to_ascii_lowercase()).cloned().unwrap_or_default();
        let kind = match class.as_str() {
            "Player" => Kind::Player,
            "Vehicle" => Kind::Vehicle(None),
            c if c.contains("Location") => Kind::Location,
            _ => Kind::Other,
        };
        (class, kind)
    }

    /// Сделать `child` ребёнком `parent` (`AddChild`).
    pub fn adopt(&mut self, parent: i32, child: i32) {
        if let Some(old) = self.get(child).and_then(|c| c.parent) {
            self.entities[old as usize].children.retain(|&c| c != child);
        }
        if let Some(c) = self.get_mut(child) {
            c.parent = Some(parent);
        }
        if let Some(p) = self.get_mut(parent) {
            p.children.push(child);
        }
    }

    /// `a` враждует с `b` (`Obj::bIsEnemyWith`): оба живы и `a` считает `b` врагом.
    pub fn enemies(&self, a: i32, b: i32) -> bool {
        match (self.get(a), self.get(b)) {
            (Some(x), Some(y)) => x.alive && y.alive && self.relations.borrow().tolerance(x.belong, y.belong) <= crate::game::ENEMY,
            _ => false,
        }
    }

    pub fn prototype_id(&mut self, name: &str) -> i32 {
        match self.prototypes.iter().position(|p| p.eq_ignore_ascii_case(name)) {
            Some(i) => i as i32,
            None => {
                self.prototypes.push(name.to_string());
                self.prototypes.len() as i32 - 1
            }
        }
    }
}
