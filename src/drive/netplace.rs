//! Безопасная расстановка (`MULTYPLAYER-TODO.md`, «Безопасная расстановка»). Сюжет идёт у хоста: его катсцены и
//! триггеры переставляют машину хоста (`SetPosition` в `r2m2`, `r3m1`, `r4m1`), а гости остаются, где стояли, — далеко
//! от сюжета или прямо в машине хоста. Поэтому после сюжетной катсцены хоста и после его скачка дальше `JUMP_FAR`
//! хост подбирает гостям, которые дальше `FAR` или стоят вплотную к нему, места рядом с собой и шлёт их
//! (`net::Place`); места подбираются по очереди, и каждое занятое учитывается следующим. Гость ставит машину на своё
//! место, если оно и в его мире свободно, иначе подбирает его сам у машины хоста. Тем же подбором гость встаёт рядом
//! с хостом при входе (`join_near_host`).
//!
//! Место годно, если: земля под ним (лучом с постройками и дорогами, `ground_for_vehicle`) не дальше 3 м по высоте от
//! земли под хостом, воды нет, склон под машиной не круче ~20°, шар машины не задевает шары препятствий оригинала
//! (`IntersectionManager` — как у `GetValidPosition`), коробка машины не задевает постройки, обстановку, невидимые
//! стены и чужие машины, а от хоста до места виден прямой путь (не за стеной и не в соседнем дворе). Не нашлось — те
//! же кольца без склона и прямого пути, потом `GetValidPosition` оригинала у хоста, потом 10 м справа от него.

use super::Drive;
use crate::level::Level;
use crate::net;
use glam::{Quat, Vec3};
use rapier3d::prelude::RigidBodyHandle;

/// Гость дальше этого (м) от хоста после катсцены или скачка хоста — переставляется к нему.
const FAR: f32 = 50.0;
/// Скачок машины хоста за шаг дальше этого (м) — телепорт скриптом (выезд из ямы `get_out_of_difficult_place` ближе):
/// к хосту — и далёкие гости. Скачок дальше `JUMP_NEAR` (короткий телепорт, выезд из ямы) переставляет только тех,
/// в чью машину хост попал.
const JUMP_FAR: f32 = 30.0;
const JUMP_NEAR: f32 = 6.0;
/// Кольца мест вокруг хоста, м: первые два — как прежнее появление гостя (10 м сбоку, 15 м сзади).
const RINGS: [f32; 6] = [10.0, 15.0, 20.0, 25.0, 32.0, 40.0];
/// Стороны от курса хоста по порядку предпочтения, градусы: справа, слева, сзади, сзади наискосок, спереди наискосок,
/// спереди.
const SIDES: [f32; 8] = [90.0, -90.0, 180.0, 135.0, -135.0, 45.0, -45.0, 0.0];
/// Перепад земли места и хоста не больше этого (м) — не в обрыв и не на скалу.
const STEP_UP: f32 = 3.0;
/// Склон под машиной: перепад на полкорпуса не больше `SLOPE` × плечо + `SLOPE_PAD` (около 20°).
const SLOPE: f32 = 0.36;
const SLOPE_PAD: f32 = 0.3;
/// Коробка машины проверяется приподнятой на столько (м): мелкие неровности и бордюры под днищем не мешают.
const LIFT: f32 = 0.5;
/// Гость ждёт, чтобы поставить машину на присланное место (катсцена у него ещё идёт, он мёртв), не дольше этого, с.
const PENDING: f64 = 10.0;

/// Машина, которой ищется место: габариты корпуса, шар пересечения и тела, которые не считать препятствием (её саму и
/// других переставляемых сейчас).
pub(super) struct Mover<'a> {
    pub size: Vec3,
    pub radius: f32,
    pub except: &'a [RigidBodyHandle],
}

impl Drive {
    /// Земля под машиной в точке: лучом сверху с постройками и дорогами, без них — рельеф.
    fn ground_at(&self, level: &Level, x: f32, z: f32) -> f32 {
        self.physics.ground_for_vehicle(x, z).unwrap_or_else(|| level.terrain.height(x, z))
    }

    /// Шары препятствий оригинала рядом с `center` (машины, ломаемые, турели, ящики), без машин `except`. Поселения и
    /// шары объезда статики не в счёт: шар поселения — весь посёлок, шар статики — дом или скала целиком (до 45 м у
    /// дома Лисы на r1m1), а постройки точно ловит коробка (`car_box_blocked`).
    fn place_obstacles(&self, center: Vec3, except: &[RigidBodyHandle]) -> Vec<(Vec3, f32)> {
        let Some(script) = self.script.as_ref() else { return Vec::new() };
        let sh = script.shared.borrow();
        let near = [(center, RINGS[RINGS.len() - 1] + 20.0)];
        let units: Vec<RigidBodyHandle> = std::iter::once(&self.player).chain(self.others.iter()).map(|u| u.car.body()).collect();
        let hidden: Vec<bool> = std::iter::once(&self.player).chain(self.others.iter()).map(|u| u.hidden).collect();
        super::collect_obstacles_near(&self.physics, &self.player, &self.others, &self.chests, self.chest_radius, &self.target_obstacles, &self.target_health, &[], &[], &sh.world, Some(&near))
            .into_iter()
            .filter(|o| o.owner.is_none_or(|k| !except.contains(&units[k]) && !hidden[k]))
            .map(|o| (o.pos, o.radius))
            .collect()
    }

    /// Годится ли место `(x, z)` для машины `m` у хоста, стоящего на земле `base` в `center` (см. шапку модуля);
    /// `strict` — со склоном и прямым путём от хоста. Годится — точка на земле. `EXM_DEBUG_PLACE=1` — чем не годится.
    #[allow(clippy::too_many_arguments)]
    fn spot_ok(&self, level: &Level, center: Vec3, base: f32, x: f32, z: f32, rot: Quat, m: &Mover, taken: &[(Vec3, f32)], strict: bool) -> Option<Vec3> {
        let why = self.spot_why(level, center, base, x, z, rot, m, taken, strict);
        if std::env::var("EXM_DEBUG_PLACE").is_ok() {
            println!("расстановка: ({x:.1} {z:.1}){} — {}", if strict { "" } else { " мягко" }, why.as_ref().err().copied().unwrap_or("годится"));
        }
        why.ok()
    }

    #[allow(clippy::too_many_arguments)]
    fn spot_why(&self, level: &Level, center: Vec3, base: f32, x: f32, z: f32, rot: Quat, m: &Mover, taken: &[(Vec3, f32)], strict: bool) -> Result<Vec3, &'static str> {
        let g = self.ground_at(level, x, z);
        if (g - base).abs() > STEP_UP {
            return Err("перепад с хостом");
        }
        if level.water.level_at(x, z) > g + 0.2 {
            return Err("вода");
        }
        let arm = m.size.x.max(m.size.z) * 0.5;
        if strict && [(arm, 0.0), (-arm, 0.0), (0.0, arm), (0.0, -arm)].iter().any(|&(dx, dz)| (self.ground_at(level, x + dx, z + dz) - g).abs() > arm * SLOPE + SLOPE_PAD) {
            return Err("склон");
        }
        let at = Vec3::new(x, g + m.size.y * 0.5, z);
        if let Some(&(c, r)) = taken.iter().find(|&&(c, r)| c.distance(at) < r + m.radius) {
            if std::env::var("EXM_DEBUG_PLACE").is_ok() {
                println!("расстановка: шар ({:.1} {:.1} {:.1}) радиус {r:.1}", c.x, c.y, c.z);
            }
            return Err("шар препятствия");
        }
        if self.physics.car_box_blocked(Vec3::new(x, g + LIFT + m.size.y * 0.5, z), m.size * 0.5, rot, m.except) {
            return Err("коробка задевает");
        }
        if strict {
            let from = Vec3::new(center.x, base + 1.5, center.z);
            let to = Vec3::new(x, g + 1.5, z);
            let (dir, len) = ((to - from).normalize_or_zero(), from.distance(to));
            if self.physics.static_ray(from, dir, len).is_some_and(|d| d < len - 0.5) {
                return Err("не видно от хоста");
            }
        }
        Ok(Vec3::new(x, g, z))
    }

    /// Места у машины хоста `center` с поворотом `rot` для машин `movers` — по очереди, каждое занятое учитывается
    /// следующим; `turn` — сдвиг по сторонам (гость при входе начинает со стороны своего слота, чтобы двое входящих
    /// разом не выбрали одно место). Место и курс хоста в градусах.
    pub(super) fn safe_spots(&self, level: &Level, center: Vec3, rot: Quat, movers: &[Mover], turn: usize) -> Vec<(Vec3, f32)> {
        let fwd = rot * Vec3::Z;
        let yaw = fwd.x.atan2(fwd.z);
        let face = Quat::from_rotation_y(yaw);
        let base = self.ground_at(level, center.x, center.z);
        let except: Vec<RigidBodyHandle> = movers.iter().flat_map(|m| m.except.iter().copied()).collect();
        let mut taken = self.place_obstacles(center, &except);
        let mut out = Vec::new();
        for m in movers {
            let ring = |strict: bool| {
                RINGS.iter().flat_map(|&d| (0..SIDES.len()).map(move |i| (d, SIDES[(i + turn) % SIDES.len()]))).find_map(|(d, side)| {
                    let dir = Quat::from_rotation_y(yaw + side.to_radians()) * Vec3::Z;
                    self.spot_ok(level, center, base, center.x + dir.x * d, center.z + dir.z * d, face, m, &taken, strict)
                })
            };
            let spot = ring(true).or_else(|| ring(false)).unwrap_or_else(|| {
                // Как `GetValidPosition` оригинала: шар машины у хоста, без земли и построек; нет и его — справа.
                let right = Quat::from_rotation_y(yaw + std::f32::consts::FRAC_PI_2) * Vec3::Z;
                let p = self.valid_position(center + right * RINGS[0], m.radius, &taken).unwrap_or(center + right * RINGS[0]);
                Vec3::new(p.x, self.ground_at(level, p.x, p.z), p.z)
            });
            taken.push((spot + Vec3::Y * m.size.y * 0.5, m.radius));
            out.push((spot, yaw.to_degrees()));
        }
        out
    }

    /// Поставить свою машину на место `at` (земля) курсом `yaw`: на землю лучом, по нормали рельефа, без скорости.
    /// Скачок сам делает призраки рядом проходимыми, пока не разъедутся (`move_ghosts`).
    pub(super) fn put_player_at(&mut self, level: &Level, at: Vec3, yaw: f32) {
        if let Some(id) = self.entities.first().copied().flatten() {
            self.ext_paths.remove(&id);
        }
        let body = self.player.car.body();
        self.physics.place_car(body, Vec3::new(at.x, at.y + 50.0, at.z), Some(Quat::from_rotation_y(yaw.to_radians())));
        self.put_on_ground(level, 0, at);
    }

    /// Хост, перед шагом (`move_ghosts`): `jump` — на сколько прыгнула своя машина за шаг, `cine_end` — кончилась
    /// сюжетная катсцена. Пора — места гостям, которые вплотную (и далеко — после катсцены и дальнего скачка), в
    /// `place_out` (уйдут в `net_out`).
    pub(super) fn net_place_host(&mut self, level: &Level, jump: f32, cine_end: bool) {
        // Скачок от личного триггера (переезд Пешта, №282) или в своей катсцене — не сюжетный: гостей к себе не собирать.
        let personal = self.script.as_ref().is_some_and(|s| {
            let mut sh = s.shared.borrow_mut();
            std::mem::take(&mut sh.personal_ran) || sh.cine.personal
        });
        let Some(role) = self.net.as_mut().filter(|r| r.host) else { return };
        if personal && jump > JUMP_NEAR {
            return;
        }
        // Скачок в первые секунды карты — старт (`--car`, конец вступления), а не сюжет.
        let start = self.clock < 2.0;
        if (jump > JUMP_FAR && !start) || cine_end {
            role.place_due = Some(true);
        } else if jump > JUMP_NEAR && !start && role.place_due.is_none() {
            role.place_due = Some(false);
        }
        let (due, passing) = (role.place_due, role.pass.is_some());
        let Some(far) = due else { return };
        if passing || self.player.dead || self.in_town.is_some() || self.cinematic_mode() || start {
            return;
        }
        self.net.as_mut().unwrap().place_due = None;
        let place = self.physics.car_transform(&self.player.car);
        let (_, rot, center) = place.to_scale_rotation_translation();
        let close = self.player.radius;
        let mut ids = Vec::new();
        let mut bodies = Vec::new();
        let mut shapes = Vec::new();
        for g in self.ghosts.iter().filter(|g| g.key == 0 && g.shown()) {
            let Some(slot) = g.slot() else { continue };
            let u = &self.others[slot];
            if u.dead || u.hidden || !g.last().is_some_and(|p| p.alive) {
                continue;
            }
            let at = self.physics.car_transform(&u.car).w_axis.truncate();
            let d = at.distance(center);
            if (far && d > FAR) || d < close + u.radius {
                ids.push(g.id);
                bodies.push(u.car.body());
                shapes.push((u.size, u.radius));
            }
        }
        if ids.is_empty() {
            return;
        }
        let movers: Vec<Mover> = shapes.iter().map(|&(size, radius)| Mover { size, radius, except: &bodies }).collect();
        let spots = self.safe_spots(level, center, rot, &movers, 0);
        for (id, (p, _)) in ids.iter().zip(&spots) {
            println!("сеть: расстановка — {id} встаёт в ({:.1} {:.1}), хост в ({:.1} {:.1})", p.x, p.z, center.x, center.z);
        }
        // К местам, что поставили скрипты (`net_remote_move`), — подобранные.
        let role = self.net.as_mut().unwrap();
        role.place_out.retain(|s| !ids.contains(&s.0));
        role.place_out.extend(ids.into_iter().zip(spots).map(|(id, (p, yaw))| (id, p.to_array(), yaw)));
    }

    /// Гость: хост прислал расстановку — запомнить своё место (ставится в `net_place_guest`, когда можно).
    pub(super) fn net_place_event(&mut self, p: net::Place) {
        // «Телепортироваться к хосту» выключен (пожелание #34): сбор к хосту — нет, место скрипта — да.
        if !p.forced && !self.coop_teleport {
            println!("сеть: расстановка хоста пропущена (телепорт к хосту выключен)");
            return;
        }
        let Some(role) = self.net.as_mut().filter(|r| !r.host) else { return };
        if let Some(&(_, pos, yaw)) = p.spots.iter().find(|s| s.0 == role.me) {
            role.place_in = Some((Vec3::from_array(pos), yaw, role.now));
        }
    }

    /// Гость, перед шагом: присланное место — своей машине, когда она жива, не в городе, не в катсцене и не ждёт у
    /// выезда. Место занято в своём мире (свой ломаемый объект, свой ящик) — подбор у машины хоста.
    pub(super) fn net_place_guest(&mut self, level: &Level) {
        let Some(role) = self.net.as_ref().filter(|r| !r.host) else { return };
        let Some((at, yaw, since)) = role.place_in else { return };
        if role.now - since > PENDING {
            self.net.as_mut().unwrap().place_in = None;
            return;
        }
        // Катсцена хоста ещё идёт (телепорт хоста часто её и начинает) — ждать её конца, срок не тикает.
        if self.in_cinematic() || self.cinematic_mode() {
            let role = self.net.as_mut().unwrap();
            role.place_in = Some((at, yaw, role.now));
            return;
        }
        if self.player.dead || self.in_town.is_some() || role.pass_pinned {
            return;
        }
        // Присланное место — и вход к хосту (`join_near_host` после него не нужен).
        let role = self.net.as_mut().unwrap();
        role.place_in = None;
        role.near_host = true;
        let own = [self.player.car.body()];
        let m = Mover { size: self.player.size, radius: self.player.radius, except: &own };
        let face = Quat::from_rotation_y(yaw.to_radians());
        let taken = self.place_obstacles(at, &own);
        let base = self.ground_at(level, at.x, at.z);
        let spot = match self.spot_ok(level, at, base, at.x, at.z, face, &m, &taken, false) {
            Some(p) => Some((p, yaw)),
            None => self.host_place().map(|(center, rot)| self.safe_spots(level, center, rot, &[m], self.net_turn())[0]),
        };
        let Some((p, yaw)) = spot else { return };
        println!("сеть: расстановка хоста — встаю в ({:.1} {:.1})", p.x, p.z);
        self.put_player_at(level, p, yaw);
    }

    /// Гость: место и поворот машины хоста по её последней позе на этой карте.
    pub(super) fn host_place(&self) -> Option<(Vec3, Quat)> {
        let host = self.net.as_ref()?.host_id?;
        let p = self.ghosts.iter().find(|g| g.id == host && g.key == 0 && !g.gone).and_then(|g| g.last()).filter(|p| p.alive)?;
        let q = Quat::from_array(p.rot);
        Some((Vec3::from_array(p.pos), if q.length_squared() > 1e-6 && q.is_finite() { q.normalize() } else { Quat::IDENTITY }))
    }

    /// Гость: с какой стороны от хоста начинать подбор — по своему слоту.
    pub(super) fn net_turn(&self) -> usize {
        self.net.as_ref().map_or(0, |r| (r.slot as usize).saturating_sub(1))
    }
}
