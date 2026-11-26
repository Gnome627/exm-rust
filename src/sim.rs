//! Шаг мира одним местом. Окно (`App::update`), прогон `--shot` и стенд `EXM_BENCH` ведут мир через `step` и `advance`,
//! а не зовут `Drive::step` каждый по-своему: до шага и после него здесь стоят точки сети — до шага призраки других
//! игроков встают на позы (`Drive::move_ghosts`), после шага уходит своя поза. Без сети порядок вызовов и числа те же,
//! что были до сети.

use crate::drive::{Drive, NetRole};
use crate::game::Game;
use crate::level::Level;
use crate::net;
use crate::physics;
use crate::weapongroups::GROUPS;
use std::time::{Duration, Instant};

/// Ввод игрока одной структурой: что он нажимает на этом шаге. Пишут `App::update` (раскладка клавиш и мыши) и режим
/// `--shot` (аргументы), читает шаг мира; по сети этот же набор будет ходить между машинами.
#[derive(Clone, Copy, Default)]
pub struct PlayerInput {
    /// Педали, руль и ручник (`Vehicle::Update` игрока).
    pub pedals: physics::Input,
    /// Нажаты ли импульсы групп оружия (`IM_CAR_FIRE_0`…`4` или `IM_CAR_FIRE_ALL`).
    pub fire_groups: [bool; GROUPS],
    /// Гашетка нажата.
    pub firing: bool,
}

/// Сетевая сессия игры (`--host`/`--join`) и её часы: живёт весь запуск, карта за картой.
pub struct Net {
    pub session: net::Session,
    /// Кампания хоста; `None` — совместимость с сохранениями без идентификатора.
    pub campaign: Option<u64>,
    started: Instant,
    /// Шагов мира с начала сессии: номер шага в позе (по нему приёмник выстраивает позы во времени).
    steps: u32,
    /// События, принятые, пока боя ещё нет (`--net-wait`): отдаются бою первым кадром.
    queued: Vec<net::Event>,
    /// Прогон `--shot`: когда пошёл шаг 0 (шаги привязаны к настоящему времени, иначе позы не успевают).
    paced: Option<Instant>,
    /// Хост: кто ждёт снимок мира (собирает игра — `take_wanted`), и ушёл ли кто-то (сетевое автосохранение).
    wanted: Vec<net::NetId>,
    left: bool,
    /// Гость: принятый снимок мира; хост сменил мир (`WorldReset`).
    snapshot: Option<Vec<u8>>,
    reset: bool,
    reset_restore: bool,
    /// Все игроки, которых сессия видела (идентификатор, ник, аватар): у хоста, продолжившего игру, — и из `session.xml`.
    pub known: Vec<(String, String, String)>,
    /// Итог сюжета (`worldsync`): у хоста — когда собирали, свёртка и когда слали последний; у гостя — принятый, ещё
    /// не наложенный.
    world_at: f64,
    world_hash: Option<u64>,
    world_sent: f64,
    world: Option<Vec<u8>>,
    /// Общие прилавки (`netshop`): у хоста — сделки гостей, просьбы замков, ушедшие (их замки — прочь), когда слали
    /// таблицу замков; у гостя — присланная таблица и посланная своя просьба.
    trades: Vec<(net::NetId, Vec<u8>)>,
    busy_reqs: Vec<(net::NetId, Option<crate::netshop::Key>)>,
    gone: Vec<net::NetId>,
    busy_sent: f64,
    busy_list: Option<(Vec<(net::NetId, crate::netshop::Key)>, Vec<(net::NetId, crate::netshop::Key)>)>,
    /// Переезд вместе (`drive/netpass.rs`): хост разослал ожидание у выезда (гостям надо сказать об отмене), когда слал
    /// последний раз и до какого времени повторять отмену.
    pass_on: bool,
    pass_sent: f64,
    pass_cancel: f64,
    /// Действия скриптов хоста (`drive/netops.rs`): у гостя — принятые, ещё не сделанные (карта, действия); у хоста —
    /// поломки ломаемых объектов от гостей.
    ops: Vec<(String, Vec<net::Op>)>,
    broke: Vec<(u32, bool)>,
    /// Гость: машина снимка стоит на своём месте из мира хоста (`netsave::personalize`) — к хосту не переставлять.
    pub own_place: bool,
    /// Гость записал свой сейв после гибели (№284): уже как после возрождения — снятый процесс деньги не сохранит.
    pub dead_saved: bool,
    /// Свёртка личного при последнем своём сейве (№287, `Drive::net_personal_digest`): сменилась — сейв раньше пяти минут.
    pub personal_digest: Option<u64>,
    /// `EXM_PROFILE=1` (№288): время частей `frame` — опрос, события бою, поручения, итог сюжета, прилавки и ящики,
    /// переезд; раз в 10 с — среднее на вызов.
    prof: ([f64; 6], u32, f64),
    /// Гость: до какого времени сверять прилавки (в городе и секунду после выезда) и когда сверял (№288).
    shop_until: f64,
    shop_at: f64,
    pub save_requests: Vec<u32>,
    pub save_data: Vec<(net::NetId, u32, Vec<u8>)>,
    pub save_releases: Vec<u32>,
    pub save_pending: Option<SavePending>,
    pub save_hold: Option<u32>,
    pub save_sent: Option<u32>,
    pub save_seq: u32,
    pub load_preparing: bool,
    pub load_ready: bool,
    pub load_failed: bool,
}

pub struct SavePending {
    pub seq: u32,
    pub request: SaveRequest,
    pub waiting: std::collections::HashSet<net::NetId>,
    pub players: crate::netsave::PlayerStates,
    pub last_request: Instant,
    pub started: Instant,
}

pub struct SaveRequest {
    pub dir: std::path::PathBuf,
    pub name: String,
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub camera: (glam::Vec3, f32, f32),
    pub for_load: bool,
}

impl Net {
    pub fn new(session: net::Session) -> Net {
        let campaign = session.is_host().then(|| session.lineage().0);
        Net { session, campaign, started: Instant::now(), steps: 0, queued: Vec::new(), paced: None, wanted: Vec::new(), left: false, snapshot: None, reset: false, reset_restore: false, known: Vec::new(), world_at: 0.0, world_hash: None, world_sent: 0.0, world: None, trades: Vec::new(), busy_reqs: Vec::new(), gone: Vec::new(), busy_sent: 0.0, busy_list: None, pass_on: false, pass_sent: 0.0, pass_cancel: 0.0, ops: Vec::new(), broke: Vec::new(), own_place: false, dead_saved: false, personal_digest: None, prof: ([0.0; 6], 0, 0.0), shop_until: 0.0, shop_at: f64::NEG_INFINITY, save_requests: Vec::new(), save_data: Vec::new(), save_releases: Vec::new(), save_pending: None, save_hold: None, save_sent: None, save_seq: 0, load_preparing: false, load_ready: false, load_failed: false }
    }

    pub fn reset_world(&mut self, map: &str, restore: bool) {
        self.world_hash = None;
        self.world_at = f64::MIN;
        self.session.set_map(map);
        self.session.world_reset(restore);
    }

    pub fn kick_guest(&mut self, id: net::NetId) {
        if let Some(event) = self.session.kick(id) {
            self.left = true;
            self.gone.push(id);
            self.queued.push(event);
        }
    }

    /// Часы сессии, секунды.
    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    /// Принять пакеты и напечатать события в лог; в бой они идут из `frame`.
    fn poll(&mut self, map: &str) {
        let now = self.now();
        for event in self.session.poll() {
            log_event(&event, map, now);
            // Снимок мира — дело игры, а не боя.
            match event {
                net::Event::SnapshotWanted(id) => self.wanted.push(id),
                net::Event::Snapshot(b) => {
                    // Итог сюжета, принятый до снимка, старше его.
                    self.world = None;
                    self.queued.clear();
                    self.broke.clear();
                    self.busy_list = None;
                    self.snapshot = Some(b);
                }
                net::Event::World(b) => self.world = Some(b),
                net::Event::Trade(id, b) => self.trades.push((id, b)),
                net::Event::BusyReq(id, key) => self.busy_reqs.push((id, key)),
                net::Event::BusyList(locks, refused) => self.busy_list = Some((locks, refused)),
                net::Event::WorldReset(_, restore) => {
                    self.snapshot = None;
                    self.world = None;
                    self.ops.clear();
                    self.queued.clear();
                    self.broke.clear();
                    self.busy_list = None;
                    self.save_hold = None;
                    self.save_requests.clear();
                    self.reset = true;
                    self.reset_restore = restore;
                }
                net::Event::Ops(map, ops) => self.ops.push((map, ops)),
                // Снимок несёт всё принятое до него.
                net::Event::OpsBase => self.ops.clear(),
                net::Event::Broke(_, index, removed) => self.broke.push((index, removed)),
                net::Event::SaveRequest(seq) => self.save_requests.push(seq),
                net::Event::SaveData(id, seq, data) => self.save_data.push((id, seq, data)),
                net::Event::SaveRelease(seq) => self.save_releases.push(seq),
                e => {
                    if matches!(e, net::Event::Disconnected(_)) { self.save_hold = None; }
                    self.left |= self.session.is_host() && matches!(e, net::Event::Left(..));
                    if let net::Event::Left(p, _) = &e {
                        self.gone.push(p.id);
                    }
                    self.queued.push(e);
                }
            }
        }
    }

    /// Каждый кадр окна и каждый шаг прогона, и в паузе: принять пакеты (на них держится связь — `Ping`, тайм-ауты) и
    /// отдать события бою.
    pub fn frame(&mut self, drive: &mut Drive, map: &str, game: &Game) {
        let t0 = std::time::Instant::now();
        self.poll(map);
        let t_poll = t0.elapsed().as_secs_f64();
        // Сброшенный мир не должен получать события, пока меню не начнёт загрузку нового снимка.
        if !self.session.is_host() && self.reset {
            return;
        }
        let now = self.now();
        let fresh = drive.net.is_none();
        let role = drive.net.get_or_insert_with(|| NetRole::new(self.session.is_host(), self.session.id()));
        // Объекты мира из снимка хоста — с номерами хоста (`netops`).
        if fresh {
            // Своё место из мира хоста — к хосту не переставляться (`join_near_host`).
            role.near_host = !self.session.is_host() && self.own_place;
            role.op_base =drive.script.as_ref().map_or(0, |s| s.shared.borrow().world.entities.len() as i32);
            // Ящики снимка — хостовые (`netchest::adopt`, №221).
            if !self.session.is_host() {
                if let Some(s) = drive.script.as_ref() {
                    let mut sh = s.shared.borrow_mut();
                    let sh = &mut *sh;
                    crate::netchest::adopt(&sh.world, &mut sh.net_chest);
                }
            }
        }
        role.now = now;
        role.host_id = self.session.players().find(|p| p.slot == 0).map(|p| p.id);
        role.slot = self.session.slot();
        for event in std::mem::take(&mut self.queued) {
            drive.net_event(event, now, map);
        }
        for g in drive.ghosts.iter_mut().filter(|g| g.nick.is_empty() && g.key == 0) {
            if let Some(p) = self.session.players().find(|p| p.id == g.id) {
                g.nick = p.nick.clone();
            }
        }
        // Действия скриптов хоста — когда мир хоста уже загружен (не посреди снимка или смены мира).
        if !(self.session.snapshot_progress().is_some() || self.snapshot.is_some() || self.reset) {
            for (map, ops) in std::mem::take(&mut self.ops) {
                drive.net_apply_ops(&map, ops);
            }
        }
        for (index, removed) in std::mem::take(&mut self.broke) {
            drive.net_break_placement(index, removed);
        }
        let t1 = std::time::Instant::now();
        self.quest_frame(drive, now);
        let t2 = std::time::Instant::now();
        self.world_frame(drive, now, game);
        let t3 = std::time::Instant::now();
        self.shop_frame(drive, now, game);
        let t4 = std::time::Instant::now();
        self.pass_frame(drive, now);
        let t5 = std::time::Instant::now();
        if std::env::var_os("EXM_PROFILE").is_some() {
            let parts = [t_poll, (t1 - t0).as_secs_f64() - t_poll, (t2 - t1).as_secs_f64(), (t3 - t2).as_secs_f64(), (t4 - t3).as_secs_f64(), (t5 - t4).as_secs_f64()];
            for (sum, p) in self.prof.0.iter_mut().zip(parts) {
                *sum += p;
            }
            self.prof.1 += 1;
            if now - self.prof.2 >= 10.0 {
                let n = self.prof.1.max(1) as f64;
                let ms: Vec<String> = self.prof.0.iter().map(|s| format!("{:.3}", s / n * 1000.0)).collect();
                println!("сеть {now:.1} с: кадр сети, мс на вызов (опрос, события бою, поручения, итог сюжета, прилавки и ящики, переезд): {}", ms.join(" / "));
                self.prof = ([0.0; 6], 0, now);
            }
        }
    }

    /// Поручения барменов (№220): хосту — кто из гостей на связи и их машины (он даёт им свои поручения), гостю —
    /// свой NetId и зеркало (`dynquests::NetQuests`); гость повторяет просьбы взять поручение, пока хост не ответит
    /// зеркалом (раз в секунду, сделкой `DynTake`).
    fn quest_frame(&mut self, drive: &Drive, now: f64) {
        let Some(script) = drive.script.as_ref() else { return };
        let host = self.session.is_host();
        let me = self.session.id();
        let guests: Vec<net::NetId> = self.session.players().filter(|p| p.id != me).map(|p| p.id).collect();
        let mut sh = script.shared.borrow_mut();
        let n = &mut sh.world.dynamic.net;
        (n.host, n.mirror, n.me) = (host, !host, me.as_str().to_string());
        if host {
            n.guests = guests.into_iter().map(|g| (g.as_str().to_string(), drive.net_guest_car(g))).collect();
            return;
        }
        let due: Vec<i32> = n.takes.iter_mut().filter(|(_, at)| now - **at >= 1.0).map(|(q, at)| {
            *at = now;
            *q
        }).collect();
        drop(sh);
        for q in due {
            let mut doc = crate::formats::xml::Element::new("DynTake");
            doc.set("Quest", q);
            let data = miniz_oxide::deflate::compress_to_vec(crate::formats::xml::write(&doc).as_bytes(), 6);
            let sent = self.session.send_trade(&data);
            println!("сеть {now:.1} с: прошу поручение {q}{}", if sent { "" } else { " — не послано" });
        }
        // Свои личные отклонения отношений из сейва (#115) — хосту раз за мир: дальше их ведёт он.
        let seed = {
            let mut sh = script.shared.borrow_mut();
            let w = &mut sh.world;
            (!w.net_relations_sent && !w.net_relations.is_empty()).then(|| {
                w.net_relations_sent = true;
                crate::world::net_relations_node(&w.net_relations)
            })
        };
        if let Some(doc) = seed {
            let data = miniz_oxide::deflate::compress_to_vec(crate::formats::xml::write(&doc).as_bytes(), 6);
            let sent = self.session.send_trade(&data);
            println!("сеть {now:.1} с: свои отношения хосту ({}){}", doc.children.len(), if sent { "" } else { " — не послано" });
        }
    }

    /// Переезд вместе (`drive/netpass.rs`): хост ведёт ожидание у выезда и рассылает его при перемене и раз в
    /// `PASS_EVERY`; отменённое — пустым ожиданием ещё `PASS_CANCEL` секунд.
    fn pass_frame(&mut self, drive: &mut Drive, now: f64) {
        if !self.session.is_host() {
            return;
        }
        let me = self.session.id();
        let guests: Vec<net::NetId> = self.session.players().filter(|p| p.id != me).map(|p| p.id).collect();
        let changed = drive.net_pass_host(guests);
        match drive.net_pass().cloned() {
            Some(p) => {
                if changed || now - self.pass_sent >= PASS_EVERY {
                    self.session.send_pass(&p);
                    self.pass_sent = now;
                }
                self.pass_on = true;
            }
            None if self.pass_on => {
                self.pass_on = false;
                self.pass_cancel = now + PASS_CANCEL;
                self.pass_sent = f64::MIN;
            }
            None => {}
        }
        if drive.net_pass().is_none() && now < self.pass_cancel && now - self.pass_sent >= PASS_EVERY {
            self.session.send_pass(&net::PassWait::default());
            self.pass_sent = now;
        }
    }

    /// Хост уезжает с карты (экран стемнел, дальше загрузка): гостям — `go` (и после сюжетного переезда без ожидания),
    /// они темнеют и ждут его новый мир (`WorldReset` после загрузки — `announce_world`).
    pub fn leave_map(&mut self, drive: &Drive) {
        if let Some(p) = drive.net_pass_leaving() {
            println!("сеть: хост уезжает на {}", p.map);
            for _ in 0..3 {
                self.session.send_pass(&p);
            }
        }
        (self.pass_on, self.pass_cancel) = (false, 0.0);
    }

    /// Общие прилавки (`netshop`): хост применяет сделки гостей и ведёт замки (таблица — всем при перемене и раз в
    /// секунду); гость шлёт свои сделки и просьбы замков, принимает таблицу.
    fn shop_frame(&mut self, drive: &Drive, now: f64, game: &Game) {
        let Some(script) = drive.script.as_ref() else { return };
        let host = self.session.is_host();
        let nicks: Vec<(net::NetId, String)> = self.session.players().map(|p| (p.id, p.nick.clone())).collect();
        let nick_of = |id: net::NetId| nicks.iter().find(|n| n.0 == id).map_or(id.as_str().to_string(), |n| n.1.clone());
        let mut sh = script.shared.borrow_mut();
        let sh = &mut *sh;
        let st = &mut sh.net_shop;
        st.on = true;
        st.host = host;
        st.me = self.session.id().as_str().to_string();
        st.nick = self.session.nick().to_string();
        if host {
            for (id, data) in std::mem::take(&mut self.trades) {
                match miniz_oxide::inflate::decompress_to_vec_with_limit(&data, 1 << 20).ok().and_then(|raw| String::from_utf8(raw).ok()).and_then(|t| crate::formats::xml::parse(&t).ok()) {
                    // Ящики (`netchest`): взятого уже нет — отказ в таблице замков.
                    Some(doc) if doc.name == "ChestTrade" => {
                        let (log, refused) = crate::netchest::apply_trade(&mut sh.world, &mut sh.net_chest, id.as_str(), &doc);
                        println!("сеть {now:.1} с: ящики {id}: {log}");
                        for k in refused {
                            sh.net_shop.refuse(id.as_str(), k, now);
                        }
                        continue;
                    }
                    // Поручение бармена (№220): гость берёт своё — решает хост, ответ — зеркалом в итоге сюжета.
                    // Личные отношения гостя из его сейва (#115): первые за мир хоста — его, дальше ведёт хост.
                    Some(doc) if doc.name == "NetRelations" => {
                        let Some(base) = sh.world.player_belong() else { continue };
                        let values = crate::world::parse_net_relations(&doc);
                        let n = values.len();
                        let ok = sh.world.relations.borrow_mut().seed(id.as_str(), base, values);
                        println!("сеть {now:.1} с: личные отношения {id}: {n}{}", if ok { "" } else { " — уже есть, не беру" });
                        continue;
                    }
                    Some(doc) if doc.name == "DynTake" => {
                        let q = doc.attr("Quest").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(-1);
                        let ok = crate::dynquests::take_foreign(sh, id.as_str(), q);
                        println!("сеть {now:.1} с: {id} берёт поручение {q}{}", if ok { "" } else { " — уже нет или взято" });
                        continue;
                    }
                    Some(doc) => println!("сеть {now:.1} с: сделка {id}: {}", crate::netshop::apply_trade(game, &mut sh.world, &doc)),
                    None => println!("сеть {now:.1} с: сделка {id} не разобрана"),
                }
                // Покупка по замку дошла — замок больше не нужен.
                sh.net_shop.release_quick(id.as_str(), now);
            }
            for (id, key) in std::mem::take(&mut self.busy_reqs) {
                // Запоздалый повтор просьбы, чья покупка уже пришла сделкой, — не замок заново (№217).
                if key.as_ref().is_some_and(|k| sh.net_shop.stale_request(id.as_str(), k, now)) {
                    continue;
                }
                // «Кто первый, тот и купил»: предмета прилавка орудий или товара у хоста уже нет — отказ.
                if let Some(k) = key.as_ref().filter(|k| crate::netshop::quick(k) && !crate::netshop::available(game, &sh.world, &sh.net_shop, id.as_str(), k)) {
                    println!("сеть {now:.1} с: {id} просит {}:{}:{},{} {} — уже куплено", k.building, k.counter, k.x, k.y, k.proto);
                    sh.net_shop.refuse(id.as_str(), k.clone(), now);
                    continue;
                }
                let st = &mut sh.net_shop;
                let ok = st.set_lock(id.as_str(), &nick_of(id), key.clone());
                println!("сеть {now:.1} с: {id} {} {}", if key.is_some() { "просит" } else { "отпускает" }, if ok { "— да" } else { "— занято" });
                // Отказ — тоже повод разослать таблицу: гость увидит, кто держит.
                st.dirty = true;
            }
            let st = &mut sh.net_shop;
            st.refused.retain(|r| r.2 > now);
            for id in std::mem::take(&mut self.gone) {
                st.set_lock(id.as_str(), "", None);
            }
            if st.dirty || now - self.busy_sent >= 1.0 {
                if st.dirty {
                    println!("сеть {now:.1} с: замки {:?}", st.locks.iter().map(|l| format!("{} {}:{}:{},{} {}", l.nick, l.key.building, l.key.counter, l.key.x, l.key.y, l.key.proto)).collect::<Vec<_>>());
                }
                st.dirty = false;
                self.busy_sent = now;
                let locks = st.locks.iter().filter_map(|l| Some((net::NetId::parse(&l.id)?, l.key.clone()))).collect();
                let refused = st.refused.iter().filter_map(|r| Some((net::NetId::parse(&r.0)?, r.1.clone()))).collect();
                self.session.send_busy_list(locks, refused);
            }
            return;
        }
        self.gone.clear();
        if let Some((locks, refused)) = self.busy_list.take() {
            if std::env::var("EXM_DEBUG_NET").is_ok() || locks.len() != st.locks.len() {
                println!("сеть {now:.1} с: замки хоста {:?}", locks.iter().map(|(id, k)| format!("{id} {}:{}:{},{} {}", k.building, k.counter, k.x, k.y, k.proto)).collect::<Vec<_>>());
            }
            let refused: Vec<(String, crate::netshop::Key)> = refused.into_iter().map(|(id, k)| (id.as_str().to_string(), k)).collect();
            // Ящики: взятое нами хост уже отдал другому — предмет пропадает.
            for (_, k) in refused.iter().filter(|(id, k)| *id == st.me && k.counter == crate::netchest::CHESTS) {
                if crate::netchest::refused(&mut sh.world, &mut sh.net_chest, k.x) {
                    println!("сеть {now:.1} с: ящик {}: {} уже забрал другой игрок", k.building, k.proto);
                    sh.messages.push(crate::script::Message { important: false, by_id: false, text: crate::strings::tr("net.chest_taken").into(), params: Vec::new() });
                }
            }
            let st = &mut sh.net_shop;
            st.set_locks(locks.into_iter().map(|(id, key)| crate::netshop::Lock { id: id.as_str().to_string(), nick: nick_of(id), key }).collect(), refused);
        }
        let st = &mut sh.net_shop;
        if st.dirty {
            st.dirty = false;
            self.session.send_busy(st.asked.clone());
        }
        // Сверка прилавков (`view_of` всех зданий карты) — около 1 мс: только в городе (сделки — там) и секунду после
        // выезда, не чаще `SHOP_DIFF_EVERY` (№288: раньше — каждый кадр окна).
        if drive.in_town.is_some() {
            self.shop_until = now + 1.0;
        }
        let shop_due = now < self.shop_until && now - self.shop_at >= SHOP_DIFF_EVERY;
        if shop_due {
            self.shop_at = now;
        }
        if let Some(doc) = shop_due.then(|| crate::netshop::diff(game, &sh.world, &mut sh.net_shop, now)).flatten() {
            let data = miniz_oxide::deflate::compress_to_vec(crate::formats::xml::write(&doc).as_bytes(), 6);
            let sent = self.session.send_trade(&data);
            println!("сеть {now:.1} с: своя сделка ({} байт){}", data.len(), if sent { "" } else { " — не послана" });
        }
        if let Some(doc) = crate::netchest::diff(&sh.world, &mut sh.net_chest, now) {
            let data = miniz_oxide::deflate::compress_to_vec(crate::formats::xml::write(&doc).as_bytes(), 6);
            let sent = self.session.send_trade(&data);
            println!("сеть {now:.1} с: свои ящики ({} байт){}", data.len(), if sent { "" } else { " — не послано" });
        }
    }

    /// Итог сюжета (`worldsync`): хост раз в `EVERY` собирает его и шлёт, если сменился (или раз в `RESYNC` — поправить
    /// игровое время); гость накладывает принятый на свой мир.
    fn world_frame(&mut self, drive: &Drive, now: f64, game: &Game) {
        let Some(script) = drive.script.as_ref() else { return };
        if !self.session.is_host() {
            if let Some(b) = self.world.take() {
                match crate::worldsync::unpack(&b) {
                    Some(doc) => println!("сеть {now:.1} с: итог сюжета хоста ({} байт): {}", b.len(), crate::worldsync::apply(game, script, &doc, now)),
                    None => println!("сеть {now:.1} с: итог сюжета хоста не разобран ({} байт)", b.len()),
                }
            }
            return;
        }
        if !self.session.connected() || now - self.world_at < crate::worldsync::EVERY {
            return;
        }
        self.world_at = now;
        let mut doc = crate::worldsync::collect(game, script);
        if let Some(w) = drive.weather.as_ref() {
            doc.set("Weather", w.current);
        }
        // Часы переставлены (`SetGameTime` сюжета меняет `ms0`) — это перемена: гостям сразу, а не через `RESYNC`, иначе
        // время суток у них сменится позже, чем у хоста.
        let time = { let t = &script.shared.borrow().world.time; (t.ms, t.ms0) };
        doc.set("Seconds0", time.1);
        let h = crate::worldsync::hash(&doc);
        if self.world_hash == Some(h) && now - self.world_sent < crate::worldsync::RESYNC {
            return;
        }
        let data = crate::worldsync::pack(&doc, time);
        if self.world_hash != Some(h) {
            println!("сеть {now:.1} с: итог сюжета сменился, {} байт", data.len());
            // `EXM_DEBUG_WORLDSYNC=папка`: каждый сменившийся итог — файлом (что именно меняется).
            if let Ok(dir) = std::env::var("EXM_DEBUG_WORLDSYNC") {
                let _ = std::fs::write(std::path::Path::new(&dir).join(format!("worldsync_{:06.1}.xml", now)), crate::formats::xml::write(&doc));
            }
        }
        self.world_hash = Some(h);
        self.world_sent = now;
        self.session.send_world(&data);
    }

    /// `--net-wait`: до начала прогона ждать подключения (хост — первого игрока, клиент — `Welcome` или отказа).
    pub fn wait(&mut self, map: &str, seconds: f32) {
        if seconds <= 0.0 {
            return;
        }
        let started = Instant::now();
        while started.elapsed().as_secs_f32() < seconds && !self.session.connected() && !matches!(self.session.state(), net::State::Rejected | net::State::Closed) {
            self.poll(map);
            std::thread::sleep(Duration::from_millis(5));
        }
        self.poll(map);
        println!("сеть: ожидание {:.1} с, подключено: {}", started.elapsed().as_secs_f32(), if self.session.connected() { "да" } else { "нет" });
    }

    /// Список игроков для меню паузы (`MULTYPLAYER-TODO.md`, «Меню паузы»): ник, идентификатор, на связи ли, аватар — все,
    /// кого сессия видела, сначала хост.
    pub fn roster(&mut self) -> Vec<(String, String, bool, String)> {
        let mut now: Vec<&net::PlayerInfo> = self.session.players().collect();
        now.sort_by_key(|p| p.slot);
        for p in &now {
            let id = p.id.as_str().to_string();
            match self.known.iter_mut().find(|k| k.0 == id) {
                Some(k) => (k.1, k.2) = (p.nick.clone(), p.avatar.clone()),
                None => self.known.push((id, p.nick.clone(), p.avatar.clone())),
            }
        }
        let host = now.iter().find(|p| p.slot == 0).map(|p| p.id.as_str().to_string());
        let mut list: Vec<(String, String, bool, String)> = self.known.iter().map(|(id, nick, avatar)| (nick.clone(), id.clone(), now.iter().any(|p| p.id.as_str() == id), avatar.clone())).collect();
        list.sort_by_key(|p| Some(&p.1) != host.as_ref());
        list
    }

    /// Хост: игроки, ждущие снимок мира (`Session::offer_snapshot`).
    pub fn take_wanted(&mut self) -> Vec<net::NetId> {
        std::mem::take(&mut self.wanted)
    }

    /// Гость: хост сменил мир с прошлого вызова — взять снимок заново (`Join::reload`).
    pub fn take_reset(&mut self) -> bool {
        std::mem::take(&mut self.reset)
    }

    /// Хост: кто-то ушёл с прошлого вызова (сетевое автосохранение).
    pub fn take_left(&mut self) -> bool {
        std::mem::take(&mut self.left)
    }

    /// Текст отказа хоста, если он уже пришёл (окно меню показывает его игроку).
    pub fn rejected(&self) -> Option<String> {
        self.queued.iter().find_map(|e| if let net::Event::Rejected(t) = e { Some(t.clone()) } else { None })
    }

    /// Прогон `--shot`: шаг `i` — не раньше `i × STEP` настоящего времени от шага 0.
    pub fn pace(&mut self, i: usize) {
        let start = *self.paced.get_or_insert_with(Instant::now);
        let due = start + Duration::from_secs_f64(i as f64 * physics::STEP as f64);
        let now = Instant::now();
        if due > now {
            std::thread::sleep(due - now);
        }
    }

    /// Итог прогона: игроки сессии и призраки с последней позой.
    pub fn report(&self, drive: &Drive) {
        let players: Vec<String> = self.session.players().map(|p| format!("{} ({}, слот {})", p.nick, p.id, p.slot)).collect();
        println!("сеть: {}, игроки: {}", if self.session.connected() { "на связи" } else { "нет связи" }, players.join(", "));
        println!("сеть: призраков {}", drive.ghosts.iter().filter(|g| g.shown()).count());
        for g in &drive.ghosts {
            if let Some(p) = g.last() {
                println!("  призрак {} ({}): {} в ({:.1} {:.1} {:.1}), шаг {}, здоровье {:.0}{}", g.nick, g.id, p.proto, p.pos[0], p.pos[1], p.pos[2], p.step, p.health, if p.alive { "" } else { ", остов" });
            }
        }
    }
}

/// Гость подключается из окна «Новая игра», не останавливая окно: ждёт `Welcome`, просит снимок мира хоста и принимает его
/// (`tick` — каждый кадр меню). Готово — `JoinStep::Done` со снимком (сжатый сейв хоста, `netsave::unpack`).
pub struct Join {
    pub net: Net,
    /// Возрождение: прошлая машина из своего сейва без орудий, гаджетов и груза, 100 монет, место у хоста
    /// (`netsave::personalize_mode` с `respawn`).
    pub fresh: bool,
    pub restore: bool,
    pub initial: bool,
    /// С какого времени ждём: ответа хоста (`Welcome`) или, после просьбы снимка, — очередного куска.
    since: Instant,
    asked: bool,
    got: usize,
}

pub enum JoinStep {
    Wait(String),
    Done(Vec<u8>),
    Failed(String),
}

/// Гость: как часто сверять свои прилавки с видом хоста (№288).
const SHOP_DIFF_EVERY: f64 = 0.1;

/// Сколько ждать ответа хоста и сколько — очередного куска снимка.
const JOIN_WAIT: Duration = Duration::from_secs(5);
/// Ожидание у выезда: повтор, пока идёт, и сколько повторять отмену, с.
const PASS_EVERY: f64 = 0.5;
const PASS_CANCEL: f64 = 2.0;
const SNAP_STALL: Duration = Duration::from_secs(15);

impl Join {
    pub fn new(net: Net) -> Join {
        Join { net, fresh: false, restore: true, initial: true, since: Instant::now(), asked: false, got: 0 }
    }

    /// Хост сменил мир (загрузил сейв, начал сначала после гибели): сессия есть, мир хоста — заново, своё — из своего
    /// сетевого сохранения (его пишут перед этим).
    pub fn reload(net: Net) -> Join {
        let restore = net.reset_restore;
        Join { restore, initial: false, ..Join::new(net) }
    }

    /// Возрождение гостя (`MULTYPLAYER-TODO.md`, «Респавн»): сессия уже есть, мир хоста — заново, как при первом входе.
    pub fn respawn(net: Net) -> Join {
        Join { fresh: true, restore: false, initial: false, ..Join::new(net) }
    }

    pub fn tick(&mut self) -> JoinStep {
        self.net.poll("");
        // Хост мог снова загрузить игру, пока принимался предыдущий снимок.
        if self.net.take_reset() {
            self.restore = self.net.reset_restore;
            self.initial = false;
            self.asked = false;
            self.got = 0;
            self.since = Instant::now();
        }
        if let Some(b) = self.net.snapshot.take() {
            return JoinStep::Done(b);
        }
        let waited = self.since.elapsed();
        match self.net.session.state() {
            net::State::Rejected => JoinStep::Failed(crate::strings::trf("net.rejected", &[("text", &self.net.rejected().unwrap_or_default())])),
            net::State::Closed => JoinStep::Failed(crate::strings::tr("net.closed").into()),
            net::State::Connecting if waited > JOIN_WAIT => JoinStep::Failed(crate::strings::tr("net.no_answer").into()),
            net::State::Connecting => JoinStep::Wait(crate::strings::tr("net.connecting").into()),
            net::State::Connected => {
                if !self.asked {
                    self.asked = true;
                    self.since = Instant::now();
                    self.net.session.request_snapshot();
                }
                match self.net.session.snapshot_progress() {
                    Some((got, total)) => {
                        if got != self.got {
                            (self.got, self.since) = (got, Instant::now());
                        }
                        if self.since.elapsed() > SNAP_STALL {
                            return JoinStep::Failed(crate::strings::tr("net.world_stalled").into());
                        }
                        JoinStep::Wait(crate::strings::trf("net.world_loading", &[("p", &(got * 100 / total.max(1)))]))
                    }
                    None if waited > SNAP_STALL => JoinStep::Failed(crate::strings::tr("net.world_missing").into()),
                    None => JoinStep::Wait(crate::strings::tr("net.world_saving").into()),
                }
            }
        }
    }
}

/// Событие сети — в лог.
fn log_event(event: &net::Event, map: &str, now: f64) {
    let who = |p: &net::PlayerInfo| format!("{} ({}, слот {})", p.nick, p.id, p.slot);
    match event {
        net::Event::Connected { slot, map: theirs, players } => {
            println!("сеть {now:.1} с: хост принял, слот {slot}, карта хоста {theirs}, игроков {}", players.len());
            if !map.is_empty() && theirs != map {
                println!("сеть {now:.1} с: карта хоста {theirs}, а у нас {map} — машины других игроков показываться не будут");
            }
        }
        net::Event::Joined(p) => println!("сеть {now:.1} с: присоединился {}", who(p)),
        net::Event::Left(p, why) => println!("сеть {now:.1} с: {} отключился ({why:?})", who(p)),
        net::Event::Rejected(text) => println!("сеть {now:.1} с: хост отказал: {text}"),
        net::Event::Disconnected(why) => println!("сеть {now:.1} с: связь потеряна: {why:?}"),
        // `EXM_DEBUG_NET=1`: каждая принятая поза.
        net::Event::Pose(p) if std::env::var("EXM_DEBUG_NET").is_ok() => println!("сеть {now:.2} с: поза {}:{} шаг {} {} ({:.1} {:.1} {:.1}), здоровье {:.0}, броня {:.0}+{:.0}", p.id, p.key, p.step, p.proto, p.pos[0], p.pos[1], p.pos[2], p.health, p.armor[0], p.armor[1]),
        net::Event::Pose(_) => {}
        net::Event::Wear(w) if std::env::var("EXM_DEBUG_NET").is_ok() => println!("сеть {now:.1} с: износ {}:{} — {:?}", w.id, w.key, w.parts.iter().map(|p| (p.slot.as_str(), p.durability, p.variants.iter().filter(|&&v| v > 0).count(), p.jaded.len(), p.dents.len())).collect::<Vec<_>>()),
        net::Event::Wear(_) => {}
        net::Event::Outfit(o) => println!("сеть {now:.1} с: снаряжение {}:{} — {}, частей {}", o.id, o.key, o.proto, o.parts.len()),
        net::Event::Damage(d) if std::env::var("EXM_DEBUG_NET").is_ok() => println!("сеть {now:.2} с: урон от {}:{} по {} часть {} — {:.1}", d.from, d.by, d.key, d.part, d.raw),
        net::Event::Damage(_) => {}
        net::Event::SnapshotWanted(id) => println!("сеть {now:.1} с: {id} просит снимок мира"),
        net::Event::Snapshot(b) => println!("сеть {now:.1} с: снимок мира принят, {} байт", b.len()),
        net::Event::WorldReset(m, _) => println!("сеть {now:.1} с: хост сменил мир, карта {m}"),
        net::Event::Cine(c) if std::env::var("EXM_DEBUG_NET").is_ok() => println!("сеть {now:.2} с: катсцена хоста {}, камера {}", c.active, c.zoom > 0.0),
        net::Event::Cine(_) => {}
        net::Event::World(b) if std::env::var("EXM_DEBUG_NET").is_ok() => println!("сеть {now:.2} с: итог сюжета принят, {} байт", b.len()),
        net::Event::World(_) => {}
        net::Event::Trade(id, b) => println!("сеть {now:.1} с: сделка {id}, {} байт", b.len()),
        net::Event::BusyReq(..) | net::Event::BusyList(..) => {}
        net::Event::Ops(m, ops) if std::env::var("EXM_DEBUG_NET").is_ok() => println!("сеть {now:.2} с: действий хоста {} ({m})", ops.len()),
        net::Event::Ops(..) | net::Event::OpsBase => {}
        net::Event::Broke(id, i, r) => println!("сеть {now:.1} с: {id} {} ломаемый {i}", if *r { "убрал" } else { "сорвал" }),
        net::Event::PassWait(p) if p.map.is_empty() => println!("сеть {now:.1} с: хост отменил переезд"),
        net::Event::PassWait(p) if std::env::var("EXM_DEBUG_NET").is_ok() || p.go => println!("сеть {now:.2} с: хост у выезда на {}, в сборе {}, едем {}", p.map, p.ready.len(), p.go),
        net::Event::PassWait(_) => {}
        net::Event::Place(p) => println!("сеть {now:.1} с: расстановка хоста №{}, мест {}", p.seq, p.spots.len()),
        net::Event::Ask { seq, text, .. } => println!("сеть {now:.1} с: вопрос хоста №{seq}: {text}"),
        net::Event::Answer(id, seq, r) => println!("сеть {now:.1} с: {id} ответил на №{seq}: {r}"),
        net::Event::Took(id, v) => println!("сеть {now:.1} с: {id} пересел в машину {v}"),
        net::Event::PassCancel(id) => println!("сеть {now:.1} с: {id} отменил свой переезд"),
        net::Event::SaveRequest(seq) => println!("сеть {now:.1} с: запрос сохранения {seq}"),
        net::Event::SaveData(id, seq, data) => println!("сеть {now:.1} с: данные игрока {id} для сохранения {seq}, {} байт", data.len()),
        net::Event::SaveRelease(seq) => println!("сеть {now:.1} с: сохранение {seq} завершено"),
        net::Event::Turrets(list) => {
            if std::env::var("EXM_DEBUG_NET").is_ok() {
                println!("сеть {now:.1} с: турели хоста {:?}", list.iter().map(|t| (t.target, t.firing, t.health as i32)).collect::<Vec<_>>());
            }
        }
    }
}

/// Перед шагом мира: ввод уже лежит в `Drive::input`; призраки встают на позы к концу шага.
fn before_step(drive: &mut Drive, net: Option<&mut Net>, game: &Game, level: &Level) {
    if let Some(net) = net {
        drive.move_ghosts(net.now(), game, level);
    }
}

/// После шага мира: позы (своя — 30 в секунду, у хоста машины ИИ рядом с другими игроками), снаряжение, катсцена
/// хоста, урон по чужим машинам (`Drive::net_out`).
fn after_step(drive: &mut Drive, net: Option<&mut Net>, level: &Level) {
    let Some(net) = net else { return };
    net.steps = net.steps.wrapping_add(1);
    let out = drive.net_out(net.steps, &level.name);
    let debug = std::env::var("EXM_DEBUG_NET").is_ok();
    for o in &out.outfits {
        net.session.send_outfit(o);
    }
    for w in &out.wears {
        net.session.send_wear(w);
    }
    for pose in &out.poses {
        if debug && pose.key == 0 && net.steps % 60 == 0 {
            println!("сеть {:.2} с: своя поза шаг {} ({:.1} {:.1} {:.1}), ИИ {}, связь {:?}", net.now(), pose.step, pose.pos[0], pose.pos[1], pose.pos[2], out.poses.len() - 1, net.session.state());
        }
        net.session.send_pose(pose);
    }
    if let Some(c) = &out.cine {
        net.session.send_cine(c);
    }
    let (ops, broke) = drive.net_take_ops();
    if !ops.is_empty() {
        net.session.send_ops(&level.name, ops);
    }
    for (index, removed) in broke {
        net.session.send_broke(index, removed);
    }
    // Окно триггера от лица гостя (`drive/netask.rs`): хост — вопрос, гость — ответы и отмена своего переезда.
    if net.session.is_host() {
        let me = net.session.id();
        let guests: Vec<net::NetId> = net.session.players().filter(|p| p.id != me).map(|p| p.id).collect();
        if let Some(a) = drive.net_ask_due(&guests) {
            net.session.send_ask(a.to, a.seq, &a.text, a.buttons);
        }
    } else {
        let (answers, cancel) = drive.net_take_answers();
        for (seq, r) in answers {
            net.session.send_answer(seq, r);
        }
        drive.net_collect_took();
        for v in drive.net.as_mut().map(|n| std::mem::take(&mut n.took_out)).unwrap_or_default() {
            println!("сеть: пересел в машину мира {v} — хосту");
            net.session.send_took(v);
        }
        if cancel {
            net.session.send_pass_cancel();
        }
    }
    if !out.place.is_empty() {
        net.session.send_place(out.place, false);
    }
    if !out.forced.is_empty() {
        net.session.send_place(out.forced, true);
    }
    net.session.send_turrets(out.turrets);
    for d in &out.damages {
        if debug {
            println!("сеть {:.2} с: свой урон по {}:{} часть {} — {:.1}", net.now(), d.to, d.key, d.part, d.raw);
        }
        net.session.send_damage(d);
    }
}

/// Один шаг мира (`physics::STEP`) с педалями `pedals`.
pub fn step(drive: &mut Drive, mut net: Option<&mut Net>, pedals: physics::Input, game: &Game, level: &Level) {
    drive.input.pedals = pedals;
    before_step(drive, net.as_deref_mut(), game, level);
    drive.step(game, level);
    after_step(drive, net, level);
}

/// Шаги мира, пока накопленного времени `pending` хватает на шаг; остаток остаётся в `pending`. Сколько шагов
/// сделано — рендеру (`Renderer::stepped`, №146: в кадре с шагом он откладывает дальние каскады теней).
pub fn advance(drive: &mut Drive, mut net: Option<&mut Net>, pending: &mut f32, pedals: physics::Input, game: &Game, level: &Level) -> u32 {
    let mut steps = 0;
    while *pending >= physics::STEP {
        step(drive, net.as_deref_mut(), pedals, game, level);
        *pending -= physics::STEP;
        steps += 1;
    }
    steps
}
