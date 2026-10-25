//! Машины других игроков по сети (призраки). Владелец считает свою машину сам и шлёт позы (`net::Pose`), здесь они
//! показываются: модель по прототипу владельца, кинематическое тело (в него врезаются, само оно не падает и ни во что
//! не упирается), позы — с задержкой `DELAY` между двумя принятыми. Бой, ИИ и номера `Who` призраков не видят: они в
//! своём списке `Drive::ghosts`, а не в `others`. Урон по призраку владельцу не передаётся — ограничение первого шага.

use super::{Drive, Unit};
use crate::game::Game;
use crate::net;
use crate::physics;
use crate::render::Renderer;
use crate::script::Message;
use crate::vehicle;
use glam::{Quat, Vec3};
use std::collections::VecDeque;

/// Задержка показа: призрак рисуется на столько позади последней позы — между двумя принятыми, а не догадкой вперёд.
const DELAY: f64 = 0.1;
/// Сколько поз помнить (30 в секунду — секунда с запасом).
const KEEP: usize = 40;
/// Дальше последней позы призрак ведётся по её скорости не больше этого, потом стоит.
const EXTRAPOLATE: f64 = 0.25;
/// Скачок дальше этого (м) за шаг — телепорт, а не путь (5 м за 1/60 с — 1000 км/ч).
const JUMP: f32 = 5.0;
/// Ближе этого (м) к своей машине призрак проходим (`set_ghost_solid`).
const APART: f32 = 8.0;
/// Позы шлются каждый второй шаг: 30 в секунду.
pub const SEND_EVERY: u32 = 2;

pub struct Ghost {
    pub id: net::NetId,
    pub nick: String,
    /// Прототип, по которому собрана модель (`unit`); сменился у владельца — собрать заново.
    built: String,
    unit: Option<Unit>,
    /// Принятые позы со временем владельца (номер шага × `STEP`) по возрастанию.
    poses: VecDeque<(f64, net::Pose)>,
    /// Время владельца минус наше время приёма: наименьшее (самый быстрый пакет), медленно ползёт вверх — так часы
    /// владельца переводятся в наши без синхронизации.
    offset: Option<f64>,
    /// Ушёл: модель и тело убираются в `sync_ghosts`.
    gone: bool,
    /// Тело уже стоит на позе (иначе первая поза — телепортом).
    placed: bool,
    /// Твёрдый: в него врезаются. Возник рядом со своей машиной — проходим, пока не разъедутся.
    solid: bool,
    /// Где была своя машина на прошлом шаге: её телепорт на призрак — тоже повод стать проходимым.
    mine: Option<Vec3>,
}

impl Ghost {
    pub fn last(&self) -> Option<&net::Pose> {
        self.poses.back().map(|p| &p.1)
    }

    pub fn shown(&self) -> bool {
        self.unit.is_some() && !self.gone
    }
}

/// Позиция и поворот позы.
fn place_of(p: &net::Pose) -> (Vec3, Quat) {
    let q = Quat::from_array(p.rot);
    (Vec3::from_array(p.pos), if q.length_squared() > 1e-6 { q.normalize() } else { Quat::IDENTITY })
}

/// Числа позы годятся (не NaN и не за краем мира): пакет с мусором не должен уронить физику.
fn sane(p: &net::Pose) -> bool {
    p.pos.iter().chain(&p.rot).chain(&p.vel).all(|v| v.is_finite() && v.abs() < 1.0e6)
}

impl Drive {
    /// Сообщение панели езды (`AddFadingMsg`) без строки из файла.
    fn net_message(&mut self, text: String) {
        println!("сообщение: {text}");
        if let Some(script) = self.script.as_ref() {
            script.shared.borrow_mut().messages.push(Message { important: false, by_id: false, text, params: Vec::new() });
        }
    }

    /// Событие сессии: вход и уход игроков, позы. `now` — наше время в секундах (часы сессии), `map` — наша карта.
    pub fn net_event(&mut self, event: net::Event, now: f64, map: &str) {
        match event {
            net::Event::Joined(p) => self.net_message(format!("К вашему путешествию присоединился {}", p.nick)),
            net::Event::Connected { .. } => {}
            net::Event::Left(p) => {
                self.net_message(format!("{} отключился", p.nick));
                self.drop_ghost(p.id);
            }
            net::Event::Disconnected(why) => {
                self.net_message(format!("Связь с хостом потеряна: {why}"));
                for g in &mut self.ghosts {
                    g.gone = true;
                }
            }
            net::Event::Rejected(text) => self.net_message(format!("Хост отказал: {text}")),
            net::Event::Pose(p) => {
                // Другая карта — не показывать (переезд с другими игроками — следующий этап); ушёл туда — убрать.
                if p.map != map || !sane(&p) {
                    if p.map != map {
                        self.drop_ghost(p.id);
                    }
                    return;
                }
                let i = match self.ghosts.iter().position(|g| g.id == p.id && !g.gone) {
                    Some(i) => i,
                    None => {
                        self.ghosts.push(Ghost { id: p.id, nick: String::new(), built: String::new(), unit: None, poses: VecDeque::new(), offset: None, gone: false, placed: false, solid: true, mine: None });
                        self.ghosts.len() - 1
                    }
                };
                let g = &mut self.ghosts[i];
                let t = p.step as f64 * physics::STEP as f64;
                // Номер шага у владельца начался заново (новая карта, перезапуск) — прежние позы не в счёт.
                if g.poses.back().is_some_and(|(last, _)| t + 1.0 < *last) {
                    g.poses.clear();
                    g.offset = None;
                    g.placed = false;
                }
                if g.poses.back().is_some_and(|(last, _)| t <= *last) {
                    return;
                }
                let o = t - now;
                g.offset = Some(match g.offset {
                    Some(prev) if o > prev => prev + (o - prev).min(0.001),
                    _ => o,
                });
                g.poses.push_back((t, p));
                while g.poses.len() > KEEP {
                    g.poses.pop_front();
                }
            }
        }
    }

    fn drop_ghost(&mut self, id: net::NetId) {
        for g in self.ghosts.iter_mut().filter(|g| g.id == id) {
            g.gone = true;
        }
    }

    /// Своя поза для сети: игрок `id`, шаг `step`, прототип и место машины игрока.
    pub fn net_pose(&self, id: net::NetId, step: u32, map: &str) -> net::Pose {
        let (_, rot, pos) = self.physics.car_transform(&self.player.car).to_scale_rotation_translation();
        let vel = self.physics.car_velocity(&self.player.car);
        net::Pose {
            id,
            step,
            proto: self.player.prototype.clone(),
            map: map.to_string(),
            pos: pos.to_array(),
            rot: rot.to_array(),
            vel: vel.to_array(),
            ang: [0.0; 3],
            health: self.player.health,
            alive: !self.player.dead,
        }
    }

    /// Перед шагом мира: призраки — к позе на время `now - DELAY` (по часам владельца), между двумя принятыми.
    pub fn move_ghosts(&mut self, now: f64) {
        let mine = self.physics.car_transform(&self.player.car).w_axis.truncate();
        for g in &mut self.ghosts {
            let (Some(unit), Some(offset), false) = (g.unit.as_ref(), g.offset, g.gone) else { continue };
            // К концу шага, который сейчас будет.
            let t = now + physics::STEP as f64 + offset - DELAY;
            let Some((pos, rot)) = sample(&g.poses, t) else { continue };
            let jump = !g.placed || physics_distance(&self.physics, unit, pos) > JUMP;
            self.physics.move_ghost(&unit.car, pos, rot, jump);
            g.placed = true;
            let apart = mine.distance(pos) > APART;
            let mine_jumped = g.mine.is_none_or(|m| m.distance(mine) > JUMP);
            g.mine = Some(mine);
            // Телепорт призрака на свою машину или своей на призрак (старт, телепорт скрипта) — проходим, пока не
            // разъедутся.
            if (jump || mine_jumped) && !apart && g.solid {
                self.physics.set_ghost_solid(&unit.car, false);
                g.solid = false;
            } else if apart && !g.solid {
                self.physics.set_ghost_solid(&unit.car, true);
                g.solid = true;
            }
        }
    }

    /// В `sync`: призракам без модели — собрать машину по прототипу, ушедшим — убрать модели и тело; остальных
    /// нарисовать.
    pub(super) fn sync_ghosts(&mut self, game: &Game, renderer: &mut Renderer, rand: &mut dyn FnMut() -> u32) {
        for g in &mut self.ghosts {
            let want = g.last().map(|p| p.proto.clone());
            let rebuild = g.gone || want.as_ref().is_some_and(|w| *w != g.built);
            if rebuild {
                if let Some(unit) = g.unit.take() {
                    for piece in unit.parts.iter().chain(&unit.wheels) {
                        if let Some(h) = piece.handle {
                            renderer.release_dynamic(h);
                        }
                    }
                    self.physics.remove_car(&unit.car);
                }
                g.placed = false;
            }
            if g.gone {
                continue;
            }
            if g.unit.is_none() {
                let Some(p) = g.last() else { continue };
                let proto = p.proto.clone();
                let (pos, rot) = place_of(p);
                g.built = proto.clone();
                let spec = match vehicle::build(game, &proto) {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("сеть: машина {} ({}) не собралась по прототипу {proto}: {e:#}", g.nick, g.id);
                        continue;
                    }
                };
                let mut unit = Unit::new(game, renderer, &mut self.physics, &spec, pos, rot, self.player.belong);
                unit.prototype = proto.clone();
                self.physics.make_ghost(&unit.car);
                self.physics.move_ghost(&unit.car, pos, rot, true);
                g.placed = true;
                g.solid = self.physics.car_transform(&self.player.car).w_axis.truncate().distance(pos) > APART;
                if !g.solid {
                    self.physics.set_ghost_solid(&unit.car, false);
                }
                println!("сеть: призрак {} ({}) — {proto} в ({:.1} {:.1} {:.1})", g.nick, g.id, pos.x, pos.y, pos.z);
                g.unit = Some(unit);
            }
            if let Some(unit) = g.unit.as_mut() {
                unit.sync(game, &self.physics, renderer, rand);
            }
        }
        self.ghosts.retain(|g| !g.gone);
    }
}

fn physics_distance(physics: &physics::Physics, unit: &Unit, pos: Vec3) -> f32 {
    physics.car_transform(&unit.car).w_axis.truncate().distance(pos)
}

/// Поза на время владельца `t`: между двумя принятыми — по прямой и сферически, после последней — по её скорости
/// не дальше `EXTRAPOLATE`, до первой — первая.
fn sample(poses: &VecDeque<(f64, net::Pose)>, t: f64) -> Option<(Vec3, Quat)> {
    let (first_t, first) = poses.front()?;
    if t <= *first_t {
        return Some(place_of(first));
    }
    for (a, b) in poses.iter().zip(poses.iter().skip(1)) {
        if t <= b.0 {
            let k = ((t - a.0) / (b.0 - a.0).max(1e-6)) as f32;
            let (pa, ra) = place_of(&a.1);
            let (pb, rb) = place_of(&b.1);
            return Some((pa.lerp(pb, k), ra.slerp(rb, k)));
        }
    }
    let (last_t, last) = poses.back()?;
    let (pos, rot) = place_of(last);
    let ahead = (t - last_t).min(EXTRAPOLATE) as f32;
    Some((pos + Vec3::from_array(last.vel) * ahead, rot))
}
