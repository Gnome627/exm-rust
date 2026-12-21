//! Склады предметов: кузов машины, ящик, «земля» вокруг машины (`GeomRepository`,
//! `IzvratRepository`, `GeomRepositoryItem` оригинала).
//!
//! Склад — сетка клеток. Предмет — объект реестра (`world.rs`) и занимает прямоугольник размером
//! `geomsize` своего типа ресурса (`resourcetypes.xml`; потомок без своего размера берёт размер
//! родителя). Обычный склад (`GeomRepository`: ящик 200×2000, «земля» 18×300) — просто сетка.
//! Склад кузова (`IzvratRepository`) живёт внутри сетки наибольшего размера (`IzvratRepository
//! MaxSize`, 13×12): поле кузова (`RepositorySize` прототипа кузова) стоит в её середине, а места
//! орудий кузова (`RepositoryDescription/Slot`) с рамкой в клетку вырезаются из него. Клетка знает,
//! чья она: −2 — вне поля, −1 — свободна, иначе номер предмета.
//!
//! Оригинал умеет и «ресурсы» — стопки до 5 штук без объекта, — но в игре их кладёт только загрузка
//! сохранения; здесь предметы — всегда объекты, и стопок нет (у объекта их и в оригинале нет).

use crate::formats::xml;
use crate::game::Game;
use std::collections::{BTreeMap, HashMap};

/// Предмет на складе: объект реестра, его размер, левый верхний угол и номер типа ресурса
/// (`m_resourceId`: по нему склад с сортировкой раскладывает предметы; −1 — не задан).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Item {
    pub obj: i32,
    pub size: (i32, i32),
    pub origin: (i32, i32),
    pub res: i32,
}

/// Прямоугольник клеток (`BoundsBase<int>`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub x0: i32,
    pub y0: i32,
    pub w: i32,
    pub h: i32,
}

impl Bounds {
    pub fn new(x0: i32, y0: i32, w: i32, h: i32) -> Self {
        Bounds { x0, y0, w, h }
    }

    /// Пересечение; пустое — нулевой ширины или высоты.
    fn intersect(&self, o: &Bounds) -> Bounds {
        let (x0, y0) = (self.x0.max(o.x0), self.y0.max(o.y0));
        let (x1, y1) = ((self.x0 + self.w).min(o.x0 + o.w), (self.y0 + self.h).min(o.y0 + o.h));
        Bounds { x0, y0, w: (x1 - x0).max(0), h: (y1 - y0).max(0) }
    }
}

impl Item {
    fn bounds(&self) -> Bounds {
        Bounds::new(self.origin.0, self.origin.1, self.size.0, self.size.1)
    }
}

/// Поле кузова внутри сетки наибольшего размера и метки клеток.
#[derive(Clone, Debug)]
struct Izvrat {
    max: (i32, i32),
    cells: Vec<i32>,
}

impl Izvrat {
    /// Отступ поля кузова от края сетки (`ToMaxSzRelative`).
    fn offset(&self, size: (i32, i32)) -> (i32, i32) {
        ((self.max.0 - size.0) / 2, (self.max.1 - size.1) / 2)
    }

    /// Пометить клетки куска (`MarkCellPieceByValue`; с `keep` — кроме клеток с этим значением).
    fn mark(&mut self, value: i32, piece: Bounds, keep: Option<i32>) {
        let area = Bounds::new(0, 0, self.max.0, self.max.1).intersect(&piece);
        for x in area.x0..area.x0 + area.w {
            for y in area.y0..area.y0 + area.h {
                let cell = (x + y * self.max.0) as usize;
                if cell < self.cells.len() && keep != Some(self.cells[cell]) {
                    self.cells[cell] = value;
                }
            }
        }
    }

    /// Общее значение клеток куска (`GetUnifyCellValueFromPiece`): −3, если кусок пуст или клетки
    /// разные; клетки самого предмета `own` вперемешку со свободными дают −1.
    fn unify(&self, piece: Bounds, own: i32) -> i32 {
        let region = Bounds::new(0, 0, self.max.0, self.max.1).intersect(&piece);
        let mut unified = -3;
        let mut first = true;
        for col in region.x0..region.x0 + region.w {
            for row in region.y0..region.y0 + region.h {
                let cell = self.cells[(row * self.max.0 + col) as usize];
                if first {
                    unified = cell;
                    first = false;
                } else if cell != unified {
                    if own != -1 && ((cell == own && unified == -1) || (cell == -1 && unified == own)) {
                        unified = -1;
                    } else {
                        return -3;
                    }
                }
            }
        }
        unified
    }
}

/// Склад.
#[derive(Clone, Debug)]
pub struct Repository {
    pub size: (i32, i32),
    pub items: Vec<Item>,
    izvrat: Option<Izvrat>,
    /// Содержимое менялось (`m_Changed`): интерфейсу и массе машины пора обновиться.
    pub changed: bool,
    /// Сортировка по типу ресурса (`SORT_BY_RESOURCE`): после каждого добавления и изъятия всё
    /// перекладывается заново, тип за типом.
    pub sorted: bool,
}

impl Repository {
    /// Обычный склад (`GeomRepository`) заданного размера.
    pub fn plain(size: (i32, i32)) -> Self {
        Repository { size, items: Vec::new(), izvrat: None, changed: false, sorted: false }
    }

    /// Склад кузова (`IzvratRepository`): сетка `max`, поле — `SetMaxGeomSize` (1×1 до первого
    /// `SetGeomSize`).
    pub fn izvrat(max: (i32, i32)) -> Self {
        let mut r = Repository { size: (1, 1), items: Vec::new(), izvrat: Some(Izvrat { max, cells: Vec::new() }), changed: false, sorted: false };
        r.set_size((1, 1));
        r
    }

    /// Сетка наибольшего размера (у кузова) или сам склад.
    pub fn max_size(&self) -> (i32, i32) {
        self.izvrat.as_ref().map_or(self.size, |z| z.max)
    }

    /// Метки клеток сетки наибольшего размера: −2 — вне поля, −1 — свободна, иначе номер предмета.
    pub fn cells(&self) -> Option<&[i32]> {
        self.izvrat.as_ref().map(|z| &z.cells[..])
    }

    /// Где поле кузова в сетке наибольшего размера (`ToMaxSzRelative`).
    pub fn offset(&self) -> (i32, i32) {
        self.izvrat.as_ref().map_or((0, 0), |z| z.offset(self.size))
    }

    /// Встанет ли предмет размера `size` углом в `origin` (`CanAddThingToPlace`; у объекта — 1 или 0).
    /// `own` — номер этого же предмета на складе, если он переезжает (его клетки — свободны).
    pub fn fits(&self, size: (i32, i32), origin: (i32, i32), own: Option<usize>) -> bool {
        let piece = Bounds::new(origin.0, origin.1, size.0, size.1);
        match &self.izvrat {
            Some(z) => {
                let (dx, dy) = z.offset(self.size);
                let shifted = Bounds::new(piece.x0 + dx, piece.y0 + dy, piece.w, piece.h);
                z.unify(shifted, own.map_or(-1, |i| i as i32)) == -1
            }
            None => {
                if size == (0, 0) {
                    return false;
                }
                // Весь предмет — в пределах сетки.
                if Bounds::new(0, 0, self.size.0, self.size.1).intersect(&piece) != piece {
                    return false;
                }
                // Задевает чужой предмет — места нет. Совпасть с местом стопки для объекта значит
                // то же самое: объект в стопку не принимается.
                !self.items.iter().enumerate().any(|(i, it)| {
                    let o = piece.intersect(&it.bounds());
                    o.w != 0 && o.h != 0 && !(Some(i) == own && it.origin == origin)
                })
            }
        }
    }

    /// Положить предмет углом в `origin` (`AddThingToPlace`).
    pub fn add_at(&mut self, obj: i32, size: (i32, i32), origin: (i32, i32)) -> bool {
        self.put_at(Item { obj, size, origin, res: -1 })
    }

    /// Положить предмет на первое свободное место, ряд за рядом начиная с `min_y` (`AddThing`).
    pub fn add(&mut self, obj: i32, size: (i32, i32), min_y: i32) -> bool {
        self.put(Item { obj, size, origin: (0, 0), res: -1 }, min_y)
    }

    /// `AddThingToPlace` с типом ресурса. Склад с сортировкой после этого перекладывается весь,
    /// так что место, куда предмет положили, ничего не значит.
    pub fn put_at(&mut self, item: Item) -> bool {
        if item.obj < 0 || !self.fits(item.size, item.origin, None) {
            return false;
        }
        self.items.push(item);
        let n = self.items.len() as i32 - 1;
        let offset = self.offset();
        if let Some(z) = &mut self.izvrat {
            z.mark(n, Bounds::new(item.origin.0 + offset.0, item.origin.1 + offset.1, item.size.0, item.size.1), None);
        }
        if self.sorted {
            self.repack();
        }
        self.changed = true;
        true
    }

    /// `AddThing` с типом ресурса.
    pub fn put(&mut self, item: Item, min_y: i32) -> bool {
        if min_y < 0 {
            return false;
        }
        for y in min_y..self.size.1 - item.size.1 + 1 {
            for x in 0..self.size.0 - item.size.0 + 1 {
                if self.put_at(Item { origin: (x, y), ..item }) {
                    return true;
                }
            }
        }
        false
    }

    /// Первый ряд под всеми предметами (`_GetMinEmptyY`); склад заполнен до низа — −1.
    fn min_empty_y(&self) -> i32 {
        let y = self.items.iter().map(|it| it.origin.1 + it.size.1).max().unwrap_or(0).max(0);
        if y < self.size.1 { y } else { -1 }
    }

    /// Поместятся ли `count` предметов такого размера (`CanPlaceItems`: оригинал кладёт их по-настоящему
    /// и вынимает обратно).
    pub fn can_place(&self, size: (i32, i32), count: i32) -> bool {
        let mut probe = self.clone();
        (0..count).all(|_| probe.add(i32::MAX, size, 0))
    }

    /// Вынуть предмет (`GiveUpThingByObjId`): склад тут же уплотняет список (`Purge`).
    pub fn give_up(&mut self, obj: i32) -> bool {
        let Some(i) = self.items.iter().position(|it| it.obj == obj) else { return false };
        self.remove_at(i);
        true
    }

    /// Вынуть предмет по номеру и уплотнить список (`GiveUpThingFromSlot` и `Purge`; склад с
    /// сортировкой после `Purge` перекладывается).
    pub fn remove_at(&mut self, i: usize) -> Item {
        let item = self.items.remove(i);
        let offset = self.offset();
        if let Some(z) = &mut self.izvrat {
            let b = item.bounds();
            z.mark(-1, Bounds::new(b.x0 + offset.0, b.y0 + offset.1, b.w, b.h), None);
            // Номера предметов сдвинулись — клетки размечаются заново.
            for (n, it) in self.items.iter().enumerate() {
                let b = it.bounds();
                z.mark(n as i32, Bounds::new(b.x0 + offset.0, b.y0 + offset.1, b.w, b.h), None);
            }
        }
        if self.sorted && !self.items.is_empty() {
            self.repack();
        }
        self.changed = true;
        item
    }

    /// Включить или выключить сортировку (`SetSortStyle(…, bRepackImmediate = true)`): включённая
    /// сразу перекладывает склад.
    pub fn set_sorted(&mut self, sorted: bool) -> bool {
        let was = self.sorted;
        self.sorted = sorted;
        if sorted && !was {
            return self.repack();
        }
        true
    }

    /// Опустошить склад (`Clear`): у кузова свободными становятся все клетки поля.
    pub fn clear(&mut self) -> Vec<Item> {
        let items = std::mem::take(&mut self.items);
        if let Some(z) = &mut self.izvrat {
            let max = z.max;
            z.mark(-1, Bounds::new(0, 0, max.0, max.1), Some(-2));
        }
        self.changed = true;
        items
    }

    /// Переложить всё заново (`_RepackItems`): `false`, если что-то не встало. Без сортировки —
    /// по порядку на первые свободные места. С сортировкой — по возрастанию номера типа ресурса
    /// (`std::sort` оригинала на списке короче 32 — вставками, то есть с сохранением порядка), и
    /// каждый новый тип начинается с ряда под всем уже уложенным (`_AddThingUnsorted`).
    fn repack(&mut self) -> bool {
        let mut items = self.clear();
        let mut ok = true;
        let sorted = std::mem::replace(&mut self.sorted, false);
        if sorted {
            items.sort_by_key(|it| it.res);
            let mut cur = None;
            let mut min_y = 0;
            for it in items {
                if cur != Some(it.res) {
                    min_y = self.min_empty_y();
                    cur = Some(it.res);
                }
                ok &= self.put(it, min_y);
            }
        } else {
            for it in items {
                ok &= self.put(it, 0);
            }
        }
        self.sorted = sorted;
        ok
    }

    /// Новый размер поля (`SetGeomSize`): у кузова — не больше сетки, посередине; предметы
    /// перекладываются, а если не влезли — остаются прежние размер и раскладка.
    pub fn set_size(&mut self, size: (i32, i32)) -> bool {
        let old = (self.size, self.items.clone(), self.izvrat.clone());
        let mut size = size;
        if let Some(z) = &mut self.izvrat {
            size = (size.0.min(z.max.0), size.1.min(z.max.1));
            z.cells = vec![-2; (z.max.0 * z.max.1).max(0) as usize];
            let (x0, y0) = ((z.max.0 - size.0) / 2, (z.max.1 - size.1) / 2);
            z.mark(-1, Bounds::new(x0, y0, (z.max.0 + size.0) / 2 - x0, (z.max.1 + size.1) / 2 - y0), None);
        }
        self.size = size;
        if self.items.is_empty() || self.repack() {
            return true;
        }
        // В оригинале клетки кузова при откате остаются от нового размера — похоже на ошибку;
        // здесь возвращаются и они.
        (self.size, self.items, self.izvrat) = old;
        false
    }

    /// Вырезать кусок из поля кузова (`SnapPiece`): там станет «вне поля», предметы переложатся.
    pub fn snap(&mut self, piece: Bounds) {
        if let Some(z) = &mut self.izvrat {
            z.mark(-2, piece, None);
        }
        self.repack();
    }
}

/// Кузов: размер поля и места его орудий (по имени гнезда — угол в сетке наибольшего размера).
#[derive(Clone, Debug)]
pub struct Basket {
    pub size: (i32, i32),
    pub slots: BTreeMap<String, (i32, i32)>,
}

/// Что известно о предметах и складах из данных игры.
#[derive(Default)]
pub struct Catalog {
    /// Размер типа ресурса в клетках (имя в нижнем регистре).
    geom: HashMap<String, (i32, i32)>,
    /// Тип ресурса прототипа и масса предмета (у частей машины — `Mass`, у товаров и прочих
    /// объектов без физики — 0, как `GeomRepository::GetMass`).
    resource: HashMap<String, String>,
    mass: HashMap<String, f32>,
    /// Прочность нового предмета (`Durability` прототипа) — у товаров, орудий, гаджетов.
    durability: HashMap<String, f32>,
    /// Тип ресурса гнезда машины (`VehiclePartTypes.xml`; имя гнезда — как в файле).
    part_resource: HashMap<String, String>,
    /// Кузова по прототипу и кузов прототипа машины по умолчанию.
    baskets: HashMap<String, Basket>,
    vehicle_basket: HashMap<String, String>,
    /// Дерево типов ресурсов.
    pub resources: crate::generator::Resources,
    /// Сетка кузова (`IzvratRepository MaxSize`) и «земли» вокруг машины (`GroundRepository Size`).
    pub max_size: (i32, i32),
    /// Прототипы по порядку номеров (`GetNumOfPrototypes`) и для энциклопедии у каждого: виден ли в ней
    /// (`VisibleInEncyclopedia`, наследуется; у машин по умолчанию нет), абстрактный ли (`Abstract`, свой),
    /// родитель (`ParentPrototype`, нижним регистром).
    pub order: Vec<String>,
    pub enc: HashMap<String, (bool, bool, String)>,
    /// Именованные группировки (`globalproperties.xml` `Belongs Values`, `m_namedBelongIds`): только они
    /// попадают в энциклопедию.
    pub named_belongs: std::collections::HashSet<i32>,
    pub ground_size: (i32, i32),
    /// Половинки составных орудий (`CompoundGun`, `m_PartInfo`): имя части (`BASKET_SIDE_GUN_L`) и прототип по порядку.
    compounds: HashMap<String, Vec<(String, String)>>,
}

/// Склад ящика (`Chest::Chest`).
pub const CHEST_SIZE: (i32, i32) = (200, 2000);

/// Классы предметов без физики: их прочность тоже идёт в объект.
const ITEMS: &[&str] = &["Ware", "Gadget", "QuestItem"];

/// Классы объектов, которые оригинал считает физическими (`PhysicObj`, `PhysicBody`) — их масса
/// идёт в массу склада.
const PHYSICAL: &[&str] = &[
    "BulletLauncher", "RocketLauncher", "RocketVolleyLauncher", "PlasmaBunchLauncher", "ThunderboltLauncher", "Mortar",
    "MortarVolleyLauncher", "MinePusher", "TurboAccelerationPusher", "LocationPusher", "CompoundGun", "Cabin", "Basket", "Chassis",
    "Wheel", "VehiclePart",
];

/// Значение по имени прототипа: точное имя, иначе нижний регистр (`lower_aliases`).
fn by_name<'a, V>(map: &'a HashMap<String, V>, name: &str) -> Option<&'a V> {
    map.get(name).or_else(|| map.get(&name.to_ascii_lowercase()))
}

/// Добавить к таблице по именам прототипов ключи в нижнем регистре, которых ещё нет: точное имя
/// (`tank01` — пушка) не перекрывается псевдонимом другого (`Tank01` — машина). Из нескольких
/// кандидатов на псевдоним — первый по имени, чтобы не зависеть от порядка `HashMap`.
fn lower_aliases<V: Clone>(map: &mut HashMap<String, V>) {
    let mut names: Vec<String> = map.keys().filter(|k| k.to_ascii_lowercase() != **k).cloned().collect();
    names.sort();
    for n in names {
        let lower = n.to_ascii_lowercase();
        if !map.contains_key(&lower) {
            let v = map[&n].clone();
            map.insert(lower, v);
        }
    }
}

impl Catalog {
    /// Размер типа ресурса гнезда в клетках (`Resource::GetGeomSize`).
    pub fn slot_geom(&self, slot: &str) -> Option<(i32, i32)> {
        self.part_resource.get(slot).and_then(|r| self.geom.get(r)).copied()
    }

    /// Тип ресурса гнезда машины (`GetResourceNameByVehiclePartName`), нижним регистром.
    pub fn part_resource(&self, slot: &str) -> Option<&str> {
        self.part_resource.get(slot).map(String::as_str)
    }

    /// Половинки составного орудия: имя части и прототип; у прочих прототипов — пусто.
    pub fn compound_parts(&self, prototype: &str) -> &[(String, String)] {
        by_name(&self.compounds, prototype).map_or(&[], Vec::as_slice)
    }

    pub fn load(game: &Game) -> Self {
        let mut c = Catalog { max_size: (13, 12), ground_size: (18, 300), resources: crate::generator::Resources::load(&game.root), ..Default::default() };
        // Размер типа: свой `geomsize` или родителя (`Resource::Resource(parent)`).
        fn walk(el: &xml::Element, parent: (i32, i32), out: &mut HashMap<String, (i32, i32)>) {
            for t in el.children_named("Type") {
                let Some(name) = t.attr("Name") else { continue };
                let mut size = parent;
                if let Some(g) = t.attr("geomsize") {
                    let v: Vec<i32> = g.split_whitespace().filter_map(|s| s.parse().ok()).collect();
                    if v.len() >= 2 {
                        size = (v[0], v[1]);
                    }
                }
                out.insert(name.to_ascii_lowercase(), size);
                walk(t, size, out);
            }
        }
        if let Ok(doc) = xml::load(&game.root.join("data/gamedata/resourcetypes.xml")) {
            walk(&doc, (0, 0), &mut c.geom);
        }
        let props = xml::load(&game.root.join("data/gamedata/globalproperties.xml")).ok();
        let vec2 = |el: Option<&xml::Element>, attr: &str| el.and_then(|e| e.attr_floats(attr)).filter(|v| v.len() >= 2).map(|v| (v[0] as i32, v[1] as i32));
        if let Some(p) = &props {
            c.max_size = vec2(p.child("IzvratRepository"), "MaxSize").unwrap_or(c.max_size);
            c.named_belongs = p.child("Belongs").and_then(|b| b.attr("Values")).unwrap_or("").split(|ch: char| !ch.is_ascii_digit() && ch != '-').filter_map(|v| v.parse().ok()).collect();
            c.ground_size = vec2(p.child("GroundRepository"), "Size").unwrap_or(c.ground_size);
        }
        for name in game.prototype_order() {
            let chain = game.prototype_chain(name);
            let class = chain.iter().find_map(|p| p.attr("Class")).unwrap_or("");
            let flag = |v: &str| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes");
            let visible = chain.iter().find_map(|p| p.attr("VisibleInEncyclopedia")).map_or(class != "Vehicle", flag);
            let own = chain.first();
            let abstract_ = own.and_then(|p| p.attr("Abstract")).is_some_and(flag);
            let parent = own.and_then(|p| p.attr("ParentPrototype")).unwrap_or("").to_ascii_lowercase();
            // `Tank01` и `tank01` дают один ключ: первый по номерам, как до учёта регистра.
            c.enc.entry(name.to_ascii_lowercase()).or_insert((visible, abstract_, parent));
            // Имя — как записано в данных (`Name` прототипа), порядок — номера прототипов.
            c.order.push(own.and_then(|p| p.attr("Name")).unwrap_or(name).to_string());
        }
        let types = props.as_ref().and_then(|p| find_attr(p, "VehiclePartTypes")).unwrap_or("data/gamedata/VehiclePartTypes.xml".into());
        if let Ok(doc) = xml::load(&game.root.join(types)) {
            for part in doc.children_named("VehiclePart") {
                if let (Some(n), Some(r)) = (part.attr("PartName"), part.attr("ResourceName")) {
                    c.part_resource.insert(n.to_string(), r.to_ascii_lowercase());
                }
            }
        }
        for name in game.prototype_names() {
            let key = name.to_string();
            let class = game.prototype_attr(name, "Class").unwrap_or("");
            if let Some(r) = game.prototype_attr(name, "ResourceType") {
                c.resource.insert(key.clone(), r.trim().to_ascii_lowercase());
                if PHYSICAL.contains(&class) {
                    c.mass.insert(key.clone(), game.prototype_f32(name, "Mass").unwrap_or(0.0));
                }
                if PHYSICAL.contains(&class) || ITEMS.contains(&class) {
                    if let Some(d) = game.prototype_f32(name, "Durability") {
                        c.durability.insert(key.clone(), d);
                    }
                }
            }
            if class == "Basket" {
                let desc = game.prototype_chain(name).into_iter().find_map(|p| p.child("RepositoryDescription"));
                let mut b = Basket { size: (10, 10), slots: BTreeMap::new() };
                if let Some(d) = desc {
                    b.size = vec2(Some(d), "RepositorySize").unwrap_or((0, 0));
                    for s in d.children_named("Slot") {
                        b.slots.insert(s.attr("Name").unwrap_or("").to_string(), vec2(Some(s), "Pos").unwrap_or((0, 0)));
                    }
                }
                c.baskets.insert(key.clone(), b);
            }
            if class == "Vehicle" {
                if let Some(b) = crate::generator::default_parts(game, name).get("BASKET") {
                    c.vehicle_basket.insert(key, b.clone());
                }
            }
        }
        // Составное орудие: прочность и масса — суммы половинок (`CompoundVehiclePart::GetMaxDurability`, `GetMass`).
        for name in game.prototype_names() {
            if game.prototype_attr(name, "Class") != Some("CompoundGun") {
                continue;
            }
            let parts: Vec<(String, String)> = game
                .prototype_chain(name)
                .iter()
                .flat_map(|p| p.children_named("Part").chain(p.children_named("Parts").flat_map(|ps| ps.children_named("Part"))))
                .filter_map(|p| Some((p.attr("id")?.to_string(), p.attr("Prototype")?.to_string())))
                .collect();
            let key = name.to_string();
            let durability: f32 = parts.iter().filter_map(|(_, p)| c.durability_of(p)).sum();
            if durability > 0.0 {
                c.durability.insert(key.clone(), durability);
            }
            c.mass.insert(key.clone(), parts.iter().map(|(_, p)| game.prototype_f32(p, "Mass").unwrap_or(0.0)).sum());
            c.compounds.insert(key, parts);
        }
        // Ключи — имена из данных (с учётом регистра, как у оригинала); нижний регистр — запасной путь.
        lower_aliases(&mut c.resource);
        lower_aliases(&mut c.mass);
        lower_aliases(&mut c.durability);
        lower_aliases(&mut c.baskets);
        lower_aliases(&mut c.vehicle_basket);
        lower_aliases(&mut c.compounds);
        c
    }

    /// Размер предмета прототипа в клетках (размер его типа ресурса; без типа — 0×0, такой предмет
    /// никуда не кладётся).
    pub fn size_of(&self, prototype: &str) -> (i32, i32) {
        by_name(&self.resource, prototype).and_then(|r| self.geom.get(r)).copied().unwrap_or((0, 0))
    }

    /// Размер типа ресурса в клетках (`Resource::GetGeomSize`).
    pub fn resource_size(&self, resource: &str) -> (i32, i32) {
        self.geom.get(&resource.to_ascii_lowercase()).copied().unwrap_or((1, 1))
    }

    /// Масса предмета для массы склада.
    pub fn mass_of(&self, prototype: &str) -> f32 {
        by_name(&self.mass, prototype).copied().unwrap_or(0.0)
    }

    /// Прочность нового предмета прототипа.
    pub fn durability_of(&self, prototype: &str) -> Option<f32> {
        by_name(&self.durability, prototype).copied()
    }

    /// Тип ресурса прототипа (в нижнем регистре).
    pub fn resource_of(&self, prototype: &str) -> Option<&str> {
        by_name(&self.resource, prototype).map(String::as_str)
    }

    /// Кузов прототипа машины по умолчанию.
    pub fn vehicle_basket(&self, vehicle: &str) -> Option<&str> {
        by_name(&self.vehicle_basket, vehicle).map(String::as_str)
    }

    pub fn basket(&self, basket: &str) -> Option<&Basket> {
        by_name(&self.baskets, basket)
    }

    /// Место орудия кузова с рамкой в клетку (`BasketPrototypeInfo::GetSlotBounds(…, true)`), в
    /// клетках сетки наибольшего размера.
    fn slot_bounds(&self, basket: &Basket, slot: &str) -> Bounds {
        let Some(&(x, y)) = basket.slots.get(slot) else { return Bounds::new(0, 0, 0, 0) };
        let Some(&(w, h)) = self.part_resource.get(slot).and_then(|r| self.geom.get(r)) else {
            eprintln!("кузов: у гнезда {slot} нет типа ресурса в VehiclePartTypes");
            return Bounds::new(0, 0, 0, 0);
        };
        Bounds::new(x - 1, y - 1, w + 2, h + 2)
    }

    /// Вместимость кузова в клетках (`BasketPrototypeInfo::GetRepositoryCapacity`): поле кузова
    /// посередине сетки наибольшего размера за вычетом того, что на него заходят места орудий с
    /// рамкой (перекрытия мест вычитаются дважды, как в оригинале); больше сетки — 0.
    pub fn basket_capacity(&self, basket: &str) -> i32 {
        let Some(b) = self.basket(basket) else { return 0 };
        let (x, y) = b.size;
        if x > self.max_size.0 || y > self.max_size.1 {
            return 0;
        }
        let field = Bounds::new((self.max_size.0 - x) / 2, (self.max_size.1 - y) / 2, x, y);
        let mut capacity = x * y;
        for slot in b.slots.keys() {
            let s = self.slot_bounds(b, slot);
            let w = (field.x0 + field.w).min(s.x0 + s.w) - field.x0.max(s.x0);
            let h = (field.y0 + field.h).min(s.y0 + s.h) - field.y0.max(s.y0);
            if w > 0 && h > 0 {
                capacity -= w * h;
            }
        }
        capacity
    }

    /// Склад машины с этим кузовом (`Vehicle::_UpdateRepositoryOnChangeBasket`): поле кузова и
    /// вырезанные места его орудий. Нет кузова — нет склада.
    pub fn basket_repository(&self, basket: Option<&str>, old: Option<Repository>) -> Option<Repository> {
        let b = self.basket(basket?)?;
        let mut repo = old.unwrap_or_else(|| Repository::izvrat(self.max_size));
        repo.set_size(b.size);
        for slot in b.slots.keys() {
            let bounds = self.slot_bounds(b, slot);
            if bounds.w != 0 || bounds.h != 0 {
                repo.snap(bounds);
            }
        }
        Some(repo)
    }
}

/// Атрибут где-то в дереве (`globalproperties.xml` раскладывает свойства по разделам).
fn find_attr(el: &xml::Element, name: &str) -> Option<String> {
    el.attr(name).map(str::to_string).or_else(|| el.children.iter().find_map(|c| find_attr(c, name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Бортовая установка CR (`hailSideGun`): половинки по порядку, прочность и масса — их суммы
    /// (`CompoundVehiclePart::GetMaxDurability`, `GetMass`).
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn compound_gun_sums_halves() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let c = Catalog::load(&game);
        let halves: Vec<&str> = c.compound_parts("hailSideGun").iter().map(|(_, p)| p.as_str()).collect();
        assert_eq!(halves, ["hail01L", "hail01R"]);
        assert_eq!(c.durability_of("hailSideGun"), Some(600.0));
        assert_eq!(c.mass_of("hailSideGun"), 2.0);
        assert!(c.compound_parts("hail01L").is_empty());
    }

    /// Обычный склад: предметы ложатся ряд за рядом, второй — правее первого.
    #[test]
    fn plain_rows() {
        let mut r = Repository::plain((5, 4));
        assert!(r.add(1, (2, 2), 0));
        assert!(r.add(2, (2, 2), 0));
        assert_eq!(r.items[1].origin, (2, 0));
        assert!(r.add(3, (2, 2), 0));
        assert_eq!(r.items[2].origin, (0, 2));
        assert!(r.add(4, (2, 2), 0));
        assert!(!r.add(5, (2, 2), 0), "места больше нет");
        assert!(r.can_place((1, 1), 4) && !r.can_place((1, 1), 5));
        assert!(r.give_up(2));
        assert!(r.add(5, (2, 2), 0));
        assert_eq!(r.items.last().unwrap().origin, (2, 0));
    }

    /// Кузов 6×6 в сетке 13×12 с местом орудия 2×3 у края: поле стоит посередине (3…8, 3…8), рамка
    /// места орудия (9…12, 1…5) поле не задевает, а место у самого поля вырезает столбец.
    #[test]
    fn izvrat_basket() {
        let mut r = Repository::izvrat((13, 12));
        r.set_size((6, 6));
        assert_eq!(r.offset(), (3, 3));
        let free = |r: &Repository| r.cells().unwrap().iter().filter(|&&c| c == -1).count();
        assert_eq!(free(&r), 36);
        r.snap(Bounds::new(9, 1, 4, 5));
        assert_eq!(free(&r), 36);
        r.snap(Bounds::new(8, 1, 4, 5));
        assert_eq!(free(&r), 33, "столбец 8 в строках 3…5 вырезан");
        // Товары 2×2 в 6×6 без трёх клеток справа сверху: в правом столбце встаёт только один, ниже
        // выреза (`(4, 3)`), — всего семь.
        let mut n = 0;
        while r.add(100 + n, (2, 2), 0) {
            n += 1;
        }
        assert_eq!(n, 7);
        assert!(r.items.iter().any(|it| it.origin == (4, 3)));
        assert!(r.items.iter().all(|it| it.origin.0 + it.size.0 <= 6));
        // Вынутый предмет освобождает клетки, номера остальных размечаются заново.
        let first = r.items[0].obj;
        assert!(r.give_up(first));
        let cells = r.cells().unwrap();
        assert!(cells.iter().all(|&c| c < r.items.len() as i32));
        assert!(r.add(200, (2, 2), 0));
    }

    /// Кузов меньше не берёт предметы, которые в него не влезают: остаются прежний размер и раскладка.
    #[test]
    fn shrink_fails() {
        let mut r = Repository::izvrat((13, 12));
        r.set_size((4, 4));
        for i in 0..4 {
            assert!(r.add(i, (2, 2), 0));
        }
        assert!(!r.set_size((2, 2)));
        assert_eq!(r.size, (4, 4));
        assert_eq!(r.items.len(), 4);
        assert!(!r.add(9, (1, 1), 0));
    }
}
