//! Общие прилавки кооператива (`MULTYPLAYER-TODO.md`, «Синхронизация мира»; решение пользователя 26.10.2026: прилавки
//! общие, а кабину, кузов или машину мастерской, за которую идёт сделка, держит один игрок).
//!
//! Товар ведёт хост. Его прилавки и товары зданий текущей карты едут в итоге сюжета (`worldsync`, узел `Counters`), гость
//! заменяет ими свои (`apply`), кроме здания, где он сейчас в сделке. Свои покупки и продажи гость делает у себя как
//! обычно (деньги, кузов и машина — его), а хосту шлёт разницу прилавков с последним хостовым видом (`diff`: что взято,
//! что положено, на сколько сменились товары) — хост применяет её (`apply_trade`), и следующий итог несёт её всем.
//! Предмет прилавка в обоих мирах узнаётся не номером объекта (у каждого свои), а ключом: здание, прилавок, клетка и
//! прототип (`Key`).
//!
//! Замки: открывая сделку за кабину, кузов или машину мастерской, игрок держит её (`State::mine`); у остальных строка
//! подсвечена с ником и сделка не открывается. Хост ведёт таблицу замков и рассылает её; гость просит замок
//! (`BusyReq`) и открывает сделку, когда хост его дал.
//!
//! Прилавок орудий и товары магазина — «кто первый, тот и купил» (решение пользователя 26.10.2026): покупку гостя
//! подтверждает хост. Гость просит замок на предмет (товар — ключ `ware_key`), хост даёт его, только если предмет у него
//! ещё есть (`available`), иначе отказывает (`refused` таблицы: «уже купили»); получив замок, гость покупает у себя, и
//! замок снимает его сделка (`release_quick` у хоста). Хост покупает сразу, но не то, что держит гость.

use crate::formats::xml::Element;
use crate::game::Game;
use crate::world::{Counter, World};
use std::collections::{BTreeMap, HashMap};

/// Сколько гость не принимает прилавки здания от хоста после своей сделки (с): хост ещё не применил разницу, и старый
/// вид вернул бы проданное на прилавок.
pub const HOLD: f64 = 2.0;

/// Сколько секунд хост повторяет в таблице замков отказ «предмета уже нет» (таблица идёт без подтверждения).
const REFUSED: f64 = 3.0;
/// Сколько секунд хост пропускает повторы просьбы, чей замок снят сделкой (`State::released`).
const RELEASED: f64 = 2.0;

/// «Прилавок» товаров магазина в ключе (`ware_key`): товар узнаётся по зданию и прототипу.
pub const WARES: u8 = u8::MAX;

/// Предмет прилавка: здание, прилавок (номер в `Counter::ALL`), клетка, прототип.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub building: i32,
    pub counter: u8,
    pub x: i32,
    pub y: i32,
    pub proto: String,
}

/// Замок: кто держит предмет (идентификатор и ник).
#[derive(Clone, Debug, PartialEq)]
pub struct Lock {
    pub id: String,
    pub nick: String,
    pub key: Key,
}

/// Вид прилавков здания: предметы по ключам с их узлами (аффиксы и прочность у одинаковых деталей разные) и товары
/// (прототип — сколько).
#[derive(Clone, Debug, Default, PartialEq)]
struct View {
    items: BTreeMap<Key, String>,
    wares: BTreeMap<String, u32>,
    /// Товары целиком (цены и их множители — хоста).
    articles: String,
}

/// Сеть в торговле — у игры (`Shared::net_shop`): замки и что видно из окон.
#[derive(Default, Debug)]
pub struct State {
    /// Сетевая игра; мы — хост; свой идентификатор и ник.
    pub on: bool,
    pub host: bool,
    pub me: String,
    pub nick: String,
    /// Все замки (у хоста — его таблица, у гостя — присланная хостом).
    pub locks: Vec<Lock>,
    /// Гость: замок, о котором просили (ответа нет), и ник того, кто держит, если отказали; отказали, потому что
    /// предмета у хоста уже нет.
    pub asked: Option<Key>,
    pub denied: Option<String>,
    pub sold: bool,
    /// Хост: отказы «предмета уже нет» (игрок, предмет) и до какого времени повторять их в таблице.
    pub refused: Vec<(String, Key, f64)>,
    /// Хост: замки, снятые сделкой (игрок, предмет, до какого времени), — запоздалые повторы той же просьбы
    /// (`Session::send_busy` шлёт её несколько раз) замок заново не берут (№217).
    pub released: Vec<(String, Key, f64)>,
    /// Здание, где мы в сделке (прилавки его хост не заменяет).
    pub trading: Option<i32>,
    /// Хост: предмет своей сделки и его место на прилавке. Сделка снимает его с прилавка, а гостям он должен остаться
    /// виден — подписанным «занята» (`counters_node` кладёт его на его клетку).
    pub trade_obj: Option<(Key, i32)>,
    /// Таблица замков сменилась — разослать (хост) или своя просьба сменилась — послать (гость).
    pub dirty: bool,
    /// Гость: последний вид прилавков по зданию — с ним сравниваются свои сделки; когда здание снова можно заменять.
    base: HashMap<i32, View>,
    hold: HashMap<i32, f64>,
}

impl State {
    /// Кто, кроме нас, держит предмет.
    pub fn held_by(&self, key: &Key) -> Option<&str> {
        self.locks.iter().find(|l| &l.key == key && l.id != self.me).map(|l| l.nick.as_str())
    }

    /// Сколько штук товара держат другие (замок на товар — одна штука, держать его могут несколько игроков сразу).
    pub fn reserved(&self, key: &Key) -> u32 {
        self.locks.iter().filter(|l| &l.key == key && l.id != self.me).count() as u32
    }

    /// Свой замок.
    pub fn mine(&self) -> Option<&Key> {
        self.locks.iter().find(|l| l.id == self.me).map(|l| &l.key)
    }

    /// Взять замок (`Some`) или отпустить (`None`). Хост решает сам: занято — ник держащего; гость — просит хоста
    /// (ответ — в `locks`, отказ — в `denied`).
    pub fn lock(&mut self, key: Option<Key>) -> Result<(), String> {
        if let Some(k) = key.as_ref().filter(|k| k.counter != WARES) {
            if let Some(nick) = self.held_by(k) {
                return Err(nick.to_string());
            }
        }
        if self.host {
            let (me, nick) = (self.me.clone(), self.nick.clone());
            self.set_lock(&me, &nick, key);
        } else {
            self.asked = key;
            self.denied = None;
            self.sold = false;
        }
        self.dirty = true;
        Ok(())
    }

    /// Гость: покупка по замку сделана — замок забывается молча: хост снимет его сам, приняв сделку (`release_quick`),
    /// иначе он мог бы отпустить предмет раньше, чем узнал, что тот куплен.
    pub fn forget_quick(&mut self) {
        let me = self.me.clone();
        self.locks.retain(|l| l.id != me);
        self.asked = None;
    }

    /// Хост: сделка игрока `id` пришла — его замок на предмет прилавка орудий или товар снят.
    pub fn release_quick(&mut self, id: &str, now: f64) {
        if let Some(k) = self.locks.iter().find(|l| l.id == id && quick(&l.key)).map(|l| l.key.clone()) {
            self.set_lock(id, "", None);
            self.released.retain(|(i, _, until)| i != id && *until > now);
            self.released.push((id.to_string(), k, now + RELEASED));
        }
    }

    /// Хост: просьба игрока `id` — запоздалый повтор той, чей замок уже снят сделкой.
    pub fn stale_request(&self, id: &str, key: &Key, now: f64) -> bool {
        self.released.iter().any(|(i, k, until)| i == id && k == key && *until > now)
    }

    /// Хост: отказ игроку `id` — предмета уже нет; повторяется в таблице `REFUSED` секунд.
    pub fn refuse(&mut self, id: &str, key: Key, now: f64) {
        self.refused.retain(|(i, k, until)| !(i == id && *k == key) && *until > now);
        self.refused.push((id.to_string(), key, now + REFUSED));
        self.dirty = true;
    }

    /// Хост: замок игрока `id` — взять (если свободен) или отпустить. `false` — занят другим.
    pub fn set_lock(&mut self, id: &str, nick: &str, key: Option<Key>) -> bool {
        if let Some(k) = key.as_ref().filter(|k| k.counter != WARES) {
            if self.locks.iter().any(|l| &l.key == k && l.id != id) {
                return false;
            }
        }
        let before = self.locks.len();
        self.locks.retain(|l| l.id != id);
        let changed = before != self.locks.len() || key.is_some();
        if let Some(k) = key {
            self.locks.push(Lock { id: id.to_string(), nick: nick.to_string(), key: k });
        }
        self.dirty |= changed;
        true
    }

    /// Гость: хост прислал таблицу замков и отказов — наша просьба исполнена или отклонена.
    pub fn set_locks(&mut self, locks: Vec<Lock>, refused: Vec<(String, Key)>) {
        if let Some(k) = self.asked.clone() {
            if refused.iter().any(|(id, rk)| *id == self.me && *rk == k) {
                self.sold = true;
                self.asked = None;
            } else if let Some(l) = locks.iter().find(|l| l.key == k) {
                if l.id == self.me {
                    self.asked = None;
                } else {
                    self.denied = Some(l.nick.clone());
                    self.asked = None;
                }
            }
        }
        self.locks = locks;
    }
}

/// Номер прилавка в `Counter::ALL`.
fn counter_index(c: Counter) -> u8 {
    Counter::ALL.iter().position(|&x| x == c).unwrap_or(0) as u8
}

/// Ключ предмета прилавка (`None` — объект лежит не на прилавке).
pub fn key_of(world: &World, obj: i32) -> Option<Key> {
    let mut found = None;
    for (&(building, counter), cid) in &world.counters {
        let Some(it) = world.repos.get(cid).and_then(|r| r.items.iter().find(|it| it.obj == obj)) else { continue };
        let proto = world.get(obj)?.prototype.clone();
        found = Some(Key { building, counter: counter_index(counter), x: it.origin.0, y: it.origin.1, proto });
    }
    found
}

/// Ключ товара магазина (замок на покупку одной штуки).
pub fn ware_key(building: i32, proto: &str) -> Key {
    Key { building, counter: WARES, x: -1, y: -1, proto: proto.to_string() }
}

/// Замок на покупку с прилавка орудий или товара — его снимает сделка, а не конец окна сделки.
pub fn quick(key: &Key) -> bool {
    key.counter == WARES || Counter::ALL.get(key.counter as usize) == Some(&Counter::GunsAndGadgets)
}

/// Хост: есть ли ещё предмет ключа — на прилавке, а товар — штука сверх тех, что держат другие (`state` — без игрока
/// `id`).
pub fn available(game: &Game, world: &World, state: &State, id: &str, key: &Key) -> bool {
    if key.counter == WARES {
        let others = state.locks.iter().filter(|l| &l.key == key && l.id != id).count() as u32;
        return world.shops.get(&key.building).is_some_and(|s| s.amount(game, &key.proto) > others);
    }
    obj_of(world, key).is_some()
}

/// Объект прилавка по ключу.
pub fn obj_of(world: &World, key: &Key) -> Option<i32> {
    let counter = *Counter::ALL.get(key.counter as usize)?;
    let cid = world.counters.get(&(key.building, counter))?;
    world.repos.get(cid)?.items.iter().find(|it| it.origin == (key.x, key.y) && world.get(it.obj).is_some_and(|e| e.prototype == key.proto)).map(|it| it.obj)
}

/// Узел предмета прилавка — как его читает `World::load_counter_item`: клетка, прототип, свойства (аффиксы,
/// прочность), у машины — части по гнёздам. Без номера объекта: у каждого мира свои.
pub(crate) fn item_node(world: &World, obj: i32, counter: Counter, origin: (i32, i32)) -> Option<Element> {
    let e = world.get(obj)?;
    let mut props = Element::new("Item");
    crate::save::write_props(world, obj, &mut props);
    // Свойства лежат в `HashMap`: по имени, чтобы свёртка итога не менялась без перемен.
    props.attrs.sort();
    let mut n = Element::new("Item");
    n.set("PosX", origin.0).set("PosY", origin.1).set("Prototype", &e.prototype);
    n.attrs.extend(props.attrs);
    n.children = props.children;
    if counter == Counter::Vehicles {
        let ps = n.add(Element::new("Parts"));
        for (slot, part) in world.parts_of(obj) {
            if let Some(p) = world.get(part) {
                ps.add(Element::new(&slot)).set("Prototype", &p.prototype);
            }
        }
    }
    Some(n)
}

/// Здания текущей карты с прилавками или товарами — по номеру.
fn buildings(world: &World) -> Vec<i32> {
    let mut b: Vec<i32> = world.counters.keys().map(|&(b, _)| b).chain(world.shops.keys().copied()).collect();
    b.sort_unstable();
    b.dedup();
    b
}

/// Хост: прилавки и товары всех зданий карты — узел `Counters` итога сюжета.
pub fn counters_node(game: &Game, world: &World, trade: Option<&(Key, i32)>) -> Element {
    let mut out = Element::new("Counters");
    for b in buildings(world) {
        let bn = out.add(Element::new("Building"));
        bn.set("Id", b);
        for c in Counter::ALL {
            let Some(cid) = world.counters.get(&(b, c)) else { continue };
            let cn = bn.add(Element::new(c.node()));
            let mut items: Vec<(i32, i32, i32)> = world.repos.get(cid).map(|r| r.items.iter().map(|it| (it.origin.0, it.origin.1, it.obj)).collect()).unwrap_or_default();
            // Предмет сделки хоста — на своей клетке, пока сделка идёт.
            if let Some((k, obj)) = trade.filter(|(k, obj)| k.building == b && k.counter == counter_index(c) && !items.iter().any(|it| it.2 == *obj)) {
                items.push((k.x, k.y, *obj));
            }
            // Сортированный прилавок (орудия и гаджеты) раскладывает предметы по порядку вставки (`_RepackItems`): гость
            // кладёт их в порядке узла, и только порядок склада хоста даёт ему те же клетки (№223: по клеткам `(x, y)`
            // раскладка расходилась, и хост отвечал на просьбу гостя «уже купил другой игрок»).
            if !world.repos.get(cid).is_some_and(|r| r.sorted) {
                items.sort_unstable();
            }
            for (x, y, obj) in items {
                if let Some(n) = item_node(world, obj, c, (x, y)) {
                    cn.children.push(n);
                }
            }
        }
        if let Some(shop) = world.shops.get(&b) {
            let an = bn.add(Element::new("Articles"));
            an.children.extend(shop.articles.values().map(|a| article_node(game, a)));
        }
    }
    out
}

/// Товар здания для сети: без часов пополнения (`AfterLastRegeneration` тикает каждый шаг, а товар у гостя не идёт —
/// его ведёт хост), иначе итог менялся бы каждую секунду.
fn article_node(game: &Game, a: &crate::shop::Article) -> Element {
    let mut n = a.save_xml(game);
    strip_clock(&mut n);
    n
}

fn strip_clock(n: &mut Element) {
    n.attrs.retain(|(k, _)| !k.eq_ignore_ascii_case("AfterLastRegeneration"));
    for c in &mut n.children {
        strip_clock(c);
    }
}

/// Вид прилавков здания в своём мире.
fn view_of(game: &Game, world: &World, building: i32) -> View {
    let mut v = View::default();
    for c in Counter::ALL {
        let Some(cid) = world.counters.get(&(building, c)) else { continue };
        for it in world.repos.get(cid).map(|r| r.items.as_slice()).unwrap_or_default() {
            if let (Some(e), Some(n)) = (world.get(it.obj), item_node(world, it.obj, c, it.origin)) {
                v.items.insert(Key { building, counter: counter_index(c), x: it.origin.0, y: it.origin.1, proto: e.prototype.clone() }, crate::formats::xml::write(&n));
            }
        }
    }
    if let Some(shop) = world.shops.get(&building) {
        v.wares = shop.articles.values().map(|a| (a.proto.clone(), a.amount)).collect();
        v.articles = shop.articles.values().map(|a| crate::formats::xml::write(&article_node(game, a))).collect();
    }
    v
}

/// Вид прилавков здания из узла хоста.
fn view_of_node(game: &Game, building: i32, bn: &Element) -> View {
    let mut v = View::default();
    for (i, c) in Counter::ALL.iter().enumerate() {
        for it in bn.child(c.node()).into_iter().flat_map(|n| n.children_named("Item")) {
            let num = |a: &str| it.attr_f32(a).map_or(-1, |v| v as i32);
            v.items.insert(Key { building, counter: i as u8, x: num("PosX"), y: num("PosY"), proto: it.attr("Prototype").unwrap_or("").to_string() }, crate::formats::xml::write(it));
        }
    }
    for a in bn.child("Articles").into_iter().flat_map(|n| n.children.iter()).filter_map(|a| crate::shop::Article::from_save(game, a)) {
        v.wares.insert(a.proto.clone(), a.amount);
        v.articles.push_str(&crate::formats::xml::write(&article_node(game, &a)));
    }
    v
}

/// Гость: прилавки хоста — поверх своих (здание, где мы в сделке или только что торговали, ждёт). Сколько зданий
/// заменено.
pub fn apply(game: &Game, world: &mut World, state: &mut State, node: &Element, now: f64) -> usize {
    let mut changed = 0;
    for bn in node.children_named("Building") {
        let Some(b) = bn.attr("Id").and_then(|v| v.trim().parse::<i32>().ok()) else { continue };
        if world.get(b).is_none() || state.trading == Some(b) || state.hold.get(&b).is_some_and(|&t| now < t) {
            continue;
        }
        let host = view_of_node(game, b, bn);
        if view_of(game, world, b) != host {
            world.replace_counters(game, b, bn);
            if let Some(an) = bn.child("Articles") {
                let shop = world.shops.entry(b).or_default();
                shop.articles = an.children.iter().filter_map(|a| crate::shop::Article::from_save(game, a)).filter_map(|a| Some((game.prototype_id(&a.proto)?, a))).collect();
            }
            changed += 1;
        }
        state.base.insert(b, view_of(game, world, b));
    }
    changed
}

/// Гость: свои сделки с прошлого вызова — разница прилавков с последним хостовым видом (`Trade`: `Take` — взято с
/// прилавка, `Put` — положено, узел предмета; `Ware` — товар здания сменился на столько). Здание, где идёт сделка, ждёт
/// её конца. `None` — ничего не сменилось.
pub fn diff(game: &Game, world: &World, state: &mut State, now: f64) -> Option<Element> {
    let mut out = Element::new("Trade");
    let ids: Vec<i32> = state.base.keys().copied().collect();
    for b in ids {
        if state.trading == Some(b) {
            continue;
        }
        let cur = view_of(game, world, b);
        let base = &state.base[&b];
        if *base == cur {
            continue;
        }
        // Сменившийся на месте предмет (другие свойства) — взят и положен.
        for k in base.items.keys().filter(|k| cur.items.get(*k) != base.items.get(*k)) {
            out.add(Element::new("Take")).set("Building", b).set("Counter", k.counter).set("PosX", k.x).set("PosY", k.y).set("Prototype", &k.proto);
        }
        for k in cur.items.keys().filter(|k| cur.items.get(*k) != base.items.get(*k)) {
            let counter = Counter::ALL[k.counter as usize];
            let Some(obj) = obj_of(world, k) else { continue };
            if let Some(mut n) = item_node(world, obj, counter, (k.x, k.y)) {
                n.name = "Put".into();
                n.set("Building", b).set("Counter", k.counter);
                out.children.push(n);
            }
        }
        for (proto, &n) in &cur.wares {
            let was = base.wares.get(proto).copied().unwrap_or(0);
            if n != was {
                out.add(Element::new("Ware")).set("Building", b).set("Prototype", proto).set("Delta", n as i64 - was as i64);
            }
        }
        state.base.insert(b, cur);
        state.hold.insert(b, now + HOLD);
    }
    (!out.children.is_empty()).then_some(out)
}

/// Хост: сделка гостя — на свои прилавки. Взятого уже нет (купил кто-то раньше) — пропуск. Строка для лога.
pub fn apply_trade(game: &Game, world: &mut World, node: &Element) -> String {
    let (mut took, mut put, mut wares) = (0, 0, 0);
    let num = |e: &Element, a: &str| e.attr_f32(a).map_or(-1, |v| v as i32);
    // Взятое — сперва все объекты по ключам, потом прочь (№217): прилавок орудий сортированный, и снятый предмет
    // перекладывает остальные — ключи `(x, y)` следующих `Take` (посчитанные гостем по прежней раскладке) уже не
    // нашлись бы, а их `Put` легли бы вторыми копиями.
    let taken: Vec<i32> = node
        .children
        .iter()
        .filter(|op| op.name == "Take" && world.get(num(op, "Building")).is_some())
        .filter_map(|op| obj_of(world, &Key { building: num(op, "Building"), counter: num(op, "Counter") as u8, x: num(op, "PosX"), y: num(op, "PosY"), proto: op.attr("Prototype").unwrap_or("").to_string() }))
        .collect();
    for obj in taken {
        world.remove(obj);
        took += 1;
    }
    for op in &node.children {
        let b = num(op, "Building");
        if world.get(b).is_none() {
            continue;
        }
        match op.name.as_str() {
            "Put" => {
                let Some(&counter) = Counter::ALL.get(num(op, "Counter").max(0) as usize) else { continue };
                let mut item = op.clone();
                item.name = "Item".into();
                item.attrs.retain(|(k, _)| k != "Building" && k != "Counter");
                let mut bn = Element::new("Building");
                bn.add(Element::new(counter.node())).children.push(item);
                world.add_counter_items(game, b, &bn);
                put += 1;
            }
            "Ware" => {
                let proto = op.attr("Prototype").unwrap_or("");
                let delta = op.attr("Delta").and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(0);
                if let Some(a) = game.prototype_id(proto).and_then(|id| world.shops.get_mut(&b)?.articles.get_mut(&id)) {
                    a.amount = (a.amount as i64 + delta).max(0) as u32;
                    wares += 1;
                }
            }
            _ => {}
        }
    }
    format!("взято {took}, положено {put}, товаров {wares}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::Rand;
    use crate::formats::xml;

    /// Мир r1m1 с городами: прилавки разложены генераторами со своим засевом (у хоста и гостя товар разный).
    fn world(game: &Game, seed: u32) -> World {
        let dir = game.root.join("data/maps/r1m1");
        let mut w = World::load(game, &dir, "r1m1", 4096.0);
        crate::towns::load(game, &dir, &mut w, &mut Rand::new(seed));
        w
    }

    fn text(game: &Game, w: &World) -> String {
        xml::write(&counters_node(game, w, None))
    }

    /// Гость принимает прилавки хоста, торгует у себя (взял предмет, положил новый, продал товар) — разница доходит до
    /// хоста, и прилавки снова одинаковы; повтор взятого (его уже нет) пропускается.
    #[test]
    fn guest_trade_reaches_host() {
        let root = crate::game::Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let mut host = world(&game, 1);
        let mut guest = world(&game, 2);
        assert_ne!(text(&game, &host), text(&game, &guest), "засевы разные — товар разный");
        let mut st = State { on: true, me: "GST1".into(), ..Default::default() };
        let node = counters_node(&game, &host, None);
        assert!(apply(&game, &mut guest, &mut st, &node, 0.0) > 0);
        assert_eq!(text(&game, &host), text(&game, &guest), "прилавки гостя — как у хоста");
        assert!(diff(&game, &guest, &mut st, 0.0).is_none(), "без сделок разницы нет");
        // Сделки гостя: предмет с прилавка орудий Южного, новый предмет туда же, товар −3.
        let shop = guest.counters.keys().filter(|(_, c)| *c == Counter::GunsAndGadgets).map(|&(b, _)| b).min().expect("магазин");
        let cid = guest.counters[&(shop, Counter::GunsAndGadgets)];
        let taken = guest.repos[&cid].items[0].obj;
        guest.remove(taken);
        let new = guest.create("hurricane01");
        assert!(guest.repo_add_object(cid, new));
        let ware = guest.shops.get_mut(&shop).and_then(|s| s.articles.values_mut().find(|a| a.amount >= 3)).map(|a| {
            a.amount -= 3;
            a.proto.clone()
        });
        let trade = diff(&game, &guest, &mut st, 0.0).expect("разница");
        assert!(trade.children.iter().any(|c| c.name == "Take") && trade.children.iter().any(|c| c.name == "Put"));
        assert_eq!(trade.children.iter().any(|c| c.name == "Ware"), ware.is_some());
        let log = apply_trade(&game, &mut host, &trade);
        assert_eq!(text(&game, &host), text(&game, &guest), "после сделки одинаково ({log})");
        // Повтор: взятого больше нет, положенное ложится ещё раз — так что повторы отсекает сеть (`seen_trades`).
        let took_again = apply_trade(&game, &mut host, &Element { children: trade.children.iter().filter(|c| c.name == "Take").cloned().collect(), ..Element::new("Trade") });
        assert!(took_again.starts_with("взято 0"), "{took_again}");
        // Здание после своей сделки `HOLD` секунд не заменяется хостовым видом, потом — да.
        let other = world(&game, 3);
        let node = counters_node(&game, &other, None);
        apply(&game, &mut guest, &mut st, &node, 0.5);
        assert_eq!(apply(&game, &mut guest, &mut st, &node, 0.5), 0, "остальные уже как у хоста, магазин ждёт");
        assert_eq!(apply(&game, &mut guest, &mut st, &node, HOLD + 1.0), 1, "дождался — заменён");
    }

    /// №217: гость купил орудие прилавка прямо в гнездо — у хоста предмет уходит с прилавка ровно один раз, прилавки
    /// хоста и гостя после сделки одинаковы.
    #[test]
    fn guest_buy_into_slot_reaches_host() {
        let root = crate::game::Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let mut host = world(&game, 1);
        let mut guest = world(&game, 2);
        let mut st = State { on: true, me: "GST1".into(), ..Default::default() };
        apply(&game, &mut guest, &mut st, &counters_node(&game, &host, None), 0.0);
        let car = guest.player_vehicle().expect("машина игрока");
        let who = guest.host();
        guest.add_money(who, 100000);
        let shop = guest.counters.keys().filter(|(_, c)| *c == Counter::GunsAndGadgets).map(|&(b, _)| b).min().expect("магазин");
        let cid = guest.counters[&(shop, Counter::GunsAndGadgets)];
        let slot = "CABIN_SMALL_GUN";
        let obj = guest.repos[&cid].items.iter().map(|it| it.obj).find(|&o| crate::garage::fits_slot(&game, &guest, car, slot, o)).expect("орудие в гнездо");
        let before = guest.repos[&cid].items.len();
        crate::garage::buy_into_slot(&game, &mut guest, who, shop, cid, obj, car, slot).expect("купил");
        assert_eq!(guest.repos[&cid].items.len(), before - 1);
        let trade = diff(&game, &guest, &mut st, 0.0).expect("разница");
        let log = apply_trade(&game, &mut host, &trade);
        let hc = host.counters[&(shop, Counter::GunsAndGadgets)];
        assert_eq!(host.repos[&hc].items.len(), before - 1, "у хоста ушёл один предмет ({log}): {}", xml::write(&trade));
        assert_eq!(text(&game, &host), text(&game, &guest), "после сделки одинаково ({log})");
    }

    /// №223: прилавок орудий и гаджетов сортированный — гость, принявший прилавки хоста, раскладывает их на те же
    /// клетки, и хост находит каждый предмет по ключу гостя (по клеткам `(x, y)` раскладка расходилась, и просьба
    /// купить получала отказ «уже купил другой игрок»). Потом гость покупает гаджеты — прилавки снова одинаковы.
    #[test]
    fn guest_counters_laid_out_as_host() {
        let root = crate::game::Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let hs = State { on: true, host: true, me: "HOST".into(), ..Default::default() };
        for map in ["r1m2", "r2m2", "r3m1"] {
            for seed in 1..4 {
                let dir = game.root.join("data/maps").join(map);
                let mut host = World::load(&game, &dir, map, 4096.0);
                crate::towns::load(&game, &dir, &mut host, &mut Rand::new(seed));
                let mut guest = World::load(&game, &dir, map, 4096.0);
                crate::towns::load(&game, &dir, &mut guest, &mut Rand::new(seed + 10));
                let mut st = State { on: true, me: "GST1".into(), ..Default::default() };
                apply(&game, &mut guest, &mut st, &counters_node(&game, &host, None), 0.0);
                for cid in guest.counters.values() {
                    for it in &guest.repos[cid].items {
                        let key = key_of(&guest, it.obj).expect("ключ");
                        assert!(available(&game, &host, &hs, "GST1", &key), "{map}/{seed}: хост не находит {key:?}");
                    }
                }
                let who = guest.host();
                guest.add_money(who, 1000000);
                let Some(car) = guest.player_vehicle() else { continue };
                let Some((shop, cid)) = guest.counters.iter().filter(|((_, c), _)| *c == Counter::GunsAndGadgets).map(|(&(b, _), &cid)| (b, cid)).min() else { continue };
                let gadget = |w: &World| w.repos[&cid].items.iter().map(|it| it.obj).find(|&o| w.get(o).is_some_and(|e| e.class == "Gadget"));
                for _ in 0..2 {
                    let Some(g) = gadget(&guest) else { break };
                    let key = key_of(&guest, g).expect("ключ");
                    assert!(available(&game, &host, &hs, "GST1", &key), "{map}/{seed}: хост не находит гаджет {key:?}");
                    if crate::shop::buy_from_counter(&game, &mut guest, who, shop, cid, g, car, None).is_err() {
                        break;
                    }
                    let trade = diff(&game, &guest, &mut st, 0.0).expect("разница");
                    let log = apply_trade(&game, &mut host, &trade);
                    assert_eq!(text(&game, &host), text(&game, &guest), "{map}/{seed}: после сделки одинаково ({log})");
                }
            }
        }
    }

    /// Замки: хост берёт сам, второй на тот же предмет — отказ с ником; гость ждёт таблицы хоста.
    #[test]
    fn locks() {
        let key = Key { building: 7, counter: 1, x: 0, y: 0, proto: "Cabin".into() };
        let mut host = State { on: true, host: true, me: "HOST".into(), nick: "Хост".into(), ..Default::default() };
        assert!(host.lock(Some(key.clone())).is_ok());
        assert_eq!(host.mine(), Some(&key));
        assert!(!host.set_lock("GST1", "Гость", Some(key.clone())), "занято хостом");
        let mut guest = State { on: true, me: "GST1".into(), ..Default::default() };
        guest.set_locks(host.locks.clone(), vec![]);
        assert_eq!(guest.held_by(&key), Some("Хост"));
        assert_eq!(guest.lock(Some(key.clone())), Err("Хост".into()));
        assert!(host.lock(None).is_ok());
        guest.set_locks(host.locks.clone(), vec![]);
        assert!(guest.lock(Some(key.clone())).is_ok());
        assert_eq!(guest.asked.as_ref(), Some(&key));
        assert!(host.set_lock("GST1", "Гость", Some(key.clone())));
        guest.set_locks(host.locks.clone(), vec![]);
        assert_eq!(guest.mine(), Some(&key), "хост дал замок");
        assert_eq!(host.held_by(&key), Some("Гость"));
    }

    /// «Кто первый, тот и купил»: хост купил предмет прилавка орудий — просьба гостя на него получает отказ «уже
    /// куплено»; товар держат по штуке — двум гостям хватает двух штук, третьему нет, сделка гостя снимает замок.
    #[test]
    fn first_buyer_wins() {
        let root = crate::game::Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let mut world = world(&game, 1);
        let shop = world.counters.keys().filter(|(_, c)| *c == Counter::GunsAndGadgets).map(|&(b, _)| b).min().expect("магазин");
        let cid = world.counters[&(shop, Counter::GunsAndGadgets)];
        let obj = world.repos[&cid].items[0].obj;
        let key = key_of(&world, obj).expect("ключ");
        let mut host = State { on: true, host: true, me: "HOST".into(), nick: "Хост".into(), ..Default::default() };
        assert!(quick(&key) && available(&game, &world, &host, "GST1", &key));
        // Хост купил первым.
        world.remove(obj);
        assert!(!available(&game, &world, &host, "GST1", &key), "предмета больше нет");
        let mut guest = State { on: true, me: "GST1".into(), ..Default::default() };
        assert!(guest.lock(Some(key.clone())).is_ok());
        host.refuse("GST1", key.clone(), 0.0);
        guest.set_locks(host.locks.clone(), host.refused.iter().map(|r| (r.0.clone(), r.1.clone())).collect());
        assert!(guest.sold && guest.asked.is_none() && guest.mine().is_none(), "отказ: уже куплено");
        // Товар: две штуки — двое гостей держат по одной, третьему не хватает, хосту тоже.
        let ware = ware_key(shop, &world.shops.get(&shop).and_then(|s| s.articles.values().find(|a| a.amount > 0)).expect("товар").proto.clone());
        let id = game.prototype_id(&ware.proto).expect("прототип");
        world.shops.get_mut(&shop).unwrap().articles.get_mut(&id).unwrap().amount = 2;
        assert!(quick(&ware));
        for g in ["GST1", "GST2"] {
            assert!(available(&game, &world, &host, g, &ware), "{g}: штука есть");
            assert!(host.set_lock(g, g, Some(ware.clone())));
        }
        assert!(!available(&game, &world, &host, "GST3", &ware), "две штуки держат двое");
        assert_eq!(host.reserved(&ware), 2, "хосту не хватает");
        guest.set_locks(host.locks.clone(), vec![]);
        assert_eq!(guest.mine(), Some(&ware));
        guest.forget_quick();
        assert!(guest.mine().is_none() && guest.asked.is_none(), "гость забыл замок молча");
        host.release_quick("GST1", 0.0);
        assert!(host.stale_request("GST1", &ware, 1.0) && !host.stale_request("GST1", &ware, 2.5), "повтор просьбы после сделки — пропуск (№217)");
        assert_eq!(host.reserved(&ware), 1, "сделка GST1 пришла — её штука свободна");
    }
}
