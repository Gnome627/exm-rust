//! Водитель ИИ: руление к точке, разворот, застревание и объезд препятствий
//! (`Vehicle::_CalcSteeringForce`, `_DriveBySteeringForce`, `_CalcRepulsionForObstacle`, `obstacle.cpp`).

use crate::formats::xml;
use crate::physics;
use glam::{Mat3, Mat4, Quat, Vec3};
use rapier3d::na::{Isometry3, Quaternion, Translation3, UnitQuaternion, Vector3};
use rapier3d::parry::query;
use rapier3d::parry::shape::{Ball, Cuboid};
use std::path::Path;

/// Водитель ИИ (`Vehicle::_DriveBySteeringForce` и проверка застревания в `_CalcSteeringForce`).
#[derive(Default)]
pub struct Pilot {
    /// Разворот назад: 0 — ещё не решено, 1 — не нужен, 2 — разгон задом, 3 — торможение.
    pub turning_back: u8,
    previous_force: Vec3,
    stuck_timer: f32,
    stuck_pos: Vec3,
    pub was_stuck: bool,
}

/// Угол от носа машины на точку, справа — плюс (`Vehicle::_GetAngleTo`).
fn angle_to(place: Mat4, point: Vec3) -> f32 {
    let to = point - place.w_axis.truncate();
    if to.length() < 0.01 {
        return 0.0;
    }
    let local = place.inverse().transform_vector3(to.normalize());
    let angle = local.z.clamp(-0.999_999, 0.999_999).acos();
    if local.x < 0.0 { -angle } else { angle }
}

impl Pilot {
    /// Газ и руль к силе руления (длина — не больше 1).
    pub fn drive(&mut self, place: Mat4, velocity: Vec3, force: Vec3) -> physics::Input {
        let forward_moving = place.transform_vector3(Vec3::Z).dot(velocity) > 0.0;
        let angle = angle_to(place, place.w_axis.truncate() + force);
        let mut steer = angle;
        let mut throttle = angle.abs();
        // Разворот: если цель сзади, машина сдаёт назад с вывернутым рулём.
        if throttle < 2.513_274 && forward_moving && velocity.length() > 8.333_334 {
            self.turning_back = 1;
        } else {
            match self.turning_back {
                0 => self.turning_back = if throttle >= std::f32::consts::FRAC_PI_2 { 2 } else { 1 },
                2 if throttle < 0.942_477_9 => self.turning_back = 3,
                3 if velocity.length_squared() < 1.0 => self.turning_back = 1,
                1 if throttle > 1.884_955_8 => self.turning_back = 2,
                _ => {}
            }
        }
        if self.turning_back == 1 {
            if throttle > 0.523_598_8 {
                steer = steer.signum() * 0.523_598_8;
            }
            steer *= 1.909_859_3;
            throttle = force.length() * (4.0 - steer.abs() * 2.7) * 0.25;
        } else if self.turning_back == 2 {
            steer = -(if steer >= 0.0 { 1.0 } else { -1.0 });
            throttle = -1.0;
        } else {
            steer = 0.0;
            throttle = 0.0;
        }
        // Застряв, машина рулит и едет наоборот.
        let flip = if self.was_stuck { -1.0 } else { 1.0 };
        physics::Input { throttle: force.length().clamp(0.0, 1.0) * flip * throttle, steer: steer.clamp(-1.0, 1.0) * flip, handbrake: false, auto_brake: true }
    }

    /// Проверка застревания: за секунду ровного руления сдвинулась меньше чем на 0,3 м — 2 секунды
    /// ехать наоборот.
    pub fn check_stuck(&mut self, force: Vec3, pos: Vec3) {
        self.stuck_timer -= physics::STEP;
        if !self.was_stuck && force.dot(self.previous_force) < 0.0 {
            self.stuck_timer = 1.0;
        }
        self.previous_force = force;
        if self.stuck_timer < 0.0 {
            if self.was_stuck {
                self.was_stuck = false;
                self.stuck_timer = 1.0;
            } else if pos.distance_squared(self.stuck_pos) < 0.1 {
                self.was_stuck = true;
                self.stuck_timer = 2.0;
            } else {
                self.stuck_pos = pos;
                self.stuck_timer = 1.0;
            }
        }
    }
}

/// Сила к точке пути (`_CalcSteeringForceToPathPoint`): единичная по земле, ноль — пока машина
/// внутри круга торможения перед крутым поворотом в этой точке.
pub fn force_to_point(pos: Vec3, speed: f32, point: Vec3, next: Vec3) -> Vec3 {
    let next_angle = turn_angle(pos, point, next);
    let to = Vec3::new(point.x - pos.x, 0.0, point.z - pos.z);
    let braking = next_angle.abs() * speed * speed * 0.025_484_2;
    let scale = if next_angle.abs() <= 0.157_079_64 || braking <= to.length() { 1.0 } else { 0.0 };
    to.normalize_or_zero() * scale
}

/// Угол поворота пути в точке (`GetAngleBetween`): совпадающие точки — разворот (π).
fn turn_angle(pos: Vec3, point: Vec3, next: Vec3) -> f32 {
    if point.distance(next) < 0.01 {
        return std::f32::consts::PI;
    }
    let a = Vec3::new(point.x - pos.x, 0.0, point.z - pos.z).normalize_or_zero();
    let b = Vec3::new(next.x - point.x, 0.0, next.z - point.z).normalize_or_zero();
    a.dot(b).clamp(-1.0, 1.0).acos()
}

/// Точка пройдена (`_bPassedPathPoint`): машина в круге проверки и за линией поперёк пути.
pub fn passed_point(pos: Vec3, size: Vec3, point: Vec3, next: Vec3, precisely: bool) -> bool {
    let angle = turn_angle(pos, point, next).abs().min(2.513_274);
    let mut radius = ((2.2 - angle * 0.795_774_7) * size.x).max(size.length() * 0.5);
    if !precisely {
        radius *= 3.0;
    }
    let normal = Vec3::new(next.x - point.x, 0.0, next.z - point.z).normalize_or_zero();
    let origin = point - normal * size.x * 0.2;
    Vec3::new(point.x - pos.x, 0.0, point.z - pos.z).length() < radius && pos.x * normal.x + pos.z * normal.z > origin.x * normal.x + origin.z * normal.z
}

/// Числа объезда препятствий (`ObstacleAvoidance` в `globalproperties.xml`).
#[derive(Clone, Copy)]
pub struct Avoidance {
    /// Длина коробки обзора (вдоль хода) и коробки цели (на точку пути), м.
    pub look_box: f32,
    pub target_box: f32,
    pub repulsive: f32,
    /// На сколько секунд вперёд предсказывается положение.
    pub prediction: f32,
}

impl Avoidance {
    pub fn load(root: &Path) -> Self {
        let mut a = Avoidance { look_box: 50.0, target_box: 50.0, repulsive: 1.0, prediction: 1.0 };
        fn find<'a>(el: &'a xml::Element, name: &str) -> Option<&'a xml::Element> {
            if el.name == name {
                return Some(el);
            }
            el.children.iter().find_map(|c| find(c, name))
        }
        if let Some(el) = xml::load(&root.join("data/gamedata/globalproperties.xml")).ok().as_ref().and_then(|d| find(d, "ObstacleAvoidance")) {
            a.look_box = el.attr_f32("DefaultLookBoxLength").unwrap_or(a.look_box);
            a.target_box = el.attr_f32("DefaultTargetBoxLength").unwrap_or(a.target_box);
            a.repulsive = el.attr_f32("RepulsiveCoeff").unwrap_or(a.repulsive);
            a.prediction = el.attr_f32("PredictionTime").unwrap_or(a.prediction);
        }
        a
    }
}

/// Препятствие (`ai::Obstacle`): шар объекта с `IntersectionRadius` или коробка статики из
/// `static_obstacles.xml` с шаром вокруг неё.
#[derive(Clone, Copy)]
pub struct Obstacle {
    pub pos: Vec3,
    pub vel: Vec3,
    pub radius: f32,
    /// Половины размеров и поворот коробки; у шара — `None`.
    pub cuboid: Option<(Vec3, Quat)>,
    /// Чья это машина (номер связи: 0 — игрок, `i + 1` — чужая): своя себе не помеха.
    pub owner: Option<usize>,
}

/// Коробки статических препятствий карты (`CWorld::LoadStaticObstacles`). Как в оригинале, центр
/// коробки — в `origin`, а не посередине между `min` и `max`.
pub fn load_static(path: &Path) -> Vec<Obstacle> {
    let Ok(doc) = xml::load(path) else { return Vec::new() };
    doc.children_named("Box")
        .filter_map(|b| {
            let v = |n: &str| b.attr_floats(n).filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2]));
            let size = v("max")? - v("min")?;
            let rot = b.attr_floats("rotation").filter(|q| q.len() >= 4).map_or(Quat::IDENTITY, |q| Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize());
            Some(Obstacle { pos: v("origin")?, vel: Vec3::ZERO, radius: size.length() * 0.5, cuboid: Some((size.abs() * 0.5, rot)), owner: None })
        })
        .collect()
}

/// Машина, которая ищет путь между препятствиями.
pub struct Me {
    pub pos: Vec3,
    pub vel: Vec3,
    pub forward: Vec3,
    pub size: Vec3,
    /// `IntersectionRadius` и `LookRadius` прототипа машины.
    pub radius: f32,
    pub look_radius: f32,
    pub key: usize,
}

const EPS: f32 = 0.000_000_119_209_29;

fn iso(pos: Vec3, rot: Quat) -> Isometry3<f32> {
    Isometry3::from_parts(Translation3::new(pos.x, pos.y, pos.z), UnitQuaternion::from_quaternion(Quaternion::new(rot.w, rot.x, rot.y, rot.z)))
}

/// Поворот, ставящий ось Z коробки по направлению `dir` (ось Y — по возможности вверх).
fn facing(dir: Vec3) -> Quat {
    let z = dir.normalize_or_zero();
    let x = Vec3::Y.cross(z);
    if z == Vec3::ZERO || x.length_squared() < 1e-6 {
        return Quat::from_rotation_arc(Vec3::Z, if z == Vec3::ZERO { Vec3::Z } else { z });
    }
    let x = x.normalize();
    Quat::from_mat3(&Mat3::from_cols(x, z.cross(x), z))
}

/// Коробка обзора (вдоль `guide`) или цели (на точку пути) перед машиной (`_AdjustLookBox`):
/// в полторы ширины машины, в две высоты, длиной до точки пути, но не длиннее заданной.
fn look_box(me: &Me, looking: bool, path_point: Vec3, guide: Vec3, av: &Avoidance) -> (Vec3, Vec3, Quat) {
    let to = path_point - me.pos;
    let dist = to.length();
    let (default, dir) = if looking {
        (av.look_box, guide / (guide.length_squared() + EPS).sqrt())
    } else {
        (av.target_box, to / (to.length_squared() + EPS).sqrt())
    };
    let length = dist.min(default).max(0.01);
    let half = Vec3::new(me.size.x * 1.5, me.size.y * 2.0, length) * 0.5;
    (me.pos + dir * length * 0.5, half, facing(dir))
}

/// Задевает ли шар `(p, r)` препятствие, как `IntersectionManager::_GetIntersectedObjectsCustom` с `bCheckBoxes`:
/// шары пересекаются, а у препятствия с коробкой (`static_obstacles.xml`) шар задевает и саму коробку — шар такого
/// препятствия описан вокруг всей коробки (у пирса r1m4 — 100 м) и один ничего не говорит.
pub fn sphere_hits(ob: &Obstacle, p: Vec3, r: f32) -> bool {
    if ob.pos.distance_squared(p) >= (ob.radius + r).powi(2) {
        return false;
    }
    let Some((half, rot)) = ob.cuboid else { return true };
    let local = rot.inverse() * (p - ob.pos);
    local.distance_squared(local.clamp(-half, half)) < r * r
}

/// Точка касания препятствия и коробки (`dCollide`), если они пересекаются.
fn touch(ob: &Obstacle, (center, half, rot): (Vec3, Vec3, Quat)) -> Option<Vec3> {
    let reach = half.length();
    if ob.pos.distance(center) > ob.radius + reach {
        return None;
    }
    let mine = Cuboid::new(Vector3::new(half.x, half.y, half.z));
    let contact = match ob.cuboid {
        Some((h, r)) => query::contact(&iso(ob.pos, r), &Cuboid::new(Vector3::new(h.x, h.y, h.z)), &iso(center, rot), &mine, 0.0),
        None => query::contact(&iso(ob.pos, Quat::IDENTITY), &Ball::new(ob.radius), &iso(center, rot), &mine, 0.0),
    };
    let c = contact.ok()??;
    let p = (c.point1.coords + c.point2.coords) * 0.5;
    Some(Vec3::new(p.x, p.y, p.z))
}

/// Боковое направление `up × steer` по земле.
fn side_of(steer: Vec3) -> Vec3 {
    let side = Vec3::new(steer.z, 0.0, -steer.x);
    side / (side.length_squared() + EPS).sqrt()
}

/// Отталкивание от одного препятствия (`_CalcRepulsionForObstacle`). Коробка обзора объезжает то,
/// что впереди по ходу; коробка цели — то, что стоит на пути к цели. Притяжение к цели может
/// обнулиться, если машина уже влезла в препятствие или не успевает затормозить.
fn repulsion(me: &Me, ob: &Obstacle, my_box: (Vec3, Vec3, Quat), looking: bool, predicted: Vec3, guide: Vec3, attraction: &mut Vec3, av: &Avoidance) -> Vec3 {
    if !looking && attraction.length_squared() < 0.001 {
        return Vec3::ZERO;
    }
    let ob_predicted = ob.pos + ob.vel * av.prediction;
    let delta = me.pos - ob.pos;
    let flat_sq = delta.x * delta.x + delta.z * delta.z;
    let dist = delta.length() - (ob.radius + me.radius);
    let mut pd = predicted - ob_predicted;
    let pd_sq = pd.length_squared();
    let mut pdist = pd_sq.sqrt() - (ob.radius + me.radius);
    let steer = if looking { guide } else { *attraction };

    // Уже глубоко в шаре препятствия: забыть о цели и выбираться наружу, чуть забирая вбок.
    if !(pdist >= -2.0 && dist >= -1.0) && ob.cuboid.is_none() {
        *attraction = Vec3::ZERO;
        let push = pd / (pd_sq + EPS).sqrt() * av.repulsive;
        return side_of(steer) * push.length() * 0.1 + push;
    }
    let Some(contact) = touch(ob, my_box) else { return Vec3::ZERO };

    // Направление от препятствия к машине по земле, умноженное на направление руления.
    let flat = Vec3::new(delta.x, 0.0, delta.z) / (flat_sq + EPS).sqrt();
    let cross_y = flat.z * steer.x - steer.z * flat.x;
    if cross_y * cross_y < 0.001 {
        // Препятствие прямо по курсу: отталкиваться от ближнего из предсказанного места и касания.
        let from_contact = me.pos - contact;
        let contact_sq = from_contact.length_squared();
        if pd_sq > contact_sq {
            pd = from_contact;
            pdist = contact_sq.sqrt() - me.radius;
        }
        let mut rel = me.vel - ob.vel;
        if pd.length_squared() > 0.01 {
            rel = pd.normalize() * rel.length();
        }
        // Не успевает затормозить: цель побоку, рулить круче.
        let cannot_brake = rel.length_squared() * 0.050_968_397 > pdist;
        if cannot_brake {
            *attraction = Vec3::ZERO;
        }
        let falloff = 1.0 / (pdist * pdist).max(1.0);
        let push = pd.normalize_or_zero() * av.repulsive * falloff;
        let side_scale = if cannot_brake { 0.5 } else { 0.1 };
        return side_of(steer) * push.length() * side_scale + push;
    }

    // Вбок от направления руления. Коробка обзора уходит туда, куда уже тянет цель, иначе — на
    // ту сторону, где машина уже стоит относительно препятствия.
    let side = Vec3::new(steer.z * cross_y, 0.0, -cross_y * steer.x).normalize_or_zero();
    let attraction_side = attraction.normalize_or_zero().dot(side);
    let sign = if attraction.length_squared() > 0.000_1 && looking && attraction_side.abs() > 0.1 {
        if attraction_side < 0.0 { -1.0 } else { 1.0 }
    } else if side.x * delta.x + side.z * delta.z < 0.0 {
        -1.0
    } else {
        1.0
    };
    let swerve = side * sign * av.repulsive;
    if looking { swerve / pdist.max(1.0) } else { swerve }
}

/// Сила руления (`Vehicle::_CalcSteeringForce`): притяжение к точке плюс отталкивание от
/// препятствий в радиусе обзора; длина — не больше 1.
pub fn steering_force(me: &Me, obstacles: &[Obstacle], attraction: Vec3, path_point: Vec3, av: &Avoidance) -> Vec3 {
    let guide = if me.vel.length_squared() <= 1.0 { me.forward } else { me.vel };
    let predicted = me.pos + me.vel * av.prediction;
    // Препятствия, чей шар задевает шар обзора машины (`IntersectWithWorld`).
    let near: Vec<&Obstacle> = obstacles
        .iter()
        .filter(|o| o.owner != Some(me.key) && o.pos.distance_squared(me.pos) < (o.radius + me.look_radius).powi(2))
        .collect();
    let mut attraction = attraction;
    let mut sum = Vec3::ZERO;
    for looking in [true, false] {
        let my_box = look_box(me, looking, path_point, guide, av);
        for ob in &near {
            sum += repulsion(me, ob, my_box, looking, predicted, guide, &mut attraction, av);
        }
    }
    let force = sum + attraction;
    let len_sq = force.length_squared();
    force * len_sq.sqrt().min(1.0) / (len_sq + EPS).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me(vel: Vec3) -> Me {
        Me { pos: Vec3::ZERO, vel, forward: Vec3::Z, size: Vec3::new(2.0, 1.5, 4.0), radius: 2.5, look_radius: 200.0, key: 1 }
    }

    const AV: Avoidance = Avoidance { look_box: 100.0, target_box: 40.0, repulsive: 5.0, prediction: 0.2 };

    #[test]
    fn swerves_from_obstacle_ahead() {
        // Препятствие чуть правее курса: машина уходит влево (к −X), цель — далеко прямо.
        let ob = Obstacle { pos: Vec3::new(1.0, 0.0, 20.0), vel: Vec3::ZERO, radius: 2.5, cuboid: None, owner: None };
        let f = steering_force(&me(Vec3::Z * 10.0), &[ob], Vec3::Z, Vec3::Z * 200.0, &AV);
        assert!(f.x < -0.1, "{f:?}");
        // Своя машина себе не помеха; без препятствий — просто к цели.
        let own = Obstacle { owner: Some(1), ..ob };
        let f = steering_force(&me(Vec3::Z * 10.0), &[own], Vec3::Z, Vec3::Z * 200.0, &AV);
        assert!((f - Vec3::Z).length() < 1e-3, "{f:?}");
    }

    #[test]
    fn swerves_from_static_box() {
        let ob = load_box(Vec3::new(-1.0, 0.0, 30.0));
        let f = steering_force(&me(Vec3::Z * 10.0), &[ob], Vec3::Z, Vec3::Z * 200.0, &AV);
        assert!(f.x > 0.1, "{f:?}");
    }

    fn load_box(pos: Vec3) -> Obstacle {
        let half = Vec3::new(5.0, 3.0, 5.0);
        Obstacle { pos, vel: Vec3::ZERO, radius: half.length(), cuboid: Some((half, Quat::IDENTITY)), owner: None }
    }
}
