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
    for _ in 0..10 {
        let removed = ui.animate(1000.0);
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
