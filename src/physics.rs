//! Физика: мир rapier с рельефом и машина на лучевых колёсах.
//!
//! Оригинал держит колёса отдельными телами на шарнирах ODE; здесь корпус — одно твёрдое тело,
//! а каждое колесо — луч вниз с пружиной и силой сцепления в точке касания. Числа из прототипов
//! (масса, скорость, скорость руля, ход подвески) используются, остальное подобрано.

use crate::formats::gam;
use crate::game::Game;
use crate::level::{Level, Terrain, CELL};
use std::collections::{HashMap, HashSet};
use crate::vehicle::VehicleSpec;
use glam::{Mat4, Quat, Vec3};
use rapier3d::control::{DynamicRayCastVehicleController, WheelTuning};
use rapier3d::na::{DMatrix, Isometry3, Point3, Quaternion, Translation3, UnitQuaternion, Vector3};
use rapier3d::prelude::*;

pub use rapier3d::prelude::{ColliderHandle, RigidBodyHandle};

pub const STEP: f32 = 1.0 / 60.0;
/// Массы в прототипах заданы в условных единицах оригинала; во столько раз они легче килограммов.
const MASS_SCALE: f32 = 10.0;
/// Разгон на полном газу с места, м/с².
const ACCELERATION: f32 = 6.0;
const MAX_STEER: f32 = 0.6;
/// Замедление тормозами и накатом (без газа), м/с².
const BRAKING: f32 = 9.0;
const COASTING: f32 = 0.2;
/// Тормоз стоящей чужой машины: держит её на склоне, но от удара она откатывается.
const PARKED: f32 = 2.5;
/// Длина пружины в покое и её ход на единицу `SuspensionRange`.
const SUSPENSION_REST: f32 = 0.35;
const SUSPENSION_TRAVEL: f32 = 0.3;
/// На столько выше точки крепления начинается луч колеса. Луч, начатый под поверхностью,
/// её не находит, и колесо проваливается; запас спасает на ударах, ямах и крутых склонах.
const RAY_HEADROOM: f32 = 0.9;
/// Днище корпуса для столкновений — на столько радиусов колеса выше оси. Ниже работают только
/// колёса: с низким днищем машина садится носом и хвостом на любой бугор и вывешивает колёса.
const HULL_FLOOR: f32 = 0.25;
/// Сорванный объект легче, чем записано в прототипе: в оригинале дерево остаётся на шарнире
/// и просто отгибается, здесь оно свободное тело, и полная масса останавливала бы машину.
const BROKEN_MASS_SCALE: f32 = 1.5;
/// Доля скорости, которую машина сохраняет, сбив объект.
const BREAK_SPEED_KEEP: f32 = 0.88;

/// Ломаемый объект: стоит неподвижно, пока в него не въедут достаточно сильно.
struct BreakableBody {
    body: RigidBodyHandle,
    /// Номер расстановки в уровне — по нему рендер двигает модель.
    placement: usize,
    critical_energy: f32,
    broken: bool,
    /// Уничтожен выстрелом: тела в мире больше нет.
    removed: bool,
    /// Масса в единицах оригинала и разрушаем ли объект — для урона машине от удара о него.
    mass: f32,
    destroyable: bool,
}

/// Обо что ударился корпус машины.
#[derive(Clone, Copy)]
pub enum Obstacle {
    /// Рельеф, дорога, постройка, устоявший ломаемый объект: весь удар достаётся машине.
    Fixed,
    /// Другая машина: её коллайдер.
    Car(ColliderHandle),
    /// Свободное тело (обломок, сорванный объект): его масса в единицах оригинала; у
    /// разрушаемого объекта удар вдвое слабее.
    Loose(f32, bool),
}

/// Новое касание корпуса на этом шаге: чем, обо что и с какой скоростью сближения по нормали.
#[derive(Clone, Copy)]
pub struct Impact {
    pub collider: ColliderHandle,
    pub obstacle: Obstacle,
    pub speed: f32,
}

/// Во что попала пуля.
#[derive(Clone, Copy, PartialEq)]
pub enum Hit {
    /// Рельеф, дорога, обстановка без владельца.
    World,
    /// Твёрдая расстановка уровня (например, часть турели): её номер.
    Placement(usize),
    /// Ломаемый объект: номер расстановки и разрушаем ли он.
    Breakable(usize),
    /// Корпус машины.
    Car(ColliderHandle),
}

#[derive(Clone, Copy, Default)]
pub struct Input {
    /// 1 — газ вперёд, -1 — назад.
    pub throttle: f32,
    /// -1 — влево, 1 — вправо.
    pub steer: f32,
    pub handbrake: bool,
}

fn iso(pos: Vec3, rot: Quat) -> Isometry3<f32> {
    Isometry3::from_parts(Translation3::new(pos.x, pos.y, pos.z), UnitQuaternion::from_quaternion(Quaternion::new(rot.w, rot.x, rot.y, rot.z)))
}

pub struct Physics {
    gravity: Vector<Real>,
    params: IntegrationParameters,
    pipeline: PhysicsPipeline,
    islands: IslandManager,
    broad: DefaultBroadPhase,
    narrow: NarrowPhase,
    bodies: RigidBodySet,
    colliders: ColliderSet,
    impulse_joints: ImpulseJointSet,
    multibody_joints: MultibodyJointSet,
    ccd: CCDSolver,
    query: QueryPipeline,
    breakables: Vec<BreakableBody>,
    breakable_colliders: HashMap<ColliderHandle, usize>,
    /// Коллайдеры твёрдой обстановки -> номер расстановки.
    solid_colliders: HashMap<ColliderHandle, usize>,
    /// Пары, которые касались на прошлом шаге: удар считается один раз, в момент касания.
    touching: HashSet<(ColliderHandle, ColliderHandle)>,
    /// Удары корпусов машин за последний шаг.
    pub impacts: Vec<Impact>,
}

pub struct Car {
    body: RigidBodyHandle,
    /// Коробки корпуса: коллайдер и номер части машины, которую он изображает.
    colliders: Vec<(ColliderHandle, usize)>,
    /// Масса в единицах оригинала — в них же заданы пороги ломаемых объектов.
    game_mass: f32,
    controller: DynamicRayCastVehicleController,
    /// Точки крепления колёс и их рулевой множитель.
    wheels: Vec<(Mat4, f32)>,
    mass: f32,
    max_speed: f32,
    steering_speed: f32,
    steer: f32,
    /// Уничтожена: остов стоит на тормозе и не едет.
    pub dead: bool,
}

impl Car {
    pub fn body(&self) -> RigidBodyHandle {
        self.body
    }

    /// Часть машины, которой принадлежит коллайдер, если он её.
    pub fn part_of(&self, collider: ColliderHandle) -> Option<usize> {
        self.colliders.iter().find(|c| c.0 == collider).map(|c| c.1)
    }
}

impl Physics {
    pub fn new(terrain: &Terrain) -> Self {
        let mut colliders = ColliderSet::new();
        // Рельеф: строка матрицы идёт вдоль Z, столбец — вдоль X, как в displace.bin.
        let n = terrain.n;
        let heights = DMatrix::from_fn(n, n, |row, col| terrain.at(col, row));
        let size = (n - 1) as f32 * CELL;
        colliders.insert(
            ColliderBuilder::heightfield(heights, Vector3::new(size, 1.0, size))
                .translation(Vector3::new(size * 0.5, 0.0, size * 0.5))
                .friction(1.0),
        );
        let mut params = IntegrationParameters::default();
        params.dt = STEP;
        Self {
            gravity: Vector3::new(0.0, -9.81, 0.0),
            params,
            pipeline: PhysicsPipeline::new(),
            islands: IslandManager::new(),
            broad: DefaultBroadPhase::new(),
            narrow: NarrowPhase::new(),
            bodies: RigidBodySet::new(),
            colliders,
            impulse_joints: ImpulseJointSet::new(),
            multibody_joints: MultibodyJointSet::new(),
            ccd: CCDSolver::new(),
            query: QueryPipeline::new(),
            breakables: Vec::new(),
            breakable_colliders: HashMap::new(),
            solid_colliders: HashMap::new(),
            touching: HashSet::new(),
            impacts: Vec::new(),
        }
    }

    /// Твёрдая обстановка карты: постройки, камни, мосты. Берётся сетка столкновений модели,
    /// а если её нет — примитивы. Возвращает число поставленных тел.
    pub fn add_statics(&mut self, game: &Game, level: &Level) -> usize {
        let mut models: HashMap<&str, Option<gam::Model>> = HashMap::new();
        let mut count = 0;
        for (index, p) in level.placements.iter().enumerate().filter(|(_, p)| p.solid) {
            let model = models.entry(p.model.as_str()).or_insert_with(|| game.model_file(&p.model).and_then(|f| gam::Model::load(&f).ok()));
            let Some(model) = model else { continue };
            let place = iso(p.pos, p.rot);
            if let Some(mesh) = &model.collision {
                // Масштаб экземпляра запекается в вершины: у коллайдера своего масштаба нет.
                let points = mesh.points.iter().map(|v| Point3::new(v[0] * p.scale.x, v[1] * p.scale.y, v[2] * p.scale.z)).collect();
                let triangles = mesh.triangles.iter().map(|t| [t[0] as u32, t[1] as u32, t[2] as u32]).collect();
                let handle = self.colliders.insert(ColliderBuilder::trimesh(points, triangles).position(place).friction(0.8));
                self.solid_colliders.insert(handle, index);
                count += 1;
                continue;
            }
            if model.geoms.is_empty() {
                continue;
            }
            for geom in &model.geoms {
                let [x, y, z, w] = geom.rotation;
                let rot = Quat::from_xyzw(x, y, z, w);
                let rot = if rot.length_squared() > 1e-6 { rot.normalize() } else { Quat::IDENTITY };
                let local = iso(Vec3::from(geom.translation) * p.scale, rot);
                let s = Vec3::from(geom.sizes) * p.scale;
                let shape = match geom.kind {
                    gam::GEOM_SPHERE => ColliderBuilder::ball(s.x),
                    // Ось цилиндра в данных не подписана; берётся вертикальная — так стоят столбы.
                    gam::GEOM_CYLINDER => ColliderBuilder::cylinder(s.y * 0.5, s.x),
                    _ => ColliderBuilder::cuboid(s.x * 0.5, s.y * 0.5, s.z * 0.5),
                };
                let handle = self.colliders.insert(shape.position(place * local).friction(0.8));
                self.solid_colliders.insert(handle, index);
                count += 1;
            }
        }
        // Ломаемые объекты: коробка из прототипа, стоящая на земле. Отдельная группа столкновений —
        // чтобы камера не дёргалась от каждого дерева между ней и машиной.
        for (index, p) in level.placements.iter().enumerate() {
            let Some(b) = p.breakable else { continue };
            let body = self.bodies.insert(RigidBodyBuilder::fixed().position(iso(p.pos, p.rot)));
            let collider = ColliderBuilder::cuboid(b.size.x * 0.5, b.size.y * 0.5, b.size.z * 0.5)
                .translation(Vector3::new(0.0, b.size.y * 0.5, 0.0))
                .mass(b.mass * BROKEN_MASS_SCALE)
                .friction(0.7)
                .collision_groups(InteractionGroups::new(Group::GROUP_2, Group::ALL));
            let handle = self.colliders.insert_with_parent(collider, body, &mut self.bodies);
            self.breakable_colliders.insert(handle, self.breakables.len());
            self.breakables.push(BreakableBody { body, placement: index, critical_energy: b.critical_energy, broken: false, removed: false, mass: b.mass, destroyable: b.destroyable });
        }

        // Дороги и обрывы — той же геометрией, что на экране: в оригинале каждый кусок дороги
        // тоже отдельная сетка столкновений. Мосты из дорожных кусков держат машину именно так.
        for batch in &level.roads {
            if batch.indices.len() < 3 {
                continue;
            }
            let points = batch.vertices.iter().map(|v| Point3::new(v.pos[0], v.pos[1], v.pos[2])).collect();
            let triangles = batch.indices.chunks_exact(3).map(|t| [t[0] as u32, t[1] as u32, t[2] as u32]).collect();
            self.colliders.insert(ColliderBuilder::trimesh(points, triangles).friction(1.0));
            count += 1;
        }
        count
    }

    /// Расстояние от точки вдоль луча до первой преграды (рельеф, обстановка), не считая машины.
    pub fn ray_distance(&self, car: &Car, from: Vec3, dir: Vec3, max: f32) -> Option<f32> {
        let ray = Ray::new(Point3::new(from.x, from.y, from.z), Vector3::new(dir.x, dir.y, dir.z));
        self.query
            .cast_ray(
                &self.bodies,
                &self.colliders,
                &ray,
                max,
                true,
                QueryFilter::default().exclude_rigid_body(car.body).groups(InteractionGroups::new(Group::ALL, Group::ALL.difference(Group::GROUP_2))),
            )
            .map(|(_, toi)| toi)
    }

    /// Путь пули: расстояние до первой преграды и что это. Ломаемые объекты и машины пулю
    /// останавливают; машина стрелка (`shooter`) и его собственные расстановки (`own` — части
    /// стреляющей турели) — нет.
    pub fn bullet_ray(&self, shooter: Option<&Car>, own: &[usize], from: Vec3, dir: Vec3, max: f32) -> Option<(f32, Hit)> {
        let ray = Ray::new(Point3::new(from.x, from.y, from.z), Vector3::new(dir.x, dir.y, dir.z));
        let filter = match shooter {
            Some(car) => QueryFilter::default().exclude_rigid_body(car.body),
            None => QueryFilter::default(),
        };
        let not_own = |handle: ColliderHandle, _: &Collider| !self.solid_colliders.get(&handle).is_some_and(|p| own.contains(p));
        let filter = filter.predicate(&not_own);
        let (collider, distance) = self.query.cast_ray(&self.bodies, &self.colliders, &ray, max, true, filter)?;
        let hit = if let Some(&index) = self.breakable_colliders.get(&collider) {
            Hit::Breakable(self.breakables[index].placement)
        } else if let Some(&placement) = self.solid_colliders.get(&collider) {
            Hit::Placement(placement)
        } else if self.colliders[collider].parent().is_some_and(|b| self.bodies[b].is_dynamic()) {
            Hit::Car(collider)
        } else {
            Hit::World
        };
        Some((distance, hit))
    }

    /// Убрать из мира ломаемый объект, уничтоженный выстрелом.
    pub fn remove_breakable(&mut self, placement: usize) {
        let Some(b) = self.breakables.iter_mut().find(|b| b.placement == placement && !b.removed) else { return };
        b.removed = true;
        let body = b.body;
        self.bodies.remove(body, &mut self.islands, &mut self.colliders, &mut self.impulse_joints, &mut self.multibody_joints, true);
    }

    /// Гибель машины: её подбрасывает силой в `throw_coeff` весов на один шаг
    /// (`AddForce(0, mass * ThrowCoeff * g, 0)` оригинала), дальше это остов на тормозе.
    pub fn kill_car(&mut self, car: &mut Car, throw_coeff: f32) {
        if car.dead {
            return;
        }
        car.dead = true;
        let impulse = car.mass * throw_coeff * 9.81 * STEP;
        self.bodies[car.body].apply_impulse(Vector3::new(0.0, impulse, 0.0), true);
    }

    /// Колесо отлетело: эта опора машину больше не держит и не тормозит.
    pub fn drop_wheel(&mut self, car: &mut Car, wheel: usize) {
        if let Some(w) = car.controller.wheels_mut().get_mut(wheel) {
            w.max_suspension_force = 0.0;
            w.friction_slip = 0.0;
        }
    }

    /// Корпус разнесло взрывом: остова нет, тело остаётся на месте пустым и неподвижным.
    pub fn vanish_car(&mut self, car: &mut Car) {
        car.dead = true;
        for (handle, _) in car.colliders.drain(..) {
            self.colliders.remove(handle, &mut self.islands, &mut self.bodies, true);
        }
        for w in car.controller.wheels_mut() {
            w.max_suspension_force = 0.0;
            w.friction_slip = 0.0;
        }
        self.bodies[car.body].set_body_type(RigidBodyType::Fixed, true);
    }

    /// Толчок машине в единицах оригинала (`AddImpulse`).
    pub fn push_car(&mut self, body: RigidBodyHandle, impulse: Vec3) {
        let i = impulse * MASS_SCALE;
        if self.bodies[body].is_dynamic() {
            self.bodies[body].apply_impulse(Vector3::new(i.x, i.y, i.z), true);
        }
    }

    /// Сила в единицах оригинала, приложенная на один шаг в точке корпуса (`dBodyAddForceAtRelPos`).
    pub fn force_car_at(&mut self, body: RigidBodyHandle, force: Vec3, at: Vec3) {
        let body = &mut self.bodies[body];
        if !body.is_dynamic() {
            return;
        }
        let point = body.position() * Point3::new(at.x, at.y, at.z);
        let i = force * (STEP * MASS_SCALE);
        body.apply_impulse_at_point(Vector3::new(i.x, i.y, i.z), point, true);
    }

    /// Сопротивление воды: сила против скорости, в единицах оригинала.
    pub fn drag_car(&mut self, body: RigidBodyHandle, coeff: f32) {
        let body = &mut self.bodies[body];
        if body.is_dynamic() {
            let i = -*body.linvel() * (coeff * STEP * MASS_SCALE);
            body.apply_impulse(i, true);
        }
    }

    pub fn remove_body(&mut self, body: RigidBodyHandle) {
        self.bodies.remove(body, &mut self.islands, &mut self.colliders, &mut self.impulse_joints, &mut self.multibody_joints, true);
    }

    /// Что задевает шар: машины, ломаемые объекты, части турелей. Рельеф и постройки не в счёт.
    pub fn sphere_hits(&self, center: Vec3, radius: f32) -> Vec<Hit> {
        let mut hits = Vec::new();
        let at = Isometry3::translation(center.x, center.y, center.z);
        self.query.intersections_with_shape(&self.bodies, &self.colliders, &at, &Ball::new(radius), QueryFilter::default(), |collider| {
            if let Some(&index) = self.breakable_colliders.get(&collider) {
                if !self.breakables[index].removed {
                    hits.push(Hit::Breakable(self.breakables[index].placement));
                }
            } else if let Some(&placement) = self.solid_colliders.get(&collider) {
                hits.push(Hit::Placement(placement));
            } else if self.colliders[collider].parent().is_some_and(|b| self.bodies[b].is_dynamic()) {
                hits.push(Hit::Car(collider));
            }
            true
        });
        hits
    }

    /// Порог ломаемого объекта (`CriticalHitEnergy`), если он ещё стоит в мире.
    pub fn breakable_threshold(&self, placement: usize) -> Option<f32> {
        self.breakables.iter().find(|b| b.placement == placement && !b.removed).map(|b| b.critical_energy)
    }

    /// Часть оторвалась или взорвалась: её коробки на корпусе больше нет.
    pub fn detach_part(&mut self, car: &mut Car, part: usize) {
        for (handle, _) in car.colliders.iter().filter(|c| c.1 == part) {
            self.colliders.remove(*handle, &mut self.islands, &mut self.bodies, true);
        }
        car.colliders.retain(|c| c.1 != part);
    }

    /// Обломок — свободное тело-коробка, летящее с заданной скоростью. Камера и колёса его не
    /// замечают, как и ломаемые объекты.
    pub fn spawn_debris(&mut self, at: Mat4, half: Vec3, velocity: Vec3, spin: Vec3, mass: f32) -> RigidBodyHandle {
        let (_, rot, pos) = at.to_scale_rotation_translation();
        let body = self.bodies.insert(
            RigidBodyBuilder::dynamic()
                .position(iso(pos, rot))
                .linvel(Vector3::new(velocity.x, velocity.y, velocity.z))
                .angvel(Vector3::new(spin.x, spin.y, spin.z)),
        );
        let collider = ColliderBuilder::cuboid(half.x.max(0.1), half.y.max(0.1), half.z.max(0.1))
            .mass(mass.max(1.0))
            .friction(0.7)
            .collision_groups(InteractionGroups::new(Group::GROUP_2, Group::ALL));
        self.colliders.insert_with_parent(collider, body, &mut self.bodies);
        body
    }

    pub fn body_transform(&self, body: RigidBodyHandle) -> Mat4 {
        let iso = self.bodies[body].position();
        let (t, q) = (iso.translation.vector, iso.rotation.coords);
        Mat4::from_rotation_translation(Quat::from_xyzw(q.x, q.y, q.z, q.w), Vec3::new(t.x, t.y, t.z))
    }

    pub fn car_velocity(&self, car: &Car) -> Vec3 {
        let v = self.bodies[car.body].linvel();
        Vec3::new(v.x, v.y, v.z)
    }

    pub fn add_car(&mut self, spec: &VehicleSpec, pos: Vec3, rot: Quat) -> Car {
        let mass = spec.mass.max(10.0) * MASS_SCALE;
        // Распределение массы — ящик MassSize, сдвинутый на MassTranslation (обычно вниз).
        let s = spec.mass_size;
        let inertia = Vector3::new(s.y * s.y + s.z * s.z, s.x * s.x + s.z * s.z, s.x * s.x + s.y * s.y) * (mass / 12.0);
        let o = spec.mass_offset;
        let position = iso(pos, rot);
        let body = self.bodies.insert(
            RigidBodyBuilder::dynamic()
                .position(position)
                .additional_mass_properties(MassProperties::new(Point3::new(o.x, o.y + 0.6, o.z), mass, inertia))
                .linear_damping(0.05)
                .angular_damping(0.6)
                .ccd_enabled(true)
                .can_sleep(false),
        );
        // Корпус для столкновений — коробки шасси, кабины и кузова по габаритам моделей. Снизу
        // они подрезаны выше осей колёс: в стену и чужую машину корпус упирается, а землю не цепляет.
        let floor = spec.wheels.iter().map(|w| w.mount.w_axis.y + w.radius * HULL_FLOOR).fold(f32::MIN, f32::max);
        // Каждая часть — свой коллайдер: по нему видно, во что попала пуля.
        let mut boxes = Vec::new();
        for &(part, center, half) in &spec.hull {
            let (top, bottom) = (center.y + half.y, (center.y - half.y).max(floor));
            if top - bottom > 0.1 {
                let c = Vec3::new(center.x, (top + bottom) * 0.5, center.z);
                boxes.push((part, c, Vec3::new(half.x, (top - bottom) * 0.5, half.z)));
            }
        }
        if boxes.is_empty() {
            boxes.push((0, Vec3::new(0.0, 1.0, 0.0), Vec3::new(s.x * 0.33, 0.5, s.z * 0.4)));
        }
        let mut colliders = Vec::new();
        for (part, c, half) in boxes {
            let collider = ColliderBuilder::cuboid(half.x, half.y, half.z).translation(Vector3::new(c.x, c.y, c.z)).density(0.0).friction(0.3);
            colliders.push((self.colliders.insert_with_parent(collider, body, &mut self.bodies), part));
        }

        // Шары орудий ни с чем не сталкиваются (как датчики они замедляли шаг в 14 раз): пустая
        // маска столкновений, а лучи пуль и шары взрывов их всё равно находят.
        for &(part, c, radius) in &spec.gun_balls {
            let collider = ColliderBuilder::ball(radius)
                .translation(Vector3::new(c.x, c.y, c.z))
                .density(0.0)
                .collision_groups(InteractionGroups::new(Group::GROUP_3, Group::NONE));
            colliders.push((self.colliders.insert_with_parent(collider, body, &mut self.bodies), part));
        }

        let mut controller = DynamicRayCastVehicleController::new(body);
        controller.index_up_axis = 1;
        controller.index_forward_axis = 2;
        let mut wheels = Vec::new();
        for wheel in &spec.wheels {
            let mount = wheel.mount.w_axis.truncate();
            let tuning = WheelTuning {
                suspension_stiffness: 28.0,
                suspension_compression: 2.6,
                suspension_damping: 3.4,
                max_suspension_travel: SUSPENSION_TRAVEL * wheel.suspension_range,
                friction_slip: 2.2,
                // Потолок силы пружины — с запасом от веса машины: иначе тяжёлые садятся на днище.
                max_suspension_force: mass * 9.81 * 4.0 / spec.wheels.len() as f32,
                ..Default::default()
            };
            controller.add_wheel(
                Point3::new(mount.x, mount.y + SUSPENSION_REST + RAY_HEADROOM, mount.z),
                Vector3::new(0.0, -1.0, 0.0),
                Vector3::new(-1.0, 0.0, 0.0),
                SUSPENSION_REST + RAY_HEADROOM,
                wheel.radius,
                &tuning,
            );
            wheels.push((wheel.mount, wheel.steering));
        }
        Car { body, colliders, game_mass: spec.mass, controller, wheels, mass, max_speed: spec.max_speed / 3.6, steering_speed: spec.steering_speed, steer: 0.0, dead: false }
    }

    /// Один шаг длиной `STEP`: машина игрока слушается ввода, остальные стоят на тормозе.
    pub fn step(&mut self, car: &mut Car, input: Input, parked: &mut [&mut Car]) {
        let velocity = *self.bodies[car.body].linvel();
        let spin = *self.bodies[car.body].angvel();
        self.control(car, input, BRAKING);
        for other in parked.iter_mut() {
            self.control(other, Input { handbrake: true, ..Input::default() }, PARKED);
        }
        // Скорости тел до шага: по ним считается сила удара.
        let before: HashMap<RigidBodyHandle, (Vector3<f32>, Vector3<f32>, Point3<f32>)> = std::iter::once(&*car)
            .chain(parked.iter().map(|c| &**c))
            .map(|c| {
                let b = &self.bodies[c.body];
                (c.body, (*b.linvel(), *b.angvel(), *b.center_of_mass()))
            })
            .collect();
        self.advance(car, velocity, spin);
        self.collect_impacts(car, parked, &before);
    }

    /// Новые касания корпусов машин: скорость сближения по нормали берётся до шага.
    fn collect_impacts(&mut self, car: &Car, parked: &[&mut Car], before: &HashMap<RigidBodyHandle, (Vector3<f32>, Vector3<f32>, Point3<f32>)>) {
        self.impacts.clear();
        let mut touching = HashSet::new();
        let point_velocity = |body: Option<RigidBodyHandle>, point: &Point3<f32>| {
            body.and_then(|b| before.get(&b)).map_or(Vector3::zeros(), |(lin, ang, com)| lin + ang.cross(&(point - com)))
        };
        for c in std::iter::once(car).chain(parked.iter().map(|c| &**c)) {
            for &(own, _) in &c.colliders {
                for pair in self.narrow.contact_pairs_with(own) {
                    if !pair.has_any_active_contact {
                        continue;
                    }
                    let other = if pair.collider1 == own { pair.collider2 } else { pair.collider1 };
                    let key = if own.into_raw_parts() < other.into_raw_parts() { (own, other) } else { (other, own) };
                    if !touching.insert(key) || self.touching.contains(&key) {
                        continue;
                    }
                    let Some(manifold) = pair.manifolds.iter().find(|m| !m.points.is_empty()) else { continue };
                    let point = self.colliders[pair.collider1].position() * manifold.points[0].local_p1;
                    let other_body = self.colliders.get(other).and_then(|c| c.parent());
                    let closing = point_velocity(Some(c.body), &point) - point_velocity(other_body, &point);
                    let speed = closing.dot(&manifold.data.normal).abs();
                    let other_is_car = other_body.is_some_and(|b| before.contains_key(&b));
                    let obstacle = if other_is_car {
                        Obstacle::Car(other)
                    } else if let Some(&index) = self.breakable_colliders.get(&other) {
                        let b = &self.breakables[index];
                        if b.broken { Obstacle::Loose(b.mass, b.destroyable) } else { Obstacle::Fixed }
                    } else if let Some(body) = other_body.filter(|b| self.bodies[*b].is_dynamic()) {
                        Obstacle::Loose(self.bodies[body].mass() / MASS_SCALE, false)
                    } else {
                        Obstacle::Fixed
                    };
                    self.impacts.push(Impact { collider: own, obstacle, speed });
                    // Вторая машина получает свой удар от того же касания.
                    if other_is_car {
                        self.impacts.push(Impact { collider: other, obstacle: Obstacle::Car(own), speed });
                    }
                }
            }
        }
        self.touching = touching;
    }

    /// Масса машины в единицах оригинала.
    pub fn car_mass(&self, car: &Car) -> f32 {
        car.game_mass
    }

    /// Руль, тяга и тормоз одной машины; её колёса ищут опору.
    fn control(&mut self, car: &mut Car, input: Input, braking_power: f32) {
        // Остов не едет и не рулит — только стоит на тормозе.
        let (input, braking_power) = if car.dead { (Input { handbrake: true, ..Input::default() }, PARKED) } else { (input, braking_power) };
        let speed = {
            let body = &self.bodies[car.body];
            (body.rotation() * Vector3::z()).dot(body.linvel())
        };

        // Руль доворачивается со скоростью из прототипа и зажимается на большой скорости.
        let limit = MAX_STEER / (1.0 + speed.abs() / 14.0);
        let target = input.steer.clamp(-1.0, 1.0) * limit;
        let rate = car.steering_speed * 2.0 * STEP;
        car.steer += (target - car.steer).clamp(-rate, rate);

        // Газ против движения — это тормоз; тяга спадает к максимальной скорости.
        let throttle = input.throttle.clamp(-1.0, 1.0);
        let braking = (throttle > 0.0 && speed < -1.0) || (throttle < 0.0 && speed > 1.0);
        let top = if throttle >= 0.0 { car.max_speed } else { car.max_speed * 0.35 };
        let fade = (1.0 - (speed.abs() / top).powi(2)).clamp(0.0, 1.0);
        let engine = if braking { 0.0 } else { throttle * car.mass * ACCELERATION * fade / car.wheels.len() as f32 };
        // Тормоз колеса — предел импульса за шаг; сверху его всё равно ограничит сцепление.
        let slowing = if input.handbrake || braking {
            braking_power
        } else if throttle == 0.0 {
            COASTING
        } else {
            0.0
        };
        let brake = car.mass * slowing * STEP / car.wheels.len() as f32;

        for (wheel, (_, steering)) in car.controller.wheels_mut().iter_mut().zip(&car.wheels) {
            wheel.engine_force = engine;
            wheel.brake = brake;
            wheel.steering = car.steer * steering;
        }
        car.controller.update_vehicle(
            STEP,
            &mut self.bodies,
            &self.colliders,
            &self.query,
            // Колёса опираются только на неподвижное; на чужую машину они бы въезжали, как на трамплин.
            QueryFilter::exclude_dynamic().exclude_rigid_body(car.body),
        );
    }

    /// Шаг мира и разбор того, что машина игрока сбила.
    fn advance(&mut self, car: &Car, velocity: Vector3<f32>, spin: Vector3<f32>) {
        self.pipeline.step(
            &self.gravity,
            &self.params,
            &mut self.islands,
            &mut self.broad,
            &mut self.narrow,
            &mut self.bodies,
            &mut self.colliders,
            &mut self.impulse_joints,
            &mut self.multibody_joints,
            &mut self.ccd,
            Some(&mut self.query),
            &(),
            &(),
        );

        // Во что машина упёрлась на этом шаге. Удар сильнее порога срывает объект с места, и он
        // падает как обычное тело; машина при этом почти не теряет ход. Слабый удар её останавливает.
        let energy = 0.5 * car.game_mass * velocity.norm_squared();
        let mut hit = Vec::new();
        for (pair, own) in car.colliders.iter().flat_map(|c| self.narrow.contact_pairs_with(c.0).map(move |p| (p, c.0))) {
            if !pair.has_any_active_contact {
                continue;
            }
            let other = if pair.collider1 == own { pair.collider2 } else { pair.collider1 };
            if let Some(&index) = self.breakable_colliders.get(&other) {
                let b = &self.breakables[index];
                if !b.broken && !b.removed && b.critical_energy >= 0.0 && energy > b.critical_energy {
                    hit.push(index);
                }
            }
        }
        if !hit.is_empty() {
            for index in hit {
                let b = &mut self.breakables[index];
                b.broken = true;
                let body = &mut self.bodies[b.body];
                body.set_body_type(RigidBodyType::Dynamic, true);
                // Объект получает толчок по ходу машины.
                body.set_linvel(velocity * 0.6, true);
            }
            let body = &mut self.bodies[car.body];
            body.set_linvel(velocity * BREAK_SPEED_KEEP, true);
            body.set_angvel(spin, true);
        }
    }

    /// Сорванные объекты, которые ещё двигаются: номер расстановки и положение в мире.
    pub fn moving_breakables(&self) -> impl Iterator<Item = (usize, Mat4)> + '_ {
        self.breakables.iter().filter(|b| b.broken && !b.removed).filter_map(|b| {
            let body = &self.bodies[b.body];
            if body.is_sleeping() {
                return None;
            }
            let (t, q) = (body.translation(), body.rotation().coords);
            Some((b.placement, Mat4::from_rotation_translation(Quat::from_xyzw(q.x, q.y, q.z, q.w), Vec3::new(t.x, t.y, t.z))))
        })
    }

    pub fn broken_count(&self) -> usize {
        self.breakables.iter().filter(|b| b.broken).count()
    }

    /// Положение корпуса в мире.
    pub fn car_transform(&self, car: &Car) -> Mat4 {
        let iso = self.bodies[car.body].position();
        let (t, q) = (iso.translation.vector, iso.rotation.coords);
        Mat4::from_rotation_translation(Quat::from_xyzw(q.x, q.y, q.z, q.w), Vec3::new(t.x, t.y, t.z))
    }

    /// Скорость вдоль корпуса, м/с.
    pub fn car_speed(&self, car: &Car) -> f32 {
        let body = &self.bodies[car.body];
        (body.rotation() * Vector3::z()).dot(body.linvel())
    }

    /// Положения колёс в мире: ход подвески, поворот руля и вращение поверх точки крепления.
    pub fn wheel_transforms(&self, car: &Car) -> Vec<Mat4> {
        let chassis = self.car_transform(car);
        car.controller
            .wheels()
            .iter()
            .zip(&car.wheels)
            .map(|(wheel, (mount, _))| {
                let at = mount.w_axis.truncate();
                let drop = wheel.raycast_info().suspension_length - SUSPENSION_REST - RAY_HEADROOM;
                let mount_rot = Mat4::from_quat(Quat::from_mat4(mount));
                chassis
                    * Mat4::from_translation(Vec3::new(at.x, at.y - drop, at.z))
                    * Mat4::from_rotation_y(wheel.steering)
                    * Mat4::from_rotation_x(wheel.rotation)
                    * mount_rot
            })
            .collect()
    }

    pub fn wheels_on_ground(&self, car: &Car) -> usize {
        car.controller.wheels().iter().filter(|w| w.raycast_info().is_in_contact).count()
    }
}
