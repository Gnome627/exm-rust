use super::*;

fn workshop() -> (Game, crate::script::Script, Ui, Inventory, i32, i32) {
    let game = Game::open(Game::locate(None).expect("папка игры")).expect("игра");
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
    inv.vehicle = Some(v);
    inv.open = true;
    inv.attach_panel(&mut ui);
    inv.set_view(&mut ui, Some(&script), Some("Characteristic"));
    settle(&mut inv, &mut ui);
    (game, script, ui, inv, ws, v)
}

fn settle(inv: &mut Inventory, ui: &mut Ui) {
    for _ in 0..180 {
        let removed = ui.animate(1000.0 / 60.0);
        inv.on_removed(ui, &removed);
    }
}

/// #97: смена вкладки отменяет примерку до открытия магазина, без выезда из города.
#[test]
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
        let money = w.money_of(w.host());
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
        assert_eq!(w.money_of(w.host()), money);
        let counter = w.counter(ws, crate::world::Counter::CabinsAndBaskets).unwrap();
        assert_eq!(w.repos[&counter].items.iter().find(|it| it.obj == cabin).map(|it| it.origin), Some(origin));
    }
    settle(&mut inv, &mut ui);
    assert!(!inv.garage.as_ref().unwrap().trade_shown(&ui));
}

/// #98: ни завершённая анимация ухода, ни быстрый возврат не воскрешают старую примерку.
#[test]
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
                    let money = w.money_of(w.host());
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
                assert_eq!(w.money_of(w.host()), money);
            }
        }
    }
}
