//! Общие ящики кооператива (M4; решение пользователя 26.10.2026: ящик на всех один, копаются в нём все, как в
//! магазине, — предмет достаётся тому, кто взял его первым).
//!
//! Ящики ведёт хост: выпадают они у него (противники — его), его же скрипты ставят ящики сцены. Ящики текущей карты с
//! содержимым едут в итоге сюжета (`worldsync`, узел `Chests`), гость держит их зеркало (`apply`): ящик и предмет хоста —
//! свой объект (`State::chests`, `State::items`; после снимка и на свежей карте номера совпадают — объекты берутся как
//! есть). Пока у гостя открыта «земля», зеркало ждёт: она собрана из ящиков в миг открытия, как в оригинале.
//!
//! Своё гость делает у себя сразу, без ожидания ответа, а хосту шлёт сделку `ChestTrade` (`diff` → `send_trade`):
//! - взял предмет (тот ушёл из ящика и с «земли») — `Take`: хост отдаёт его, если тот ещё в ящике, иначе отказывает в
//!   таблице замков (`netshop::State::refuse`, ключ `key` с прилавком `CHESTS`) — у гостя предмет пропадает с сообщением
//!   (`refused`). Хост берёт сам сразу: кто первым дошёл до хоста, тот и взял;
//! - положил предмет в ящик или новый ящик (закрыл «землю», ящик у машины, своя гибель) — `Put` с меткой своего объекта:
//!   хост заводит предмет у себя и шлёт его с меткой `From`, по ней гость узнаёт свой объект и не заводит копию.

use crate::formats::xml::Element;
use crate::netshop::Key;
use crate::world::{Counter, Kind, World, GROUND, GROUND_CHEST};
use glam::Vec3;
use std::collections::{HashMap, HashSet};

/// «Прилавок» ящиков в ключе отказа (`key`): здание — ящик хоста, клетка — его предмет.
pub const CHESTS: u8 = u8::MAX - 1;

/// Гость: сколько ждать отказа хоста на взятый предмет (дальше он свой: отказ хост повторяет в таблице замков столько же,
/// `netshop::REFUSED`) и сколько держать свой вклад, которого хост ещё не прислал с меткой (дальше вклад считается
/// потерянным и уходит — вид хоста главнее).
const TAKE_WAIT: f64 = 3.0;
const PUT_WAIT: f64 = 10.0;

/// Свой ящик расходится с хостовым дальше стольких метров — ставится на место хоста.
const MOVE_FAR: f32 = 3.0;

/// Сеть в ящиках — у игры (`Shared::net_chest`).
#[derive(Default, Debug)]
pub struct State {
    /// Гость: ящики хоста — свои объекты; предметы хоста — свой объект и ящик хоста, где он лежит.
    chests: HashMap<i32, i32>,
    items: HashMap<i32, (i32, i32)>,
    /// Гость: взятые предметы, отказа на которые ещё нет: свой номер — номер хоста и когда взят.
    taking: HashMap<i32, (i32, f64)>,
    /// Гость: свои ящики и предметы, посланные хосту вкладом, — когда.
    put: HashMap<i32, f64>,
    /// Гость: вид хоста уже был. До него свои ящики — копии из снимка или своей загрузки карты, а не вклады.
    synced: bool,
    /// Гость: свой ящик — на место хоста (номер, точка); забирает `Drive::net_chest_moves`.
    pub moves: Vec<(i32, Vec3)>,
    /// Хост: объекты, заведённые по вкладам гостей, — метка вклада «идентификатор:свой номер».
    from: HashMap<i32, String>,
}

/// Ключ отказа: ящик хоста, его предмет, прототип.
pub fn key(chest: i32, item: i32, proto: &str) -> Key {
    Key { building: chest, counter: CHESTS, x: item, y: 0, proto: proto.to_string() }
}

/// Ящики на земле (не в машине и не в чужом складе), живые.
fn ground_chests(world: &World) -> Vec<i32> {
    world.entities.iter().filter(|e| e.kind == Kind::Chest && e.alive && e.holder.is_none()).map(|e| e.id).collect()
}

fn alive_chest(world: &World, id: i32) -> bool {
    world.get(id).is_some_and(|e| e.alive && e.kind == Kind::Chest && e.holder.is_none())
}

/// Лежит ли предмет в ящике или на открытой «земле».
fn in_box(world: &World, obj: i32) -> bool {
    world.get(obj).filter(|e| e.alive).and_then(|e| e.holder).is_some_and(|h| h == GROUND || world.get(h).is_some_and(|c| c.kind == Kind::Chest))
}

/// Предметы ящика: его склад и то, что из него лежит на открытой «земле» (клетка там не его — без клетки).
fn contents(world: &World, chest: i32) -> Vec<(i32, (i32, i32))> {
    let mut out: Vec<(i32, (i32, i32))> = world.repos.get(&chest).map_or(Vec::new(), |r| r.items.iter().map(|it| (it.obj, it.origin)).collect());
    if let Some(g) = world.repos.get(&GROUND) {
        out.extend(g.items.iter().filter(|it| world.ground_origin.get(&it.obj) == Some(&chest)).map(|it| (it.obj, (-1, -1))));
    }
    out
}

fn pos_attr(p: Vec3) -> String {
    // До метра: ящик на земле чуть дрожит, а свёртка итога не должна меняться без перемен.
    format!("{:.0} {:.0} {:.0}", p.x, p.y, p.z)
}

fn pos_of(n: &Element) -> Option<Vec3> {
    let v: Vec<f32> = n.attr("Pos")?.split_whitespace().filter_map(|s| s.parse().ok()).collect();
    (v.len() == 3 && v.iter().all(|x| x.is_finite())).then(|| Vec3::new(v[0], v[1], v[2]))
}

fn int(n: &Element, a: &str) -> Option<i32> {
    n.attr(a).and_then(|v| v.trim().parse().ok())
}

/// Предмет из узла (`netshop::item_node`): объект со свойствами — на клетку ящика, занята — на первую свободную.
/// `false` — не влез (объект убран).
fn load_item(world: &mut World, chest: i32, n: &Element) -> Option<i32> {
    let proto = n.attr("Prototype")?;
    let obj = world.create(proto);
    if obj < 0 {
        return None;
    }
    world.load_props(n, obj);
    let at = (int(n, "PosX").unwrap_or(-1), int(n, "PosY").unwrap_or(-1));
    let item = world.repo_item(obj)?;
    let placed = (at.0 >= 0 && at.1 >= 0 && world.repos.get_mut(&chest).is_some_and(|r| r.put_at(crate::repository::Item { origin: at, ..item }))) || world.repos.get_mut(&chest).is_some_and(|r| r.put(item, 0));
    if !placed {
        world.remove(obj);
        return None;
    }
    world.claim(chest, obj);
    Some(obj)
}

/// Новый ящик в мире на точке (`Drive::spawn_scripted` поставит его телом). `free` — как ящик «земли» у машины
/// (`World::to_ground`): движок найдёт ему свободное место рядом, а не под машиной (issue #34: ящик гостя вставал в
/// его машину); зеркало ящика хоста у гостя — точно в точке хоста.
fn new_chest(world: &mut World, proto: &str, pos: Vec3, free: bool) -> Option<i32> {
    let c = world.create(proto);
    if !alive_chest(world, c) {
        if c >= 0 {
            world.remove(c);
        }
        return None;
    }
    if let Some(e) = world.get_mut(c) {
        e.pos = pos;
    }
    if free {
        world.place_free.insert(c);
    }
    world.created.push(c);
    Some(c)
}

/// Хост: ящики карты с содержимым — узел `Chests` итога сюжета.
pub fn chests_node(world: &World, state: &State) -> Element {
    let mut n = Element::new("Chests");
    for c in ground_chests(world) {
        let e = &world.entities[c as usize];
        let cn = n.add(Element::new("Chest"));
        cn.set("Id", c).set("Prototype", &e.prototype).set("Pos", pos_attr(e.pos));
        if let Some(f) = state.from.get(&c) {
            cn.set("From", f);
        }
        for (obj, origin) in contents(world, c) {
            let Some(mut it) = crate::netshop::item_node(world, obj, Counter::GunsAndGadgets, origin) else { continue };
            it.set("Id", obj);
            if let Some(f) = state.from.get(&obj) {
                it.set("From", f);
            }
            cn.children.push(it);
        }
    }
    n
}

/// Свой объект по метке вклада `From` («идентификатор:свой номер»), если метка — наша.
fn own_tag(n: &Element, me: &str) -> Option<i32> {
    let (id, tag) = n.attr("From")?.split_once(':')?;
    (id == me).then(|| tag.trim().parse().ok()).flatten()
}

/// Гость: мир хоста только что принят снимком (или той же свежей картой при `--join`) — его ящики и предметы с теми же
/// номерами и есть хостовые. Сразу, а не по первому итогу сюжета (№221): снимок засчитан хосту подтверждением последней
/// ревизии, и итог мог прийти через полминуты (`worldsync::RESYNC`). Всё это время `diff` молчал — опустошённый гостем
/// ящик хост не трогал, а первый итог (`first`) заводил его заново со всем лутом.
pub fn adopt(world: &World, state: &mut State) {
    *state = State::default();
    for c in ground_chests(world) {
        state.chests.insert(c, c);
        for (obj, _) in contents(world, c) {
            state.items.insert(obj, (obj, c));
        }
    }
    state.synced = true;
}

/// Гость: ящики хоста — поверх своих. Сколько ящиков и предметов заведено или убрано.
pub fn apply(world: &mut World, state: &mut State, node: &Element, me: &str, now: f64) -> usize {
    if world.repos.contains_key(&GROUND) {
        return 0;
    }
    let first = !state.synced;
    let mut changed = 0;
    let mut kept_chests = HashSet::new();
    let mut seen_chests = HashSet::new();
    let mut seen_items = HashSet::new();
    let mut kept_items = HashSet::new();
    let taking: HashSet<i32> = state.taking.values().map(|t| t.0).collect();
    for cn in node.children_named("Chest") {
        let (Some(hc), Some(proto), Some(pos)) = (int(cn, "Id"), cn.attr("Prototype"), pos_of(cn)) else { continue };
        let mapped: HashSet<i32> = state.chests.values().copied().collect();
        let lc = state
            .chests
            .get(&hc)
            .copied()
            .filter(|&c| alive_chest(world, c))
            .or_else(|| own_tag(cn, me).filter(|&c| alive_chest(world, c)))
            .or_else(|| (first && alive_chest(world, hc) && !mapped.contains(&hc) && world.get(hc).is_some_and(|e| e.prototype.eq_ignore_ascii_case(proto))).then_some(hc));
        let lc = match lc {
            Some(c) => {
                if world.get(c).is_some_and(|e| e.pos.distance(pos) > MOVE_FAR) {
                    state.moves.push((c, pos));
                }
                c
            }
            None => {
                // Всё в нём взято нами, хост ещё не ответил — ящик опустошён, а не новый (№221).
                if cn.children_named("Item").all(|i| int(i, "Id").is_some_and(|h| taking.contains(&h))) && cn.children_named("Item").next().is_some() {
                    continue;
                }
                let Some(c) = new_chest(world, proto, pos, false) else { continue };
                changed += 1;
                c
            }
        };
        state.put.remove(&lc);
        state.chests.retain(|&h, &mut c| c != lc || h == hc);
        state.chests.insert(hc, lc);
        seen_chests.insert(hc);
        kept_chests.insert(lc);
        for inn in cn.children_named("Item") {
            let (Some(hi), Some(proto)) = (int(inn, "Id"), inn.attr("Prototype")) else { continue };
            // Взятый нами, хост ещё не ответил — не заводить копию.
            if taking.contains(&hi) {
                continue;
            }
            // Свой вклад, забранный обратно до ответа хоста (№218): копию не заводить — связать с хостовым, и `diff`
            // пошлёт его взятие. Иначе предмет оставался у гостя и вставал в ящик второй раз — дюп по кругу.
            if let Some(o) = own_tag(inn, me).filter(|&o| world.get(o).is_some_and(|e| e.alive) && !in_box(world, o)) {
                state.put.remove(&o);
                state.items.retain(|&h, m| m.0 != o || h == hi);
                state.items.insert(hi, (o, hc));
                seen_items.insert(hi);
                continue;
            }
            let li = state
                .items
                .get(&hi)
                .map(|m| m.0)
                .filter(|&o| in_box(world, o))
                .or_else(|| own_tag(inn, me).filter(|&o| in_box(world, o)))
                .or_else(|| (first && world.get(hi).is_some_and(|e| e.alive && e.holder == Some(lc) && e.prototype.eq_ignore_ascii_case(proto))).then_some(hi));
            let li = match li {
                Some(o) => {
                    if world.get(o).and_then(|e| e.holder) != Some(lc) {
                        if let Some(h) = world.get(o).and_then(|e| e.holder) {
                            world.repo_take(h, o);
                        }
                        if !world.repo_add_object(lc, o) {
                            world.remove(o);
                            continue;
                        }
                    }
                    o
                }
                None => {
                    let Some(o) = load_item(world, lc, inn) else { continue };
                    changed += 1;
                    o
                }
            };
            state.put.remove(&li);
            state.items.retain(|&h, m| m.0 != li || h == hi);
            state.items.insert(hi, (li, hc));
            seen_items.insert(hi);
            kept_items.insert(li);
        }
    }
    // Взятое другими и убранное хостом — прочь.
    for (hi, (li, _)) in state.items.clone() {
        if !seen_items.contains(&hi) {
            state.items.remove(&hi);
            if in_box(world, li) && !kept_items.contains(&li) {
                world.remove(li);
                changed += 1;
            }
        }
    }
    for (hc, lc) in state.chests.clone() {
        if !seen_chests.contains(&hc) {
            state.chests.remove(&hc);
        }
        let _ = lc;
    }
    let fresh = |state: &State, id: i32| state.put.get(&id).is_some_and(|&t| now - t < PUT_WAIT);
    for c in ground_chests(world) {
        // Свой ящик: не хостовый — копия до первого вида или вклад, который хост так и не прислал. Свежий, ещё не
        // посланный вклад (после первого вида) пошлёт `diff`.
        if !kept_chests.contains(&c) && (first || state.put.contains_key(&c) && !fresh(state, c)) {
            world.remove(c);
            state.put.remove(&c);
            changed += 1;
            continue;
        }
        for (obj, _) in contents(world, c) {
            let mine = !state.items.values().any(|m| m.0 == obj);
            if mine && !kept_items.contains(&obj) && (first || state.put.contains_key(&obj) && !fresh(state, obj)) {
                world.remove(obj);
                state.put.remove(&obj);
                changed += 1;
            }
        }
        // Опустевший — прочь, как у хоста (`close_ground`).
        if !kept_chests.contains(&c) && world.repos.get(&c).is_some_and(|r| r.items.is_empty()) {
            world.remove(c);
        }
    }
    state.synced = true;
    changed
}

/// Гость: свои перемены в ящиках с прошлого вызова — сделка `ChestTrade` хосту (`None` — перемен нет).
pub fn diff(world: &World, state: &mut State, now: f64) -> Option<Element> {
    if !state.synced {
        return None;
    }
    state.taking.retain(|_, t| now - t.1 < TAKE_WAIT);
    let mut doc = Element::new("ChestTrade");
    let mut items: Vec<(i32, (i32, i32))> = state.items.iter().map(|(&h, &m)| (h, m)).collect();
    items.sort_unstable();
    for (hi, (li, hc)) in items {
        if in_box(world, li) {
            continue;
        }
        let proto = world.get(li).map_or(String::new(), |e| e.prototype.clone());
        doc.add(Element::new("Take")).set("Chest", hc).set("Item", hi).set("Prototype", &proto);
        state.items.remove(&hi);
        state.taking.insert(li, (hi, now));
    }
    // Вклады — когда ясно, в какой ящик лёг предмет: в складе ящика или на «земле» с ящиком (`ground_origin`; выложенное
    // из кузова получает ящик сразу — `World::ground_bind_dropped`, №286). До №286 — только при закрытой «земле».
    {
        let mapped_items: HashSet<i32> = state.items.values().map(|m| m.0).collect();
        for c in ground_chests(world) {
            let hc = state.chests.iter().find(|(_, &l)| l == c).map(|(&h, _)| h);
            let new: Vec<(i32, (i32, i32))> = contents(world, c).into_iter().filter(|(o, _)| !mapped_items.contains(o) && !state.put.contains_key(o) && !state.taking.contains_key(o)).collect();
            if new.is_empty() {
                continue;
            }
            let e = &world.entities[c as usize];
            let p = doc.add(Element::new("Put"));
            p.set("Chest", hc.unwrap_or(-1)).set("Tag", c).set("Prototype", &e.prototype).set("Pos", pos_attr(e.pos));
            for (obj, origin) in new {
                let Some(mut it) = crate::netshop::item_node(world, obj, Counter::GunsAndGadgets, origin) else { continue };
                it.set("Tag", obj);
                p.children.push(it);
                state.put.insert(obj, now);
            }
            if hc.is_none() {
                state.put.entry(c).or_insert(now);
            }
        }
    }
    (!doc.children.is_empty()).then_some(doc)
}

/// Хост: сделка гостя `id` в ящиках. Строка для лога и отказы (взятого уже нет).
pub fn apply_trade(world: &mut World, state: &mut State, id: &str, doc: &Element) -> (String, Vec<Key>) {
    let mut log = Vec::new();
    let mut refused = Vec::new();
    for t in doc.children_named("Take") {
        let (Some(hc), Some(hi)) = (int(t, "Chest"), int(t, "Item")) else { continue };
        let here = world.get(hi).filter(|e| e.alive).and_then(|e| e.holder).is_some_and(|h| h == hc || h == GROUND && world.ground_origin.get(&hi) == Some(&hc));
        if !here {
            log.push(format!("взять {hi} — уже нет"));
            refused.push(key(hc, hi, t.attr("Prototype").unwrap_or("")));
            continue;
        }
        world.ground_origin.remove(&hi);
        world.remove(hi);
        log.push(format!("взят {hi}"));
        // Опустевший ящик уходит (`close_ground`), если хост сам в нём не копается.
        if !world.ground_chests.contains(&hc) && world.repos.get(&hc).is_some_and(|r| r.items.is_empty()) {
            world.remove(hc);
        }
    }
    for p in doc.children_named("Put") {
        let (Some(tag), Some(pos)) = (int(p, "Tag"), pos_of(p)) else { continue };
        let tag = format!("{id}:{tag}");
        let proto = p.attr("Prototype").unwrap_or(GROUND_CHEST).to_string();
        let mut chest = int(p, "Chest")
            .filter(|&c| alive_chest(world, c))
            .or_else(|| state.from.iter().find(|(&c, f)| **f == tag && alive_chest(world, c)).map(|(&c, _)| c));
        for it in p.children_named("Item") {
            let Some(c) = chest.or_else(|| new_chest(world, &proto, pos, true).inspect(|&c| {
                state.from.insert(c, tag.clone());
            })) else {
                break;
            };
            chest = Some(c);
            let obj = load_item(world, c, it).or_else(|| {
                // Не влез — в новый ящик рядом.
                let more = new_chest(world, &proto, pos, true)?;
                load_item(world, more, it)
            });
            match obj {
                Some(o) => {
                    if let Some(t) = int(it, "Tag") {
                        state.from.insert(o, format!("{id}:{t}"));
                    }
                    log.push(format!("положен {} в {c}", it.attr("Prototype").unwrap_or("?")));
                }
                None => log.push(format!("{} не положен", it.attr("Prototype").unwrap_or("?"))),
            }
        }
    }
    state.from.retain(|&o, _| world.get(o).is_some_and(|e| e.alive));
    (log.join(", "), refused)
}

/// Гость: хост отказал во взятом предмете `item` (его номер) — свой объект пропадает. `true` — пропал.
pub fn refused(world: &mut World, state: &mut State, item: i32) -> bool {
    let Some(li) = state.taking.iter().find(|(_, t)| t.0 == item).map(|(&l, _)| l) else { return false };
    state.taking.remove(&li);
    if !world.get(li).is_some_and(|e| e.alive) {
        return false;
    }
    crate::garage::take_from_slot(world, li);
    world.remove(li);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Game;

    fn world(game: &Game) -> World {
        World::load(game, &game.root.join("data/maps/r1m1"), "r1m1", 4096.0)
    }

    /// Ящики с меткой вклада гостя `GGGG` или без — сколько их с одним предметом.
    fn singles(w: &World) -> usize {
        ground_chests(w).iter().filter(|&&c| w.repos[&c].items.len() == 1).count()
    }

    /// Ящик хоста с двумя предметами: гость получает зеркало, берёт один — хост отдаёт; второй взял хост — гостю
    /// отказ, и его предмет пропадает; гость кладёт свой — хост заводит его с меткой, и гость не заводит копию.
    #[test]
    fn shared_chest_first_taker_wins() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let (mut h, mut g) = (world(&game), world(&game));
        let (mut hs, mut gs) = (State::default(), State::default());
        // Хост: ящик с двумя орудиями.
        let chest = new_chest(&mut h, GROUND_CHEST, Vec3::new(100.0, 10.0, 100.0), false).unwrap();
        let guns: Vec<i32> = (0..2).map(|_| h.create("hornet01")).collect();
        for &o in &guns {
            assert!(h.repo_add_object(chest, o));
        }
        let node = chests_node(&h, &hs);
        assert!(apply(&mut g, &mut gs, &node, "GGGG", 0.0) > 0);
        let mirror = gs.chests[&chest];
        assert_eq!(g.repos[&mirror].items.len(), 2);
        // Гость берёт первое в кузов (здесь — просто со склада ящика), хост сам берёт второе.
        let (l0, l1) = (gs.items[&guns[0]].0, gs.items[&guns[1]].0);
        g.repo_take(mirror, l0);
        g.repo_take(mirror, l1);
        h.remove(guns[1]);
        let trade = diff(&g, &mut gs, 0.5).expect("взятое — хосту");
        let (_, refusals) = apply_trade(&mut h, &mut hs, "GGGG", &trade);
        assert_eq!(refusals.len(), 1, "второе уже взял хост");
        assert!(!h.get(guns[0]).is_some_and(|e| e.alive), "первое отдано гостю");
        assert!(refused(&mut g, &mut gs, refusals[0].x));
        assert!(!g.get(l1).is_some_and(|e| e.alive));
        assert!(g.get(l0).is_some_and(|e| e.alive));
        // Ящик хоста опустел — ушёл; у гостя зеркало уходит со следующим видом.
        assert!(!alive_chest(&h, chest));
        apply(&mut g, &mut gs, &chests_node(&h, &hs), "GGGG", 1.0);
        assert!(!alive_chest(&g, mirror));
        // Гость выложил своё в новый ящик — хост заводит его, а гость узнаёт свой по метке.
        let own = new_chest(&mut g, GROUND_CHEST, Vec3::new(50.0, 10.0, 50.0), false).unwrap();
        assert!(g.repo_add_object(own, l0));
        // Взятое ждёт отказа хоста `TAKE_WAIT` — потом оно своё и уходит вкладом.
        assert!(diff(&g, &mut gs, 2.0).is_none());
        let trade = diff(&g, &mut gs, 4.0).expect("вклад — хосту");
        apply_trade(&mut h, &mut hs, "GGGG", &trade);
        let before = singles(&g);
        assert_eq!(hs.from.len(), 2, "ящик и предмет — с меткой вклада");
        apply(&mut g, &mut gs, &chests_node(&h, &hs), "GGGG", 4.5);
        assert!(alive_chest(&g, own), "свой ящик узнан, копии нет");
        assert_eq!(singles(&g), before);
        assert_eq!(ground_chests(&g).len(), ground_chests(&h).len());
        assert!(diff(&g, &mut gs, 5.0).is_none(), "перемен больше нет");
    }

    /// №218: гость положил предмет в ящик и забрал его обратно раньше ответа хоста — копия в ящике не заводится,
    /// хосту уходит взятие; сколько раз ни повторяй, предмет один.
    #[test]
    fn put_and_take_back_before_reply_no_dupe() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let (mut h, mut g) = (world(&game), world(&game));
        let (mut hs, mut gs) = (State::default(), State::default());
        apply(&mut g, &mut gs, &chests_node(&h, &hs), "GGGG", 0.0);
        let count = |w: &World| w.entities.iter().filter(|e| e.alive && e.prototype == "hornet01" && e.holder.is_some()).count();
        let car = g.player_vehicle().expect("машина игрока");
        let gun = g.create("hornet01");
        assert!(g.repo_add_object(car, gun));
        let (h0, g0) = (count(&h), count(&g));
        let mut t = 1.0;
        for round in 0..3 {
            // Положил в новый ящик — вклад ушёл хосту.
            let own = new_chest(&mut g, GROUND_CHEST, Vec3::new(50.0, 10.0, 50.0), false).unwrap();
            g.repo_take(car, gun);
            assert!(g.repo_add_object(own, gun));
            let put = diff(&g, &mut gs, t).expect("вклад");
            // Забрал обратно, пока хост не ответил; ящик опустел и ушёл.
            g.repo_take(own, gun);
            assert!(g.repo_add_object(car, gun));
            g.remove(own);
            assert!(diff(&g, &mut gs, t + 0.1).is_none(), "{round}: взятого вклада хост ещё не знает");
            apply_trade(&mut h, &mut hs, "GGGG", &put);
            assert_eq!(count(&h), h0 + 1, "{round}: у хоста вклад");
            apply(&mut g, &mut gs, &chests_node(&h, &hs), "GGGG", t + 0.5);
            assert_eq!(count(&g), g0, "{round}: у гостя копии нет");
            let take = diff(&g, &mut gs, t + 0.6).expect("взятие — хосту");
            let (_, refusals) = apply_trade(&mut h, &mut hs, "GGGG", &take);
            assert!(refusals.is_empty());
            assert_eq!(count(&h), h0, "{round}: хост отдал вклад");
            apply(&mut g, &mut gs, &chests_node(&h, &hs), "GGGG", t + 1.0);
            assert_eq!(count(&g), g0, "{round}: предмет у гостя один");
            assert!(g.get(gun).is_some_and(|e| e.alive && e.holder == Some(car)));
            assert_eq!(ground_chests(&g).len(), ground_chests(&h).len(), "{round}: ящики сходятся");
            t += 5.0;
        }
    }

    /// №221: гость вошёл снимком и сразу выложил вещь — вклад уходит хосту, первый итог хоста не убирает ящик гостя
    /// как «копию из загрузки» (раньше ящик пропадал вместе с вещами).
    #[test]
    fn drop_right_after_snapshot_reaches_host() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let (mut h, mut g) = (world(&game), world(&game));
        let (mut hs, mut gs) = (State::default(), State::default());
        adopt(&g, &mut gs);
        let car = g.player_vehicle().expect("машина игрока");
        let gun = g.create("hornet01");
        assert!(g.repo_add_object(car, gun));
        g.repo_take(car, gun);
        g.to_ground(car, vec![gun]);
        let own = g.get(gun).and_then(|e| e.holder).expect("вещь в ящике");
        let put = diff(&g, &mut gs, 0.5).expect("вклад — хосту сразу");
        // Первый итог хоста, собранный до вклада, — ящик гостя остаётся.
        apply(&mut g, &mut gs, &chests_node(&h, &hs), "GGGG", 0.6);
        assert!(alive_chest(&g, own), "ящик гостя убран первым итогом");
        assert!(g.get(gun).is_some_and(|e| e.alive && e.holder == Some(own)));
        apply_trade(&mut h, &mut hs, "GGGG", &put);
        apply(&mut g, &mut gs, &chests_node(&h, &hs), "GGGG", 1.0);
        assert!(alive_chest(&g, own), "свой ящик узнан по метке");
        assert_eq!(ground_chests(&g).len(), ground_chests(&h).len(), "ящики сходятся");
    }

    /// №286: гость выложил вещь на «землю» и держит окно открытым — ящик заводится сразу, вклад уходит хосту, у хоста
    /// ящик с вещью; закрытие окна потом ничего не дублирует.
    #[test]
    fn drop_on_open_ground_reaches_host_before_close() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let (mut h, mut g) = (world(&game), world(&game));
        let (mut hs, mut gs) = (State::default(), State::default());
        adopt(&g, &mut gs);
        let car = g.player_vehicle().expect("машина игрока");
        let gun = g.create("hornet01");
        assert!(g.repo_add_object(car, gun));
        let chests_before = ground_chests(&h).len();
        g.open_ground(&[]);
        assert!(g.move_item(car, gun, GROUND, (0, 0)), "на «землю»");
        assert!(g.ground_bind_dropped(car), "новый ящик у машины");
        assert!(!g.ground_bind_dropped(car), "второй раз — тот же ящик");
        let put = diff(&g, &mut gs, 0.5).expect("вклад — хосту, не дожидаясь закрытия окна");
        apply_trade(&mut h, &mut hs, "GGGG", &put);
        assert_eq!(ground_chests(&h).len(), chests_before + 1, "у хоста — ящик");
        assert!(h.entities.iter().any(|e| e.alive && e.prototype == "hornet01" && e.holder.is_some_and(|c| ground_chests(&h).contains(&c))));
        g.close_ground(car);
        assert!(g.get(gun).and_then(|e| e.holder).is_some_and(|c| ground_chests(&g).contains(&c)), "после закрытия — в том же ящике");
        assert!(diff(&g, &mut gs, 1.0).is_none(), "закрытие не шлёт нового вклада");
        apply(&mut g, &mut gs, &chests_node(&h, &hs), "GGGG", 1.5);
        assert_eq!(ground_chests(&g).len(), ground_chests(&h).len(), "ящики сходятся");
    }

    /// №221: гость опустошил ящик снимка до первого итога хоста — взятие уходит хосту сразу, а запоздалый итог (ещё с
    /// предметами) и следующий не заводят ящик и лут заново.
    #[test]
    fn chest_emptied_before_first_world_stays_gone() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let (mut h, mut g) = (world(&game), world(&game));
        let (mut hs, mut gs) = (State::default(), State::default());
        // Ящик хоста попал в снимок: у гостя он с теми же номерами.
        let mut chests = Vec::new();
        for w in [&mut h, &mut g] {
            let chest = new_chest(w, GROUND_CHEST, Vec3::new(100.0, 10.0, 100.0), false).unwrap();
            let guns: Vec<i32> = (0..2).map(|_| w.create("hornet01")).collect();
            for &o in &guns {
                assert!(w.repo_add_object(chest, o));
            }
            chests.push((chest, guns));
        }
        assert_eq!(chests[0], chests[1], "снимок хранит номера");
        let (chest, guns) = chests.remove(0);
        let stale = chests_node(&h, &hs);
        adopt(&g, &mut gs);
        // Гость забрал всё, ящик опустел и ушёл (`close_ground`).
        let car = g.player_vehicle().expect("машина игрока");
        for &o in &guns {
            g.repo_take(chest, o);
            assert!(g.repo_add_object(car, o));
        }
        g.remove(chest);
        let left = ground_chests(&g).len();
        let take = diff(&g, &mut gs, 0.5).expect("взятие — хосту сразу");
        assert_eq!(take.children_named("Take").count(), 2);
        // Итог, собранный хостом до взятия, — ящик не встаёт.
        apply(&mut g, &mut gs, &stale, "GGGG", 0.6);
        assert_eq!(ground_chests(&g).len(), left, "опустошённый ящик заведён заново");
        let (_, refusals) = apply_trade(&mut h, &mut hs, "GGGG", &take);
        assert!(refusals.is_empty());
        assert!(!alive_chest(&h, chest), "у хоста ящик опустел");
        apply(&mut g, &mut gs, &chests_node(&h, &hs), "GGGG", 1.0);
        assert_eq!(ground_chests(&g).len(), left);
        assert_eq!(ground_chests(&h).len(), left, "ящики сходятся");
        assert!(guns.iter().all(|&o| g.get(o).is_some_and(|e| e.alive && e.holder == Some(car))), "лут у гостя один раз");
        assert_eq!(g.entities.iter().filter(|e| e.alive && e.prototype == "hornet01" && e.holder.is_some()).count(), 2);
    }
}
