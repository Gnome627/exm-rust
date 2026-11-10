//! Действия скриптов хоста у гостей (`MULTYPLAYER-TODO.md`, «Синхронизация мира»). Снимок при входе даёт гостю мир
//! хоста на тот миг, а итог сюжета (`worldsync`) — квесты, триггеры и журнал. Но скрипты хоста ещё и меняют мир: ставят
//! постройки, ворота и людей катсцен (`CreateNewObject`, `CreateNewDummyObject`), двигают и анимируют их, убирают
//! объекты, ломают ломаемые, включают свою музыку и эффекты, пишут сообщения сюжета на панель. У гостя триггеры молчат, и без этого модуля его мир
//! расходился с хостовым: ворота закрыты, в катсцене пусто, снесённое стоит.
//!
//! Хост собирает такие действия (`net::Op`) по ходу шага — там же, где их делает бой: объект скрипта встал в мир
//! (`spawn_scripted`), команда скрипта пустышке (`commands`), эффект скрипта, просьба музыки — и шлёт потоком по
//! порядку с подтверждением (`net::Session::send_ops`). Гость делает то же самое у себя теми же командами боя. Номера
//! объектов — хоста: у объектов из снимка они те же (сейв хранит номера), у поставленных позже гость ведёт свою таблицу
//! (`NetRole::op_ids`).
//!
//! Ломаемые объекты расстановки (заборы, столбы, деревья) ломают все: сломавший гость шлёт хосту `Broke`, хост ломает у
//! себя и, как любое своё, рассылает всем действием `Placement`. Повтор того, что уже сломано, ничего не делает.
//!
//! Машины сюда не идут — они призраки (`ghosts.rs`); ящики — итогом сюжета (`netchest`), здесь только их места.

use super::{BreakEvent, Drive};
use crate::net;
use crate::world::{Command, Entity, Kind};
use glam::{Quat, Vec3};

impl Drive {
    /// Гость: ящики хоста, разошедшиеся со своими, — на место хоста (`netchest::State::moves`). Срок жизни ящиков
    /// у гостя не идёт: ящик убирает хост. `true` — мы гость.
    pub(super) fn net_chest_moves(&mut self) -> bool {
        if !self.net.as_ref().is_some_and(|n| !n.host) {
            return false;
        }
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return true };
        for (id, pos) in std::mem::take(&mut shared.borrow_mut().net_chest.moves) {
            if let Some(c) = self.chests.iter().find(|c| c.entity == id && !c.gone) {
                self.physics.set_body_state(c.body, pos, Quat::IDENTITY, Vec3::ZERO, Vec3::ZERO);
            }
        }
        true
    }

    /// Хост сетевой игры (действия собираются только у него).
    fn ops_host(&self) -> bool {
        self.net.as_ref().is_some_and(|n| n.host)
    }

    /// Хост: объект скрипта встал в мир — гостям.
    pub(super) fn net_op_spawn(&mut self, id: i32) {
        if !self.ops_host() {
            return;
        }
        let Some(script) = self.script.as_ref() else { return };
        let sh = script.shared.borrow();
        let Some(e) = sh.world.get(id).filter(|e| e.alive) else { return };
        let op = net::Op::Spawn(net::Spawn {
            id,
            parent: e.parent.unwrap_or(-1),
            proto: e.prototype.clone(),
            name: e.name.clone(),
            model: e.model.clone().unwrap_or_default(),
            skin: e.skin.clamp(0, 255) as u8,
            scale: e.scale,
            belong: e.belong,
            pos: e.pos.to_array(),
            rot: e.rot.to_array(),
        });
        drop(sh);
        self.net.as_mut().unwrap().ops_out.push(op);
    }

    /// Хост: команда скрипта объекту, который не машина и не ящик, — гостям (место и поворот — как они в реестре после
    /// команды).
    pub(super) fn net_op_command(&mut self, command: &Command) {
        if !self.ops_host() {
            return;
        }
        let Some(script) = self.script.as_ref() else { return };
        let id = command.target();
        let op = {
            let sh = script.shared.borrow();
            let Some(e) = sh.world.get(id) else { return };
            if matches!(e.kind, Kind::Vehicle(_) | Kind::Chest | Kind::Player) {
                return;
            }
            // Пешеход ходит сам (у гостя — тот же путь, `WalkPath`): его шаги и анимации не идут, только снос.
            if sh.world.walkers.contains_key(&id) && !matches!(command, Command::Kill(_)) {
                return;
            }
            match *command {
                Command::SetPosition(..) | Command::SetRotation(..) => net::Op::Move { id, pos: e.pos.to_array(), rot: e.rot.to_array() },
                Command::Kill(_) => net::Op::Kill { id },
                Command::NodeAction(_, action, restart) => net::Op::Anim { id, action: action.min(u16::MAX as usize) as u16, restart },
                Command::NextForAnimation(_, action, next) => net::Op::Next { id, action: action.min(u16::MAX as usize) as u16, next: next.map(|n| n.min(u16::MAX as usize - 1) as u16) },
                Command::Break(_, destroyed) => net::Op::Break { id, destroyed },
                _ => return,
            }
        };
        self.net.as_mut().unwrap().ops_out.push(op);
    }

    /// Хост: эффекты скрипта этого кадра — гостям.
    pub(super) fn net_op_effects(&mut self, effects: &[(String, Vec3, Option<f32>)]) {
        if !self.ops_host() || effects.is_empty() {
            return;
        }
        let ops = effects.iter().map(|(name, at, life)| net::Op::Effect { name: name.clone(), pos: at.to_array(), life: *life });
        self.net.as_mut().unwrap().ops_out.extend(ops);
    }

    /// Ломаемый объект расстановки сменил состояние: хост — гостям действием, гость — хосту (`Broke`). Пришедшее по сети
    /// обратно не идёт.
    pub(super) fn net_op_placement(&mut self, placement: usize, removed: bool) {
        let number = self.net_keys.placement(placement);
        let Some(n) = self.net.as_mut() else { return };
        if n.remote_breaks.remove(&(placement, removed)) {
            return;
        }
        // По сети — номер ключа объекта, а не индекс расстановки (№221).
        let Some(number) = number else { return };
        if n.host {
            n.ops_out.push(net::Op::Placement { index: number, removed });
        } else {
            n.broke_out.push((number, removed));
        }
    }

    /// Что собрано для сети за шаг: действия (хост) и свои поломки (гость). Музыка и пути пешеходов — из очереди
    /// скриптов хоста.
    pub fn net_take_ops(&mut self) -> (Vec<net::Op>, Vec<(u32, bool)>) {
        let scripted = self.script.as_ref().map(|s| std::mem::take(&mut s.shared.borrow_mut().net_ops)).unwrap_or_default();
        let Some(n) = self.net.as_mut() else { return Default::default() };
        n.ops_out.extend(scripted);
        (std::mem::take(&mut n.ops_out), std::mem::take(&mut n.broke_out))
    }

    /// Номер своего объекта для номера хоста: поставленный после снимка — по таблице, из снимка — тот же, если он есть.
    fn op_id(&self, id: i32) -> Option<i32> {
        let n = self.net.as_ref()?;
        match n.op_ids.get(&id) {
            Some(&own) => Some(own),
            None if id >= 0 && id < n.op_base => Some(id),
            None => None,
        }
    }

    /// Гость: действия скриптов хоста на карте `map` — у себя, теми же командами боя.
    pub fn net_apply_ops(&mut self, map: &str, ops: Vec<net::Op>) {
        let Some(script) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        if self.net.is_none() || !script.borrow().world.level_name.eq_ignore_ascii_case(map) {
            return;
        }
        let debug = std::env::var("EXM_DEBUG_NET").is_ok();
        for op in ops {
            if debug {
                println!("сеть: действие хоста {op:?}");
            }
            match op {
                net::Op::Spawn(s) => {
                    let mut sh = script.borrow_mut();
                    // Из снимка: тот же объект уже стоит.
                    let same = sh.world.get(s.id).is_some_and(|e| e.alive && e.prototype == s.proto && e.name == s.name);
                    let own = if s.id < self.net.as_ref().unwrap().op_base && same {
                        s.id
                    } else {
                        let (class, kind) = sh.world.class_of(&s.proto);
                        let parent = (s.parent >= 0).then(|| self.op_id(s.parent)).flatten().filter(|&p| sh.world.get(p).is_some_and(|e| e.alive));
                        let mut e = Entity::new(s.name.clone(), s.proto.clone(), class, kind, s.belong, parent);
                        e.pos = Vec3::from_array(s.pos);
                        e.rot = Quat::from_array(s.rot).normalize();
                        e.model = (!s.model.is_empty()).then(|| s.model.clone());
                        e.scale = s.scale;
                        e.skin = s.skin as i32;
                        let id = sh.world.add(e);
                        sh.world.created.push(id);
                        id
                    };
                    drop(sh);
                    self.net.as_mut().unwrap().op_ids.insert(s.id, own);
                }
                net::Op::Move { id, pos, rot } => {
                    let Some(own) = self.op_id(id) else { continue };
                    let mut sh = script.borrow_mut();
                    let Some(e) = sh.world.get_mut(own).filter(|e| e.alive) else { continue };
                    e.pos = Vec3::from_array(pos);
                    e.rot = Quat::from_array(rot).normalize();
                    sh.world.commands.push(Command::SetPosition(own, Vec3::from_array(pos)));
                }
                net::Op::Kill { id } => {
                    let Some(own) = self.op_id(id) else { continue };
                    let mut sh = script.borrow_mut();
                    if sh.world.get(own).is_some_and(|e| e.alive) {
                        sh.world.remove(own);
                        sh.world.commands.push(Command::Kill(own));
                    }
                }
                net::Op::Anim { id, action, restart } => {
                    if let Some(own) = self.op_id(id) {
                        script.borrow_mut().world.commands.push(Command::NodeAction(own, action as usize, restart));
                    }
                }
                net::Op::Next { id, action, next } => {
                    if let Some(own) = self.op_id(id) {
                        script.borrow_mut().world.commands.push(Command::NextForAnimation(own, action as usize, next.map(usize::from)));
                    }
                }
                net::Op::Break { id, destroyed } => {
                    if let Some(own) = self.op_id(id) {
                        script.borrow_mut().world.commands.push(Command::Break(own, destroyed));
                    }
                }
                net::Op::Placement { index, removed } => self.net_break_placement(index, removed),
                net::Op::Music(m) => script.borrow_mut().music.push(m),
                net::Op::Fading { important, by_id, text, params } => {
                    let params = params.into_iter().map(|(num, p)| if num { crate::script::MsgParam::Num(p.parse().unwrap_or(0)) } else { crate::script::MsgParam::Str(p) }).collect();
                    script.borrow_mut().messages.push(crate::script::Message { important, by_id, text, params });
                }
                net::Op::WalkPath { id, name, set } => {
                    let Some(own) = self.op_id(id) else { continue };
                    let mut sh = script.borrow_mut();
                    let w = &mut sh.world;
                    let path = w.external_paths.get(&name).cloned().unwrap_or_default();
                    let proto = w.get(own).map(|e| e.prototype.to_ascii_lowercase()).unwrap_or_default();
                    let props = w.walker_props.get(&proto).copied().unwrap_or_default();
                    let walker = w.walkers.entry(own).or_insert_with(|| crate::walkers::Walker::new(props));
                    if set {
                        walker.set_path(&name, &path);
                    } else {
                        walker.add_path(&name, &path);
                    }
                }
                net::Op::Effect { name, pos, life } => script.borrow_mut().effects.push((name, Vec3::from_array(pos), life)),
                net::Op::Turret { target } => self.net_turret_destroyed(target),
                net::Op::Credit { to, belong } => self.net_take_credit(to, belong),
                net::Op::Money { amount } => {
                    let mut sh = script.borrow_mut();
                    if let Some(p) = sh.world.player {
                        sh.world.add_money(p, amount as i64);
                        println!("сеть: награда хоста — {amount}");
                    }
                }
            }
        }
    }

    /// Ломаемый объект расстановки по сети: сорвать или убрать, если он ещё не в таком состоянии (обломки, эффект,
    /// провода — как у своего, `sync_breakables`); обратно в сеть не идёт. `number` — сетевой номер (`netkeys`).
    pub fn net_break_placement(&mut self, number: u32, removed: bool) {
        let Some(placement) = self.net_keys.placement_index(number) else { return };
        let Some(state) = self.physics.breakable_states().into_iter().find(|b| b.0 == placement).map(|b| b.1) else { return };
        let want = if removed { 2 } else { 1 };
        if state >= want {
            return;
        }
        // У гостя пришедшее не уходит обратно; хост рассылает поломку гостя всем.
        if let Some(n) = self.net.as_mut().filter(|n| !n.host) {
            n.remote_breaks.insert((placement, removed));
        }
        if removed {
            self.physics.remove_breakable(placement);
            self.breaks.push(BreakEvent { placement, removed: true, cause: None, removing: None });
        } else {
            self.physics.break_placement(placement);
        }
    }
}
