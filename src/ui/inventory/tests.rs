use super::*;

fn workshop() -> (Game, crate::script::Script, Ui, Inventory, i32, i32) {
    let game = Game::open(crate::test_snapshot()).expect("игра");
    let dir = game.root.join("data/maps/r1m1");
    let mut world = crate::world::World::load(&game, &dir, "r1m1", 4096.0);
    let v = world.player_vehicle().expect("машина игрока");
    let proto = world.get(v).unwrap().prototype.clone();
    let mut parts: Vec<_> = crate::generator::default_parts(&game, &proto).into_iter().collect();
    parts.sort();
    for (slot, proto) in parts {
        let obj = world.create(&proto);
        world.set_part(v, &slot, Some(obj));
    }
    let towns = crate::towns::load(&game, &dir, &mut world, &mut crate::combat::Rand::new(1));
    let town = towns.iter().position(|t| t.name == "TheTown").expect("Южный");
    let ws = towns[town].workshop.unwrap();
    let script = crate::script::Script::new(&game.root, world, &dir).expect("скрипты");
    let mut ui = Ui::new(&game, "r1m1", 1920.0, 1080.0);
    let mut inv = Inventory::new(&game, &mut ui).expect("панель");
    inv.town = Some(town);
    inv.workshop_building = Some(ws);
    inv.shop_building = towns[town].shop;
    inv.bar_building = towns[town].bar;
    inv.vehicle = Some(v);
    inv.open = true;
    inv.attach_panel(&mut ui);
    inv.set_view(&mut ui, Some(&script), Some("Characteristic"));
    settle(&mut inv, &mut ui);
    (game, script, ui, inv, ws, v)
}

#[test]
#[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
fn town_ui_bar_switch_updates_title_in_both_directions() {
    let (_game, script, mut ui, mut inv, ws, _) = workshop();
    let label = inv.town_name.unwrap();
    let bar = inv.bar_building.unwrap();
    inv.other_bar = Some(ws);
    let town = ui.object_names["thetown"].clone();
    // Для второго окна достаточно ещё одного именованного здания.
    for (i, id, title) in [(0, bar, "Бар"), (1, ws, "Клуб")] {
        inv.bars[i].as_mut().unwrap().bar = Some(id);
        let name = script.shared.borrow().world.get(id).unwrap().name.to_ascii_lowercase();
        ui.object_names.insert(name, title.into());
    }
    for (tab, expected) in [("AdditionalBuilding", "Клуб"), ("Bar", "Бар"), ("AdditionalBuilding", "Клуб"), ("Inventory", town.as_str())] {
        inv.set_view(&mut ui, Some(&script), Some(tab));
        settle(&mut inv, &mut ui);
        inv.sync_bar_windows(&mut ui, &script, Some("TheTown"));
        assert_eq!(ui.wnds[label].caption, expected, "{tab}");
    }
}

#[test]
#[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
fn town_tab_images_follow_each_building() {
    let (_game, _script, ui, mut inv, ws, _) = workshop();
    let shop = inv.shop_building.unwrap();
    let town = inv.town;
    for (in_town, store, garage) in [(true, true, true), (true, false, true), (true, true, false), (true, false, false), (false, true, true)] {
        inv.town = if in_town { town } else { None };
        inv.shop_building = store.then_some(shop);
        inv.workshop_building = garage.then_some(ws);
        for (name, present) in [("Inventory", store), ("Characteristic", garage)] {
            let tab = inv.tabs.iter().find(|t| t.tab == name).unwrap();
            let mode = if in_town && present { "InTown" } else { "InField" };
            for (selected, index) in [(Some(name), 0), (None, 1)] {
                inv.cur_tab = selected;
                let icon = ui.icon_at(&format!("TabBtn_{name}_{mode}"), index).unwrap();
                assert_eq!(inv.tab_image(tab), Some(&icon), "{name} {mode} {index}");
            }
        }
    }
}

fn settle(inv: &mut Inventory, ui: &mut Ui) {
    for _ in 0..180 {
        let removed = ui.animate(1000.0 / 60.0);
        inv.on_removed(ui, &removed);
    }
}

/// #97: смена вкладки отменяет примерку до открытия магазина, без выезда из города.
#[test]
#[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
fn shop_restores_items_from_cabin_trade() {
    let (game, script, mut ui, mut inv, ws, v) = workshop();
    let (cabin, old_cabin, gun_slot, gun, gadget_slot, gadget, origin, money) = {
        let mut sh = script.shared.borrow_mut();
        let w = &mut sh.world;
        let (_, gs, _) = crate::gadgets::slots(w, v).into_iter().find(|(r, _, _)| r.eq_ignore_ascii_case("GADGET_WEAPON")).unwrap();
        let gadget = w.create("cooling_system_guns");
        assert!(crate::gadgets::add(w, v, gadget, gs));
        let cabin = crate::garage::compatible_parts(&game, w, ws, v, "CABIN").into_iter().find(|&c| {
            w.gadget_db.cabin_slots(&w.get(c).unwrap().prototype).iter().any(|(r, _, _)| r.eq_ignore_ascii_case("GADGET_WEAPON"))
        }).expect("кабина с гаджетом");
        let counter = w.counter(ws, crate::world::Counter::CabinsAndBaskets).unwrap();
        let origin = w.repos[&counter].items.iter().find(|it| it.obj == cabin).unwrap().origin;
        let t = crate::garage::start_trade(&game, w, ws, cabin, v).unwrap();
        let old = w.part_in(v, "CABIN");
        let (slot, gun) = w.parts_of(v).into_iter().find(|(s, _)| s.starts_with("CABIN_")).unwrap();
        crate::garage::transfer_all(&game, w, &t, true);
        assert_eq!(w.part_in(t.hacked, &slot), Some(gun));
        assert!(crate::gadgets::of(w, t.hacked).values().any(|&g| g == gadget));
        let money = w.money_of(w.player_id());
        inv.trade = Some(t);
        (cabin, old, slot, gun, gs, gadget, origin, money)
    };
    inv.set_view(&mut ui, Some(&script), Some("Characteristic"));
    settle(&mut inv, &mut ui);
    assert!(inv.garage.as_ref().unwrap().trade_shown(&ui));
    inv.set_view(&mut ui, Some(&script), Some("Inventory"));
    assert!(inv.trade.is_none(), "сделка отменена сразу при уходе");
    assert!(inv.bags_shown, "магазин показывает инвентарь после отмены");
    {
        let sh = script.shared.borrow();
        let w = &sh.world;
        assert_eq!(w.part_in(v, "CABIN"), old_cabin);
        assert_eq!(w.part_in(v, &gun_slot), Some(gun));
        assert_eq!(crate::gadgets::in_slot(w, v, gadget_slot), Some(gadget));
        assert_eq!(w.money_of(w.player_id()), money);
        let counter = w.counter(ws, crate::world::Counter::CabinsAndBaskets).unwrap();
        assert_eq!(w.repos[&counter].items.iter().find(|it| it.obj == cabin).map(|it| it.origin), Some(origin));
    }
    settle(&mut inv, &mut ui);
    assert!(!inv.garage.as_ref().unwrap().trade_shown(&ui));
}

/// #99: сделки мастерской (перенос туда и обратно, покупка, отмена) не «запекают» правку гаджета в орудиях.
#[test]
#[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
fn trades_keep_gadget_reload_consistent() {
    use crate::affix::RECHARGING_TIME;
    use crate::garage::TradeKind;
    let check = |w: &crate::world::World, guns: &[i32], what: &str| {
        for &g in guns {
            let Some(e) = w.get(g) else { continue };
            let base = crate::affix::default(w, &e.prototype, RECHARGING_TIME).unwrap().0;
            let k = match (e.slot.as_ref(), e.parent) {
                (Some(_), Some(p)) => crate::gadgets::of(w, p).values().filter(|&&x| w.get(x).is_some_and(|o| o.prototype == "cooling_system_guns")).count(),
                _ => 0,
            } as f32;
            let now = crate::affix::get(w, g, RECHARGING_TIME);
            assert!((now - base * (1.0 - 0.2 * k)).abs() < 1e-3, "{what}: орудие {g} ({:?}, гаджетов {k}) {now}, прототип {base}", e.slot);
        }
    };
    for kind in [TradeKind::Cabin, TradeKind::Basket, TradeKind::Vehicle] {
        for variant in 0..4 {
            let (game, script, _ui, _inv, ws, v) = workshop();
            let mut sh = script.shared.borrow_mut();
            let w = &mut sh.world;
            let (_, gs, _) = crate::gadgets::slots(w, v).into_iter().find(|(r, _, _)| r.eq_ignore_ascii_case("GADGET_WEAPON")).unwrap();
            let gadget = w.create("cooling_system_guns");
            assert!(crate::gadgets::add(w, v, gadget, gs));
            // Орудие вне кабины (как на кузове Урала): при сделке за кабину остаётся на машине игрока.
            let proto = w.parts_of(v).into_iter().find(|(s, _)| s.contains("GUN")).map(|(_, o)| w.get(o).unwrap().prototype.clone()).unwrap();
            let outer = w.create(&proto);
            w.set_part(v, "TEST_OUTER_GUN", Some(outer));
            let guns: Vec<i32> = w.parts_of(v).into_iter().filter(|(s, _)| s.contains("GUN")).map(|(_, o)| o).collect();
            let obj = if kind == TradeKind::Vehicle {
                crate::garage::workshop_vehicles(w, ws)[0]
            } else {
                crate::garage::compatible_parts(&game, w, ws, v, kind.slot())[0]
            };
            w.add_money(w.player_id(), 10_000_000);
            let t = crate::garage::start_trade(&game, w, ws, obj, v).unwrap();
            let what = format!("{kind:?}/{variant}");
            crate::garage::transfer_all(&game, w, &t, true);
            check(w, &guns, &format!("{what} перенос"));
            if variant & 1 == 1 {
                crate::garage::transfer_all(&game, w, &t, false);
                check(w, &guns, &format!("{what} обратно"));
            }
            if variant & 2 == 2 {
                let who = w.player_id();
                assert!(crate::garage::trade_buy(&game, w, &mut crate::combat::Rand::new(1), who, &t).is_ok(), "{what}");
                check(w, &guns, &format!("{what} покупка"));
                // Купленное — снять орудия в кузов.
                let car = w.player_vehicle().unwrap();
                for (s, o) in w.parts_of(car).into_iter().filter(|(s, _)| s.contains("GUN")) {
                    w.set_part(car, &s, None);
                    w.add_thing(car, o);
                }
                check(w, &guns, &format!("{what} снятые после покупки"));
            } else {
                crate::garage::trade_cancel(w, &t);
                check(w, &guns, &format!("{what} отмена"));
            }
        }
    }
}

/// #98: ни завершённая анимация ухода, ни быстрый возврат не воскрешают старую примерку.
#[test]
#[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
fn workshop_reopens_without_previous_trade() {
    use crate::garage::TradeKind;
    let (game, script, mut ui, mut inv, ws, v) = workshop();
    assert!(script.shared.borrow_mut().world.repo_add_items(v, "potato", 1));
    for kind in [TradeKind::Cabin, TradeKind::Basket, TradeKind::Vehicle] {
        for tab in [Some("Inventory"), Some("Bar"), Some("AdditionalBuilding"), Some("Map"), Some("Journal"), Some("Questlog"), None] {
            for fast in [false, true] {
                let (parts, gadgets, cargo, money) = {
                    let mut sh = script.shared.borrow_mut();
                    let w = &mut sh.world;
                    let obj = if kind == TradeKind::Vehicle {
                        crate::garage::workshop_vehicles(w, ws)[0]
                    } else {
                        crate::garage::compatible_parts(&game, w, ws, v, kind.slot())[0]
                    };
                    let parts = w.parts_of(v);
                    let gadgets = crate::gadgets::of(w, v);
                    let cargo = w.repos[&v].items.iter().map(|it| (it.obj, it.origin)).collect::<Vec<_>>();
                    let money = w.money_of(w.player_id());
                    let t = crate::garage::start_trade(&game, w, ws, obj, v).unwrap();
                    crate::garage::transfer_all(&game, w, &t, true);
                    inv.trade = Some(t);
                    (parts, gadgets, cargo, money)
                };
                inv.set_view(&mut ui, Some(&script), Some("Characteristic"));
                settle(&mut inv, &mut ui);
                assert!(inv.garage.as_ref().unwrap().trade_shown(&ui));
                // Повторная раскладка того же экрана не отменяет активную примерку.
                inv.set_view(&mut ui, Some(&script), Some("Characteristic"));
                assert!(inv.trade.is_some());
                inv.set_view(&mut ui, Some(&script), tab);
                assert!(inv.trade.is_none(), "{kind:?} -> {tab:?}, fast={fast}");
                if !fast {
                    settle(&mut inv, &mut ui);
                }
                inv.set_view(&mut ui, Some(&script), Some("Characteristic"));
                settle(&mut inv, &mut ui);
                let g = inv.garage.as_ref().unwrap();
                assert_eq!(ui.wnds[g.wnd].parent, Some(inv.panel));
                assert!(!g.trade_shown(&ui));
                assert!(!inv.bags_shown);
                assert!(inv.suspended_show.is_none(), "{kind:?} -> {tab:?}, fast={fast}");
                for slot in [Slot::TradeLeft, Slot::TradeRight, Slot::TradeCommon] {
                    assert!(!inv.panels.contains_key(&slot));
                }
                let sh = script.shared.borrow();
                let w = &sh.world;
                assert_eq!(w.parts_of(v), parts);
                assert_eq!(crate::gadgets::of(w, v), gadgets);
                assert_eq!(w.repos[&v].items.iter().map(|it| (it.obj, it.origin)).collect::<Vec<_>>(), cargo);
                assert_eq!(w.money_of(w.player_id()), money);
            }
        }
    }
}

/// #99: машина Tex (сейв 014): Урал, кабина uralCab02 с Омегой, кузов uralCargo04 с Омегой, гаджеты
/// add_speed_and_torque, add_damage_explosion2, cooling_system_explosion2; на прилавке — uralCab04.
#[test]
#[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
fn tex_ural_trade_fuzz() {
    use crate::affix::{DAMAGE, RECHARGING_TIME};
    let (game, script, _ui, inv, ws, v) = workshop();
    let shop = inv.shop_building.expect("магазин");
    let mut sh = script.shared.borrow_mut();
    let w = &mut sh.world;
    w.add_money(w.player_id(), 1_000_000_000);
    for (s, _) in w.parts_of(v) {
        w.set_part(v, &s, None);
    }
    w.get_mut(v).unwrap().prototype = "UralForSale".into();
    for (slot, proto) in [("CHASSIS", "uralChassis"), ("CABIN", "uralCab02"), ("BASKET", "uralCargo04"), ("CABIN_BIG_GUN_1", "omega01"), ("BASKET_BIG_GUN_0", "omega01")] {
        let o = w.create(proto);
        w.set_part(v, slot, Some(o));
    }
    let mut guns: Vec<i32> = w.parts_of(v).into_iter().filter(|(s, _)| s.contains("GUN")).map(|(_, o)| o).collect();
    assert_eq!(guns.len(), 2);
    let gadget_protos = ["add_speed_and_torque", "add_damage_explosion2", "cooling_system_explosion2"];
    let mut gadgets = Vec::new();
    for p in gadget_protos {
        let g = w.create(p);
        let s = crate::gadgets::valid_slot(w, v, g, None).expect("гнездо");
        assert!(crate::gadgets::add(w, v, g, s));
        gadgets.push(g);
    }
    let counter = w.counter(ws, crate::world::Counter::CabinsAndBaskets).unwrap();
    let check = |w: &crate::world::World, guns: &[i32], log: &[String]| {
        for &g in guns {
            let Some(e) = w.get(g).filter(|e| e.alive) else { continue };
            let k = |name: &str| match (e.slot.as_ref(), e.parent) {
                (Some(_), Some(p)) => crate::gadgets::of(w, p).values().filter(|&&x| w.get(x).is_some_and(|o| o.alive && o.prototype == name)).count() as f32,
                _ => 0.0,
            };
            let rt = crate::affix::get(w, g, RECHARGING_TIME);
            let dmg = crate::affix::get(w, g, DAMAGE);
            let ok = (rt - 8.0 * (1.0 - 0.4 * k("cooling_system_explosion2"))).abs() < 1e-3 && (dmg - 170.0 * (1.0 + 0.4 * k("add_damage_explosion2"))).abs() < 1e-2;
            assert!(ok, "орудие {g} ({:?} у {:?}) перезарядка {rt}, урон {dmg}\n{}", e.slot, e.parent, log[log.len().saturating_sub(20)..].join("\n"));
        }
    };
    check(w, &guns, &[]);
    let mut rand = crate::combat::Rand::new(199);
    let mut log: Vec<String> = Vec::new();
    let mut trade: Option<crate::garage::Trade> = None;
    for _ in 0..30000 {
        let r = rand.next() as usize;
        let op = [0, 1, 2, 3, 2, 3, 4, 4, 5, 5, 6, 7, 8, 8, 9, 9][r % 16];
        let player = w.player_vehicle().unwrap();
        let mut cars = vec![player];
        if let Some(t) = trade.as_ref() {
            cars.push(t.hacked);
        }
        let car = cars[(r / 9) % cars.len()];
        // Прилавку — новая uralCab04, проданное — заново в кузов.
        if !w.repos[&counter].items.iter().any(|it| w.get(it.obj).is_some_and(|e| e.prototype == "uralCab04")) {
            let c = w.create("uralCab04");
            w.repo_add_object(counter, c);
        }
        for x in guns.iter_mut() {
            if !w.get(*x).is_some_and(|e| e.alive) {
                *x = w.create("omega01");
                w.add_thing(player, *x);
            }
        }
        for (i, x) in gadgets.iter_mut().enumerate() {
            if !w.get(*x).is_some_and(|e| e.alive) {
                *x = w.create(gadget_protos[i]);
                w.add_thing(player, *x);
            }
        }
        let gun = guns[(r / 17) % guns.len()];
        let gadget = gadgets[(r / 19) % gadgets.len()];
        let desc = match op {
            0 if trade.is_none() => {
                let cabins: Vec<i32> = w.repos[&counter].items.iter().map(|it| it.obj).filter(|&o| w.get(o).is_some_and(|e| e.prototype.starts_with("uralCab"))).collect();
                let c = cabins[(r / 23) % cabins.len()];
                trade = crate::garage::start_trade(&game, w, ws, c, player);
                format!("сделка за кабину {c}: {}", trade.is_some())
            }
            1 => match trade.as_ref() {
                Some(t) => {
                    let to = r / 29 % 2 == 0;
                    crate::garage::transfer_all(&game, w, t, to);
                    format!("перенести всё, в мастерскую: {to}")
                }
                None => continue,
            },
            2 | 3 => {
                let s = ["CABIN_BIG_GUN_1", "BASKET_BIG_GUN_0", "CABIN_BIG_GUN_0", "CABIN_SMALL_GUN"][(r / 31) % 4];
                let ok = crate::garage::install(&game, w, car, s, gun, false);
                format!("орудие {gun} в {car}/{s}: {ok:?}")
            }
            4 => {
                let Some((_, a, b)) = crate::gadgets::slots(w, car).into_iter().find(|(res, _, _)| res.eq_ignore_ascii_case(if gadget == gadgets[0] { "GADGET_COMMON" } else { "GADGET_WEAPON" })) else { continue };
                let s = a + ((r / 37) as i32 % (b - a + 1));
                let ok = crate::garage::install(&game, w, car, &crate::gadgets::slot_name(s), gadget, false);
                format!("гаджет {gadget} в {car}/{s}: {ok:?}")
            }
            5 => {
                let obj = if r / 41 % 2 == 0 { gun } else { gadget };
                crate::garage::take_from_slot(w, obj);
                if let Some(h) = w.get(obj).and_then(|e| e.holder) {
                    w.repo_take(h, obj);
                }
                let ok = w.add_thing(player, obj);
                format!("{obj} в кузов игрока: {ok}")
            }
            6 => match trade.take() {
                Some(t) => {
                    crate::garage::trade_cancel(w, &t);
                    "отмена".to_string()
                }
                None => continue,
            },
            7 => match trade.take() {
                Some(t) => {
                    let who = w.player_id();
                    let ok = crate::garage::trade_buy(&game, w, &mut crate::combat::Rand::new(1), who, &t);
                    if ok.is_err() {
                        trade = Some(t);
                    }
                    format!("покупка: {ok:?}")
                }
                None => continue,
            },
            8 => {
                // Продать из гнезда на прилавок мастерской.
                let Some(gc) = w.counter(shop, crate::world::Counter::GunsAndGadgets) else { continue };
                let obj = if r / 43 % 2 == 0 { gun } else { gadget };
                let Some((v2, s)) = (if obj == gun { w.get(obj).and_then(|e| Some((e.parent?, e.slot.clone()?))) } else { w.gadgets.iter().find_map(|(&v2, m)| m.iter().find(|(_, &o)| o == obj).map(|(&s, _)| (v2, crate::gadgets::slot_name(s)))) }) else { continue };
                let who = w.player_id();
                let ok = crate::garage::sell_from_slot(&game, w, who, shop, gc, v2, &s);
                format!("продать {obj} из {v2}/{s}: {ok}")
            }
            9 => {
                // Купить с прилавка прямо в гнездо.
                let Some(gc) = w.counter(shop, crate::world::Counter::GunsAndGadgets) else { continue };
                let items: Vec<i32> = w.repos[&gc].items.iter().map(|it| it.obj).filter(|&o| guns.contains(&o) || gadgets.contains(&o)).collect();
                if items.is_empty() {
                    continue;
                }
                let obj = items[(r / 47) % items.len()];
                let s = if gadgets.contains(&obj) {
                    let Some((_, a, b)) = crate::gadgets::slots(w, car).into_iter().find(|(res, _, _)| res.eq_ignore_ascii_case(if obj == gadgets[0] { "GADGET_COMMON" } else { "GADGET_WEAPON" })) else { continue };
                    crate::gadgets::slot_name(a + ((r / 53) as i32 % (b - a + 1)))
                } else {
                    ["CABIN_BIG_GUN_1", "BASKET_BIG_GUN_0"][(r / 53) % 2].to_string()
                };
                let who = w.player_id();
                let ok = crate::garage::buy_into_slot(&game, w, who, shop, gc, obj, car, &s);
                format!("купить {obj} в {car}/{s}: {ok:?}")
            }
            _ => continue,
        };
        log.push(desc);
        check(w, &guns, &log);
    }
    let mut kinds: std::collections::BTreeMap<String, usize> = Default::default();
    for l in &log {
        let k: String = l.split(|c: char| c.is_ascii_digit()).next().unwrap_or("").to_string() + if l.ends_with("true") || l.ends_with("Ok(())") { " +" } else { "" };
        *kinds.entry(k).or_default() += 1;
    }
    println!("{} операций: {kinds:?}", log.len());
}

/// №332: здание без строки в `object_names.xml` (бар хижины друида r3m2) называется именем поселения.
#[test]
#[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
fn unnamed_building_takes_settlement_name() {
    let game = Game::open(crate::test_snapshot()).expect("игра");
    let ui = Ui::new(&game, "r3m2", 1920.0, 1080.0);
    let town = ui.object_names.get("alonedruid").cloned().expect("имя поселения");
    assert!(!town.is_empty());
    assert!(ui.object_names.get("alonedruid_bar").is_none_or(|s| s.is_empty()), "у бара своей строки нет");
    assert_eq!(Inventory::building_title(&ui, "AloneDruid_Bar", Some("AloneDruid")), Some(town));
    let ws = ui.object_names.get("alonedruid_workshop").cloned();
    assert_eq!(Inventory::building_title(&ui, "AloneDruid_Workshop", Some("AloneDruid")), ws, "своё имя — прежнее");
}
