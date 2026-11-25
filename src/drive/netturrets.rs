//! Турели и счёт убийств в кооперативе (M4). Турели, как и противники, живут у хоста: он выбирает им цель, их пули
//! бьют и по гостям (урон уходит владельцу машины). Гостю хост раз в `AI_EVERY` шагов шлёт турели рядом с гостями —
//! куда целится, стреляет ли, здоровье (`net::Turrets`); гость стреляет своей копией туда же, вхолостую (урон гостю от
//! своих турелей не идёт — `net_hurt`). Урон гостя по турели уходит хосту (`Damage` с ключом `TURRET_KEY`), гибель
//! турели хост рассылает потоком действий (`Op::Turret`).
//!
//! Удар и убийство машиной другого игрока хост засчитывает как своему игроку: отношение группировки жертвы к игрокам
//! (оно у всех одно — итог сюжета) и статистика карты; охоты бармена — личные, их счёт уходит убийце (`Op::Credit`).

use super::ghosts::{AI_EVERY as AI_EVERY_TURRETS, AI_RANGE as AI_RANGE_TURRETS};
use super::{Drive, Kill, Who};
use crate::level::Level;
use crate::net;
use glam::Vec3;

/// Присланное хостом состояние турели старше стольких секунд — турель у гостя молчит (вышла из круга рядом).
const FRESH: f64 = 0.5;

impl Drive {
    /// Хост: машина `Who::Other(i)` — призрак машины другого игрока; чей.
    fn player_ghost(&self, who: Option<Who>) -> Option<net::NetId> {
        let Some(Who::Other(i)) = who else { return None };
        self.net.as_ref().filter(|n| n.host)?;
        self.ghosts.iter().find(|g| g.key == 0 && !g.gone && g.slot() == Some(i)).map(|g| g.id)
    }

    /// Удар засчитывается игроку: свой — всегда, машины другого игрока — у хоста (урон по противникам хоста от гостя).
    pub(super) fn credited(&self, attacker: Option<Who>) -> bool {
        attacker == Some(Who::Player) || self.player_ghost(attacker).is_some()
    }

    /// Группировка игрока, которому засчитан удар: своя или двойник другого игрока (#115, личные отношения).
    pub(super) fn credit_belong(&self, attacker: Option<Who>) -> Option<i32> {
        match attacker {
            Some(Who::Player) => Some(self.player.belong),
            a => self.player_ghost(a).and_then(|_| self.unit(a?)).map(|u| u.belong),
        }
    }

    /// Хост: двойник игрока сети по группировке — его NetId (#115).
    pub(super) fn alias_owner(&self, belong: i32) -> Option<String> {
        self.relations.borrow().aliases().iter().find(|a| a.belong == belong).map(|a| a.id.clone())
    }

    /// Хост: машину убил другой игрок — статистика карты (как своему) и счёт его охот (`Op::Credit`).
    pub(super) fn net_credit(&mut self, victim: Who, killer: Option<Who>) {
        let Some(to) = self.player_ghost(killer) else { return };
        if victim == Who::Player {
            return;
        }
        let belong = self.unit(victim).map_or(-1, |u| u.belong);
        if let Some(script) = self.script.as_ref() {
            let mut sh = script.shared.borrow_mut();
            let level = sh.world.level_name.clone();
            sh.world.stats.add_int(crate::stats::VEHICLE_KILLED, &level, 1);
        }
        self.net.as_mut().unwrap().ops_out.push(net::Op::Credit { to, belong });
    }

    /// Гость: хост засчитал убийство — нам, если `to` — мы: охоты бармена и статистика.
    pub(super) fn net_take_credit(&mut self, to: net::NetId, belong: i32) {
        if self.net.as_ref().is_none_or(|n| n.me != to) {
            return;
        }
        println!("сеть: хост засчитал нам убийство машины группировки {belong}");
        let Some(script) = self.script.as_ref() else { return };
        let mut sh = script.shared.borrow_mut();
        let level = sh.world.level_name.clone();
        sh.world.stats.add_int(crate::stats::VEHICLE_KILLED, &level, 1);
        sh.world.dynamic.kills.push(belong);
    }

    /// Урон турели (`hurt_turret`) по сети: у гостя он уходит хосту (свой выстрел) или не считается вовсе (турели и
    /// машины гостя — копии хостовых). `true` — здесь не применять.
    pub(super) fn net_turret_hurt(&mut self, target: usize, raw: f32, attacker: Option<Who>) -> bool {
        let Some(role) = self.net.as_mut() else { return false };
        if role.host || role.applying {
            return false;
        }
        if attacker == Some(Who::Player) {
            if let Some(to) = role.host_id {
                let d = net::Damage { epoch: 0, from: role.me, to, key: net::TURRET_KEY | self.net_keys.target(target), by: 0, seq: 0, part: 0, raw, kind: 0, agent: 0, hit: None, decal: None };
                role.outbox.push(d);
            }
        }
        true
    }

    /// Хост: урон гостя по турели — как от его машины здесь.
    pub(super) fn net_turret_damage(&mut self, level: &Level, d: &net::Damage) {
        // Номер турели — сетевой (`netkeys`, №221).
        let Some(target) = self.net_keys.target_index(d.key & !net::TURRET_KEY).filter(|&t| t < level.targets.len()) else { return };
        let attacker = self.ghosts.iter().find(|g| g.id == d.from && g.key == d.by && !g.gone).and_then(|g| g.slot()).map(Who::Other);
        self.net.as_mut().unwrap().applying = true;
        self.hurt_turret(level, target, d.raw, attacker, false);
        self.net.as_mut().unwrap().applying = false;
    }

    /// Турель разрушена (`StaticAutoGun::_OnDeath`): взрыв, модель обломков; у хоста — гостям действием.
    pub(super) fn turret_down(&mut self, target: usize) {
        let Some(health) = self.target_health.get_mut(target).filter(|h| **h > 0.0) else { return };
        *health = 0.0;
        // `StaticAutoGun::_OnDeath`: `ET_PS_AUTOGUN_EXP`.
        if let Some(at) = self.turrets.iter().find(|t| t.target == target).map(|t| t.world.w_axis.truncate()) {
            self.effect("ET_PS_AUTOGUN_EXP", at);
        }
        self.destroyed[0] += 1;
        self.kills.push(Kill::Turret { target, wreck: true });
        self.deaths.push(Who::Turret(target));
        if let (Some(script), Some(id)) = (&self.script, self.turret_ids[target]) {
            if let Some(e) = script.shared.borrow_mut().world.get_mut(id) {
                e.alive = false;
                e.health = e.health.map(|(_, max)| (0.0, max));
            }
        }
        let number = self.net_keys.target(target);
        if let Some(n) = self.net.as_mut().filter(|n| n.host) {
            n.ops_out.push(net::Op::Turret { target: number });
        }
    }

    /// Гость: хост разрушил турель.
    pub(super) fn net_turret_destroyed(&mut self, number: u32) {
        let Some(target) = self.net_keys.target_index(number) else { return };
        if self.target_health.get(target).is_some_and(|&h| h > 0.0) {
            println!("сеть: турель {target} разрушена у хоста");
            self.turret_down(target);
        }
    }

    /// Гость: турели хоста рядом — запомнить; здоровье — как у хоста (гибель приходит действием).
    pub(super) fn net_turrets_in(&mut self, list: Vec<net::TurretState>) {
        let Some(role) = self.net.as_mut().filter(|n| !n.host) else { return };
        let now = role.now;
        for t in list {
            let Some(i) = self.net_keys.target_index(t.target) else { continue };
            if let Some(h) = self.target_health.get_mut(i).filter(|h| **h > 0.0) {
                *h = t.health.max(0.01);
            }
            role.turrets.insert(i, (t, now));
        }
    }

    /// Гость: куда целится и стреляет ли турель хоста (`None` — у хоста или давно не слышно: молчит).
    pub(super) fn net_turret(&self, target: usize) -> Option<(Vec3, bool)> {
        let role = self.net.as_ref().filter(|n| !n.host)?;
        let (t, at) = role.turrets.get(&target)?;
        (role.now - at < FRESH).then(|| (Vec3::from_array(t.aim), t.firing))
    }

    /// Хост: турели рядом с машинами других игроков — гостям (раз в `AI_EVERY_TURRETS` шагов).
    pub(super) fn net_turrets_out(&self, step: u32) -> Vec<net::TurretState> {
        if step % AI_EVERY_TURRETS != 0 || self.net.as_ref().is_none_or(|n| !n.host) {
            return Vec::new();
        }
        let near: Vec<Vec3> = self.ghosts.iter().filter(|g| g.key == 0 && !g.gone).filter_map(|g| g.slot()).filter(|&s| !self.others[s].hidden).map(|s| self.physics.car_transform(&self.others[s].car).w_axis.truncate()).collect();
        if near.is_empty() {
            return Vec::new();
        }
        self.turrets
            .iter()
            .filter(|t| self.target_health.get(t.target).is_some_and(|&h| h > 0.0))
            .filter(|t| near.iter().any(|p| p.distance(t.world.w_axis.truncate()) < AI_RANGE_TURRETS))
            .take(net::MAX_TURRETS)
            .map(|t| net::TurretState { target: self.net_keys.target(t.target), aim: t.aim.to_array(), firing: t.firing, health: self.target_health[t.target] })
            .collect()
    }
}
