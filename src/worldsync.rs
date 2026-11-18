//! Живой мир хоста у гостей (`MULTYPLAYER-TODO.md`, «Синхронизация мира»). Снимок при входе даёт гостю мир хоста на тот
//! миг, а дальше сюжет идёт только у хоста (у гостя триггеры карты молчат — `Script::muted`). Поэтому хост раз в секунду
//! собирает итог сюжета — то, что меняют скрипты и от чего зависят реплики, люди в барах, журнал и выезды, — в маленький
//! XML по формату сейва (`collect`); изменился — рассылает (`net::Session::send_world`), гость накладывает его на месте,
//! без загрузки (`apply`):
//! - состояния квестов (`QuestManager`) — без обработчиков (награды и последствия — у хоста), журналу — события смен:
//!   список взятых и метки на карте встают, как у хоста;
//! - ход и переменные триггеров по имени (`Variable`, `__TriggerVars`) — их читают условия реплик и скрипты городов;
//!   личные триггеры и переменные гостя (`netpersonal`, №282) остаются его;
//! - ворота городов, закрытые скриптами (`ClosedGates`, `SetOpenGateToPlayer`);
//! - журнал: изменённые цели квестов, история, книги (`GUI`);
//! - условные выезды городов (`TownDlg`) и отношения группировок (`relationship`);
//! - известные карты, разрушенные города и активность выездов на карте интерфейса (`LevelObjects`), разрушенные города
//!   в реестре (`IsRuined`);
//! - игровое время (сутки и сроки квестов у всех одни) — оно идёт само, поэтому в свёртку перемен входит только
//!   перестановка часов (`Seconds0`, `SetGameTime`), а ход
//!   поправляется заодно с другими переменами или раз в `RESYNC`; время суток по нему у всех сменяется само и плавно
//!   (`Weather::fade_day_time`);
//! - погода карты (номер, как у `SetWeather`): её сменяют скрипты хоста.
//!
//! - прилавки и товары зданий карты (`Counters`, `netshop`): торговля общая;
//! - ящики карты с содержимым (`Chests`, `netchest`): ящик на всех один;
//! - поручения барменов гостей (`DynQuests`, №220): у каждого игрока свои, ведёт их хост, гость берёт из узла только
//!   свои (`Owner`) — деньги, сообщения и журнал по ним у него (`dynquests::apply_mirror`).
//!
//! Личное не идёт: деньги, машина, груз, свои метки, энциклопедия. Туман карты общий
//! по-другому — его открывают позы машин всех игроков у каждого (`Drive::net_fog`).

use crate::formats::xml::{self, Element};
use crate::script::Script;

/// Как часто хост собирает итог сюжета (с) и через сколько секунд шлёт его без перемен (поправка игрового времени).
pub const EVERY: f64 = 1.0;
pub const RESYNC: f64 = 30.0;

/// Итог сюжета хоста.
pub fn collect(game: &crate::game::Game, script: &Script) -> Element {
    let mut doc = Element::new("WorldSync");
    let q = &script.quests;
    let quests: Vec<(String, crate::quests::State)> = q.quests.list.iter().enumerate().map(|(i, x)| (x.name.clone(), q.state(i as i32).unwrap_or_default())).collect();
    doc.children.push(crate::save::quests_node(&quests));
    let states = script.trigger_states();
    let sh = script.shared.borrow();
    let mut triggers: Vec<(&str, i32)> = sh.triggers.iter().map(|t| (t.name.as_str(), t.entity)).collect();
    triggers.sort();
    let tn = doc.add(Element::new("Triggers"));
    for (name, entity) in triggers {
        if let Some(st) = states.get(&entity) {
            let n = tn.add(Element::new("Trigger"));
            n.set("Name", name);
            crate::save::write_trigger(st, n);
        }
    }
    let (mut qi, h, b) = crate::save::journal_nodes(&sh.journal);
    // Описания лежат в `HashMap`: порядок — по имени, иначе свёртка менялась бы без перемен.
    qi.children.sort_by(|a, b| a.attr("questName").cmp(&b.attr("questName")));
    let gui = doc.add(Element::new("GUI"));
    gui.children.extend([qi, crate::save::town_dlg_node(&sh.conditional_closing), h, b]);
    doc.children.push(sh.world.relations.borrow().save_xml());
    // Личные отклонения отношений гостей (#115): каждый берёт своё.
    let nr = doc.add(Element::new("NetRelations"));
    for a in sh.world.relations.borrow().aliases().iter().filter(|a| a.seeded || !a.values.is_empty()) {
        let mut p = crate::world::net_relations_node(&a.values);
        p.name = "Player".into();
        p.set("Id", &a.id);
        nr.children.push(p);
    }
    let li = doc.add(Element::new("LevelInfo"));
    li.set("KnownLevels", sh.levels.known.iter().cloned().collect::<Vec<_>>().join(" "));
    for (level, objects) in &sh.levels.objects {
        for o in objects.values().filter(|o| o.is_town() || o.is_location()) {
            let n = li.add(Element::new("Object"));
            n.set("LevelName", level).set("Name", &o.name);
            if o.is_town() {
                n.set("IsRuined", o.ruined as i32);
            } else {
                n.set("IsActive", o.active as i32);
            }
        }
    }
    let mut ruined: Vec<&str> = sh.world.ruined.iter().filter_map(|&id| sh.world.get(id)).map(|e| e.name.as_str()).filter(|n| !n.is_empty()).collect();
    ruined.sort_unstable();
    doc.add(Element::new("Ruined")).set("Names", ruined.join(" "));
    // Ворота, закрытые скриптами (`SetOpenGateToPlayer`): Пешт открывается по сюжету у всех (№282, issue #114).
    let mut closed: Vec<&str> = sh.world.closed_gates.iter().filter_map(|&id| sh.world.get(id)).map(|e| e.name.as_str()).filter(|n| !n.is_empty()).collect();
    closed.sort_unstable();
    doc.add(Element::new("ClosedGates")).set("Names", closed.join(" "));
    doc.children.push(crate::netshop::counters_node(game, &sh.world, sh.net_shop.trade_obj.as_ref()));
    doc.children.push(crate::netchest::chests_node(&sh.world, &sh.net_chest));
    doc.children.push(sh.world.dynamic.mirror_node());
    doc
}

/// Свёртка итога без игрового времени (FNV-1a текста): одна и та же — перемен нет.
pub fn hash(doc: &Element) -> u64 {
    let text = xml::write(doc);
    text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

/// Итог с игровым временем — в пакет: текст XML, сжатый deflate.
pub fn pack(doc: &Element, time: (i64, i64)) -> Vec<u8> {
    let mut doc = doc.clone();
    doc.set("Seconds", time.0).set("Seconds0", time.1);
    miniz_oxide::deflate::compress_to_vec(xml::write(&doc).as_bytes(), 6)
}

/// Пакет — в итог (`None` — мусор: он пришёл по сети).
pub fn unpack(data: &[u8]) -> Option<Element> {
    let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(data, 16 << 20).ok()?;
    let doc = xml::parse(std::str::from_utf8(&raw).ok()?).ok()?;
    (doc.name == "WorldSync").then_some(doc)
}

/// Гость: итог сюжета хоста — поверх своего мира. Строка для лога: что сменилось.
pub fn apply(game: &crate::game::Game, script: &Script, doc: &Element, now: f64) -> String {
    let mut out = Vec::new();
    if let Some(q) = doc.child("QuestManager") {
        let mut q = q.clone();
        q.name = "quests".into();
        let n = script.quests.replace(&q);
        if n > 0 {
            out.push(format!("квестов {n}"));
        }
    }
    if let Some(tn) = doc.child("Triggers") {
        let saved: std::collections::HashMap<String, crate::save::TriggerState> = tn.children_named("Trigger").map(|t| (t.attr("Name").unwrap_or("").to_string(), crate::save::trigger_state(t))).collect();
        // Личные триггеры и переменные гостя (`netpersonal`, №282) итог хоста не трогает.
        let kept = script.personal_keep();
        script.shared.borrow_mut().world.saved_triggers = saved;
        script.apply_saved_triggers();
        script.personal_restore(kept);
    }
    {
        let mut sh = script.shared.borrow_mut();
        let sh = &mut *sh;
        if let Some(g) = doc.child("GUI") {
            let (h0, b0) = (sh.journal.history.len(), sh.journal.books.len());
            sh.journal.load_save(g);
            let (h1, b1) = (sh.journal.history.len(), sh.journal.books.len());
            if (h0, b0) != (h1, b1) {
                out.push(format!("история {h0}→{h1}, книги {b0}→{b1}"));
            }
            let closing: Vec<(String, String)> = g.child("TownDlg").into_iter().flat_map(|t| t.children_named("ConditionalClosingInfo")).map(|c| (c.attr("TownName").unwrap_or("").to_string(), c.attr("LevelName").unwrap_or("").to_string())).collect();
            if closing != sh.conditional_closing {
                sh.conditional_closing = closing;
                out.push("условные выезды".into());
            }
        }
        if let Some(rel) = doc.child("relationship") {
            sh.world.relations.borrow_mut().load_format1(rel);
            // Свои личные отклонения (#115): ведёт их хост; нет своей строки — хост ещё не принял наши из сейва.
            let me = sh.world.dynamic.net.me.clone();
            if let Some(p) = doc.child("NetRelations").and_then(|n| n.children_named("Player").find(|p| p.attr("Id") == Some(me.as_str()))) {
                let mine = crate::world::parse_net_relations(p);
                if mine != sh.world.net_relations {
                    out.push(format!("личные отношения: {}", mine.len()));
                }
                sh.world.net_relations = mine;
                // Хост их уже ведёт: свои из сейва ему не слать (иначе вернули бы ему его же, но устаревшие).
                sh.world.net_relations_sent = true;
            }
            sh.world.overlay_net_relations();
        }
        if let Some(li) = doc.child("LevelInfo") {
            for l in li.attr("KnownLevels").unwrap_or("").split_whitespace() {
                sh.levels.add_known(l);
            }
            for o in li.children_named("Object") {
                let (level, name) = (o.attr("LevelName").unwrap_or(""), o.attr("Name").unwrap_or(""));
                let flag = |a: &str| o.attr(a).map(|v| v.trim() == "1");
                if let Some(r) = flag("IsRuined").filter(|&r| sh.levels.object(level, name).is_some_and(|x| x.ruined != r)) {
                    sh.levels.on_town_ruined(level, name, r);
                    sh.levels.version += 1;
                }
                if let Some(a) = flag("IsActive").filter(|&a| sh.levels.object(level, name).is_some_and(|x| x.active != a)) {
                    sh.levels.on_location_state_changed(level, name, a);
                    sh.levels.version += 1;
                }
            }
        }
        if let Some(r) = doc.child("Ruined") {
            let ruined: std::collections::HashSet<i32> = r.attr("Names").unwrap_or("").split_whitespace().filter_map(|n| sh.world.find(n)).collect();
            if ruined != sh.world.ruined {
                sh.world.ruined = ruined;
                out.push("разрушенные города".into());
            }
        }
        if let Some(g) = doc.child("ClosedGates") {
            let closed: std::collections::HashSet<i32> = g.attr("Names").unwrap_or("").split_whitespace().filter_map(|n| sh.world.find(n)).collect();
            if closed != sh.world.closed_gates {
                sh.world.closed_gates = closed;
                out.push("ворота городов".into());
            }
        }
        if let Some(c) = doc.child("Counters") {
            let n = crate::netshop::apply(game, &mut sh.world, &mut sh.net_shop, c, now);
            if n > 0 {
                out.push(format!("прилавков {n}"));
            }
        }
        if let Some(c) = doc.child("Chests") {
            let me = sh.net_shop.me.clone();
            let n = crate::netchest::apply(&mut sh.world, &mut sh.net_chest, c, &me, now);
            if n > 0 {
                out.push(format!("ящиков и предметов в них {n}"));
            }
        }
        // Свои поручения барменов (№220): их ведёт хост, у гостя — зеркало.
        if let Some(d) = doc.child("DynQuests").filter(|_| sh.world.dynamic.net.mirror) {
            let log = crate::dynquests::apply_mirror(sh, d);
            if !log.is_empty() {
                out.push(log);
            }
        }
        let num = |a: &str| doc.attr(a).and_then(|v| v.trim().parse::<i64>().ok());
        if let (Some(ms), Some(ms0)) = (num("Seconds"), num("Seconds0")) {
            (sh.world.time.ms, sh.world.time.ms0) = (ms, ms0);
        }
        // Погода хоста (её сменяют скрипты сюжета — `SetWeather`): гостю — та же, сменит `Drive::update_weather`.
        sh.net_weather = num("Weather").map(|i| i as usize);
    }
    script.pump_journal();
    if out.is_empty() {
        "без перемен".into()
    } else {
        out.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Итог сюжета проходит пакет туда и обратно, а время в свёртку не входит.
    #[test]
    fn pack_roundtrip_and_hash_without_time() {
        let mut doc = Element::new("WorldSync");
        doc.add(Element::new("QuestManager")).add(Element::new("quest")).set("Name", "Квест").set("IsTaken", 1);
        let h = hash(&doc);
        let back = unpack(&pack(&doc, (1000, 500))).expect("пакет");
        assert_eq!(back.attr("Seconds"), Some("1000"));
        assert_eq!(back.child("QuestManager").and_then(|q| q.child("quest")).and_then(|q| q.attr("Name")), Some("Квест"));
        let mut again = back.clone();
        again.attrs.retain(|(k, _)| k != "Seconds" && k != "Seconds0");
        assert_eq!(hash(&again), h);
        assert!(unpack(b"garbage").is_none());
    }
}
