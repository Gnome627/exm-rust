//! Переезд вместе (`MULTYPLAYER-TODO.md`, «Переходы между картами»; решение пользователя 26.10.2026). Выезд с карты —
//! триггер хоста (`PassToMap` после «Выехать?»): в сети с гостями экран не темнеет сразу, а хост ждёт у выезда, пока все
//! игроки не соберутся в круге `RADIUS` вокруг него. Ждущие — хост сразу, гость, как въехал в круг, — закреплены
//! (`Physics::pin_car`) и неуязвимы. Собрались — `go`: у всех темнеет экран, хост переезжает, гости берут его мир на
//! новой карте (`WorldReset` → `sim::Join::reload`) и встают рядом с ним. Сюжетный переезд из катсцены (`immediate`) не
//! ждёт. Хост отменяет ожидание по Esc (`net_pass_cancel`): переезд снят, машины отпущены.

use super::Drive;
use crate::net;
use glam::Vec3;

/// Круг сбора у выезда, м.
const RADIUS: f32 = 40.0;
/// Как часто повторять подсказку ожидания, с.
const HINT_EVERY: f64 = 5.0;

impl Drive {
    fn own_pos(&self) -> Vec3 {
        self.physics.car_transform(&self.player.car).w_axis.truncate()
    }

    fn pin_own(&mut self, pinned: bool) {
        self.physics.pin_car(&self.player.car, pinned);
    }

    /// Ожидание у выезда, если оно идёт.
    pub fn net_pass(&self) -> Option<&net::PassWait> {
        self.net.as_ref()?.pass.as_ref()
    }

    /// Хост: каждый кадр (`sim::Net::frame`, `guests` — гости на связи) — начать ожидание, когда скрипт позвал
    /// `PassToMap`, отметить собравшихся, дать `go`, когда в круге все. `true` — ожидание сменилось (разослать сразу).
    pub fn net_pass_host(&mut self, guests: Vec<net::NetId>) -> bool {
        let Some(role) = self.net.as_mut().filter(|r| r.host) else { return false };
        role.guests = guests;
        let passage = self.script.as_ref().and_then(|s| s.shared.borrow().passage.as_ref().map(|p| (p.map.clone(), p.immediate)));
        let Some((map, false)) = passage else {
            return false;
        };
        let role = self.net.as_ref().unwrap();
        if role.pass.is_none() {
            if role.guests.is_empty() {
                return false;
            }
            let pos = self.own_pos();
            self.pin_own(true);
            println!("сеть: переезд на {map} — ждём игроков у выезда ({:.0} {:.0})", pos.x, pos.z);
            let role = self.net.as_mut().unwrap();
            role.pass = Some(net::PassWait { map, pos: pos.to_array(), radius: RADIUS, ready: Vec::new(), go: false });
            role.pass_hint = f64::MIN;
        }
        let level = self.script.as_ref().map(|s| s.shared.borrow().world.level_name.clone()).unwrap_or_default();
        let role = self.net.as_ref().unwrap();
        let pass = role.pass.as_ref().unwrap();
        if pass.go {
            return false;
        }
        let at = Vec3::from_array(pass.pos);
        let ready: Vec<net::NetId> = role
            .guests
            .iter()
            .copied()
            .filter(|&id| {
                self.ghosts.iter().find(|g| g.id == id && g.key == 0 && !g.gone).and_then(|g| g.last()).is_some_and(|p| p.alive && p.map.eq_ignore_ascii_case(&level) && flat_dist(Vec3::from_array(p.pos), at) <= RADIUS)
            })
            .collect();
        let (total, now) = (role.guests.len(), role.now);
        let role = self.net.as_mut().unwrap();
        let hint = now - role.pass_hint >= HINT_EVERY;
        if hint {
            role.pass_hint = now;
        }
        let pass = role.pass.as_mut().unwrap();
        let changed = ready != pass.ready;
        let count = ready.len();
        pass.ready = ready;
        if count >= total {
            pass.go = true;
            println!("сеть: все у выезда — едем на {}", pass.map);
            self.net_message("Все в сборе — едем.".into());
            return true;
        }
        if hint {
            self.net_message(format!("Ждём игроков у выезда: {count} из {total} в сборе. Esc — отменить переезд."));
        }
        changed
    }

    /// Гость: ожидание хоста пришло (пустая карта — отменено).
    pub fn net_pass_event(&mut self, p: net::PassWait) {
        let Some(role) = self.net.as_mut() else { return };
        if p.map.is_empty() {
            if role.pass.take().is_some() {
                let pinned = std::mem::take(&mut role.pass_pinned);
                if pinned {
                    self.pin_own(false);
                }
                self.net_message("Хост отменил переезд.".into());
            }
            return;
        }
        let fresh = role.pass.is_none();
        if p.go && !role.pass.as_ref().is_some_and(|q| q.go) {
            println!("сеть: хост едет на {}", p.map);
        }
        role.pass = Some(p);
        if fresh {
            role.pass_hint = f64::MIN;
        }
    }

    /// Хост ждёт у выезда, `go` ещё не было (Esc отменяет ожидание, а не открывает меню).
    pub fn net_pass_waiting(&self) -> bool {
        self.net.as_ref().is_some_and(|r| r.host && r.pass.as_ref().is_some_and(|p| !p.go))
    }

    /// Хост отменил ожидание у выезда: переезд снят (триггер выезда сработает снова на новом въезде), машина отпущена;
    /// гостям отмену разошлёт `sim::Net::frame`.
    pub fn net_pass_cancel(&mut self) -> bool {
        if !self.net_pass_waiting() {
            return false;
        }
        if let Some(s) = self.script.as_ref() {
            s.shared.borrow_mut().passage = None;
        }
        self.net.as_mut().unwrap().pass = None;
        self.pin_own(false);
        println!("сеть: переезд отменён");
        self.net_message("Переезд отменён.".into());
        true
    }

    /// Хост уезжает (экран стемнел): ожидание с `go` для гостей — и для сюжетного переезда, который не ждал.
    pub fn net_pass_leaving(&self) -> Option<net::PassWait> {
        let role = self.net.as_ref().filter(|r| r.host)?;
        let map = self.script.as_ref()?.shared.borrow().passage.as_ref()?.map.clone();
        let mut p = role.pass.clone().unwrap_or_default();
        (p.map, p.go) = (map, true);
        Some(p)
    }

    /// Из `passage_frame`, каждый кадр: `Some` — переездом ведает сеть (хост ждёт, гость ждёт или темнеет), `None` —
    /// обычный переезд. Гость в круге закрепляется; ждущие неуязвимы (`god`).
    pub(super) fn net_pass_frame(&mut self, dt: f32) -> Option<bool> {
        let role = self.net.as_ref()?;
        if role.host {
            let holds = role.pass.as_ref().map_or(!role.guests.is_empty(), |p| !p.go);
            let script = self.script.as_ref()?;
            let mut sh = script.shared.borrow_mut();
            let p = sh.passage.as_mut().filter(|p| !p.immediate)?;
            if !holds {
                return None;
            }
            p.fading = 0.0;
            self.god = true;
            return Some(false);
        }
        let pass = role.pass.clone()?;
        let at = Vec3::from_array(pass.pos);
        let dist = flat_dist(self.own_pos(), at);
        if !role.pass_pinned && (pass.go || dist <= pass.radius) && !self.player.dead && self.in_town.is_none() {
            self.pin_own(true);
            self.net.as_mut().unwrap().pass_pinned = true;
            if !pass.go {
                self.net_message("Вы у выезда — ждём остальных.".into());
            }
        }
        let role = self.net.as_mut().unwrap();
        self.god = role.pass_pinned || pass.go;
        if pass.go {
            role.pass_fade += dt;
        } else if !role.pass_pinned && role.now - role.pass_hint >= HINT_EVERY {
            role.pass_hint = role.now;
            self.net_message(format!("Хост ждёт у выезда — подъезжайте к нему (до него {:.0} м).", dist));
        }
        Some(false)
    }

    /// Гость: доля затемнения перед переездом хоста (`None` — хост не едет).
    pub(super) fn net_pass_fade(&self) -> Option<f32> {
        let role = self.net.as_ref().filter(|r| !r.host)?;
        role.pass.as_ref().filter(|p| p.go)?;
        Some((role.pass_fade / self.fade_before_map.max(0.001)).clamp(0.0, 1.0))
    }
}

/// Расстояние по земле (без высоты).
fn flat_dist(a: Vec3, b: Vec3) -> f32 {
    Vec3::new(a.x - b.x, 0.0, a.z - b.z).length()
}
