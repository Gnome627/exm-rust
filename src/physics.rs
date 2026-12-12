//! Физика: мир rapier с рельефом и машина на лучевых колёсах.
//!
//! Оригинал держит колёса отдельными телами на шарнирах ODE; здесь корпус — одно твёрдое тело,
//! а каждое колесо — луч вниз с пружиной и силой сцепления в точке касания. Числа из прототипов
//! (масса, скорость, скорость руля, ход подвески) используются, остальное подобрано.

use crate::formats::gam;
use crate::game::Game;
use crate::level::{Level, Terrain, CELL};
use std::collections::{HashMap, HashSet};
use crate::vehicle::{Engine, VehicleSpec};
#[path = "physics/distance.rs"]
mod distance;
mod pilot;
pub(crate) use pilot::{PilotHull, PilotVehicle};
#[path = "physics/unstuck.rs"]
mod unstuck;

/// Передаточные числа пяти передач (`Vehicle::GEAR_RATIOS`).
const GEAR_RATIOS: [f32; 5] = [4.0, 2.5, 1.5, 1.0, 0.7];
/// Руль игрока выворачивается на 45° (`view32.cpp`).
pub const FULL_STEER: f32 = 0.785_398_2;
/// Решение пользователя 03.12.2026: ручник даёт четверть полного момента колёсам без руления.
const HANDBRAKE: f32 = 0.25;
/// Решение пользователя 04.12.2026: поперечное сцепление колеса под ручником снижается вдвое.
/// 09.12.2026: подтюнил значение
const HANDBRAKE_SIDE_GRIP: f32 = 0.45;
/// Шаг ODE в оригинале — длина кадра; жёсткость подвески из CFM и ERP считается для такого шага.
const ODE_STEP: f32 = 1.0 / 60.0;
/// Текстура следа колеса по умолчанию (`skidTexName`, без записи в `config.cfg`).
const SKID_TEXTURE: &str = r"data\fx\protector.tga";
/// Затухание скорости и вращения всех тел мира, в долях за секунду (`dWorldSetDampingParameters`
/// оригинала: 0,1 и 0,3).
const LINEAR_DAMPING: f32 = 0.1;
const ANGULAR_DAMPING: f32 = 0.3;
/// Без топлива машина игрока едет не быстрее этого, м/с (`MaxSpeedWithNoFuel`).
pub const NO_FUEL_SPEED: f32 = 10.0 / 3.6;
use glam::{Mat4, Quat, Vec3};
use rapier3d::na::{DMatrix, Isometry3, Point3, Quaternion, Translation3, UnitQuaternion, Vector3};
use rapier3d::prelude::*;

pub use rapier3d::prelude::{ColliderHandle, ImpulseJointHandle, RigidBodyHandle};

pub const STEP: f32 = 1.0 / 60.0;
const ORIGINAL_GRAVITY: f32 = 9.81;

/// Решение пользователя 05.12.2026: ComRem удваивает ускорение свободного падения.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Gravity {
    #[default]
    ComRem,
    Original,
}

impl Gravity {
    pub fn acceleration(self) -> f32 {
        match self {
            Self::ComRem => 2.0 * ORIGINAL_GRAVITY,
            Self::Original => ORIGINAL_GRAVITY,
        }
    }
}
/// Массы в прототипах заданы в условных единицах оригинала; во столько раз они легче килограммов.
const MASS_SCALE: f32 = 10.0;
/// Днище корпуса для столкновений — на столько радиусов колеса выше оси. Ниже работают только
/// колёса: с низким днищем машина садится носом и хвостом на любой бугор и вывешивает колёса.
const HULL_FLOOR: f32 = 0.25;
/// Клетка, на которые режутся сетки дорог для столкновений, м.
const ROAD_CELL: f32 = 128.0;

/// Ломаемый объект: стоит неподвижно, пока в него не въедут достаточно сильно. Целый — это
/// коллайдеры на теле «мир»; сорванный получает своё подвижное тело, и они переходят на него.
/// Машина на шаге для разбора ударов о ломаемые объекты: её тело, корпус с колёсами, масса и скорости до шага.
struct Ram {
    body: RigidBodyHandle,
    colliders: Vec<ColliderHandle>,
    mass: f32,
    velocity: Vector3<f32>,
    spin: Vector3<f32>,
}

struct BreakableBody {
    body: Option<RigidBodyHandle>,
    /// Формы столкновений: геомы модели, а без них — коробка `Size` прототипа.
    colliders: Vec<ColliderHandle>,
    /// Место расстановки (начало модели — на земле) и половины коробки `Size` (по ней масса и инерция).
    place: Isometry3<f32>,
    half: Vector3<f32>,
    /// Высота шарнира сорванного над землёй — половина толщины первой формы (`GetBounds`).
    hinge: f32,
    /// Формы — геомы модели (`GEOM_TYPE_FROM_MODEL`, правка CR), а не коробка `Size`: от этого зависит инерция.
    model_shapes: bool,
    /// Номер расстановки в уровне — по нему рендер двигает модель.
    placement: usize,
    critical_energy: f32,
    broken: bool,
    /// Уничтожен выстрелом: тела в мире больше нет.
    removed: bool,
    /// Масса в единицах оригинала и разрушаем ли объект — для урона машине от удара о него.
    mass: f32,
    destroyable: bool,
    /// Радиус препятствия для ИИ.
    radius: f32,
    /// Шарнир сорванного неуничтожимого объекта у основания (`SetJointAnchor`) и шаги с срыва.
    joint: Option<ImpulseJointHandle>,
    loose_steps: u32,
}

/// Касание колеса с рельефом или дорогой на этом шаге (`CollideWheelAndLandscape`, `CollideWheelAndAsphalt`).
pub struct WheelTouch {
    pub wheel: usize,
    pub braking: bool,
    /// Тип колеса для брызг (`EffectType`).
    pub effect_type: String,
    pub point: Vec3,
    /// Нормаль касания — вверх от земли.
    pub normal: Vec3,
    /// Дорога (у оригинала — брызги типа 1000), иначе рельеф.
    pub road: bool,
    /// Скорость колеса и разница скорости обода с ней (`GetRimSpeed` − `GetSpeed`): скольжение.
    pub velocity: Vec3,
    pub slip: f32,
    /// Для следа (`TraceSkid`): почва под касанием (номер текстуры следа, `trace_textures`), ось колеса в мире
    /// (`Wheel::GetDirection`), его радиус и ширина (`GetWidth`).
    pub soil: u16,
    pub axle: Vec3,
    pub radius: f32,
    pub width: f32,
}

/// Касание земли коробкой корпуса машины (приминание травы любой частью, №193).
#[derive(Debug)]
pub struct HullTouch {
    /// Номер точки касания (по коробке и точке многообразия) — стабильный ключ следа в траве.
    pub spot: usize,
    pub point: Vec3,
    /// Скорость корпуса, м/с.
    pub velocity: Vec3,
    /// Поперечник коробки поперёк хода, м.
    pub width: f32,
}

/// Ход машины для пересборки (`Physics::motion`).
pub struct Motion {
    own_velocity: Option<Vec3>,
    lin: Vector3<f32>,
    ang: Vector3<f32>,
    wheels: Vec<Option<(Isometry3<f32>, Vector3<f32>, Vector3<f32>, Vec3, f32)>>,
    gear: usize,
    rpm: f32,
    avg_rpm: f32,
    recent_rpm: std::collections::VecDeque<f32>,
}

/// Ход машины в сейве (`Runtime` машины: `LinearVelocity`, `AngularVelocity`, `CurrentGear`, `EngineRPM`; колёса —
/// `Wheels/WheelInfo/Wheel`: место, поворот, скорости). Скорости — мировые, как `dBodyGetLinearVel`/`AngularVel`.
#[derive(Clone, Debug, Default)]
pub struct SavedMotion {
    pub lin: Vec3,
    pub ang: Vec3,
    pub wheels: Vec<Option<(Vec3, Quat, Vec3, Vec3)>>,
    pub gear: Option<usize>,
    pub rpm: Option<f32>,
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
    /// Точка и нормаль касания (`DamageInfo::hitPos`, `hitDir` удара).
    pub point: glam::Vec3,
    pub normal: glam::Vec3,
    /// Середина всех точек касания: у коробки корпуса о стену первая точка — её угол (у крыши, мимо модели), середина —
    /// середина задетой грани. Для вмятин (`deform.rs`, issue #73), у оригинала их нет.
    pub middle: glam::Vec3,
    /// Скорость движения вдоль поверхности в момент удара (для формы вмятины).
    pub slide: glam::Vec3,
    /// Неподвижная преграда — что это (для эффекта удара), и ломаемый объект — его расстановка.
    pub surface: Surface,
    pub breakable: Option<usize>,
}

/// Неподвижная преграда: рельеф, дорога, постройка.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Land,
    Road,
    Statics,
}

/// Во что попала пуля.
#[derive(Clone, Copy, PartialEq)]
pub enum Hit {
    ScriptedBreakable(i32),
    /// Рельеф, дорога, обстановка без владельца.
    World(Surface),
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
    /// `m_bAutoBrake` (`SetThrottle(x, true)`): педаль против хода и стоящая без газа машина тормозят.
    pub auto_brake: bool,
}

/// Шаг руля (`Vehicle::_KeepSteer`): к цели со скоростью руля, к середине — быстрее, чем дальше вывернут. Знаки — с
/// допуском, у руля на цели знак 0: шаг, у которого знак «до» или «после» ноль либо меняется, встаёт на цель. С
/// `f32::signum` (у нуля +1) руль в покое дёргался через шаг на шаг вправо, и машину на прямой уводило вправо.
fn keep_steer(current: f32, target: f32, speed: f32) -> f32 {
    let sign = |x: f32| if x > 0.000_001 { 1 } else if x >= -0.000_001 { 0 } else { -1 };
    let speed = if (target - current) * current < -0.000_001 { speed * (current.abs() * 2.0 + 1.0) } else { speed };
    let dir = if target - current >= 0.0 { 1.0 } else { -1.0 };
    let next = current + dir * speed * STEP;
    if sign(next - target) * sign(current - target) <= 0 { target } else { next }
}

/// Годен ли луч для parry (№280). `clip_aabb_line` parry 0.17 (луч по рельефу — всегда, по коробке — с нормалью) не
/// выходит ни одной проверкой, если начало внутри коробки, а направление нулевое, или в числах NaN, или пересечения
/// уходят в бесконечность (огромные координаты): сторона входа остаётся 0, индекс −1 — паника «Matrix index out of
/// bounds» (`clip_aabb_line.rs:141`). Нулевое направление даёт `normalize_or_zero()`; начало внутри коробки рельефа —
/// любая точка над низиной ниже высшей горы карты. У ODE оригинала такой луч ничего не находит — так и здесь. Первый
/// плохой луч запуска пишется в `exm_crash.log` (в stderr — тоже), со стеком: по нему искать, откуда он.
fn ray_ok(ray: &Ray, max: f32) -> bool {
    const FAR: f32 = 1.0e9;
    let ok = ray.origin.coords.iter().all(|v| v.is_finite() && v.abs() < FAR) && ray.dir.iter().all(|v| v.is_finite()) && ray.dir.norm_squared() > 1.0e-12 && !max.is_nan();
    if !ok {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            use std::io::Write;
            let text = format!("=== физика: плохой луч из {:?} по {:?} (до {max}) пропущен (№280)\n{}\n", ray.origin.coords, ray.dir, std::backtrace::Backtrace::force_capture());
            eprintln!("{text}");
            if !cfg!(test) {
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open("exm_crash.log") {
                    let _ = writeln!(f, "{text}");
                }
            }
        });
    }
    ok
}

fn iso(pos: Vec3, rot: Quat) -> Isometry3<f32> {
    Isometry3::from_parts(Translation3::new(pos.x, pos.y, pos.z), UnitQuaternion::from_quaternion(Quaternion::new(rot.w, rot.x, rot.y, rot.z)))
}

/// Масса коллайдеров неподвижного мира — готовая нулевая: иначе при каждой смене набора коллайдеров тела «мир» (сорвано
/// дерево, скрипт поставил модель, старт карты) rapier пересчитывал массу всех его 24 тысяч коллайдеров по форме, у
/// сеток дорог — интегралами по треугольникам: 25–30 мс на шаг. Ломаемым она тоже нулевая, как была плотность 0.
const NO_MASS: MassProperties = MassProperties { local_com: Point3::new(0.0, 0.0, 0.0), inv_mass: 0.0, inv_principal_inertia_sqrt: Vector3::new(0.0, 0.0, 0.0), principal_inertia_local_frame: UnitQuaternion::new_unchecked(Quaternion::new(1.0, 0.0, 0.0, 0.0)) };

/// Коробки коллайдеров неподвижного мира (тело неподвижное или его нет) — для неподвижного дерева запросов.
struct FixedAabbs<'a> {
    bodies: &'a RigidBodySet,
    colliders: &'a ColliderSet,
    /// Тело невидимых стен игрока: лучам и поиску земли их не видно.
    pass: Option<RigidBodyHandle>,
}

impl rapier3d::parry::partitioning::QbvhDataGenerator<ColliderHandle> for FixedAabbs<'_> {
    fn size_hint(&self) -> usize {
        self.colliders.len()
    }

    fn for_each(&mut self, mut f: impl FnMut(ColliderHandle, Aabb)) {
        for (h, co) in self.colliders.iter_enabled() {
            if co.parent() != self.pass && co.parent().is_none_or(|b| self.bodies.get(b).is_none_or(|rb| rb.is_fixed())) {
                f(h, co.compute_aabb());
            }
        }
    }
}

/// Коробки коллайдеров подвижных тел (машины, колёса, обломки, ящики, куклы) — их дерево строится каждый шаг.
struct MovingAabbs<'a> {
    bodies: &'a RigidBodySet,
    colliders: &'a ColliderSet,
}

impl rapier3d::parry::partitioning::QbvhDataGenerator<ColliderHandle> for MovingAabbs<'_> {
    fn size_hint(&self) -> usize {
        64
    }

    fn for_each(&mut self, mut f: impl FnMut(ColliderHandle, Aabb)) {
        for (_, rb) in self.bodies.iter().filter(|(_, rb)| !rb.is_fixed() && rb.is_enabled()) {
            for &h in rb.colliders() {
                if let Some(co) = self.colliders.get(h).filter(|c| c.is_enabled()) {
                    f(h, co.compute_aabb());
                }
            }
        }
    }
}

pub struct Physics {
    pub(crate) impact_min_speed: f32,
    /// Неподвижное тело, на котором висит вся обстановка.
    world_body: RigidBodyHandle,
    /// Положения подвижных тел до последнего шага и доля шага, на которую кадр отстаёт от физики (`Some` — пока кадр
    /// рисуется): шаги фиксированные, а кадры приходят с частотой монитора, и без этого на мониторе не 60 Гц тела и
    /// камера шли рывками — одни кадры получали шаг, другие нет.
    prev_poses: HashMap<RigidBodyHandle, Isometry3<f32>>,
    pub render_alpha: Option<f32>,
    /// Колёса машин по телу корпуса (`Vehicle::m_wheels`); снятое колесо — `None`.
    car_wheels: HashMap<RigidBodyHandle, Vec<Option<WheelBody>>>,
    own_updates: HashMap<RigidBodyHandle, distance::OwnUpdate>,
    /// Оси колёс в мире на этом шаге — обработчику контакта колеса.
    wheel_axles: HashMap<ColliderHandle, Vector3<f32>>,
    wheel_owners: HashMap<ColliderHandle, RigidBodyHandle>,
    /// Масло, турбо и боковое сцепление под ручником. Колёса с обычным сцеплением здесь не лежат.
    wheel_grip: HashMap<ColliderHandle, WheelGrip>,
    /// Пространство машины по телу (корпус, колёса, прицеп): внутри него столкновений нет.
    spaces: HashMap<RigidBodyHandle, RigidBodyHandle>,
    /// Тела, которые касаются только неподвижного мира (№286: остовы и ящики в сети — их места у игроков расходятся,
    /// и машина билась о то, чего у другого нет): машины и прочее подвижное проходят сквозь них.
    passable: HashSet<RigidBodyHandle>,
    /// Прицеп по телу тягача (`m_trailerObjId`): прицеп — ребёнок тягача и переезжает вместе с ним.
    tows: HashMap<RigidBodyHandle, RigidBodyHandle>,
    /// Замер шага (`EXM_PROFILE`): колёса и управление, шаг мира rapier, разбор ударов, секунды.
    pub prof: [f64; 3],
    gravity: Vector<Real>,
    params: IntegrationParameters,
    pipeline: PhysicsPipeline,
    islands: IslandManager,
    broad: crate::broad::GridBroadPhase,
    narrow: NarrowPhase,
    bodies: RigidBodySet,
    colliders: ColliderSet,
    impulse_joints: ImpulseJointSet,
    multibody_joints: MultibodyJointSet,
    ccd: CCDSolver,
    /// Деревья запросов (лучи, шары): неподвижный мир и подвижные тела отдельно. Одно общее дерево rapier обновлял по
    /// шагам частично, оно портилось от движущихся машин, и его приходилось раз в секунду строить заново — на `r1m3`
    /// это 5 мс ступенькой каждую секунду. Неподвижное строится, только когда неподвижный мир сменился (подпись
    /// `static_sig`: число его коллайдеров и счётчик `static_version`); подвижное — каждый шаг, оно маленькое.
    query: QueryPipeline,
    query_moving: QueryPipeline,
    static_version: u64,
    static_sig: (usize, u64),
    /// Шагов мира с начала.
    advances: u64,
    breakables: Vec<BreakableBody>,
    /// Сорванные на последних шагах (номера расстановок), пока бой их не забрал.
    broken_now: Vec<(usize, bool)>,
    breakable_colliders: HashMap<ColliderHandle, usize>,
    scripted_breakable_colliders: HashMap<ColliderHandle, (i32, f32, bool)>,
    scripted_rams: Vec<i32>,
    /// Сорванные на шарнире у основания (№251): тело → ось шарнира в мире и радиус «стопы» вокруг неё (`Hooks::pivots`).
    breakable_pivots: HashMap<RigidBodyHandle, (Point3<f32>, f32)>,
    /// Коллайдеры твёрдой обстановки -> номер расстановки.
    solid_colliders: HashMap<ColliderHandle, usize>,
    /// Коллайдеры моделей городов -> `NumCollisionLayersBelowVehicle` прототипа (`ground_for_vehicle`).
    town_layers: HashMap<ColliderHandle, u32>,
    /// Удары корпусов машин за последний шаг.
    pub impacts: Vec<Impact>,
    /// Коллайдер рельефа и коллайдеры дорог: колесо на дороге держится как на асфальте.
    terrain: Option<ColliderHandle>,
    roads: HashSet<ColliderHandle>,
    /// Высоты рельефа: тело машины, ушедшее серединой под поверхность, heightfield уже не видит (`unbury`).
    ground: Terrain,
    water_surface: Option<crate::level::Water>,
    /// Грунт под колесом: трение и сопротивление качению по ячейкам карты тайлов
    /// (`data/tiles/TilesProps.xml`).
    soil: Vec<(f32, f32)>,
    /// Брызги грунта клеток почвы: номер в `splash_names`.
    soil_splash: Vec<u16>,
    splash_names: Vec<String>,
    /// Почва для следов колёс (`SoilProps::m_idx`): у клетки — номер текстуры тайла в палитре карты, у дороги — номер
    /// после палитры по текстуре следа набора (`_InitWheelTraces`); текстура следа по номеру.
    soil_tile: Vec<u16>,
    road_soil: HashMap<ColliderHandle, u16>,
    pub trace_textures: Vec<String>,
    soil_side: usize,
    soil_cell: f32,
    /// Группировка тела каждой машины и тела боссов: части босса своих не задевают (`CollideBoss03PartAndVehiclePart`).
    belongs: HashMap<RigidBodyHandle, i32>,
    flyers: HashSet<RigidBodyHandle>,
    /// Неподвижное тело невидимых стен `player_passmap.bin` (`GeomObjectPassCell`): держат только машину игрока.
    pass_body: Option<RigidBodyHandle>,
    /// Ломаемые объекты расстановки, которые при постановке сели на землю не там, где записаны: рендер двигает их модели.
    pub grounded: Vec<usize>,
}

/// Геомы модели (`GetCollisionInfoByServerHandle`) формами rapier в осях модели, с масштабом экземпляра.
fn breakable_shapes(model: Option<&gam::Model>, scale: Vec3, half: Vec3) -> (Vec<(SharedShape, Isometry3<f32>)>, bool) {
    let shapes = model.map_or_else(Vec::new, |m| geom_shapes(m, scale));
    if shapes.is_empty() {
        (vec![(SharedShape::cuboid(half.x, half.y, half.z), Isometry3::translation(0.0, half.y, 0.0))], false)
    } else {
        (shapes, true)
    }
}

fn geom_shapes(model: &gam::Model, scale: Vec3) -> Vec<(SharedShape, Isometry3<f32>)> {
    model
        .geoms
        .iter()
        .map(|geom| {
            let [x, y, z, w] = geom.rotation;
            let r = Quat::from_xyzw(x, y, z, w);
            let r = if r.length_squared() > 1e-6 { r.normalize() } else { Quat::IDENTITY };
            let local = iso(Vec3::from(geom.translation) * scale, r);
            let s = Vec3::from(geom.sizes) * scale;
            let shape = match geom.kind {
                gam::GEOM_SPHERE => SharedShape::ball(s.x),
                // `dCreateCCylinder` — капсула: радиус и длина без полусфер, ось повёрнута с Z на «вверх» модели.
                gam::GEOM_CYLINDER => SharedShape::capsule_y(s.y * 0.5, s.x),
                _ => SharedShape::cuboid(s.x * 0.5, s.y * 0.5, s.z * 0.5),
            };
            (shape, local)
        })
        .collect()
}

/// Фильтр пар столкновений для боссов: тело босса и машина его группировки друг друга не задевают; прочее — как
/// у rapier без фильтра (два неподвижных или кинематических тела не сталкиваются).
struct Hooks<'a> {
    belongs: &'a HashMap<RigidBodyHandle, i32>,
    /// Пространство машины (`ComplexPhysicObj::m_spaceId`) по телу: корпус, колёса, прицеп с его колёсами — в одном, и
    /// друг с другом их геометрии не сталкиваются.
    spaces: &'a HashMap<RigidBodyHandle, RigidBodyHandle>,
    flyers: &'a HashSet<RigidBodyHandle>,
    passable: &'a HashSet<RigidBodyHandle>,
    /// Оси колёс в мире на этом шаге (`Wheel::GetDirection`) по коллайдеру колеса.
    wheel_axles: &'a HashMap<ColliderHandle, Vector3<f32>>,
    wheel_grip: &'a HashMap<ColliderHandle, WheelGrip>,
    terrain: Option<ColliderHandle>,
    soil: &'a [(f32, f32)],
    soil_side: usize,
    soil_cell: f32,
    /// Тело невидимых стен и коллайдеры машины игрока (корпус и колёса) на этом шаге.
    pass_body: Option<RigidBodyHandle>,
    player: &'a [ColliderHandle],
    /// Сорванные ломаемые на шарнире: ось и радиус «стопы» (`Physics::breakable_pivots`).
    pivots: &'a HashMap<RigidBodyHandle, (Point3<f32>, f32)>,
}

impl Hooks<'_> {
    fn is_wall_pair(&self, b1: Option<RigidBodyHandle>, b2: Option<RigidBodyHandle>) -> bool {
        self.pass_body.is_some() && (b1 == self.pass_body || b2 == self.pass_body)
    }
}

impl PhysicsHooks for Hooks<'_> {
    fn filter_contact_pair(&self, c: &PairFilterContext) -> Option<SolverFlags> {
        // `CollideVehicleAndPassCell`: стена держит только машину игрока.
        if self.is_wall_pair(c.rigid_body1, c.rigid_body2) {
            let other = if c.rigid_body1 == self.pass_body { c.collider2 } else { c.collider1 };
            return self.player.contains(&other).then_some(SolverFlags::COMPUTE_IMPULSES);
        }
        let dynamic = |b: Option<RigidBodyHandle>| b.is_some_and(|b| c.bodies[b].is_dynamic());
        if !dynamic(c.rigid_body1) && !dynamic(c.rigid_body2) {
            return None;
        }
        if let (Some(a), Some(b)) = (c.rigid_body1, c.rigid_body2) {
            // Проходимое (№286) — только с неподвижным миром: оба подвижны или кинематичны — касания нет.
            if (self.passable.contains(&a) || self.passable.contains(&b)) && !c.bodies[a].is_fixed() && !c.bodies[b].is_fixed() {
                return None;
            }
            if self.spaces.get(&a).is_some_and(|x| self.spaces.get(&b) == Some(x)) {
                return None;
            }
            let flyer = self.flyers.contains(&a) || self.flyers.contains(&b);
            if flyer && self.belongs.get(&a).is_some_and(|x| self.belongs.get(&b) == Some(x)) {
                return None;
            }
        }
        Some(SolverFlags::COMPUTE_IMPULSES)
    }

    /// `CollideWheelDefault`, `CollideWheelAndLandscape`: трение шины — коробкой ODE (`dContactApprox1 | dContactMu2 |
    /// dContactFDir1`): вдоль хода (`fdir1` — поперёк оси колеса в плоскости касания) коэффициент грунта (`mu`), вдоль
    /// оси — в полтора раза больше (`mu2`). Грунт — тайл рельефа под точкой касания (`SoilProps::m_friction`); дорога и
    /// постройки — 1.
    fn modify_solver_contacts(&self, c: &mut ContactModificationContext) {
        // Стена только отталкивает вбок: касания с вертикальной долей нормали отброшены — полом она не служит. Трение
        // `PlayerPassMapUnpassableMu` (0,3), без второго направления (`mu2 = 0`, `dContactApprox1`).
        if self.is_wall_pair(c.rigid_body1, c.rigid_body2) {
            if c.normal.y.abs() > 0.001 {
                c.solver_contacts.clear();
                return;
            }
            for sc in c.solver_contacts.iter_mut() {
                sc.friction = 0.3;
                sc.friction2 = 0.0;
                sc.restitution = 0.0;
            }
            return;
        }
        // Сорванное дерево или столб на шарнире у основания (№251). Шарнир — на половине толщины ствола над землёй
        // (`SetJointAnchor`), и низ ствола при наклоне уходит в землю. У оригинала шарнир мягкий (ERP мира 0,1,
        // CFM 1e-4 — `dWorldSetERP`, `dWorldSetCFM`; своих ERP/CFM у оси нет) и уступает земле; жёсткий шарнир rapier с
        // ней боролся — дерево застревало стоя и билось со скоростью верхушки до 70 м/с, а провода на столбах трепало.
        // Повторить мягкость оси нельзя: в rapier 0.22 она общая на мир (колёса, куклы), а пружина по формуле ODE
        // возвращала дерево стоймя. Поэтому касания с неподвижным миром у самой оси (ближе нижних углов форм —
        // «стопы») гасятся: их у оригинала поглощает шарнир; крона и ствол дальше от оси ложатся на землю как прежде.
        for (body, other) in [(c.rigid_body1, c.rigid_body2), (c.rigid_body2, c.rigid_body1)] {
            let Some(&(pivot, foot)) = body.and_then(|b| self.pivots.get(&b)) else { continue };
            if other.map_or(true, |o| !c.bodies[o].is_dynamic()) {
                c.solver_contacts.retain(|sc| (sc.point - pivot).norm() > foot);
            }
        }
        // Рельеф выталкивает только вверх, как рельеф ODE оригинала (нормаль — нормаль поверхности, глубина — под
        // высотой). Треугольники heightfield двусторонние: тело, чья середина ушла под поверхность, rapier толкал вниз,
        // и машина, поставленная частично в землю, проваливалась. Нормаль касания смотрит от первого коллайдера ко второму.
        let side = if Some(c.collider1) == self.terrain { 1.0 } else if Some(c.collider2) == self.terrain { -1.0 } else { 0.0 };
        if c.normal.y * side < 0.0 {
            *c.normal = -*c.normal;
        }
        let (axle, other) = match (self.wheel_axles.get(&c.collider1), self.wheel_axles.get(&c.collider2)) {
            (Some(a), _) => (*a, c.collider2),
            (_, Some(a)) => (*a, c.collider1),
            _ => return,
        };
        let dir = c.normal.cross(&axle);
        if dir.norm_squared() < 1e-12 {
            return;
        }
        let dir = dir.normalize();
        let on_land = Some(other) == self.terrain && self.soil_side > 0;
        // `CollideWheelAndLandscape`, `CollideWheelAndAsphalt`: в масле `mu = mu2 = 0` на любой опоре, турбо умножает
        // только сцепление с грунтом.
        let wheel = if self.wheel_axles.contains_key(&c.collider1) { c.collider1 } else { c.collider2 };
        let grip = self.wheel_grip.get(&wheel).copied().unwrap_or(WheelGrip::NORMAL);
        for sc in c.solver_contacts.iter_mut() {
            let mu = if grip.oil {
                0.0
            } else if on_land {
                let (col, row) = ((sc.point.x / self.soil_cell + 0.5) as usize, (sc.point.z / self.soil_cell + 0.5) as usize);
                self.soil.get(row.min(self.soil_side - 1) * self.soil_side + col.min(self.soil_side - 1)).map_or(1.0, |s| s.0) * grip.turbo
            } else {
                1.0
            };
            sc.friction = mu;
            sc.friction2 = mu * grip.side;
            sc.friction_dir = dir;
        }
    }
}

/// Колесо — шар на шарнире (`Wheel`, `Wheel::AttachToPhysicObj`: `Hinge2`): по осям корпуса X и Z оно стоит на месте
/// крепления (`Vehicle::_AdjustWheel` каждый шаг), вдоль «вверх» корпуса ходит на пружине подвески (`SuspensionCFM`,
/// `SuspensionERP`), руль поворачивает его вокруг «вверх» (`_TurnWheelByAngle`), вокруг своей оси оно крутится
/// свободно, а мотор (`dParamVel2`, `dParamFMax2`) гонит его к оборотам двигателя.
///
/// Шарнир — звено многозвенной связи rapier (корпус — корень, колёса — звенья): запертые оси не догоняются
/// решателем, а исключены из движения совсем, и связь держится при любом соотношении масс и плеч. Шарниры-ограничения
/// при колесе на плече 120 м и корпусе с почти нулевой инерцией (`HQVehicle01` ARMADA) раскачивались и разносили
/// машину (№270). У замороженной машины (`set_body_updating`) шарнира нет — `None`.
struct WheelBody {
    body: RigidBodyHandle,
    collider: ColliderHandle,
    joint: Option<MultibodyJointHandle>,
    /// Шарнир колеса — им колесо снова крепится после заморозки.
    data: GenericJoint,
    /// Точка крепления и поворот модели колеса в осях машины (`m_initialPos`, `m_initialRot`).
    mount: Mat4,
    /// Изменение схождения от смятия рамы, в радианах.
    toe: f32,
}

#[derive(Clone, Copy, PartialEq)]
struct WheelGrip {
    oil: bool,
    turbo: f32,
    side: f32,
}

impl WheelGrip {
    // 09.12.2026: подтюнил значения для исправления чрезмерного скольжения
    const NORMAL: Self = Self { oil: false, turbo: 1.0, side: 1.25 };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BrakeHold {
    Off,
    Parking,
    Handbrake,
}

pub struct Car {
    body: RigidBodyHandle,
    /// Коробки корпуса: коллайдер и номер части машины, которую он изображает.
    colliders: Vec<(ColliderHandle, usize)>,
    /// Масса в единицах оригинала — в них же заданы пороги ломаемых объектов.
    game_mass: f32,
    hover_without_wheels: f32,
    /// Точки крепления колёс и их рулевой множитель.
    wheels: Vec<(Mat4, f32)>,
    mass: f32,
    steering_speed: f32,
    steer: f32,
    requested_steer: f32,
    script_steer: Option<f32>,
    /// Уничтожена: остов стоит на тормозе и не едет.
    pub dead: bool,
    engine: Engine,
    /// Предельная скорость по колёсам, м/с (`MaxSpeed` кабины).
    top_speed: f32,
    /// Колёса: радиус, масса, осталось ли колесо на месте.
    wheel_props: Vec<(f32, f32, bool)>,
    /// Тип колеса для брызг (`WheelSpec::effect_type`) и ширина колеса для следа (`WheelSpec::width`).
    wheel_effects: Vec<String>,
    wheel_widths: Vec<f32>,
    /// Передача, обороты, ручной тормоз, сколько колёс касается земли.
    pub gear: usize,
    pub rpm: f32,
    /// Обороты за 10 последних шагов и их среднее (`m_recentEngineRpms`, `m_averageEngineRpm`): по нему звук мотора.
    recent_rpm: std::collections::VecDeque<f32>,
    pub avg_rpm: f32,
    /// Слышимая передача (опция «Звук переключения передач», №135): сглаженная передача и та, на которой щёлкнули;
    /// сколько щелчков накопилось с прошлого `take_gear_shifts`.
    heard_gear: (f32, usize),
    gear_shifts: u32,
    brake_hold: BrakeHold,
    /// Общий тормоз последнего хода: по нему кабина и кузов берут действие езды.
    pub brake: f32,
    on_ground: usize,
    /// Топливо в баке; кончилось — машина игрока ползёт.
    pub fuel: f32,
    /// Прицеп: тело тягача. Прицеп катится сам, а передние колёса смотрят на тягач.
    towed_by: Option<RigidBodyHandle>,
    /// Точка сцепки на прицепе (`LP_TRAIL` шасси) — перецепить к пересобранному тягачу.
    hitch: Option<Vec3>,
    tow_joint: Option<ImpulseJointHandle>,
    /// Машиной правит ИИ: газ (`SetThrottle(x, true)`) и руль; без него чужая машина стоит.
    pub pilot: Option<Input>,
    /// Крейсерская скорость ИИ, м/с: выше неё мотор не тянет (`m_cruisingSpeed`).
    pub cruise: f32,
    /// Момент, навязанный скриптом (`Vehicle::SetForcedMaxTorque`), — вместо момента кабины.
    pub forced_torque: Option<f32>,
    /// Машина другого игрока по сети: руль владельца. Мотора нет — колёса катятся сами, корпус ведёт поток поз
    /// (`drive_remote`).
    pub remote: Option<f32>,
    /// Турбоускорение (`m_turboThrottleTime`, `m_turboThrottleValue`): пока время не вышло, момент, предельная
    /// скорость и обороты — × значение, сцепление с грунтом — × значение² (`TurboAccelerationPusher`).
    pub turbo: (f32, f32),
    /// В луже масла (`GetOnOilMode`): у колёс нет сцепления.
    pub on_oil: bool,
    /// На гвоздях (`GetStoppageMode`): каждый шаг скорость корпуса и колёс обнуляется.
    pub stopped: bool,
}

impl Car {
    /// Полный бак (`MaxFuel` кабины).
    pub fn max_fuel(&self) -> f32 {
        self.engine.max_fuel
    }

    /// Предел скорости по колёсам, м/с (`Vehicle::GetMaxSpeed` машины игрока).
    pub fn set_top_speed(&mut self, speed: f32) {
        self.top_speed = speed.max(0.0);
    }

    /// Момент кабины (`Cabin::SetMaxTorque`).
    pub fn set_max_torque(&mut self, torque: f32) {
        self.engine.max_torque = torque;
    }

    pub fn set_drift(&mut self, drift: f32) { self.engine.drift = drift; }

    /// Наибольший бак (`maxfuel` модификатором): бак не больше него.
    pub fn set_max_fuel(&mut self, max: f32) {
        self.engine.max_fuel = max.max(0.0);
        self.fuel = self.fuel.min(self.engine.max_fuel);
    }

    /// Поворот руля, радианы.
    pub fn steer(&self) -> f32 {
        self.steer
    }

    pub fn requested_steer(&self) -> f32 { self.requested_steer }
    pub fn set_script_steer(&mut self, radians: f32) { self.script_steer = Some(radians); self.requested_steer = radians; }

    /// Самоторможение двигателя (`SelfBrakingCoeff`).
    pub fn self_braking(&self) -> f32 {
        self.engine.self_braking
    }

    pub fn is_braking(&self) -> bool {
        self.brake > self.self_braking() + 0.000_1
    }

    /// Высота над землёй для `SetGamePositionOnGround`: у первого колеса на месте — его радиус ниже точки крепления
    /// плюс 0,1; без колёс — `None` (половина высоты машины).
    pub fn hover_height(&self) -> Option<f32> {
        let i = (0..self.wheel_props.len()).find(|&i| self.wheel_props[i].2)?;
        Some(self.wheel_props[i].0 - self.wheels[i].0.w_axis.y + 0.1)
    }

    /// Низ каждого колеса, что стоит на машине, в осях корпуса, и его радиус.
    pub fn wheel_bottoms_and_radii(&self) -> Vec<(Vec3, f32)> {
        (0..self.wheel_props.len()).filter(|&i| self.wheel_props[i].2).map(|i| (self.wheels[i].0.w_axis.truncate() - Vec3::Y * self.wheel_props[i].0, self.wheel_props[i].0)).collect()
    }

    pub fn body(&self) -> RigidBodyHandle {
        self.body
    }

    /// Тело тягача, если это прицеп на сцепке (`Vehicle::IsTrailer` + родитель).
    pub fn towed_by(&self) -> Option<RigidBodyHandle> {
        self.towed_by
    }

    /// Щелчок передачи (опция «Звук переключения передач», решение пользователя 03.11.2026, №135): `GearShiftSound`
    /// шасси оригинал читает, но не играет. Автомат оригинала при разгоне дрожит между двумя передачами каждый шаг
    /// (`_KeepGearBox`, «Принятые решения»), и щелчок на каждую смену — трещотка: слышна сглаженная передача
    /// (за 0,3 с), а щелчок — когда она ушла от прежней слышимой больше чем на 0,7 (прогоны r1m1/r1m2/r2m1:
    /// 2–7 щелчков за 25 с разгона против 11–296 смен).
    fn hear_gear(&mut self) {
        if heard_shift(&mut self.heard_gear, self.gear) {
            self.gear_shifts += 1;
        }
    }

    /// Щелчки передач с прошлого вызова (`hear_gear`).
    pub fn take_gear_shifts(&mut self) -> u32 {
        std::mem::take(&mut self.gear_shifts)
    }

    /// Часть машины, которой принадлежит коллайдер, если он её.
    pub fn part_of(&self, collider: ColliderHandle) -> Option<usize> {
        self.colliders.iter().find(|c| c.0 == collider).map(|c| c.1)
    }
}

impl Physics {
    pub fn new(terrain: &Terrain) -> Self {
        let mut colliders = ColliderSet::new();
        // Вся неподвижная обстановка — коллайдеры одного неподвижного тела «мир»: между
        // коллайдерами одного тела rapier пар не заводит, а иначе каждое дерево и каждый дом
        // давали пары с рельефом и дорогами на всю карту (на r1m2 — 135 тысяч), и их перебор
        // занимал большую часть шага.
        let mut bodies = RigidBodySet::new();
        let world_body = bodies.insert(RigidBodyBuilder::fixed());
        // Рельеф: строка матрицы идёт вдоль Z, столбец — вдоль X, как в displace.bin.
        let n = terrain.n;
        let heights = DMatrix::from_fn(n, n, |row, col| terrain.at(col, row));
        let size = (n - 1) as f32 * CELL;
        let terrain_collider = colliders.insert_with_parent(
            ColliderBuilder::heightfield(heights, Vector3::new(size, 1.0, size))
                .translation(Vector3::new(size * 0.5, 0.0, size * 0.5))
                .friction(1.0)
                .active_hooks(ActiveHooks::MODIFY_SOLVER_CONTACTS)
                .mass_properties(NO_MASS),
            world_body,
            &mut bodies,
        );
        let mut params = IntegrationParameters::default();
        params.dt = STEP;
        Self {
            gravity: Vector3::new(0.0, -ORIGINAL_GRAVITY, 0.0),
            params,
            pipeline: PhysicsPipeline::new(),
            islands: IslandManager::new(),
            broad: crate::broad::GridBroadPhase::default(),
            narrow: NarrowPhase::new(),
            bodies,
            world_body,
            prev_poses: HashMap::new(),
            render_alpha: None,
            car_wheels: HashMap::new(),
            own_updates: HashMap::new(),
            wheel_axles: HashMap::new(),
            wheel_owners: HashMap::new(),
            impact_min_speed: f32::NEG_INFINITY,
            wheel_grip: HashMap::new(),
            spaces: HashMap::new(),
            passable: HashSet::new(),
            tows: HashMap::new(),
            colliders,
            impulse_joints: ImpulseJointSet::new(),
            multibody_joints: MultibodyJointSet::new(),
            ccd: CCDSolver::new(),
            query: {
                let mut q = QueryPipeline::new();
                q.static_only = true;
                q
            },
            query_moving: QueryPipeline::new(),
            static_version: 0,
            static_sig: (usize::MAX, 0),
            advances: 0,
            breakables: Vec::new(),
            broken_now: Vec::new(),
            prof: [0.0; 3],
            breakable_colliders: HashMap::new(),
            scripted_breakable_colliders: HashMap::new(),
            scripted_rams: Vec::new(),
            breakable_pivots: HashMap::new(),
            solid_colliders: HashMap::new(),
            town_layers: HashMap::new(),
            impacts: Vec::new(),
            terrain: Some(terrain_collider),
            ground: terrain.clone(),
            water_surface: None,
            roads: HashSet::new(),
            soil: Vec::new(),
            soil_splash: Vec::new(),
            splash_names: Vec::new(),
            soil_tile: Vec::new(),
            road_soil: HashMap::new(),
            trace_textures: Vec::new(),
            soil_side: 0,
            soil_cell: 1.0,
            belongs: HashMap::new(),
            flyers: HashSet::new(),
            pass_body: None,
            grounded: Vec::new(),
        }
    }

    /// Грунты карты: у каждой текстуры тайла свой тип из `TilesProps.xml` (трение и сопротивление
    /// качению), текстура может их переопределить; неизвестная — `GRASS_GENERAL`.
    fn load_soil(&mut self, game: &Game, level: &Level) {
        let Ok(doc) = crate::formats::xml::load(&game.root.join("data/tiles/TilesProps.xml")) else { return };
        let mut types: HashMap<String, (f32, f32)> = HashMap::new();
        let mut splashes: HashMap<String, String> = HashMap::new();
        for t in doc.children_named("types").flat_map(|ts| ts.children_named("type")) {
            if let Some(name) = t.attr("name") {
                types.insert(name.to_string(), (t.attr_f32("friction").unwrap_or(1.0), t.attr_f32("resistance").unwrap_or(0.0)));
                splashes.insert(name.to_string(), t.attr("splash").unwrap_or("").trim().to_string());
            }
        }
        let tiles = doc.child("tiles");
        let props: Vec<(f32, f32)> = level
            .tiles
            .palette
            .iter()
            .map(|path| {
                let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
                let name = file.split('.').next().unwrap_or(file);
                let el = tiles.and_then(|ts| ts.children.iter().find(|c| c.name.eq_ignore_ascii_case(name)));
                let base = el.and_then(|e| e.attr("type")).and_then(|t| types.get(t)).or(types.get("GRASS_GENERAL")).copied().unwrap_or((1.0, 0.3));
                (el.and_then(|e| e.attr_f32("friction")).unwrap_or(base.0), el.and_then(|e| e.attr_f32("resistance")).unwrap_or(base.1))
            })
            .collect();
        // Брызги тайла: свой `splash`, иначе типа тайла.
        let splash: Vec<String> = level
            .tiles
            .palette
            .iter()
            .map(|path| {
                let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
                let name = file.split('.').next().unwrap_or(file);
                let el = tiles.and_then(|ts| ts.children.iter().find(|c| c.name.eq_ignore_ascii_case(name)));
                el.and_then(|e| e.attr("splash").map(|v| v.trim().to_string()))
                    .or_else(|| el.and_then(|e| e.attr("type")).and_then(|t| splashes.get(t).cloned()))
                    .unwrap_or_else(|| splashes.get("GRASS_GENERAL").cloned().unwrap_or_default())
            })
            .collect();
        // Текстура следа тайла (`wheeltracetexture`): своя, иначе типа тайла, иначе `skidTexName`.
        let skid = game.config_str("skidTexName").unwrap_or(SKID_TEXTURE).trim().to_string();
        let type_traces: HashMap<String, String> = doc
            .children_named("types")
            .flat_map(|ts| ts.children_named("type"))
            .filter_map(|t| Some((t.attr("name")?.to_string(), t.attr("wheeltracetexture")?.trim().to_string())))
            .collect();
        self.trace_textures = level
            .tiles
            .palette
            .iter()
            .map(|path| {
                let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
                let name = file.split('.').next().unwrap_or(file);
                let el = tiles.and_then(|ts| ts.children.iter().find(|c| c.name.eq_ignore_ascii_case(name)));
                el.and_then(|e| e.attr("wheeltracetexture").map(|v| v.trim().to_string()))
                    .or_else(|| el.and_then(|e| e.attr("type")).and_then(|t| type_traces.get(t).cloned()))
                    .unwrap_or_else(|| skid.clone())
            })
            .collect();
        self.soil_tile = level.tiles.cells.iter().map(|&c| c as u16).collect();
        let mut names: Vec<String> = splash.clone();
        names.sort();
        names.dedup();
        let index: Vec<u16> = splash.iter().map(|s| names.iter().position(|n| n == s).unwrap_or(0) as u16).collect();
        self.soil_splash = level.tiles.cells.iter().map(|&c| index.get(c as usize).copied().unwrap_or(0)).collect();
        self.splash_names = names;
        self.soil = level.tiles.cells.iter().map(|&c| props.get(c as usize).copied().unwrap_or((1.0, 0.3))).collect();
        self.soil_side = level.tiles.side;
        self.soil_cell = level.terrain.world_size() / level.tiles.side.max(1) as f32;
    }

    /// Трение и сопротивление качению под колесом: дорога — асфальт (1 и 0), рельеф — грунт ячейки,
    /// прочее — как асфальт (`CollideWheelDefault`).
    fn ground(&self, collider: Option<ColliderHandle>, at: Point3<f32>) -> (f32, f32) {
        if collider.is_none() || collider != self.terrain || self.soil_side == 0 {
            return (1.0, 0.0);
        }
        let (col, row) = ((at.x / self.soil_cell + 0.5) as usize, (at.z / self.soil_cell + 0.5) as usize);
        self.soil.get(row.min(self.soil_side - 1) * self.soil_side + col.min(self.soil_side - 1)).copied().unwrap_or((1.0, 0.3))
    }

    /// Твёрдая модель (постройки, камни, мосты): её сетка столкновений и все её примитивы вместе
    /// (`Landscape::LinkNodeCollisionGeomsToCell`) — у части моделей (ратуша `townhall`) сетка закрывает
    /// не всё, остальное — коробками. `index` — расстановка уровня, за которую коллайдер отвечает (по ней
    /// пуля узнаёт, во что попала). Возвращает число поставленных коллайдеров.
    fn add_model_solid(&mut self, model: &gam::Model, pos: Vec3, rot: Quat, scale: Vec3, index: Option<usize>) -> usize {
        let place = iso(pos, rot);
        let mut count = 0;
        let insert = |this: &mut Self, collider: ColliderBuilder| {
            let handle = this.colliders.insert_with_parent(collider.mass_properties(NO_MASS), this.world_body, &mut this.bodies);
            if let Some(index) = index {
                this.solid_colliders.insert(handle, index);
            }
        };
        if let Some(mesh) = &model.collision {
            // Масштаб экземпляра запекается в вершины: у коллайдера своего масштаба нет.
            let points: Vec<_> = mesh.points.iter().map(|v| Point3::new(v[0] * scale.x, v[1] * scale.y, v[2] * scale.z)).collect();
            let triangles: Vec<_> = mesh.triangles.iter().map(|t| t.map(u32::from)).collect();
            let flags = solid_mesh_flags(&points, &triangles);
            insert(self, ColliderBuilder::trimesh_with_flags(points, triangles, flags).position(place).friction(0.8));
            count += 1;
        }
        for (shape, local) in geom_shapes(model, scale) {
            insert(self, ColliderBuilder::new(shape).position(place * local).friction(0.8));
            count += 1;
        }
        count
    }

    /// Твёрдая модель, которую включают и выключают (ворота города): её коллайдеры.
    pub fn add_switchable_solid(&mut self, game: &Game, model: &str, at: Mat4) -> Vec<ColliderHandle> {
        let Some(m) = game.model_file(model).and_then(|f| gam::Model::load(&f).ok()) else { return Vec::new() };
        let (scale, rot, pos) = at.to_scale_rotation_translation();
        let before: std::collections::HashSet<ColliderHandle> = self.bodies.get(self.world_body).map(|b| b.colliders().iter().copied().collect()).unwrap_or_default();
        self.add_model_solid(&m, pos, rot, scale, None);
        self.bodies.get(self.world_body).map(|b| b.colliders().iter().copied().filter(|c| !before.contains(c)).collect()).unwrap_or_default()
    }

    pub fn add_scripted_breakable(&mut self, game: &Game, id: i32, proto: &str, model: &str, at: Mat4) -> Vec<ColliderHandle> {
        let Some(b) = crate::level::breakable_of(game, proto) else { return Vec::new() };
        let (scale, rot, pos) = at.to_scale_rotation_translation();
        let model = game.model_file(model).and_then(|file| gam::Model::load(&file).ok());
        let half = b.size * scale.abs() * 0.5;
        let (shapes, _) = breakable_shapes(model.as_ref(), scale, half);
        let place = iso(pos, rot);
        shapes.into_iter().map(|(shape, local)| {
            let handle = self.insert_breakable_shape(shape, place * local);
            self.scripted_breakable_colliders.insert(handle, (id, b.critical_energy, b.destroyable));
            handle
        }).collect()
    }

    fn insert_breakable_shape(&mut self, shape: SharedShape, at: Isometry3<f32>) -> ColliderHandle {
        let collider = ColliderBuilder::new(shape).position(at).friction(0.7).mass_properties(NO_MASS)
            .collision_groups(InteractionGroups::new(Group::GROUP_2, Group::ALL));
        self.colliders.insert_with_parent(collider, self.world_body, &mut self.bodies)
    }

    /// Часть дота из скрипта: луч и волна должны видеть тот же индекс, что у части из сцены.
    pub fn add_target_part(&mut self, game: &Game, p: &crate::level::Placement, index: usize) {
        if let Some(model) = game.model_file(&p.model).and_then(|f| gam::Model::load(&f).ok()) {
            self.add_model_solid(&model, p.pos, p.rot, p.scale, Some(index));
        }
    }

    /// Включить или выключить коллайдеры (`SetNodeCollisionGeomsEnabled`).
    pub fn set_solid_enabled(&mut self, colliders: &[ColliderHandle], on: bool) {
        for &c in colliders {
            if let Some(co) = self.colliders.get_mut(c) {
                if co.is_enabled() != on {
                    co.set_enabled(on);
                    self.static_version += 1;
                }
            }
        }
    }

    /// Невидимые стены машины игрока (`World::Load` → `LinkPassMapCellToCollisionCell`): на каждую запретную клетку —
    /// коробка 16 × 50 × 16 м с серединой на высоте рельефа в середине клетки. Стены — на своём неподвижном теле: лучи
    /// их не видят, хук пропускает только машину игрока.
    fn add_pass_walls(&mut self, level: &Level) {
        if level.pass_walls.is_empty() {
            return;
        }
        let body = self.bodies.insert(RigidBodyBuilder::fixed());
        let half = crate::level::PASS_CELL * 0.5;
        for &(x, z) in &level.pass_walls {
            let (px, pz) = ((x as f32 + 0.5) * crate::level::PASS_CELL, (z as f32 + 0.5) * crate::level::PASS_CELL);
            let py = level.terrain.height(px, pz);
            let collider = ColliderBuilder::cuboid(half, 25.0, half)
                .translation(Vector3::new(px, py, pz))
                .friction(0.3)
                .active_hooks(ActiveHooks::FILTER_CONTACT_PAIRS | ActiveHooks::MODIFY_SOLVER_CONTACTS);
            self.colliders.insert_with_parent(collider, body, &mut self.bodies);
        }
        self.pass_body = Some(body);
    }

    pub fn add_statics(&mut self, game: &Game, level: &Level) -> usize {
        self.water_surface = Some(level.water.clone());
        self.add_pass_walls(level);
        self.load_soil(game, level);
        let mut models: HashMap<&str, Option<gam::Model>> = HashMap::new();
        let mut count = 0;
        for (index, p) in level.placements.iter().enumerate().filter(|(_, p)| p.solid) {
            let model = models.entry(p.model.as_str()).or_insert_with(|| game.model_file(&p.model).and_then(|f| gam::Model::load(&f).ok()));
            let Some(model) = model else { continue };
            count += self.add_model_solid(model, p.pos, p.rot, p.scale, Some(index));
            // Модель города: машину на неё ставят по слоям (`TownPrototypeInfo`: по умолчанию 2).
            if !p.prototype.is_empty() && game.prototype_attr(&p.prototype, "Class") == Some("Town") {
                let layers = game.prototype_attr(&p.prototype, "NumCollisionLayersBelowVehicle").and_then(|v| v.trim().parse().ok()).unwrap_or(2);
                let added: Vec<ColliderHandle> = self.solid_colliders.iter().filter(|(_, &i)| i == index).map(|(&c, _)| c).collect();
                for c in added {
                    self.town_layers.insert(c, layers);
                }
            }
        }
        // Дороги и обрывы — той же геометрией, что на экране: в оригинале каждый кусок дороги
        // тоже отдельная сетка столкновений. Мосты из дорожных кусков держат машину именно так.
        // Следы на дорогах: номера после палитры тайлов, по одному на каждую текстуру следа наборов (по порядку имён).
        let skid = game.config_str("skidTexName").unwrap_or(SKID_TEXTURE).trim().to_string();
        let mut road_traces: Vec<String> = level.roads.iter().map(|b| b.trace.clone().unwrap_or_else(|| skid.clone())).collect();
        road_traces.sort();
        road_traces.dedup();
        let first_road_soil = self.trace_textures.len();
        self.trace_textures.extend(road_traces.iter().cloned());
        for batch in &level.roads {
            let trace = batch.trace.clone().unwrap_or_else(|| skid.clone());
            let road_soil = (first_road_soil + road_traces.iter().position(|t| *t == trace).unwrap_or(0)) as u16;
            if batch.indices.len() < 3 {
                continue;
            }
            // Пакет дорог одного материала тянется через всю карту: одной сеткой он попадал в пары широкой фазы с каждым
            // подвижным телом на карте, и узкая каждый шаг обходила его дерево ради сотен пар. Сетка режется на клетки
            // `ROAD_CELL` по середине треугольника — пары только с теми, кто рядом.
            let mut cells: HashMap<(i32, i32), (Vec<Point3<f32>>, Vec<[u32; 3]>, HashMap<u16, u32>)> = HashMap::new();
            for t in batch.indices.chunks_exact(3) {
                let c = t.iter().fold(Vec3::ZERO, |a, &i| a + Vec3::from(batch.vertices[i as usize].pos)) / 3.0;
                let cell = cells.entry(((c.x / ROAD_CELL).floor() as i32, (c.z / ROAD_CELL).floor() as i32)).or_default();
                let mut tri = [0u32; 3];
                for (k, &i) in t.iter().enumerate() {
                    let next = cell.0.len() as u32;
                    tri[k] = *cell.2.entry(i).or_insert_with(|| {
                        let p = batch.vertices[i as usize].pos;
                        cell.0.push(Point3::new(p[0], p[1], p[2]));
                        next
                    });
                }
                cell.1.push(tri);
            }
            let mut keys: Vec<(i32, i32)> = cells.keys().copied().collect();
            keys.sort_unstable();
            for key in keys {
                let (points, triangles, _) = cells.remove(&key).unwrap_or_default();
                // Колесо-шар катится по плоскому полотну через внутренние рёбра соседних треугольников; без
                // `FIX_INTERNAL_EDGES` касание о ребро давало наклонную нормаль, и колесо подскакивало на каждом
                // треугольнике — на ровном асфальте четверть шагов какое-то колесо висело, машину трясло. Треугольники
                // дорог ориентированы (вниз смотрят только стенки обрывов и низ мостов).
                let mesh = ColliderBuilder::trimesh_with_flags(points, triangles, TriMeshFlags::FIX_INTERNAL_EDGES);
                let handle = self.colliders.insert_with_parent(mesh.friction(1.0).mass_properties(NO_MASS), self.world_body, &mut self.bodies);
                self.roads.insert(handle);
                self.road_soil.insert(handle, road_soil);
                count += 1;
            }
        }

        // Ломаемые объекты: геомы модели (правка CR «Treecollisionfix», `BreakableObjectPrototypeInfo::RefreshFromXml`:
        // ствол и крона дерева, а не коробка по всей высоте), а без них — коробка `Size` прототипа, стоящая на земле.
        // Сетку столкновений ломаемым не дают: `CollisionTrimeshAllowed` ни у одного прототипа нет. Отдельная группа
        // столкновений — чтобы камера не дёргалась от каждого дерева между ней и машиной.
        // Спящий ломаемый объект при постановке садится на землю (`BreakableObject::SetPositionSelf` → `GetGroundPos(pos,
        // true)`: луч сверху по рельефу, дорогам и постройкам). Другие ломаемые луч не видит: `GetHeightWithCollisions`
        // зовёт `TraceLine` с `dontCollideWithDynamic`, а он берёт из ячеек только объекты с битом 4 (`_SetStatic` —
        // поселения), у ломаемых его нет (№131: записанные трижды в одну точку поддоны и ящики r4m2 у машины отца
        // вставали столбиком, а у оригинала совпадают). `static_ray` группу ломаемых и так пропускает. Высоты в
        // сцене записаны оригиналом, но CR местами сменил рельеф, и объекты висели в воздухе. Луч — не с 3000 м, как у
        // `GetHeightWithCollisions`, а с 5 м над записанным местом: иначе бочки баррикады под кроной огромного дерева r3m1
        // садились на ветви в 25 м над дорогой. Дороги — выше, до этой перестройки дерева: прежде они ставились после
        // посадки, луч их не видел, и ломаемые на полотне садились на рельеф под ним — в дорогу на 0,2–0,4 м (№278).
        self.refresh_queries(true);
        for (index, p) in level.placements.iter().enumerate() {
            let Some(b) = p.breakable else { continue };
            let mut pos = p.pos;
            if !p.loose {
                let top = pos.y + 5.0;
                let best = self.static_ray(Vec3::new(pos.x, top, pos.z), -Vec3::Y, top + 100.0);
                // Луч, начатый внутри скалы или постройки (касание сразу), места не знает — объект остаётся, где записан.
                if let Some(t) = best.filter(|&t| t > 0.01) {
                    let y = top - t;
                    if (y - pos.y).abs() > 0.01 {
                        pos.y = y;
                        self.grounded.push(index);
                    }
                }
            }
            let place = iso(pos, p.rot);
            let half_size = b.size * p.scale.abs() * 0.5;
            let half = Vector3::new(half_size.x, half_size.y, half_size.z);
            let model = models.entry(p.model.as_str()).or_insert_with(|| game.model_file(&p.model).and_then(|f| gam::Model::load(&f).ok()));
            let (shapes, model_shapes) = breakable_shapes(model.as_ref(), p.scale, half_size);
            // `GetBounds` — полные размеры первой формы (коробки); половина большей из X и Z — высота шарнира.
            let hinge = shapes[0].0.as_cuboid().map_or(half.x.max(half.z), |c| c.half_extents.x.max(c.half_extents.z));
            let colliders: Vec<ColliderHandle> = shapes
                .into_iter()
                .map(|(shape, local)| {
                    let handle = self.insert_breakable_shape(shape, place * local);
                    self.breakable_colliders.insert(handle, self.breakables.len());
                    handle
                })
                .collect();
            self.breakables.push(BreakableBody { body: None, colliders, place, half, hinge, model_shapes, placement: index, critical_energy: b.critical_energy, broken: false, removed: false, mass: b.mass, destroyable: b.destroyable, radius: b.intersection, joint: None, loose_steps: 0 });
            // Сорванный в сейве лежит, где лежал: шарнира у него уже нет (`DoTouch`), провода с него уже оборваны.
            if p.loose {
                self.break_loose(self.breakables.len() - 1, false);
            }
        }
        // Дерево запросов — по всему неподвижному миру, с ломаемыми на посаженных местах: до первого шага физики (там `refresh_queries(false)`) лучи ставят машины — прибытие с другой карты
        // (`Drive::arrive` → `put_on_ground`) вставало на рельеф под полотном, колёсами в асфальт (№155).
        self.refresh_queries(true);
        count
    }

    /// Расстояние от точки вдоль луча до первой преграды (рельеф, обстановка), не считая машины.
    pub fn ray_distance(&self, car: &Car, from: Vec3, dir: Vec3, max: f32) -> Option<f32> {
        let ray = Ray::new(Point3::new(from.x, from.y, from.z), Vector3::new(dir.x, dir.y, dir.z));
        if !ray_ok(&ray, max) {
            return None;
        }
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

    /// Луч прицела игрока (`CMiracle3d::GetMouseHitPoint`: `TraceLine(…, dontCollideWithDynamic = false,
    /// dontCollideWithLittle = false, dontCollideWithPlayer = true, dontCollideWithWater = false)`): расстояние до первого
    /// касания — и с подвижным (машины, боссы — тарелка, её станции и дроны, мелочь), кроме машины игрока с колёсами и
    /// прицепом (её пространство), датчиков и стен `player_passmap` (`GeomObjectPassCell`). До №212 прицел видел только
    /// неподвижный мир: миномёт целился в небо за тарелкой, а очередь из-за смещения стволов от камеры шла мимо дрона.
    pub fn aim_distance(&self, car: &Car, from: Vec3, dir: Vec3, max: f32) -> Option<f32> {
        let ray = Ray::new(Point3::new(from.x, from.y, from.z), Vector3::new(dir.x, dir.y, dir.z));
        let wanted = |_: ColliderHandle, c: &Collider| {
            !(c.is_sensor()
                || c.parent().is_some_and(|b| {
                    let space = self.spaces.get(&b).copied().unwrap_or(b);
                    b == car.body || space == car.body || Some(b) == self.pass_body
                }))
        };
        self.q_cast_ray(&ray, max, true, QueryFilter::default().predicate(&wanted)).map(|h| h.1)
    }

    /// Летун (`make_flyer`) на новом месте к концу шага: кинематическое тело с этим «следующим положением» — rapier
    /// сам выводит его скорость (касания толкают с ней), а кадр рисует его между шагами, как всё прочее, а не на шаг
    /// впереди (`place_car` — телепорт без хода).
    pub fn fly_to(&mut self, handle: RigidBodyHandle, pos: Vec3, rot: Quat) {
        let body = &mut self.bodies[handle];
        body.set_next_kinematic_position(iso(pos, rot));
        body.wake_up(true);
    }

    /// Что заслоняет камеру следования (`CMiracle3d::CollideCamera`): луч от точки взгляда назад (`TraceLine` с
    /// `dontCollideWithDynamic = false` — и чужие машины) и шар камеры (`CollideGeom`). Обе проверки не видят машину
    /// игрока (корпус, колёса, прицеп — её пространство), мелочь и обломки (`GROUP_2`, `dontCollideWithLittle`),
    /// снаряды, датчики и невидимые стены `player_passmap`.
    fn camera_skip(&self, car: &Car, c: &Collider) -> bool {
        c.is_sensor()
            || c.parent().is_some_and(|b| {
                let space = self.spaces.get(&b).copied().unwrap_or(b);
                b == car.body || space == car.body || self.flyers.contains(&b) || Some(b) == self.pass_body
            })
    }

    /// Расстояние от точки взгляда камеры до первой преграды на луче (см. `camera_skip`).
    pub fn camera_ray(&self, car: &Car, from: Vec3, dir: Vec3, max: f32) -> Option<f32> {
        let ray = Ray::new(Point3::new(from.x, from.y, from.z), Vector3::new(dir.x, dir.y, dir.z));
        let wanted = |_: ColliderHandle, c: &Collider| !self.camera_skip(car, c);
        let groups = InteractionGroups::new(Group::ALL, Group::ALL.difference(Group::GROUP_2));
        self.q_cast_ray(&ray, max, true, QueryFilter::default().groups(groups).predicate(&wanted)).map(|(_, toi)| toi)
    }

    /// Задевает ли шар камеры что-нибудь (см. `camera_skip`).
    pub fn camera_sphere_blocked(&self, car: &Car, center: Vec3, radius: f32) -> bool {
        // Рельеф — своей проверкой по клеткам под шаром: у parry 0.17 шар против `HeightField` проецирует центр
        // перебором всех треугольников карты (11 мс на пробу, до 21 пробы за кадр — №153). Итог тот же: ближайший
        // треугольник ближе радиуса.
        if self.ball_hits_terrain(center, radius) {
            return true;
        }
        let at = Isometry3::translation(center.x, center.y, center.z);
        let wanted = |h: ColliderHandle, c: &Collider| self.terrain != Some(h) && !self.camera_skip(car, c);
        let groups = InteractionGroups::new(Group::ALL, Group::ALL.difference(Group::GROUP_2));
        let mut blocked = false;
        self.q_intersections_with_shape(&at, &Ball::new(radius), QueryFilter::default().groups(groups).predicate(&wanted), |collider| {
            // Убранный ломаемый объект (сбит и исчез) камеру не держит.
            blocked = self.breakable_colliders.get(&collider).is_none_or(|&i| !self.breakables[i].removed);
            !blocked
        });
        blocked
    }

    /// Ближе ли рельеф к точке, чем `radius`: только треугольники клеток под коробкой шара.
    fn ball_hits_terrain(&self, center: Vec3, radius: f32) -> bool {
        let Some(c) = self.terrain.and_then(|h| self.colliders.get(h)) else { return false };
        let Some(hf) = c.shape().as_heightfield() else { return false };
        let local = c.position().inverse_transform_point(&Point3::new(center.x, center.y, center.z));
        let aabb = Aabb::from_half_extents(local, Vector3::repeat(radius));
        let mut hit = false;
        hf.map_elements_in_local_aabb(&aabb, &mut |_, tri| {
            hit = hit || tri.distance_to_local_point(&local, true) <= radius;
        });
        hit
    }

    /// Первая неподвижная преграда на луче (рельеф, дороги, постройки): подвижные тела — машины,
    /// обломки, сорванные объекты — луч не замечает (`InfoCone::TraceTo`).
    /// Земля под машиной (`GetHeightWithCollisions(x, z, forVehicle = true)` → `TraceLine` с `smartCollideWithTowns`):
    /// луч сверху с 3000 м по неподвижному, но модель города он проходит по слоям — из её касаний берётся N-е с конца
    /// (`NumCollisionLayersBelowVehicle`; при 0 город опоры не даёт). Так машина встаёт на нижний слой города (въезд в
    /// туннель Минина), а не на крышу над ним. Высота земли или `None`.
    pub fn ground_for_vehicle(&self, x: f32, z: f32) -> Option<f32> {
        const TOP: f32 = 3000.0;
        const MAX: f32 = TOP + 100.0;
        let ray = Ray::new(Point3::new(x, TOP, z), -Vector3::y());
        // `TraceLine` с `smartCollideWithTowns`: любой Town из обычного луча исключается. При нуле
        // слоев он вообще не даёт опоры (Марецция), иначе — отдельный выбор N-го касания с конца.
        let fixed = |h: ColliderHandle, c: &Collider| !self.town_layers.contains_key(&h) && !c.parent().is_some_and(|b| !self.bodies[b].is_fixed());
        let groups = InteractionGroups::new(Group::ALL, Group::ALL.difference(Group::GROUP_2));
        let mut best = self.q_cast_ray(&ray, MAX, true, QueryFilter::default().groups(groups).predicate(&fixed)).map(|(_, toi)| toi);
        // Все касания луча с моделью города (у сетки — каждая грань, как `dCollide` луча с сеткой), по расстановкам.
        let mut by_town: HashMap<usize, (u32, Vec<f32>)> = HashMap::new();
        let only_towns = |h: ColliderHandle, _: &Collider| self.town_layers.get(&h).is_some_and(|&n| n > 0);
        self.q_intersections_with_ray(&ray, MAX, true, QueryFilter::default().groups(groups).predicate(&only_towns), |h, first| {
            let (Some(c), Some(&layers), Some(&index)) = (self.colliders.get(h), self.town_layers.get(&h), self.solid_colliders.get(&h)) else { return true };
            let hits = &mut by_town.entry(index).or_insert((layers, Vec::new())).1;
            hits.push(first.time_of_impact);
            // Луч с примитивом в ODE — одно касание (вход); с сеткой — каждая пересечённая грань.
            if c.shape().as_trimesh().is_none() {
                return true;
            }
            let mut t = first.time_of_impact;
            for _ in 0..16 {
                let next = Ray::new(ray.point_at(t + 0.01), ray.dir);
                match c.shape().cast_ray(c.position(), &next, MAX - t, false) {
                    Some(d) => {
                        t += 0.01 + d;
                        hits.push(t);
                    }
                    None => break,
                }
            }
            true
        });
        for (layers, mut hits) in by_town.into_values() {
            hits.sort_by(f32::total_cmp);
            let pick = hits.len().saturating_sub(layers as usize);
            if let Some(&t) = hits.get(pick) {
                best = Some(best.map_or(t, |b| b.min(t)));
            }
        }
        best.map(|t| TOP - t)
    }

    pub fn static_ray(&self, from: Vec3, dir: Vec3, max: f32) -> Option<f32> {
        let ray = Ray::new(Point3::new(from.x, from.y, from.z), Vector3::new(dir.x, dir.y, dir.z));
        let fixed = |_: ColliderHandle, c: &Collider| !c.parent().is_some_and(|b| !self.bodies[b].is_fixed());
        let filter = QueryFilter::default().groups(InteractionGroups::new(Group::ALL, Group::ALL.difference(Group::GROUP_2))).predicate(&fixed);
        self.q_cast_ray(&ray, max, true, filter).map(|(_, toi)| toi)
    }

    /// Что за неподвижная преграда (`GeomObjectLandscape`, `GeomObjectRoad`, `GeomObjectStatics`).
    fn surface(&self, collider: ColliderHandle) -> Surface {
        if self.terrain == Some(collider) {
            Surface::Land
        } else if self.roads.contains(&collider) {
            Surface::Road
        } else {
            Surface::Statics
        }
    }

    /// Брызги грунта клетки (`SoilProps::m_splashTypeName`: `splash` типа тайла в `TilesProps.xml`).
    pub fn splash_at(&self, x: f32, z: f32) -> &str {
        if self.soil_side == 0 {
            return "GRASS";
        }
        self.soil_splash.get(self.soil_index(x, z)).and_then(|&i| self.splash_names.get(i as usize)).map_or("GRASS", String::as_str)
    }

    /// Клетка карты тайлов под точкой, как `GetSoilProps` касаний колёс: `x / клетка + 0,5` нацело.
    fn soil_index(&self, x: f32, z: f32) -> usize {
        let side = self.soil_side as i32;
        let cx = ((x / self.soil_cell + 0.5) as i32).clamp(0, side - 1) as usize;
        let cz = ((z / self.soil_cell + 0.5) as i32).clamp(0, side - 1) as usize;
        cz * self.soil_side + cx
    }

    /// Почва следа под точкой рельефа (номер текстуры тайла).
    fn soil_tile_at(&self, x: f32, z: f32) -> u16 {
        if self.soil_side == 0 {
            return 0;
        }
        self.soil_tile.get(self.soil_index(x, z)).copied().unwrap_or(0)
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
        let (collider, distance) = self.q_cast_ray(&ray, max, true, filter)?;
        let hit = if let Some(&index) = self.breakable_colliders.get(&collider) {
            Hit::Breakable(self.breakables[index].placement)
        } else if let Some(&(id, _, _)) = self.scripted_breakable_colliders.get(&collider) {
            Hit::ScriptedBreakable(id)
        } else if let Some(&placement) = self.solid_colliders.get(&collider) {
            Hit::Placement(placement)
        } else if self.colliders[collider].parent().is_some_and(|b| !self.bodies[b].is_fixed()) {
            Hit::Car(collider)
        } else {
            Hit::World(self.surface(collider))
        };
        Some((distance, hit))
    }

    /// Луч прицела ИИ (`ai::TraceLine` с исключениями): как `bullet_ray`, но мимо всех тел `except`.
    pub fn sight_ray(&self, except: &[RigidBodyHandle], own: &[usize], from: Vec3, dir: Vec3, max: f32) -> Option<(f32, Hit)> {
        let ray = Ray::new(Point3::new(from.x, from.y, from.z), Vector3::new(dir.x, dir.y, dir.z));
        let pass = |handle: ColliderHandle, c: &Collider| !c.parent().is_some_and(|b| except.contains(&b)) && !self.solid_colliders.get(&handle).is_some_and(|p| own.contains(p));
        let filter = QueryFilter::default().predicate(&pass);
        let (collider, distance) = self.q_cast_ray(&ray, max, true, filter)?;
        let hit = if self.colliders[collider].parent().is_some_and(|b| !self.bodies[b].is_fixed()) { Hit::Car(collider) } else { Hit::World(self.surface(collider)) };
        Some((distance, hit))
    }

    /// Убрать расстановку из мира целиком (объект сцены удалён — баррикада, не прошедшая `Probability`): её
    /// твёрдые коллайдеры и ломаемое тело.
    pub fn remove_placement(&mut self, placement: usize) {
        let handles: Vec<ColliderHandle> = self.solid_colliders.iter().filter(|(_, &p)| p == placement).map(|(&h, _)| h).collect();
        for h in handles {
            self.solid_colliders.remove(&h);
            self.colliders.remove(h, &mut self.islands, &mut self.bodies, true);
        }
        self.remove_breakable(placement);
    }

    /// Сорвать ломаемый объект расстановки (`BreakableObject::SetEnabled`): с места, без толчка; уничтожимый уходит из
    /// мира (бой ставит на его место обломки).
    pub fn break_placement(&mut self, placement: usize) {
        if let Some(index) = self.breakables.iter().position(|b| b.placement == placement && !b.broken && !b.removed) {
            self.break_loose(index, true);
            self.broken_now.push((placement, false));
        }
    }

    /// Убрать ломаемый объект из мира (`Remove`); место сорванного запоминается — там, где лежало тело.
    pub fn remove_breakable(&mut self, placement: usize) {
        let Some(b) = self.breakables.iter_mut().find(|b| b.placement == placement && !b.removed) else { return };
        b.removed = true;
        match b.body {
            Some(body) => {
                b.place = *self.bodies[body].position();
                b.joint = None;
                self.breakable_pivots.remove(&body);
                self.bodies.remove(body, &mut self.islands, &mut self.colliders, &mut self.impulse_joints, &mut self.multibody_joints, true);
            }
            None => {
                for &c in &b.colliders {
                    self.colliders.remove(c, &mut self.islands, &mut self.bodies, true);
                }
            }
        }
    }

    /// Гибель машины: её подбрасывает силой в `throw_coeff` весов на один шаг
    /// (`AddForce(0, mass * ThrowCoeff * g, 0)` оригинала), дальше это остов на тормозе.
    pub fn kill_car(&mut self, car: &mut Car, throw_coeff: f32) {
        if car.dead {
            return;
        }
        car.dead = true;
        // У неподвижного остова колёса и корпус могут уснуть вместе. Столкновение снова разбудит их.
        let wheels = self.wheel_bodies(car.body);
        for body in std::iter::once(car.body).chain(wheels) {
            let activation = self.bodies[body].activation_mut();
            activation.normalized_linear_threshold = RigidBodyActivation::default_normalized_linear_threshold();
            activation.angular_threshold = RigidBodyActivation::default_angular_threshold();
        }
        let impulse = car.mass * throw_coeff * ORIGINAL_GRAVITY * STEP;
        self.bodies[car.body].apply_impulse(Vector3::new(0.0, impulse, 0.0), true);
    }

    /// Колесо отлетело (`Wheel::DetachFromPhysicObj`): его тела и шарнира больше нет.
    pub fn drop_wheel(&mut self, car: &mut Car, wheel: usize) {
        let gone = self.car_wheels.get_mut(&car.body).and_then(|ws| ws.get_mut(wheel)).and_then(Option::take);
        if let Some(w) = gone {
            self.wheel_axles.remove(&w.collider);
            self.wheel_owners.remove(&w.collider);
            self.wheel_grip.remove(&w.collider);
            self.remove_body(w.body);
        }
        if let Some(p) = car.wheel_props.get_mut(wheel) {
            p.2 = false;
        }
    }

    /// Тело корпуса машины, чьё колесо — этот коллайдер.
    pub fn wheel_owner(&self, collider: ColliderHandle) -> Option<RigidBodyHandle> {
        self.wheel_owners.get(&collider).copied()
    }

    pub fn collider_body(&self, collider: ColliderHandle) -> Option<RigidBodyHandle> {
        self.colliders.get(collider)?.parent()
    }

    /// Тела колёс машины (на месте).
    fn wheel_bodies(&self, chassis: RigidBodyHandle) -> Vec<RigidBodyHandle> {
        self.car_wheels.get(&chassis).map_or(Vec::new(), |ws| ws.iter().flatten().map(|w| w.body).collect())
    }

    /// Убрать колёса машины из мира совсем (тела с шарнирами).
    fn remove_wheels(&mut self, chassis: RigidBodyHandle) {
        for w in self.car_wheels.remove(&chassis).unwrap_or_default().into_iter().flatten() {
            self.wheel_axles.remove(&w.collider);
            self.wheel_owners.remove(&w.collider);
            self.wheel_grip.remove(&w.collider);
            self.spaces.remove(&w.body);
            self.remove_body(w.body);
        }
        self.spaces.remove(&chassis);
    }

    /// Прикрепить колёса машины к корпусу шарнирами многозвенной связи (`WheelBody`). Затухание связи — своё у каждого
    /// тела, как у оригинала (`sync_wheel_joints`), поэтому собственное затухание связи rapier снято.
    fn attach_wheels(&mut self, chassis: RigidBodyHandle) {
        if !self.bodies.get(chassis).is_some_and(|b| b.is_dynamic()) {
            return;
        }
        let Some(ws) = self.car_wheels.get_mut(&chassis) else { return };
        for w in ws.iter_mut().flatten().filter(|w| w.joint.is_none()) {
            w.joint = self.multibody_joints.insert(chassis, w.body, w.data, true);
        }
        if let Some(link) = self.multibody_joints.rigid_body_link(chassis).copied() {
            if let Some(mb) = self.multibody_joints.get_multibody_mut(link.multibody) {
                mb.set_self_contacts_enabled(false);
                mb.damping_mut().fill(0.0);
            }
        }
    }

    /// Снять шарниры колёс (машина заморожена): звеном связи может быть только подвижное тело.
    fn detach_wheels(&mut self, chassis: RigidBodyHandle) {
        let Some(ws) = self.car_wheels.get_mut(&chassis) else { return };
        for w in ws.iter_mut().flatten() {
            if let Some(j) = w.joint.take() {
                self.multibody_joints.remove(j, false);
            }
        }
    }

    /// Шарнир колеса для руля и мотора.
    fn wheel_joint(&mut self, joint: Option<MultibodyJointHandle>) -> Option<&mut GenericJoint> {
        let (mb, link) = self.multibody_joints.get_mut(joint?)?;
        Some(&mut mb.link_mut(link)?.joint.data)
    }

    /// Перенос крепления после смятия рамы. Копия шарнира нужна при снятии и возврате колёс из заморозки.
    pub fn set_wheel_mount(&mut self, car: &mut Car, index: usize, at: Vec3, toe: f32) {
        let Some(w) = self.car_wheels.get_mut(&car.body).and_then(|wheels| wheels.get_mut(index)).and_then(Option::as_mut) else { return };
        let previous = w.mount.w_axis.truncate();
        if previous == at && w.toe == toe { return; }
        w.mount.w_axis = at.extend(1.0);
        w.toe = toe;
        w.data.set_local_frame1(iso(at, Quat::from_rotation_y(toe)));
        car.wheels[index].0 = w.mount;
        let (body, joint) = (w.body, w.joint);
        let steering = car.steer * car.wheels[index].1 + toe;
        if let Some(joint) = self.wheel_joint(joint) {
            joint.set_local_frame1(iso(at, Quat::from_rotation_y(steering)));
        }
        let chassis = *self.bodies[car.body].position();
        let mut wheel = chassis.inverse_transform_point(&Point3::from(*self.bodies[body].translation()));
        wheel.x = at.x;
        wheel.z = at.z;
        wheel.y += at.y - previous.y;
        self.bodies[body].set_translation((chassis * wheel).coords, true);
        self.bodies[car.body].wake_up(true);
    }

    /// Перед шагом: затухание каждого тела машины — как у оригинала (`dxStepBody`: скорость × (1 − затухание · шаг) до
    /// интегрирования), и скорости, заданные телам напрямую (скрипт, телепорт, толчок взрыва), — в координаты связи:
    /// корень — скорость корпуса, колесо — ход подвески вдоль «вверх» шарнира и вращение вокруг его оси. Скорость в
    /// связи и есть то, что решатель продолжит; без переноса заданная телу скорость пропала бы.
    fn sync_wheel_joints(&mut self) {
        let h = self.params.dt;
        let mut wheel_speeds = Vec::new();
        for &chassis in self.car_wheels.keys() {
            let Some(link) = self.multibody_joints.rigid_body_link(chassis).copied() else { continue };
            let Some(mb) = self.multibody_joints.get_multibody_mut_internal(link.multibody) else { continue };
            if link.id != 0 || self.bodies.get(chassis).map_or(true, |b| b.is_sleeping() || !b.is_dynamic()) {
                continue;
            }
            // После отрыва колеса (`drop_wheel`) rapier делит связь, и корень остатка — закреплённый, без степеней
            // свободы; свободным его делает только начало шага. Привести корень к виду тела сейчас, иначе скорости
            // корпуса легли бы на места колёс и за конец вектора (вылет при взрыве машины, №271).
            mb.forward_kinematics(&self.bodies, false);
            for l in mb.links() {
                let b = &mut self.bodies[l.rigid_body_handle()];
                let (lin, ang) = (*b.linvel() * (1.0 - LINEAR_DAMPING * h), *b.angvel() * (1.0 - ANGULAR_DAMPING * h));
                b.set_linvel(lin, false);
                b.set_angvel(ang, false);
            }
            wheel_speeds.clear();
            let mut root_speed = None;
            for l in mb.links() {
                let b = &self.bodies[l.rigid_body_handle()];
                let Some(parent) = l.parent_id().and_then(|p| mb.link(p)) else {
                    root_speed = Some([b.linvel().x, b.linvel().y, b.linvel().z, b.angvel().x, b.angvel().y, b.angvel().z]);
                    continue;
                };
                let p = &self.bodies[parent.rigid_body_handle()];
                let frame = parent.local_to_world().rotation * l.joint().data.local_frame1.rotation;
                let lin = frame.inverse() * (b.linvel() - p.linvel() - p.angvel().cross(&(b.center_of_mass() - p.center_of_mass())));
                let ang = frame.inverse() * (b.angvel() - p.angvel());
                wheel_speeds.push((l.assembly_id(), [lin.y, ang.x]));
            }
            let mut v = mb.generalized_velocity_mut();
            if let Some(values) = root_speed.filter(|values| values.len() <= v.len()) {
                v.as_mut_slice()[..values.len()].copy_from_slice(&values);
            }
            for &(at, values) in &wheel_speeds {
                if at + values.len() > v.len() {
                    continue;
                }
                for (i, x) in values.into_iter().enumerate() {
                    v[at + i] = x;
                }
            }
        }
    }

    /// Корпус разнесло взрывом: остова нет, тело остаётся на месте пустым и неподвижным.
    pub fn vanish_car(&mut self, car: &mut Car) {
        car.dead = true;
        for (handle, _) in car.colliders.drain(..) {
            self.colliders.remove(handle, &mut self.islands, &mut self.bodies, true);
        }
        self.remove_wheels(car.body);
        self.bodies[car.body].set_body_type(RigidBodyType::Fixed, true);
        self.static_version += 1;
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

    /// Силы воды за шаг. У оригинала вода — плоские квадраты 32 м на её уровне (`Landscape::ConstructCollisionData`,
    /// `GeomObjectWater`), коллайдер зовётся на каждую пару «геометрия — квадрат воды» с касанием, а касание есть, только
    /// пока тело пересекает поверхность (целиком под водой — нет). Касания коллайдеры отбрасывают — вода машину не держит.
    /// - Коробка корпуса (`CollideVehicleAndWater`): машине — сила `−v · size.y · size.x` (`size` — `GetSize` машины, не
    ///   части), на каждую пару; три части в воде тормозят втрое.
    /// - Колесо (`CollideWheelAndWater`): при скорости колеса от 1 м/с — сила `v · r²` **по ходу** (странность оригинала:
    ///   вода колесо подталкивает, а не держит).
    /// Силы — в единицах оригинала (× `MASS_SCALE`, как массы). Тела вне полной физики (дальние машины) не трогаются.
    /// Возвращает число пар коробок и колёс с водой (для отладки и тестов).
    pub fn water_forces(&mut self, car: &Car, size: Vec3) -> (usize, usize) {
        let Some(water) = self.water_surface.as_ref() else { return (0, 0) };
        let tile = crate::level::TILE;
        // Квадраты воды, которых касается тело: по клеткам под его следом на земле, уровень — между низом и верхом.
        let pairs = |lo: glam::Vec2, hi: glam::Vec2, bottom: f32, top: f32, round: Option<(glam::Vec2, f32)>| {
            if !lo.is_finite() || !hi.is_finite() || !bottom.is_finite() || !top.is_finite() {
                return 0;
            }
            let mut n = 0;
            let (c0, c1) = ((lo.x / tile).floor().max(0.0) as i64, (hi.x / tile).floor() as i64);
            let (r0, r1) = ((lo.y / tile).floor().max(0.0) as i64, (hi.y / tile).floor() as i64);
            let last = water.side as i64 - 1;
            for r in r0..=r1.min(last) {
                for c in c0..=c1.min(last) {
                    let (x0, z0) = (c as f32 * tile, r as f32 * tile);
                    let level = water.level_at(x0 + tile * 0.5, z0 + tile * 0.5);
                    if level <= 0.0 || level <= bottom || level >= top {
                        continue;
                    }
                    // Шар колеса: круг его сечения на уровне воды должен задеть квадрат.
                    if let Some((at, radius)) = round {
                        let d = glam::Vec2::new(at.x.clamp(x0, x0 + tile), at.y.clamp(z0, z0 + tile)) - at;
                        if d.length_squared() > radius * radius {
                            continue;
                        }
                    }
                    n += 1;
                }
            }
            n
        };

        let chassis = &self.bodies[car.body];
        let mut boxes = 0;
        if chassis.is_dynamic() {
            let p = chassis.position();
            let m = Mat4::from_rotation_translation(
                glam::Quat::from_xyzw(p.rotation.i, p.rotation.j, p.rotation.k, p.rotation.w),
                Vec3::new(p.translation.x, p.translation.y, p.translation.z),
            );
            for &(h, _) in &car.colliders {
                let Some(c) = self.colliders.get(h) else { continue };
                let (Some(b), Some(local)) = (c.shape().as_cuboid(), c.position_wrt_parent()) else { continue };
                let mid = m.transform_point3(Vec3::new(local.translation.x, local.translation.y, local.translation.z));
                let half = Vec3::new(b.half_extents.x, b.half_extents.y, b.half_extents.z);
                let r = local.rotation;
                let axes = glam::Mat3::from_mat4(m) * glam::Mat3::from_quat(glam::Quat::from_xyzw(r.i, r.j, r.k, r.w));
                // Полуразмеры коробки по осям мира.
                let reach = axes.x_axis.abs() * half.x + axes.y_axis.abs() * half.y + axes.z_axis.abs() * half.z;
                boxes += pairs(
                    glam::Vec2::new(mid.x - reach.x, mid.z - reach.z),
                    glam::Vec2::new(mid.x + reach.x, mid.z + reach.z),
                    mid.y - reach.y,
                    mid.y + reach.y,
                    None,
                );
            }
            if boxes > 0 {
                let body = &mut self.bodies[car.body];
                let i = -*body.linvel() * (size.y * size.x * boxes as f32 * STEP * MASS_SCALE);
                body.apply_impulse(i, true);
            }
        }

        let mut wheels = 0;
        let wheel_bodies: Vec<(RigidBodyHandle, f32)> = self.car_wheels.get(&car.body).map_or(Vec::new(), |ws| {
            ws.iter()
                .enumerate()
                .filter_map(|(i, w)| Some((w.as_ref()?.body, car.wheel_props.get(i).map_or(0.5, |p| p.0))))
                .collect()
        });
        for (handle, radius) in wheel_bodies {
            let Some(b) = self.bodies.get(handle) else { continue };
            let v = *b.linvel();
            if !b.is_dynamic() || v.norm() < 1.0 {
                continue;
            }
            let t = b.position().translation;
            let at = glam::Vec2::new(t.x, t.z);
            let n = pairs(at - radius, at + radius, t.y - radius, t.y + radius, Some((at, radius)));
            if n > 0 {
                wheels += n;
                let i = v * (radius * radius * n as f32 * STEP * MASS_SCALE);
                self.bodies[handle].apply_impulse(i, true);
            }
        }
        (boxes, wheels)
    }

    /// Убрать машину из мира (`Obj::Remove`): тело и его коллайдеры выключаются — ни шага, ни
    /// столкновений, ни лучей.
    pub fn disable_car(&mut self, car: &Car) {
        for b in std::iter::once(car.body).chain(self.wheel_bodies(car.body)) {
            if let Some(b) = self.bodies.get_mut(b) {
                b.set_enabled(false);
            }
        }
    }

    /// Твёрда ли машина (корпус и колёса): выключенные коллайдеры не сталкиваются и не ловят лучи. Сеть: призрак, возникший
    /// внутри своей машины, проходим, пока они не разъедутся.
    /// Масса колеса — его коллайдера (`.mass`), а rapier считает массу тела только по включённым коллайдерам: колесо без
    /// коллайдера — невесомое звено многозвенной связи (№270), и машина уходила в NaN (№281, №283: призрак гостя на старте
    /// внутри машины хоста). Проходимое колесо держит ту же массу добавочной.
    /// Тело (у машины — с колёсами) касается только неподвижного мира (№286): лежит на земле и постройках, а машины
    /// и всё подвижное проходят сквозь него. Касания разбирает `filter_contact_pair` — коллайдерам тела нужен хук.
    pub fn set_passable(&mut self, body: RigidBodyHandle) {
        let wheels: Vec<RigidBodyHandle> = self.car_wheels.get(&body).map_or(Vec::new(), |w| w.iter().flatten().map(|w| w.body).collect());
        for b in std::iter::once(body).chain(wheels) {
            if !self.passable.insert(b) {
                continue;
            }
            let Some(rb) = self.bodies.get(b) else { continue };
            for &c in rb.colliders() {
                if let Some(col) = self.colliders.get_mut(c) {
                    col.set_active_hooks(col.active_hooks() | ActiveHooks::FILTER_CONTACT_PAIRS);
                }
            }
        }
    }

    pub fn is_passable(&self, body: RigidBodyHandle) -> bool {
        self.passable.contains(&body)
    }

    pub fn set_car_solid(&mut self, car: &Car, solid: bool) {
        let wheels = self.wheel_bodies(car.body);
        for b in std::iter::once(car.body).chain(wheels.iter().copied()) {
            let colliders: Vec<ColliderHandle> = self.bodies.get(b).map_or(Vec::new(), |b| b.colliders().to_vec());
            let mut mass = MassProperties::default();
            for c in colliders {
                if let Some(c) = self.colliders.get_mut(c) {
                    mass += c.mass_properties().transform_by(&c.position_wrt_parent().copied().unwrap_or_else(Isometry::identity));
                    c.set_enabled(solid);
                }
            }
            if wheels.contains(&b) {
                if let Some(body) = self.bodies.get_mut(b) {
                    body.set_additional_mass_properties(if solid { MassProperties::default() } else { mass }, true);
                }
            }
        }
    }

    /// Закрепить машину на месте (корпус и колёса — кинематические, без скоростей) или отпустить. Сеть: игрок в городе
    /// стоит у ворот, пока мир идёт, — его не сдвинуть (`MULTYPLAYER-TODO.md`, «Синхронизация мира»).
    pub fn pin_car(&mut self, car: &Car, pinned: bool) {
        let kind = if pinned { RigidBodyType::KinematicPositionBased } else { RigidBodyType::Dynamic };
        // Звеном многозвенной связи может быть только подвижное тело (№270): закреплённая машина — без связи колёс,
        // как замороженная дистанционной физикой (`set_body_updating`), иначе rapier падает на шаге (#113, сбор у выезда).
        if pinned {
            self.detach_wheels(car.body);
        }
        for b in std::iter::once(car.body).chain(self.wheel_bodies(car.body)) {
            if let Some(b) = self.bodies.get_mut(b) {
                if b.body_type() != kind {
                    b.set_linvel(Vector3::zeros(), true);
                    b.set_angvel(Vector3::zeros(), true);
                    b.set_body_type(kind, true);
                }
            }
        }
        if !pinned {
            self.attach_wheels(car.body);
        }
        self.static_version += 1;
    }

    /// Вернуть спрятанную машину в мир (`PhysicObj::SetVisible` → `EnablePhysics`).
    pub fn enable_car(&mut self, car: &Car) {
        for b in std::iter::once(car.body).chain(self.wheel_bodies(car.body)) {
            if let Some(b) = self.bodies.get_mut(b) {
                b.set_enabled(true);
                b.wake_up(true);
            }
        }
    }

    /// Убрать машину из мира насовсем: тело с коллайдерами корпуса (машину пересобирают).
    /// Касания колёс машины с рельефом и дорогами (у прочего — построек, машин — брызг нет: `CollideWheelDefault`).
    pub fn wheel_touches(&self, car: &Car) -> Vec<WheelTouch> {
        let Some(ws) = self.car_wheels.get(&car.body) else { return Vec::new() };
        let mut out = Vec::new();
        for (i, w) in ws.iter().enumerate() {
            let Some(w) = w else { continue };
            let found = self.narrow.contact_pairs_with(w.collider).filter(|p| p.has_any_active_contact).find_map(|p| {
                let other = if p.collider1 == w.collider { p.collider2 } else { p.collider1 };
                let road = self.roads.contains(&other);
                if !road && Some(other) != self.terrain {
                    return None;
                }
                let m = p.manifolds.iter().find(|m| !m.data.solver_contacts.is_empty())?;
                let point = m.data.solver_contacts[0].point;
                let n = m.data.normal;
                let n = if n.y < 0.0 { -n } else { n };
                let soil = if road { self.road_soil.get(&other).copied().unwrap_or(0) } else { self.soil_tile_at(point.x, point.z) };
                Some((Vec3::new(point.x, point.y, point.z), Vec3::new(n.x, n.y, n.z), road, soil))
            });
            let Some((point, normal, road, soil)) = found else { continue };
            let axle = self.wheel_axles.get(&w.collider).map_or(Vec3::X, |a| Vec3::new(a.x, a.y, a.z));
            let b = &self.bodies[w.body];
            let (v, spin) = (*b.linvel(), *b.angvel());
            let radius = car.wheel_props.get(i).map_or(0.5, |p| p.0);
            out.push(WheelTouch {
                wheel: i,
                braking: car.is_braking() || (car.brake_hold == BrakeHold::Handbrake && car.wheels[i].1 == 0.0),
                effect_type: car.wheel_effects.get(i).cloned().unwrap_or_else(|| "BIG".into()),
                point,
                normal,
                road,
                velocity: Vec3::new(v.x, v.y, v.z),
                slip: (spin.norm() * radius - v.norm()).abs(),
                soil,
                axle,
                radius,
                width: car.wheel_widths.get(i).copied().unwrap_or(radius),
            });
        }
        out
    }

    /// Колёса без касания земли, но не выше `reach` над рельефом (низ колеса; приминание травы, №277): номер колеса,
    /// точка рельефа под ним, скорость и ширина. На кочках колёса машины отрываются на десятые доли секунды (Урал на
    /// поле r1m2 — до 5 раз за 4 с дольше 0,25 с), а трава в 2–3 м высотой под ними всё равно лежит.
    pub fn wheels_near_terrain(&self, car: &Car, reach: f32) -> Vec<(usize, Vec3, Vec3, f32)> {
        let mut out = Vec::new();
        let (Some(ws), Some(terrain)) = (self.car_wheels.get(&car.body), self.terrain) else { return out };
        let Some(ground) = self.colliders.get(terrain) else { return out };
        for (i, w) in ws.iter().enumerate() {
            let Some(w) = w else { continue };
            if self.narrow.contact_pairs_with(w.collider).any(|p| p.has_any_active_contact) {
                continue;
            }
            let b = &self.bodies[w.body];
            let radius = car.wheel_props.get(i).map_or(0.5, |p| p.0);
            let center = *b.translation();
            let ray = Ray::new(Point::from(center), -Vector3::y());
            if !ray_ok(&ray, radius + reach) {
                continue;
            }
            let Some(t) = ground.shape().cast_ray(ground.position(), &ray, radius + reach, true) else { continue };
            let point = ray.point_at(t);
            let v = *b.linvel();
            out.push((i, Vec3::new(point.x, point.y, point.z), Vec3::new(v.x, v.y, v.z), car.wheel_widths.get(i).copied().unwrap_or(radius)));
        }
        out
    }
    /// Касания земли коробками корпуса (приминание травы любой частью машины, №193, решение
    /// пользователя 08.11.2026): каждая точка касания с рельефом (дорога не считается) со
    /// скоростью корпуса и поперечником коробки поперёк хода.
    pub fn hull_touches(&self, car: &Car) -> Vec<HullTouch> {
        let mut out = Vec::new();
        let Some(terrain) = self.terrain else { return out };
        let body = &self.bodies[car.body];
        let v = *body.linvel();
        let velocity = Vec3::new(v.x, v.y, v.z);
        let flat = glam::Vec2::new(velocity.x, velocity.z);
        let forward = body.rotation() * Vector3::z();
        let course = if flat.length_squared() > 0.0025 { flat.normalize() } else { glam::Vec2::new(forward.x, forward.z).normalize_or(glam::Vec2::Y) };
        let across = glam::Vec2::new(-course.y, course.x);
        for (i, &(h, _)) in car.colliders.iter().enumerate() {
            let Some(c) = self.colliders.get(h) else { continue };
            let Some(b) = c.shape().as_cuboid() else { continue };
            let rotation = c.position().rotation;
            let extent: f32 = [Vector3::x(), Vector3::y(), Vector3::z()].iter()
                .zip([b.half_extents.x, b.half_extents.y, b.half_extents.z])
                .map(|(axis, half)| {
                    let w = rotation * axis;
                    glam::Vec2::new(w.x, w.z).dot(across).abs() * half
                })
                .sum();
            let width = extent * 2.0;
            let mut n = 0;
            for p in self.narrow.contact_pairs_with(h) {
                if !p.has_any_active_contact {
                    continue;
                }
                let other = if p.collider1 == h { p.collider2 } else { p.collider1 };
                if other != terrain {
                    continue;
                }
                for m in p.manifolds.iter().filter(|m| !m.data.solver_contacts.is_empty()) {
                    for sc in &m.data.solver_contacts {
                        if n == 16 {
                            break;
                        }
                        let point = sc.point;
                        out.push(HullTouch { spot: i * 16 + n, point: Vec3::new(point.x, point.y, point.z), velocity, width });
                        n += 1;
                    }
                }
            }
        }
        out
    }

    /// Колёса машины в мире: номер, поза тела колеса (с вращением обода — `Wheel::GetRotation`), скорость, радиус.
    pub fn wheel_poses(&self, car: &Car) -> Vec<(usize, Mat4, Vec3, f32)> {
        let Some(ws) = self.car_wheels.get(&car.body) else { return Vec::new() };
        ws.iter()
            .enumerate()
            .filter_map(|(i, w)| {
                let b = self.bodies.get(w.as_ref()?.body)?;
                let (p, r, v) = (b.position().translation, b.position().rotation, b.linvel());
                let m = Mat4::from_rotation_translation(glam::Quat::from_xyzw(r.i, r.j, r.k, r.w), Vec3::new(p.x, p.y, p.z));
                Some((i, m, Vec3::new(v.x, v.y, v.z), car.wheel_props.get(i).map_or(0.5, |p| p.0)))
            })
            .collect()
    }

    /// Ход машины: скорости корпуса, колёса (поза относительно корпуса — сжатие подвески — и скорости), коробка
    /// передач. Пересборка (`rebuild_player`) переносит его на новое тело: у оригинала смена части (`SetPartByName`)
    /// тела не пересоздаёт, и машина едет дальше, как ехала.
    pub fn motion(&self, car: &Car) -> Motion {
        let chassis = &self.bodies[car.body];
        let inverse = chassis.position().inverse();
        let wheels = self.car_wheels.get(&car.body).map_or(Vec::new(), |ws| {
            ws.iter()
                .map(|w| {
                    w.as_ref().map(|w| {
                        let b = &self.bodies[w.body];
                        (inverse * b.position(), *b.linvel(), *b.angvel(), w.mount.w_axis.truncate(), w.toe)
                    })
                })
                .collect()
        });
        Motion { own_velocity: self.own_updates.get(&car.body).filter(|v| v.active).map(|v| v.velocity), lin: *chassis.linvel(), ang: *chassis.angvel(), wheels, gear: car.gear, rpm: car.rpm, avg_rpm: car.avg_rpm, recent_rpm: car.recent_rpm.clone() }
    }

    /// Ход машины для сейва (`PhysicObj::SaveRuntimeValues`, `Vehicle::SaveRuntimeValues`): скорости корпуса, колёса
    /// по номеру (место, поворот, скорости — узел `Wheel`), передача и обороты.
    pub fn saved_motion(&self, car: &Car) -> SavedMotion {
        let v = |x: &Vector3<f32>| Vec3::new(x.x, x.y, x.z);
        let chassis = &self.bodies[car.body];
        let wheels = self.car_wheels.get(&car.body).map_or(Vec::new(), |ws| {
            ws.iter()
                .map(|w| {
                    w.as_ref().map(|w| {
                        let b = &self.bodies[w.body];
                        let (t, q) = (b.position().translation.vector, b.position().rotation.coords);
                        (Vec3::new(t.x, t.y, t.z), Quat::from_xyzw(q.x, q.y, q.z, q.w), v(b.linvel()), v(b.angvel()))
                    })
                })
                .collect()
        });
        SavedMotion { lin: v(chassis.linvel()), ang: v(chassis.angvel()), wheels, gear: Some(car.gear), rpm: Some(car.rpm) }
    }

    /// Ход из сейва (`LoadRuntimeValues`) на только что собранную машину: скорости корпуса и колёс, передача, обороты.
    /// Колёса остаются на местах крепления (их ставит сборка) — место из сейва не берётся: у машин команд оригинал
    /// пишет его в осях команды, а подвеска сядет за шаг.
    pub fn set_saved_motion(&mut self, car: &mut Car, m: &SavedMotion) {
        let chassis = &mut self.bodies[car.body];
        chassis.set_linvel(Vector3::new(m.lin.x, m.lin.y, m.lin.z), true);
        chassis.set_angvel(Vector3::new(m.ang.x, m.ang.y, m.ang.z), true);
        let wheels: Vec<Option<RigidBodyHandle>> = self.car_wheels.get(&car.body).map_or(Vec::new(), |ws| ws.iter().map(|w| w.as_ref().map(|w| w.body)).collect());
        for (i, wb) in wheels.into_iter().enumerate() {
            let Some(wb) = wb else { continue };
            let b = &mut self.bodies[wb];
            let (lin, ang) = m.wheels.get(i).copied().flatten().map_or((m.lin, None), |(_, _, l, a)| (l, Some(a)));
            b.set_linvel(Vector3::new(lin.x, lin.y, lin.z), true);
            if let Some(a) = ang {
                b.set_angvel(Vector3::new(a.x, a.y, a.z), true);
            }
        }
        if let Some(g) = m.gear {
            car.gear = g.min(GEAR_RATIOS.len() - 1);
            car.heard_gear = (car.gear as f32, car.gear);
        }
        if let Some(r) = m.rpm {
            car.rpm = r;
            car.avg_rpm = r;
        }
    }

    /// Перенести ход на машину. Колёса — только если их столько же и стоят они так же (та же машина).
    pub fn set_motion(&mut self, car: &mut Car, m: &Motion, same_wheels: bool) {
        let place = *self.bodies[car.body].position();
        let chassis = &mut self.bodies[car.body];
        chassis.set_linvel(m.lin, true);
        chassis.set_angvel(m.ang, true);
        let wheels: Vec<_> = self.car_wheels.get(&car.body).map_or(Vec::new(), |ws| ws.iter().map(|w| w.as_ref().map(|w| (w.body, w.mount.w_axis.truncate(), w.toe))).collect());
        let same = same_wheels && wheels.len() == m.wheels.len();
        for (i, wb) in wheels.into_iter().enumerate() {
            let Some((wb, mount, toe)) = wb else { continue };
            let b = &mut self.bodies[wb];
            match m.wheels.get(i).copied().flatten().filter(|_| same) {
                Some((mut rel, lin, ang, old_mount, old_toe)) => {
                    rel.translation.vector += Vector3::from((mount - old_mount).to_array());
                    if toe != old_toe {
                        rel.rotation = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), toe - old_toe) * rel.rotation;
                    }
                    b.set_position(place * rel, true);
                    b.set_linvel(lin, true);
                    b.set_angvel(ang, true);
                }
                None => b.set_linvel(m.lin, true),
            }
            self.forget_pose(wb);
        }
        car.gear = m.gear;
        car.heard_gear = (m.gear as f32, m.gear);
        car.rpm = m.rpm;
        car.avg_rpm = m.avg_rpm;
        car.recent_rpm = m.recent_rpm.clone();
        if let Some(velocity) = m.own_velocity {
            self.set_body_updating(car.body,false);
            self.own_updates.get_mut(&car.body).unwrap().velocity = velocity;
        }
    }

    pub fn remove_car(&mut self, car: &Car) {
        // Прицеп этой машины остаётся в мире — его перецепят (`retow`); сама она больше ничей не прицеп.
        self.tows.retain(|_, t| *t != car.body);
        self.remove_wheels(car.body);
        self.remove_body(car.body);
    }

    pub fn remove_body(&mut self, body: RigidBodyHandle) {
        self.own_updates.remove(&body);
        self.bodies.remove(body, &mut self.islands, &mut self.colliders, &mut self.impulse_joints, &mut self.multibody_joints, true);
    }

    /// Что задевает шар: машины, ломаемые объекты, части турелей. Рельеф и постройки не в счёт.
    pub fn sphere_hits(&self, center: Vec3, radius: f32) -> Vec<Hit> {
        let mut hits = Vec::new();
        let at = Isometry3::translation(center.x, center.y, center.z);
        // Рельеф, дороги и сетки построек волне не нужны, а точная проверка шара с ними дорогая (разрыв мины стоил
        // 11 мс): они отсеиваются до неё, по коробкам.
        let wanted = |collider: ColliderHandle, c: &Collider| {
            self.breakable_colliders.contains_key(&collider) || self.scripted_breakable_colliders.contains_key(&collider)
                || self.solid_colliders.contains_key(&collider) || c.parent().is_some_and(|b| !self.bodies[b].is_fixed())
        };
        self.q_intersections_with_shape(&at, &Ball::new(radius), QueryFilter::default().predicate(&wanted), |collider| {
            if let Some(&index) = self.breakable_colliders.get(&collider) {
                if !self.breakables[index].removed {
                    hits.push(Hit::Breakable(self.breakables[index].placement));
                }
            } else if let Some(&(id, _, _)) = self.scripted_breakable_colliders.get(&collider) {
                if !hits.iter().any(|hit| matches!(hit, Hit::ScriptedBreakable(other) if *other == id)) {
                    hits.push(Hit::ScriptedBreakable(id));
                }
            } else if let Some(&placement) = self.solid_colliders.get(&collider) {
                hits.push(Hit::Placement(placement));
            } else if self.colliders[collider].parent().is_some_and(|b| !self.bodies[b].is_fixed()) {
                hits.push(Hit::Car(collider));
            }
            true
        });
        hits
    }

    /// Занято ли место под машину (сеть, безопасная расстановка — `drive/netplace.rs`): коробка `half` с поворотом `rot`
    /// задевает постройки, обстановку, ломаемые объекты, невидимые стены или другие машины. Рельеф и дороги не в счёт
    /// (на них машина и стоит), как и тела машин `except` с их колёсами и прицепами.
    pub fn car_box_blocked(&self, center: Vec3, half: Vec3, rot: Quat, except: &[RigidBodyHandle]) -> bool {
        let at = iso(center, rot);
        let shape = Cuboid::new(Vector3::new(half.x, half.y, half.z));
        let skip = |h: ColliderHandle, c: &Collider| {
            self.terrain == Some(h) || self.roads.contains(&h) || c.parent().is_some_and(|b| except.contains(&self.spaces.get(&b).copied().unwrap_or(b)) || except.contains(&b))
        };
        let wanted = |h: ColliderHandle, c: &Collider| !skip(h, c);
        let mut blocked = false;
        self.q_intersections_with_shape(&at, &shape, QueryFilter::default().predicate(&wanted), |collider| {
            // Убранный ломаемый объект (сбит и исчез) места не занимает.
            blocked = self.breakable_colliders.get(&collider).is_none_or(|&i| !self.breakables[i].removed);
            !blocked
        });
        blocked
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
    /// Обломок: тело в позе `at` (начало модели), коробка `half` с серединой в `center` в его осях.
    pub fn spawn_debris(&mut self, at: Mat4, center: Vec3, half: Vec3, velocity: Vec3, spin: Vec3, mass: f32) -> RigidBodyHandle {
        let (_, rot, pos) = at.to_scale_rotation_translation();
        let body = self.bodies.insert(
            RigidBodyBuilder::dynamic()
                .position(iso(pos, rot))
                .linvel(Vector3::new(velocity.x, velocity.y, velocity.z))
                .angvel(Vector3::new(spin.x, spin.y, spin.z))
                .linear_damping(LINEAR_DAMPING)
                .angular_damping(ANGULAR_DAMPING),
        );
        let collider = ColliderBuilder::cuboid(half.x.max(0.1), half.y.max(0.1), half.z.max(0.1))
            .translation(Vector3::new(center.x, center.y, center.z))
            .mass(mass.max(1.0))
            .friction(0.7)
            .collision_groups(InteractionGroups::new(Group::GROUP_2, Group::ALL));
        self.colliders.insert_with_parent(collider, body, &mut self.bodies);
        body
    }

    /// Объект без физики с геометрией модели (`DisablePhysics` при `GEOM_TYPE_FROM_MODEL`: геометрия остаётся в
    /// мире на месте объекта — кран-босс): кинематическое тело; двигает его хозяин (`place_car`).
    pub fn add_kinematic_model(&mut self, model: &gam::Model, pos: Vec3, rot: Quat) -> RigidBodyHandle {
        let body = self.bodies.insert(RigidBodyBuilder::kinematic_position_based().position(iso(pos, rot)));
        let mut shapes = Vec::new();
        if let Some(mesh) = &model.collision {
            let points = mesh.points.iter().map(|v| Point3::new(v[0], v[1], v[2])).collect();
            let triangles = mesh.triangles.iter().map(|t| [t[0] as u32, t[1] as u32, t[2] as u32]).collect();
            shapes.push(ColliderBuilder::trimesh(points, triangles));
        }
        // Сетка и примитивы вместе (`GetCollisionInfoByServerHandle`).
        for geom in &model.geoms {
            let [x, y, z, w] = geom.rotation;
            let r = Quat::from_xyzw(x, y, z, w);
            let r = if r.length_squared() > 1e-6 { r.normalize() } else { Quat::IDENTITY };
            let sz = Vec3::from(geom.sizes);
            let shape = match geom.kind {
                gam::GEOM_SPHERE => ColliderBuilder::ball(sz.x),
                gam::GEOM_CYLINDER => ColliderBuilder::cylinder(sz.y * 0.5, sz.x),
                _ => ColliderBuilder::cuboid(sz.x * 0.5, sz.y * 0.5, sz.z * 0.5),
            };
            shapes.push(shape.position(iso(Vec3::from(geom.translation), r)));
        }
        for shape in shapes {
            self.colliders.insert_with_parent(shape.friction(0.8), body, &mut self.bodies);
        }
        body
    }

    /// Груз крана в руке (`BossMetalArmLoad`, `COLLIDE_NONE`): коробка, которую ставит хозяин; ни с чем не сталкивается,
    /// а пули и волны её находят.
    pub fn add_load(&mut self, half: Vec3, pos: Vec3, rot: Quat) -> (RigidBodyHandle, ColliderHandle) {
        let body = self.bodies.insert(RigidBodyBuilder::kinematic_position_based().position(iso(pos, rot)));
        let collider = ColliderBuilder::cuboid(half.x.max(0.1), half.y.max(0.1), half.z.max(0.1)).collision_groups(InteractionGroups::new(Group::GROUP_2 | Group::GROUP_4, Group::NONE));
        let collider = self.colliders.insert_with_parent(collider, body, &mut self.bodies);
        (body, collider)
    }

    /// Бросок груза (`EnablePhysics`, `SetLinearVelocity`, `COLLIDE_EXPLODE`): свободное тело с массой прототипа, со
    /// скоростью броска; сталкивается со всем.
    pub fn throw_load(&mut self, body: RigidBodyHandle, collider: ColliderHandle, velocity: Vec3, mass: f32) {
        if let Some(c) = self.colliders.get_mut(collider) {
            c.set_collision_groups(InteractionGroups::new(Group::GROUP_2 | Group::GROUP_4, Group::ALL));
            c.set_mass(mass.max(0.1) * MASS_SCALE);
        }
        let b = &mut self.bodies[body];
        b.set_body_type(RigidBodyType::Dynamic, true);
        self.static_version += 1;
        b.set_linvel(Vector3::new(velocity.x, velocity.y, velocity.z), true);
    }

    /// Тело ни с чем не сталкивается (части тарелки: `CollideBoss04Part…` — пустые обработчики), а лучи и шары его
    /// находят (запросы групп не проверяют).
    /// Ближайшая к `p` точка поверхности коллайдеров машины (прицел прогона: в неё пуля точно попадёт).
    pub fn nearest_on_car(&self, car: &Car, p: glam::Vec3) -> Option<glam::Vec3> {
        let q = Point3::new(p.x, p.y, p.z);
        car.colliders
            .iter()
            .filter_map(|&(c, _)| self.colliders.get(c))
            .map(|c| c.shape().project_point(c.position(), &q, false).point)
            .map(|x| glam::Vec3::new(x.x, x.y, x.z))
            .min_by(|a, b| a.distance_squared(p).total_cmp(&b.distance_squared(p)))
    }

    pub fn ghost_car(&mut self, car: &Car) {
        let wheels: Vec<ColliderHandle> = self.car_wheels.get(&car.body).map_or(Vec::new(), |ws| ws.iter().flatten().map(|w| w.collider).collect());
        for c in car.colliders.iter().map(|c| c.0).chain(wheels) {
            if let Some(c) = self.colliders.get_mut(c) {
                let g = c.collision_groups();
                c.set_collision_groups(InteractionGroups::new(g.memberships, Group::NONE));
            }
        }
    }

    /// Груз твёрдый, но без физики (`COLLIDE_NORMAL` + `DisablePhysics`): тело ставит хозяин, машины о него бьются.
    pub fn solid_load(&mut self, body: RigidBodyHandle, collider: ColliderHandle) {
        if let Some(c) = self.colliders.get_mut(collider) {
            c.set_collision_groups(InteractionGroups::new(Group::GROUP_2 | Group::GROUP_4, Group::ALL));
        }
        let b = &mut self.bodies[body];
        b.set_body_type(RigidBodyType::KinematicPositionBased, true);
        self.static_version += 1;
        b.set_linvel(Vector3::zeros(), true);
        b.set_angvel(Vector3::zeros(), true);
    }

    /// Касание груза (`CalcContactDeltaSpeed`): точка, нормаль и скорость того, чего он касается.
    pub fn load_contact(&self, collider: ColliderHandle) -> Option<(glam::Vec3, glam::Vec3, glam::Vec3)> {
        for pair in self.narrow.contact_pairs_with(collider) {
            if !pair.has_any_active_contact {
                continue;
            }
            let Some(manifold) = pair.manifolds.iter().find(|m| !m.points.is_empty()) else { continue };
            let Some(first) = self.colliders.get(pair.collider1) else { continue };
            let point = first.position() * manifold.points[0].local_p1;
            let other = if pair.collider1 == collider { pair.collider2 } else { pair.collider1 };
            let vel = self.colliders.get(other).and_then(|c| c.parent()).map_or(Vector3::zeros(), |b| *self.bodies[b].linvel());
            let n = manifold.data.normal;
            return Some((glam::Vec3::new(point.x, point.y, point.z), glam::Vec3::new(n.x, n.y, n.z), glam::Vec3::new(vel.x, vel.y, vel.z)));
        }
        None
    }

    /// Касается ли коллайдер чего-нибудь сейчас (первое касание брошенного груза — взрыв).
    pub fn touching(&self, collider: ColliderHandle) -> bool {
        self.narrow.contact_pairs_with(collider).any(|p| p.has_any_active_contact)
    }

    /// Обломок модели (`CompositeObj::Init`, член `Member`): коробка своей доли массы; обломки одной модели друг друга
    /// не задевают (категория 3, маска `0xFFFC`).
    pub fn spawn_member(&mut self, at: Mat4, half: Vec3, mass: f32) -> RigidBodyHandle {
        let (_, rot, pos) = at.to_scale_rotation_translation();
        // Обломки мелкие и тонкие, а толчок разгоняет их до десятков метров в секунду: без непрерывного поиска
        // столкновений они проскакивают сквозь рельеф.
        let body = self.bodies.insert(RigidBodyBuilder::dynamic().position(iso(pos, rot)).linear_damping(LINEAR_DAMPING).angular_damping(ANGULAR_DAMPING).ccd_enabled(true));
        let collider = ColliderBuilder::cuboid(half.x.max(0.05), half.y.max(0.05), half.z.max(0.05))
            .mass(mass.max(0.1) * MASS_SCALE)
            .friction(0.7)
            .collision_groups(InteractionGroups::new(Group::GROUP_2 | Group::GROUP_5, Group::ALL.difference(Group::GROUP_5)));
        self.colliders.insert_with_parent(collider, body, &mut self.bodies);
        // Масса — сразу, а не к шагу: толчок новому обломку (`InitImpulses`) иначе делится на ноль.
        self.bodies[body].recompute_mass_properties_from_colliders(&self.colliders);
        body
    }

    /// Рельеф ODE оригинала — объём: всё, что ниже высоты в точке, касается его на глубину `h − y` и выталкивается
    /// вверх. Heightfield rapier — только поверхность: форма, целиком ушедшая под неё, его не касается, а ушедшая
    /// серединой — толкается вниз. Если середина любой формы машины (корпус, колёса) ниже рельефа, машина целиком
    /// поднимается на глубину самой низкой своей точки, движение вниз гасится. Высота — той же поверхности, что у
    /// heightfield rapier (`Terrain::surface`: треугольники с той же диагональю), а не билинейная: на скрученной ячейке
    /// крутого склона билинейная выше поверхности на полметра, колесо, стоящее на земле, считалось закопанным, и машину
    /// подбрасывало толчками.
    fn unbury(&mut self, chassis: RigidBodyHandle, wreck: bool) {
        if self.bodies[chassis].is_sleeping() {
            return;
        }
        let bodies: Vec<RigidBodyHandle> = std::iter::once(chassis).chain(self.wheel_bodies(chassis)).collect();
        let mut center_depth = 0.0f32;
        for &body in &bodies {
            let rb = &self.bodies[body];
            if !rb.is_dynamic() || !rb.is_enabled() {
                return;
            }
            for &collider in rb.colliders() {
                let center = self.colliders[collider].translation();
                center_depth = center_depth.max(self.ground.surface(center.x, center.z) - center.y);
            }
        }
        if center_depth <= 0.0 {
            return;
        }
        let mut depth = center_depth;
        for &b in &bodies {
            for &c in self.bodies[b].colliders() {
                let Some(co) = self.colliders.get(c) else { continue };
                // Остов может лежать поперёк склона с частью формы ниже рельефа. Если решатель уже
                // держит его на рельефе, подъём всего корпуса лишь начинает падение заново.
                if wreck && self.terrain.and_then(|ground| self.narrow.contact_pair(c, ground))
                    .is_some_and(|pair| pair.has_any_active_contact)
                {
                    return;
                }
                // Остов может лежать на боку. Выводим его центры на поверхность: подъём до
                // самого низкого угла оставлял остов в воздухе и заново начинал падение.
                if wreck {
                    continue;
                }
                let pos = co.position();
                let center = pos.translation.vector;
                let points: Vec<Point3<f32>> = match co.shape().as_cuboid() {
                    Some(cube) => {
                        let h = cube.half_extents;
                        (0..8).map(|i| pos * Point3::new(if i & 1 == 0 { -h.x } else { h.x }, if i & 2 == 0 { -h.y } else { h.y }, if i & 4 == 0 { -h.z } else { h.z })).collect()
                    }
                    None => {
                        let aabb = co.compute_aabb();
                        vec![Point3::new(center.x, aabb.mins.y, center.z)]
                    }
                };
                for p in points {
                    depth = depth.max(self.ground.surface(p.x, p.z) - p.y);
                }
            }
        }
        if depth <= 0.0 {
            return;
        }
        for b in bodies {
            let rb = &mut self.bodies[b];
            let mut iso = *rb.position();
            iso.translation.vector.y += depth;
            rb.set_position(iso, true);
            let v = *rb.linvel();
            rb.set_linvel(Vector3::new(v.x, v.y.max(0.0), v.z), true);
        }
    }

    /// Поднять тело на высоту `y` (середина ушла под рельеф): движение вниз гасится.
    pub fn lift_body(&mut self, body: RigidBodyHandle, y: f32) {
        if let Some(b) = self.bodies.get_mut(body) {
            let mut iso = *b.position();
            iso.translation.vector.y = y;
            b.set_position(iso, true);
            let v = *b.linvel();
            b.set_linvel(Vector3::new(v.x, v.y.max(0.0), v.z), true);
        }
    }

    /// Угловая скорость тела (`SetAngularVelocity`).
    pub fn set_body_angvel(&mut self, body: RigidBodyHandle, w: Vec3) {
        if let Some(b) = self.bodies.get_mut(body) {
            b.set_angvel(Vector3::new(w.x, w.y, w.z), true);
        }
    }

    /// Тело куклы (`GeomObj::SetGeom`): коробка `size` (полные стороны) с массой `mass` в единицах оригинала.
    /// Масса звена распределена шаром, масса якоря корня — коробкой. `solid` ложно для тел без столкновений
    /// (`DisableGeometry`). Тела одной и разных кукол друг друга не задевают.
    pub fn spawn_ragdoll_member(&mut self, at: Mat4, size: Vec3, mass: f32, as_rope: bool, solid: bool, sphere_mass: bool) -> RigidBodyHandle {
        let (_, rot, pos) = at.to_scale_rotation_translation();
        // После тарана нескольких опор лёгкие звенья с длинным плечом связывают тяжёлые столбы в один остров.
        // Удваиваем число подшагов этого острова, чтобы коррекция шарниров не раскачивала всю линию (#157).
        let additional_iterations = if as_rope && sphere_mass { self.params.num_solver_iterations.get() } else { 0 };
        let body = self.bodies.insert(
            RigidBodyBuilder::dynamic()
                .position(iso(pos, rot))
                .linear_damping(LINEAR_DAMPING)
                .angular_damping(ANGULAR_DAMPING)
                .additional_solver_iterations(additional_iterations),
        );
        let m = mass.max(1e-3) * MASS_SCALE;
        let inertia = if sphere_mass {
            let mass_size = if as_rope { crate::ragdoll::ROPE_MASS_SIZE } else { crate::ragdoll::BODY_MASS_SIZE };
            let r = size.max_element() * mass_size;
            Vector3::repeat(0.4 * m * r * r)
        } else {
            Vector3::new(size.y * size.y + size.z * size.z, size.x * size.x + size.z * size.z, size.x * size.x + size.y * size.y) * (m / 12.0)
        };
        let groups = if solid { InteractionGroups::new(Group::GROUP_2 | Group::GROUP_5, Group::ALL.difference(Group::GROUP_5)) } else { InteractionGroups::none() };
        let half = size * 0.5;
        let collider = ColliderBuilder::cuboid(half.x.max(0.02), half.y.max(0.02), half.z.max(0.02))
            .density(0.0)
            .friction(0.7)
            .collision_groups(groups);
        self.colliders.insert_with_parent(collider, body, &mut self.bodies);
        // Масса — сразу, а не к следующему шагу: толчок (`InitImpulses`) приходит в тот же кадр.
        let b = &mut self.bodies[body];
        b.set_additional_mass_properties(MassProperties::new(Point3::origin(), m, inertia), true);
        b.recompute_mass_properties_from_colliders(&self.colliders);
        body
    }

    /// Шарнир куклы `Universal` (`dJointCreateUniversal` + `SetUniversalJointParams`): точки `frame` на обоих телах
    /// совпадают, поворот вокруг оси X рамки запрещён, вокруг Y и Z — в упорах `limits` (без упоров — свободно).
    /// Начало `frame` задаёт точку шарнира в текущей позе обоих тел. Оси `frame` заданы при повороте `child`
    /// в позе `child_place`, как при временной перестановке звена в оригинале.
    pub fn universal_joint(&mut self, parent: RigidBodyHandle, child: RigidBodyHandle, frame: Mat4, child_place: Mat4, limits: Option<([f32; 2], [f32; 2])>) -> ImpulseJointHandle {
        let to_iso = |m: Mat4| {
            let (_, r, t) = m.to_scale_rotation_translation();
            iso(t, r)
        };
        let f = to_iso(frame);
        let local1 = self.bodies[parent].position().inverse() * f;
        let mut local2 = to_iso(child_place).inverse() * f;
        // ODE задаёт якорь в текущей позе, до временной перестановки звена для установки осей.
        local2.translation.vector = self.bodies[child].position().inverse_transform_point(&Point3::from(f.translation.vector)).coords;
        // Кости куклы друг друга не задевают; шарнир к миру касаний не гасит, как в ODE: на теле «мир» висят рельеф и
        // обстановка, и без них сорванный столб проворачивался сквозь землю.
        let mut joint = GenericJointBuilder::new(JointAxesMask::LIN_AXES | JointAxesMask::ANG_X).local_frame1(local1).local_frame2(local2).contacts_enabled(parent == self.world_body);
        if let Some((a, b)) = limits {
            joint = joint.limits(JointAxis::AngY, a).limits(JointAxis::AngZ, b);
        }
        self.impulse_joints.insert(parent, child, joint, true)
    }

    /// Шаровой шарнир (`dJointCreateBall`): тело `child` висит в точке мира `at` на теле `parent` или, без него, на
    /// самом мире.
    pub fn ball_joint(&mut self, parent: Option<RigidBodyHandle>, child: RigidBodyHandle, at: Vec3) -> ImpulseJointHandle {
        let parent = parent.unwrap_or(self.world_body);
        let p = Point3::new(at.x, at.y, at.z);
        let joint = GenericJointBuilder::new(JointAxesMask::LIN_AXES)
            .local_anchor1(self.bodies[parent].position().inverse_transform_point(&p))
            .local_anchor2(self.bodies[child].position().inverse_transform_point(&p))
            .contacts_enabled(parent == self.world_body);
        self.impulse_joints.insert(parent, child, joint, true)
    }

    /// Перенести существующее крепление провода на тело столба, сохранив точку шарнира в мире.
    pub fn reattach_ball_joint(&mut self, joint: ImpulseJointHandle, parent: RigidBodyHandle) -> Option<ImpulseJointHandle> {
        let old = self.impulse_joints.get(joint)?;
        let anchor = self.bodies[old.body1].position() * old.data.local_anchor1();
        let child = old.body2;
        self.remove_joint(joint);
        Some(self.ball_joint(Some(parent), child, Vec3::new(anchor.x, anchor.y, anchor.z)))
    }

    /// Тело пешехода (`PhysicUnit`: `SimplePhysicObj` без физики) — коробка габарита модели на кинематическом теле:
    /// ни с чем не сталкивается (сквозь него проезжают, задевший его гибнет — это решает бой), а пули и волны его
    /// находят (запросы групп не проверяют).
    pub fn spawn_ghost(&mut self, at: Mat4, min: Vec3, max: Vec3) -> (RigidBodyHandle, ColliderHandle) {
        let (_, rot, pos) = at.to_scale_rotation_translation();
        let body = self.bodies.insert(RigidBodyBuilder::kinematic_position_based().position(iso(pos, rot)));
        let half = ((max - min) * 0.5).max(Vec3::splat(0.05));
        let c = (max + min) * 0.5;
        let collider = ColliderBuilder::cuboid(half.x, half.y, half.z).translation(Vector3::new(c.x, c.y, c.z)).collision_groups(InteractionGroups::new(Group::GROUP_2, Group::NONE));
        let handle = self.colliders.insert_with_parent(collider, body, &mut self.bodies);
        (body, handle)
    }

    pub fn remove_joint(&mut self, joint: ImpulseJointHandle) {
        self.impulse_joints.remove(joint, true);
    }

    /// Толчок телу в единицах оригинала (`PhysicObj::AddImpulse`: сила за тик ИИ — импульс).
    pub fn push_body(&mut self, body: RigidBodyHandle, impulse: Vec3) {
        let i = impulse * MASS_SCALE;
        if let Some(b) = self.bodies.get_mut(body) {
            b.apply_impulse(Vector3::new(i.x, i.y, i.z), true);
        }
    }

    /// Скорости тела: линейная и угловая.
    pub fn body_velocities(&self, body: RigidBodyHandle) -> (Vec3, Vec3) {
        let b = &self.bodies[body];
        let (v, w) = (b.linvel(), b.angvel());
        (Vec3::new(v.x, v.y, v.z), Vec3::new(w.x, w.y, w.z))
    }

    pub fn set_body_angular_velocity(&mut self, body: RigidBodyHandle, velocity: Vec3) {
        if let Some(b) = self.bodies.get_mut(body) { b.set_angvel(Vector3::new(velocity.x, velocity.y, velocity.z), true); }
    }

    /// Остров ODE, вынутый из интегратора, сохраняет геометрию. Здесь тела становятся неподвижными,
    /// а не disabled (disabled убрал бы и столкновения). Возвращение обнуляет скорости и силы оригинала.
    pub fn set_body_updating(&mut self, body: RigidBodyHandle, updating: bool) {
        let trailer = self.tows.get(&body).copied();
        let bodies: Vec<_> = std::iter::once(body).chain(self.wheel_bodies(body))
            .chain(trailer.into_iter().flat_map(|t| std::iter::once(t).chain(self.wheel_bodies(t)).collect::<Vec<_>>())).collect();
        let car = self.car_wheels.contains_key(&body);
        for root in std::iter::once(body).chain(trailer) {
            if self.car_wheels.contains_key(&root) {
                let bounds = if updating { None } else { self.pilot_body_bounds(root, Isometry3::identity()) };
                let state = self.own_updates.entry(root).or_default();
                state.active = !updating;
                state.bounds = bounds;
            }
        }
        // Кинематические тела сохраняют геометрию вне интегратора. Они остаются в малом дереве
        // запросов: превращение дальних машин в static заставило бы пересобирать дерево всей карты.
        let want = if updating { RigidBodyType::Dynamic } else if car { RigidBodyType::KinematicPositionBased } else { RigidBodyType::Fixed };
        let roots: Vec<RigidBodyHandle> = std::iter::once(body).chain(trailer).collect();
        if !updating {
            roots.iter().for_each(|&r| self.detach_wheels(r));
        }
        for body in bodies {
            if let Some(b) = self.bodies.get_mut(body) {
                if b.body_type() != want {
                    b.set_body_type(want, true);
                    if updating {
                        b.set_linvel(Vector3::zeros(), true); b.set_angvel(Vector3::zeros(), true);
                        b.reset_forces(true); b.reset_torques(true);
                    }
                }
            }
        }
        if updating {
            roots.iter().for_each(|&r| self.attach_wheels(r));
        }
    }

    pub fn set_body_game_mass(&mut self, body: RigidBodyHandle, mass: f32) {
        let Some(b) = self.bodies.get(body) else { return };
        let mut props = b.mass_properties().local_mprops;
        props.set_mass(mass.max(0.0) * MASS_SCALE, true);
        let colliders = b.colliders().to_vec();
        for c in colliders { if let Some(c) = self.colliders.get_mut(c) { c.set_mass(0.0); } }
        self.bodies[body].set_additional_mass_properties(props, true);
    }

    /// Поставить тело (сейв куклы): место, поворот и скорости.
    pub fn set_body_state(&mut self, body: RigidBodyHandle, pos: Vec3, rot: Quat, lin: Vec3, ang: Vec3) {
        let b = &mut self.bodies[body];
        b.set_position(iso(pos, rot), true);
        b.set_linvel(Vector3::new(lin.x, lin.y, lin.z), true);
        b.set_angvel(Vector3::new(ang.x, ang.y, ang.z), true);
        self.forget_pose(body);
    }

    /// Тело засыпает до первого касания (`DisablePhysicsWithAutoEnable`).
    pub fn sleep_body(&mut self, body: RigidBodyHandle) {
        if let Some(b) = self.bodies.get_mut(body) {
            b.sleep();
        }
    }

    /// Тело в мире и не спит (`GetPhysicState() & 1`).
    pub fn body_awake(&self, body: RigidBodyHandle) -> bool {
        self.bodies.get(body).is_some_and(|b| b.is_enabled() && !b.is_sleeping())
    }

    pub fn body_debug(&self, body: RigidBodyHandle) -> crate::world::BodyDebug {
        let b = &self.bodies[body];
        crate::world::BodyDebug { mass: b.mass() / MASS_SCALE, enabled: b.is_enabled(), updating: b.is_dynamic() }
    }

    /// Убрать коллайдеры с тела «мир» (твёрдая модель из скрипта, ставшая обломками).
    pub fn remove_colliders(&mut self, colliders: &[ColliderHandle]) {
        for &c in colliders {
            self.scripted_breakable_colliders.remove(&c);
            self.colliders.remove(c, &mut self.islands, &mut self.bodies, true);
        }
    }

    /// Тело выключено из мира (`DisablePhysics` + `DisableGeometry`) или включено обратно.
    pub fn set_body_enabled(&mut self, body: RigidBodyHandle, on: bool) {
        if let Some(b) = self.bodies.get_mut(body) {
            b.set_enabled(on);
        }
    }

    /// Положение тела: во время рисования кадра — между положением до последнего шага и после него.
    fn pose(&self, body: RigidBodyHandle) -> Isometry3<f32> {
        let now = *self.bodies[body].position();
        match (self.render_alpha, self.prev_poses.get(&body)) {
            (Some(a), Some(prev)) => prev.lerp_slerp(&now, a.clamp(0.0, 1.0)),
            _ => now,
        }
    }

    /// Запомнить положения подвижных тел перед шагом (для рисования между шагами).
    fn remember_poses(&mut self) {
        self.prev_poses.clear();
        for (h, b) in self.bodies.iter() {
            if !b.is_fixed() {
                self.prev_poses.insert(h, *b.position());
            }
        }
    }

    /// Тело переставлено (телепорт): между шагами оно не должно проехать путь от старого места.
    fn forget_pose(&mut self, body: RigidBodyHandle) {
        if let Some(b) = self.bodies.get(body) {
            self.prev_poses.insert(body, *b.position());
        }
    }

    /// Тело ещё в мире (машину могли пересобрать или убрать).
    pub fn has_body(&self, body: RigidBodyHandle) -> bool {
        self.bodies.contains(body)
    }

    pub fn body_transform(&self, body: RigidBodyHandle) -> Mat4 {
        let iso = self.pose(body);
        let (t, q) = (iso.translation.vector, iso.rotation.coords);
        Mat4::from_rotation_translation(Quat::from_xyzw(q.x, q.y, q.z, q.w), Vec3::new(t.x, t.y, t.z))
    }

    pub fn car_velocity(&self, car: &Car) -> Vec3 {
        if let Some(v) = self.own_updates.get(&car.body).filter(|v| v.active) { return v.velocity; }
        let v = self.bodies[car.body].linvel();
        Vec3::new(v.x, v.y, v.z)
    }

    /// Угловая скорость корпуса, рад/с.
    pub fn car_angvel(&self, car: &Car) -> Vec3 {
        let v = self.bodies[car.body].angvel();
        Vec3::new(v.x, v.y, v.z)
    }

    /// Колёса машины другого игрока (`Car::remote`): руль владельца, мотора и тормоза нет — колёса катятся по земле
    /// сами, как у оригинала свободное колесо на шарнире.
    fn coast(&mut self, car: &mut Car, steer: f32, rotation: UnitQuaternion<f32>) {
        car.steer = steer;
        car.on_ground = 0;
        let wheels: Vec<_> = self.car_wheels.get(&car.body).map_or(Vec::new(), |ws| ws.iter().enumerate().filter_map(|(i, w)| w.as_ref().map(|w| (i, w.collider, w.joint, w.mount, w.toe))).collect());
        for (i, collider, joint, mount, toe) in wheels {
            let steering = car.wheels[i].1;
            let steer_angle = steer * steering + toe;
            if let Some(grip) = self.wheel_grip.get_mut(&collider) {
                grip.side = 1.25;
            }
            if let Some(j) = self.wheel_joint(joint) {
                j.set_local_frame1(iso(mount.w_axis.truncate(), Quat::from_rotation_y(steer_angle)));
                j.set_motor_velocity(JointAxis::AngX, 0.0, 0.0);
                j.set_motor_max_force(JointAxis::AngX, 0.0);
            }
            self.wheel_axles.insert(collider, rotation * (UnitQuaternion::from_axis_angle(&Vector3::y_axis(), steer_angle) * Vector3::x()));
            if self.narrow.contact_pairs_with(collider).any(|p| p.has_any_active_contact) {
                car.on_ground += 1;
            }
        }
    }

    /// Повести машину другого игрока к позе владельца: скорость — его скорость плюс поправка к месту и повороту
    /// (за `1 / gain` с), чтобы тело оставалось телом — в него врезаются, оно толкается и подпрыгивает на подвеске, а за
    /// шаг-другой сходится с владельцем. `teleport` — сразу на место (первая поза, скачок).
    pub fn drive_remote(&mut self, car: &Car, pos: Vec3, rot: Quat, vel: Vec3, ang: Vec3, teleport: bool) {
        if teleport {
            self.place_car(car.body, pos, Some(rot));
        }
        const GAIN: f32 = 10.0;
        const MAX_FIX: f32 = 15.0;
        let body = &self.bodies[car.body];
        let t = body.translation();
        let q = body.rotation();
        let now = Quat::from_xyzw(q.i, q.j, q.k, q.w);
        let fix = ((pos - Vec3::new(t.x, t.y, t.z)) * GAIN).clamp_length_max(MAX_FIX);
        let mut turn = rot * now.inverse();
        if turn.w < 0.0 {
            turn = -turn;
        }
        let (axis, angle) = turn.to_axis_angle();
        let spin = if angle.is_finite() && axis.is_finite() { axis * angle * GAIN } else { Vec3::ZERO };
        let (v, w) = (vel + fix, ang + spin);
        let b = &mut self.bodies[car.body];
        b.set_linvel(Vector3::new(v.x, v.y, v.z), true);
        b.set_angvel(Vector3::new(w.x, w.y, w.z), true);
    }

    /// Составной объект без физики (`ComplexPhysicObj::DisablePhysics`: босс) — тело, которое ставит на место его
    /// логика; пули, взрывы и машины его задевают, а сам он не падает и ни во что не упирается.
    ///
    /// Части с геометрией столкновений модели (сетка и коробки и шары — `m_collisionInfos` частей) встают телу ею, а не
    /// габаритной коробкой: у составного объекта мелкие части висят внутри коробки крупной, и пуля иначе их не нашла бы.
    pub fn make_flyer(&mut self, car: &mut Car, parts: &[(usize, &gam::Model, Mat4)]) -> usize {
        self.bodies[car.body].set_body_type(RigidBodyType::KinematicPositionBased, true);
        self.static_version += 1;
        let mut shaped = 0;
        for &(part, model, local) in parts {
            let (_, r, t) = local.to_scale_rotation_translation();
            let place = iso(t, r);
            let mut shapes = Vec::new();
            if let Some(mesh) = &model.collision {
                let points = mesh.points.iter().map(|v| Point3::new(v[0], v[1], v[2])).collect();
                let triangles = mesh.triangles.iter().map(|t| [t[0] as u32, t[1] as u32, t[2] as u32]).collect();
                shapes.push(ColliderBuilder::trimesh(points, triangles).position(place));
            }
            for geom in &model.geoms {
                let [x, y, z, w] = geom.rotation;
                let gr = Quat::from_xyzw(x, y, z, w);
                let gr = if gr.length_squared() > 1e-6 { gr.normalize() } else { Quat::IDENTITY };
                let s = Vec3::from(geom.sizes);
                let shape = match geom.kind {
                    gam::GEOM_SPHERE => ColliderBuilder::ball(s.x),
                    gam::GEOM_CYLINDER => ColliderBuilder::cylinder(s.y * 0.5, s.x),
                    _ => ColliderBuilder::cuboid(s.x * 0.5, s.y * 0.5, s.z * 0.5),
                };
                shapes.push(shape.position(place * iso(Vec3::from(geom.translation), gr)));
            }
            if shapes.is_empty() {
                continue;
            }
            shaped += 1;
            for (c, _) in car.colliders.iter().filter(|c| c.1 == part) {
                self.colliders.remove(*c, &mut self.islands, &mut self.bodies, false);
            }
            car.colliders.retain(|c| c.1 != part);
            for shape in shapes {
                let handle = self.colliders.insert_with_parent(shape.density(0.0).friction(0.3), car.body, &mut self.bodies);
                car.colliders.push((handle, part));
            }
        }
        for &(c, _) in &car.colliders {
            self.colliders[c].set_active_hooks(ActiveHooks::FILTER_CONTACT_PAIRS);
        }
        self.flyers.insert(car.body);
        shaped
    }

    /// Группировка машины — для фильтра столкновений с боссами.
    pub fn set_belong(&mut self, car: &Car, belong: i32) {
        self.belongs.insert(car.body, belong);
    }

    /// Скорость тела (`SetLinearVelocity`).
    pub fn set_body_velocity(&mut self, body: RigidBodyHandle, velocity: Vec3) {
        self.bodies[body].set_linvel(Vector3::new(velocity.x, velocity.y, velocity.z), true);
    }

    pub fn add_car(&mut self, spec: &VehicleSpec, pos: Vec3, rot: Quat) -> Car {
        // Масса машины (`Vehicle::GetMass`) — корпус и колёса; тело корпуса — без колёс, у них свои тела.
        let mass = spec.mass.max(10.0) * MASS_SCALE;
        let chassis_mass = (spec.mass - spec.wheels.iter().map(|w| w.mass).sum::<f32>()).max(10.0) * MASS_SCALE;
        // Распределение массы — ящик MassSize, сдвинутый на MassTranslation (обычно вниз).
        let s = spec.mass_size;
        let inertia = Vector3::new(s.y * s.y + s.z * s.z, s.x * s.x + s.z * s.z, s.x * s.x + s.y * s.y) * (chassis_mass / 12.0);
        let o = spec.mass_offset;
        if std::env::var_os("EXM_DEBUG_CAR").is_some() {
            eprintln!("{}: масса {} центр масс {:?} ящик {:?}", spec.prototype, spec.mass, o, s);
            for w in &spec.wheels {
                eprintln!("  колесо {:?} радиус {} руль {:?}", w.mount.w_axis.truncate(), w.radius, w.steering);
            }
            for h in &spec.hull {
                eprintln!("  корпус {:?}", h);
            }
            eprintln!("  перед видимых частей {:.2}, коробка частей {:?}", spec.front, spec.parts_box);
        }
        let position = iso(pos, rot);
        let body = self.bodies.insert(
            RigidBodyBuilder::dynamic()
                .position(position)
                .additional_mass_properties(MassProperties::new(Point3::new(o.x, o.y, o.z), chassis_mass, inertia))
                .linear_damping(LINEAR_DAMPING)
                .angular_damping(ANGULAR_DAMPING)
                // Без CCD, как в ODE оригинала: он съедал больше половины шага мира.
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
        if boxes.is_empty() && !spec.prototype.is_empty() {
            boxes.push((0, Vec3::new(0.0, 1.0, 0.0), Vec3::new(s.x * 0.33, 0.5, s.z * 0.4)));
        }
        let mut colliders = Vec::new();
        for (part, c, half) in boxes {
            let collider = ColliderBuilder::cuboid(half.x, half.y, half.z).translation(Vector3::new(c.x, c.y, c.z)).density(0.0).friction(0.3).active_hooks(ActiveHooks::FILTER_CONTACT_PAIRS);
            colliders.push((self.colliders.insert_with_parent(collider, body, &mut self.bodies), part));
        }
        // Подрезанный низ частей (шасси у многих машин — целиком) — только для пуль и волн: ни с чем не сталкивается, как
        // шары орудий. Иначе выстрел по шасси проходил насквозь в землю (решение пользователя 25.10.2026: урон по шасси и
        // колёсам проходит от всего).
        for &(part, center, half) in &spec.hull {
            let (top, bottom) = ((center.y + half.y).min(floor), center.y - half.y);
            if top - bottom > 0.05 {
                let collider = ColliderBuilder::cuboid(half.x, (top - bottom) * 0.5, half.z)
                    .translation(Vector3::new(center.x, (top + bottom) * 0.5, center.z))
                    .density(0.0)
                    .collision_groups(InteractionGroups::new(Group::GROUP_3, Group::NONE));
                colliders.push((self.colliders.insert_with_parent(collider, body, &mut self.bodies), part));
            }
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

        // Масса тела считается лениво, на шаге мира; машине, поставленной между шагами (из скрипта),
        // колёса иначе посчитают силы с нулевой массой и получат NaN.
        self.bodies[body].recompute_mass_properties_from_colliders(&self.colliders);
        let mut wheels = Vec::new();
        let mut bodies = Vec::new();
        for wheel in &spec.wheels {
            let (_, mount_rot, mount_pos) = wheel.mount.to_scale_rotation_translation();
            let place = position * iso(mount_pos, mount_rot);
            let wb = self.bodies.insert(
                RigidBodyBuilder::dynamic().position(place).linear_damping(LINEAR_DAMPING).angular_damping(ANGULAR_DAMPING).can_sleep(false),
            );
            // `SphericBody`: шар радиуса колеса, масса распределена шаром (`dMassSetSphereTotal`). Камера колёса не
            // замечает, как и обломки (`GROUP_2`); `GROUP_6` — колёса.
            let collider = ColliderBuilder::ball(wheel.radius)
                .mass(wheel.mass * MASS_SCALE)
                .friction(1.0)
                .collision_groups(InteractionGroups::new(Group::GROUP_2 | Group::GROUP_6, Group::ALL))
                .active_hooks(ActiveHooks::MODIFY_SOLVER_CONTACTS | ActiveHooks::FILTER_CONTACT_PAIRS);
            let collider = self.colliders.insert_with_parent(collider, wb, &mut self.bodies);
            self.wheel_owners.insert(collider, body);
            self.bodies[wb].recompute_mass_properties_from_colliders(&self.colliders);
            // Пружина шарнира ODE: жёсткость ERP / (CFM · шаг), вязкость (1 − ERP) / CFM; масса в физике × 10 — и они.
            let stiffness = wheel.erp / (wheel.cfm * ODE_STEP) * MASS_SCALE;
            let damping = (1.0 - wheel.erp) / wheel.cfm * MASS_SCALE;
            let joint = GenericJointBuilder::new(JointAxesMask::LIN_X | JointAxesMask::LIN_Z | JointAxesMask::ANG_Y | JointAxesMask::ANG_Z)
                .local_frame1(iso(mount_pos, Quat::IDENTITY))
                .local_frame2(iso(Vec3::ZERO, mount_rot.inverse()))
                .contacts_enabled(false)
                .motor_model(JointAxis::LinY, MotorModel::ForceBased)
                .motor_position(JointAxis::LinY, 0.0, stiffness, damping)
                .motor_model(JointAxis::AngX, MotorModel::ForceBased)
                .motor_velocity(JointAxis::AngX, 0.0, f32::INFINITY)
                .motor_max_force(JointAxis::AngX, 0.0)
                .build();
            self.spaces.insert(wb, body);
            bodies.push(Some(WheelBody { body: wb, collider, joint: None, data: joint, mount: wheel.mount, toe: 0.0 }));
            wheels.push((wheel.mount, wheel.steering));
        }
        self.car_wheels.insert(body, bodies);
        self.attach_wheels(body);
        self.spaces.insert(body, body);
        Car {
            body,
            colliders,
            game_mass: spec.mass,
            hover_without_wheels: spec.size().y*0.5,
            wheels,
            mass,
            steering_speed: spec.steering_speed,
            steer: 0.0,
            requested_steer: 0.0,
            script_steer: None,
            dead: false,
            engine: spec.engine,
            top_speed: spec.max_speed / 3.6,
            wheel_props: spec.wheels.iter().map(|w| (w.radius, w.mass, true)).collect(),
            wheel_effects: spec.wheels.iter().map(|w| w.effect_type.clone()).collect(),
            wheel_widths: spec.wheels.iter().map(|w| w.width).collect(),
            gear: 0,
            rpm: 0.0,
            recent_rpm: std::collections::VecDeque::new(),
            avg_rpm: 0.0,
            heard_gear: (0.0, 0),
            gear_shifts: 0,
            brake_hold: BrakeHold::Off,
            brake: 0.0,
            on_ground: 0,
            fuel: spec.engine.max_fuel,
            towed_by: None,
            hitch: None,
            tow_joint: None,
            pilot: None,
            cruise: spec.max_speed / 3.6,
            forced_torque: None,
            remote: None,
            turbo: (0.0, 1.0),
            on_oil: false,
            stopped: false,
        }
    }

    /// Один шаг длиной `STEP`: управляемые машины (`controlled`: машина игрока, а в сетевой игре — каждого игрока на
    /// этой стороне) слушаются своего ввода, остальные (`parked`) стоят на тормозе. Управляемые идут первыми во всех
    /// списках шага: они же «игроки» для невидимых стен `player_passmap.bin`.
    pub fn step(&mut self, controlled: &mut [(&mut Car, Input)], parked: &mut [&mut Car]) {
        self.remember_poses();
        for car in controlled.iter().map(|(car, _)| &**car).chain(parked.iter().map(|car| &**car)) {
            if !self.own_active(car.body) { self.unbury(car.body, car.dead); }
        }
        let t0 = std::time::Instant::now();
        // Скорости машин до шага и сил колёс: по ним — удар о ломаемый объект (`CollideVehicleAndBreakableObject`
        // разбирает его до `dWorldStep` для любой машины, не только игрока).
        let rams: Vec<Ram> = controlled.iter().map(|(c, _)| &**c)
            .chain(parked.iter().map(|c| &**c))
            .map(|c| {
                let b = &self.bodies[c.body];
                let wheels = self.car_wheels.get(&c.body).map_or(Vec::new(), |ws| ws.iter().flatten().map(|w| w.collider).collect::<Vec<_>>());
                Ram { body: c.body, colliders: c.colliders.iter().map(|c| c.0).chain(wheels).collect(), mass: c.game_mass, velocity: *b.linvel(), spin: *b.angvel() }
            })
            .collect();
        // Скорости тел до шага и до сил колёс: по ним считается сила удара. У оригинала удар разбирает обработчик
        // столкновений ODE (`CalcDamageToVehicles` → `dBodyGetPointVel`) до `dWorldStep`, на скоростях конца прошлого
        // шага; толчок подвески, который ещё погасит касание, в удар не входит.
        let before: HashMap<RigidBodyHandle, (Vector3<f32>, Vector3<f32>, Point3<f32>)> = controlled.iter().map(|(c, _)| &**c)
            .chain(parked.iter().map(|c| &**c))
            .map(|c| {
                let b = &self.bodies[c.body];
                (c.body, (*b.linvel(), *b.angvel(), *b.center_of_mass()))
            })
            .collect();
        for (car, input) in controlled.iter_mut() {
            self.control(car, *input, true);
        }
        for other in parked.iter_mut() {
            self.control(other, Input::default(), false);
        }
        let t1 = std::time::Instant::now();
        let t2 = std::time::Instant::now();
        self.advance(&rams, controlled.len());
        let t3 = std::time::Instant::now();
        self.collect_impacts(controlled, parked, &before);
        self.prof[0] += (t1 - t0).as_secs_f64();
        self.prof[1] += (t3 - t2).as_secs_f64();
        self.prof[2] += t3.elapsed().as_secs_f64();
    }

    /// Касания корпусов машин (`CollideVehicleAnd…` — каждый кадр, пока касаются): скорость сближения по нормали берётся
    /// до шага. Продолжающееся касание — тоже удар, со своей скоростью сближения: трущиеся машины скрежещут
    /// (`ET_PS_VEHICLESPARKLE_SLOW`), а урон ему достаётся, только если сближение быстрее порога.
    fn collect_impacts(&mut self, controlled: &[(&mut Car, Input)], parked: &[&mut Car], before: &HashMap<RigidBodyHandle, (Vector3<f32>, Vector3<f32>, Point3<f32>)>) {
        self.impacts.clear();
        let mut touching = HashSet::new();
        let point_velocity = |body: Option<RigidBodyHandle>, point: &Point3<f32>| {
            body.and_then(|b| before.get(&b)).map_or(Vector3::zeros(), |(lin, ang, com)| lin + ang.cross(&(point - com)))
        };
        for c in controlled.iter().map(|(c, _)| &**c).chain(parked.iter().map(|c| &**c)) {
            for &(own, _) in &c.colliders {
                for pair in self.narrow.contact_pairs_with(own) {
                    if !pair.has_any_active_contact {
                        continue;
                    }
                    let other = if pair.collider1 == own { pair.collider2 } else { pair.collider1 };
                    // Невидимая стена только толкает: ни урона, ни искр (`CollideVehicleAndPassCell`).
                    if self.pass_body.is_some() && self.colliders.get(other).and_then(|c| c.parent()) == self.pass_body {
                        continue;
                    }
                    // Удар, сорвавший объект на этом шаге, уже разобран в `advance`; подвижным телом объект встретит
                    // машину на следующем шаге.
                    if self.breakable_colliders.get(&other).is_some_and(|&i| self.broken_now.iter().any(|&(p, _)| p == self.breakables[i].placement)) {
                        continue;
                    }
                    let key = if own.into_raw_parts() < other.into_raw_parts() { (own, other) } else { (other, own) };
                    if !touching.insert(key) {
                        continue;
                    }
                    let Some(manifold) = pair.manifolds.iter().find(|m| !m.points.is_empty()) else { continue };
                    let Some(first) = self.colliders.get(pair.collider1) else { continue };
                    if self.colliders.get(other).is_none() {
                        continue;
                    }
                    let point = first.position() * manifold.points[0].local_p1;
                    // Колесо чужой машины — та же машина (таран по колёсам — удар машин, урон по шасси); скорость точки —
                    // по её корпусу.
                    let other_body = self.colliders.get(other).and_then(|c| c.parent()).map(|b| if before.contains_key(&b) { b } else { self.wheel_owner(other).unwrap_or(b) });
                    let closing = point_velocity(Some(c.body), &point) - point_velocity(other_body, &point);
                    let speed = closing.dot(&manifold.data.normal).abs();
                    if speed <= self.impact_min_speed {
                        continue;
                    }
                    let other_is_car = other_body.is_some_and(|b| before.contains_key(&b));
                    let breakable = self.breakable_colliders.get(&other).map(|&i| self.breakables[i].placement);
                    let surface = self.surface(other);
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
                    let (p, n) = (glam::Vec3::new(point.x, point.y, point.z), glam::Vec3::new(manifold.data.normal.x, manifold.data.normal.y, manifold.data.normal.z));
                    let relative = Vec3::new(closing.x, closing.y, closing.z);
                    let slide = relative - n * relative.dot(n);
                    let (sum, count) = pair.manifolds.iter().flat_map(|m| &m.points).fold((Vec3::ZERO, 0), |(sum, count), c| {
                        let q = first.position() * c.local_p1;
                        (sum + Vec3::new(q.x, q.y, q.z), count + 1)
                    });
                    let middle = sum / count.max(1) as f32;
                    self.impacts.push(Impact { collider: own, obstacle, speed, point: p, normal: n, middle, slide, surface, breakable });
                    // Вторая машина получает свой удар от того же касания.
                    if other_is_car {
                        self.impacts.push(Impact { collider: other, obstacle: Obstacle::Car(own), speed, point: p, normal: -n, middle, slide: -slide, surface: Surface::Statics, breakable: None });
                    }
                }
            }
        }
    }

    /// Прицепить `trailer` к `tractor` (`Vehicle::_AttachExistingTrailer`): прицеп ставится так,
    /// чтобы его сцепка совпала со сцепкой тягача, и связывается с ним кардаными шарниром — поворот
    /// и наклон до 45°, без крена.
    /// `put` — поставить прицеп в точку сцепки курсом тягача (новый прицеп), иначе он остаётся, где стоит (из сейва).
    pub fn attach_trailer(&mut self, tractor: &Car, trailer: &mut Car, on_tractor: Vec3, on_trailer: Vec3, put: bool) {
        if put {
            let place = *self.bodies[tractor.body].position();
            let at = place * Point3::new(on_tractor.x, on_tractor.y, on_tractor.z);
            let offset = place.rotation * Vector3::new(on_trailer.x, on_trailer.y, on_trailer.z);
            let body = &mut self.bodies[trailer.body];
            body.set_position(Isometry3::from_parts(Translation3::from(at.coords - offset), place.rotation), true);
            body.set_linvel(Vector3::zeros(), true);
            self.forget_pose(trailer.body);
            self.put_wheels(trailer.body);
        }
        let joint = GenericJointBuilder::new(JointAxesMask::LIN_AXES | JointAxesMask::ANG_Z)
            .local_anchor1(Point3::new(on_tractor.x, on_tractor.y, on_tractor.z))
            .local_anchor2(Point3::new(on_trailer.x, on_trailer.y, on_trailer.z))
            .limits(JointAxis::AngX, [-FULL_STEER, FULL_STEER])
            .limits(JointAxis::AngY, [-FULL_STEER, FULL_STEER])
            // Тягач и прицеп друг о друга не бьются: их держит шарнир.
            .contacts_enabled(false);
        trailer.tow_joint = Some(self.impulse_joints.insert(tractor.body, trailer.body, joint, true));
        trailer.towed_by = Some(tractor.body);
        trailer.hitch = Some(on_trailer);
        self.tows.insert(tractor.body, trailer.body);
        self.set_space(trailer.body, self.spaces.get(&tractor.body).copied().unwrap_or(tractor.body));
    }

    /// Призрак прицепа в сети (№345, №347): «на сцепке» у призрака тягача без шарнира — оба тела ведут позы владельца;
    /// пространство тягача — друг о друга не бьются, как прицеп у оригинала. Снимается `detach_trailer`.
    pub fn ghost_tow(&mut self, tractor: &Car, trailer: &mut Car) {
        trailer.towed_by = Some(tractor.body);
        self.set_space(trailer.body, self.spaces.get(&tractor.body).copied().unwrap_or(tractor.body));
    }

    /// Корпус и колёса машины — в пространство `space`.
    fn set_space(&mut self, chassis: RigidBodyHandle, space: RigidBodyHandle) {
        for b in std::iter::once(chassis).chain(self.wheel_bodies(chassis)) {
            self.spaces.insert(b, space);
        }
    }

    /// Тягач пересобран (новое тело): прицеп, которого вёл прежний `old`, цепляется к нему там, где стоит.
    pub fn retow(&mut self, old: RigidBodyHandle, tractor: &Car, trailer: &mut Car, on_tractor: Vec3) {
        if trailer.towed_by != Some(old) {
            return;
        }
        if let Some(j) = trailer.tow_joint.take() {
            self.impulse_joints.remove(j, true);
        }
        self.tows.remove(&old);
        let on_trailer = trailer.hitch.unwrap_or(Vec3::ZERO);
        self.attach_trailer(tractor, trailer, on_tractor, on_trailer, true);
    }

    /// Отцепить прицеп (`Vehicle::DetachTrailer` → `dJointDestroy`).
    pub fn detach_trailer(&mut self, trailer: &mut Car) {
        if trailer.towed_by.take().is_some() {
            self.tows.retain(|_, t| *t != trailer.body);
            // Только шарнир сцепки: на прицепе висят и шарниры его колёс.
            if let Some(j) = trailer.tow_joint.take() {
                self.impulse_joints.remove(j, true);
            }
            self.set_space(trailer.body, trailer.body);
        }
    }

    /// Переставить машину (`SetPosition` из скриптов): место, поворот, скорость — ноль.
    pub fn place_car(&mut self, handle: RigidBodyHandle, pos: Vec3, rot: Option<Quat>) {
        // Прицеп переезжает с тягачом, как стоял за ним.
        let towed = self.tows.get(&handle).copied().filter(|t| self.bodies.contains(*t)).map(|t| (t, self.bodies[handle].position().inverse() * self.bodies[t].position()));
        let body = &mut self.bodies[handle];
        let rot = rot.unwrap_or_else(|| {
            let q = body.rotation();
            Quat::from_xyzw(q.i, q.j, q.k, q.w)
        });
        body.set_position(iso(pos, rot), true);
        body.set_linvel(Vector3::zeros(), true);
        body.set_angvel(Vector3::zeros(), true);
        self.forget_pose(handle);
        self.put_wheels(handle);
        if let Some((trailer, rel)) = towed {
            let at = *self.bodies[handle].position() * rel;
            let (t, q) = (at.translation.vector, at.rotation.coords);
            self.place_car(trailer, Vec3::new(t.x, t.y, t.z), Some(Quat::from_xyzw(q.x, q.y, q.z, q.w)));
        }
    }

    /// Колёса машины — на свои места крепления у корпуса, без скорости (корпус переставлен).
    fn put_wheels(&mut self, handle: RigidBodyHandle) {
        let place = *self.bodies[handle].position();
        let wheels: Vec<_> = self.car_wheels.get(&handle).map_or(Vec::new(), |ws| ws.iter().flatten().map(|w| (w.body, w.mount, w.toe)).collect());
        for (wb, mount, toe) in wheels {
            let (_, r, t) = mount.to_scale_rotation_translation();
            let b = &mut self.bodies[wb];
            b.set_position(place * iso(t, Quat::from_rotation_y(toe) * r), true);
            b.set_linvel(Vector3::zeros(), true);
            b.set_angvel(Vector3::zeros(), true);
            self.forget_pose(wb);
        }
    }

    /// Скорость машины по её курсу (`Vehicle::SetCustomLinearVelocity`): вращение — ноль.
    pub fn set_car_velocity(&mut self, body: RigidBodyHandle, speed: f32) {
        let forward = self.bodies[body].rotation() * Vector3::z();
        for b in std::iter::once(body).chain(self.wheel_bodies(body)) {
            let b = &mut self.bodies[b];
            b.set_linvel(forward * speed, true);
            b.set_angvel(Vector3::zeros(), true);
        }
    }

    /// Скорость машины вектором (`Vehicle::SetLinearVelocity`: корпус, колёса, прицеп — тот же вызов). Вращение не
    /// трогается.
    pub fn set_car_linvel(&mut self, body: RigidBodyHandle, v: Vec3) {
        let trailer = self.tows.get(&body).copied().filter(|t| self.bodies.contains(*t));
        let all: Vec<RigidBodyHandle> = std::iter::once(body).chain(self.wheel_bodies(body)).chain(trailer.into_iter().flat_map(|t| std::iter::once(t).chain(self.wheel_bodies(t)).collect::<Vec<_>>())).collect();
        for b in all {
            if let Some(b) = self.bodies.get_mut(b) {
                b.set_linvel(Vector3::new(v.x, v.y, v.z), true);
            }
        }
    }

    /// Масса машины в единицах оригинала.
    pub fn car_mass(&self, car: &Car) -> f32 {
        car.game_mass
    }

    /// Педали, двигатель, коробка, руль и прижим одной машины (`Vehicle::Update`: `_KeepThrottle`,
    /// `_KeepGearBox`, `_KeepSteer`, `_ApplyStabilizingForces`). У оригинала колёса — тела на
    /// шарнирах с мотором: мотор гонит колесо к целевым оборотам с моментом не больше заданного.
    /// Здесь колесо — луч, и мотор — сила на ободе, которая доводит скорость колеса до целевой.
    /// `player` — машиной правит человек; остальные ждут на месте (`SetThrottle(0, true)`).
    fn control(&mut self, car: &mut Car, input: Input, player: bool) {
        if car.dead && self.bodies[car.body].is_sleeping() {
            return;
        }
        let e = car.engine;
        let own = self.own_active(car.body);
        let (rotation, velocity, mass) = {
            let body = &self.bodies[car.body];
            let velocity = self.own_updates.get(&car.body).filter(|v| v.active).map_or(*body.linvel(), |v| Vector3::new(v.velocity.x,v.velocity.y,v.velocity.z));
            (*body.rotation(), velocity, body.mass())
        };
        if (!self.bodies[car.body].is_dynamic() && !own) || !self.bodies[car.body].is_enabled() {
            return;
        }
        if let Some(steer) = car.remote {
            self.coast(car, steer, rotation);
            return;
        }
        let forward = rotation * Vector3::z();
        let along = forward.dot(&velocity);
        let present: Vec<usize> = (0..car.wheel_props.len()).filter(|&i| car.wheel_props[i].2).collect();
        let etalon = present.first().map_or(0.5, |&i| car.wheel_props[i].0);
        // Средние обороты колёс и двигателя (`_CalcRpms`): вращение каждого колеса в осях машины — длина его части в
        // плоскости XZ со знаком X (оси колеса), среднее по колёсам.
        let wheel_spin = if own { if present.is_empty() { 0.0 } else { along / etalon } } else {
            let inv = rotation.inverse();
            let spins: Vec<f32> = self.car_wheels.get(&car.body).map_or(Vec::new(), |ws| {
                ws.iter()
                    .flatten()
                    .map(|w| {
                        let a = inv * self.bodies[w.body].angvel();
                        a.x.hypot(a.z) * if a.x < 0.0 { -1.0 } else { 1.0 }
                    })
                    .collect()
            });
            if spins.is_empty() { 0.0 } else { spins.iter().sum::<f32>() / spins.len() as f32 }
        };
        car.rpm = GEAR_RATIOS[car.gear] * e.diff_ratio * 108.0 * wheel_spin / std::f32::consts::TAU;
        if car.recent_rpm.len() >= 10 {
            car.recent_rpm.pop_front();
        }
        car.recent_rpm.push_back(car.rpm);
        car.avg_rpm = if car.recent_rpm.len() == 10 { car.recent_rpm.iter().sum::<f32>() * 0.1 } else { 0.0 };
        let rough_sign = |x: f32| if x > 0.000_001 { 1.0 } else if x < -0.000_001 { -1.0 } else { 0.0 };

        // Педали (`view32.cpp`): газ и тормоз — `SetThrottle(±1, autoBrake)`, отпущены —
        // `ReleaseAllPedals`: двигатель слегка тормозит.
        // Машину ведёт ИИ: его педаль всегда с автотормозом, как `SetThrottle(x, true)`.
        let piloted = !player && !car.dead && car.pilot.is_some();
        let input = if piloted { car.pilot.unwrap_or_default() } else { input };
        let live = (player || piloted) && !car.dead;
        let pedal = if live { input.throttle.clamp(-1.0, 1.0) } else { 0.0 };
        // Прицеп только катится (`SetThrottle(0, false)`): без тормоза, пока его тянут.
        let towed = car.towed_by.is_some() && !car.dead;
        let (mut throttle, mut brake, auto_brake) = if towed {
            (0.0, 0.0, false)
        } else if !live || piloted || pedal != 0.0 || input.auto_brake {
            (pedal, 0.0, true)
        } else {
            (0.0, e.self_braking, false)
        };
        if throttle.abs() > 0.001 || (input.auto_brake && car.brake_hold == BrakeHold::Handbrake) {
            car.brake_hold = BrakeHold::Off;
        }
        // `CMiracle3d::Controls`: SetHandBrake идёт после SetThrottle, поэтому ручник
        // действует и при зажатой педали; отпущенный ручник следующая педаль снимает.
        if live && input.handbrake {
            car.brake_hold = BrakeHold::Handbrake;
        }
        // `_KeepThrottle`: педаль против хода — это тормоз; стоя без газа — ручник.
        if auto_brake {
            let sign = rough_sign(throttle);
            // Community patch (ComMod «back sliding vehicle throttle lock»): откат назад до π/2 м/с против педали — не «не
            // туда»; у оригинала −0,1 тормозило машину, чуть съехавшую назад на подъёме, и она не могла тронуться.
            let wrong_way = (wheel_spin.abs() * 9.549_296_6 > 5.0 && rough_sign(car.rpm) * sign <= 0.0) || (wheel_spin.abs() * 9.549_296_6 <= 5.0 && (sign == 0.0 || along * sign < -std::f32::consts::FRAC_PI_2));
            if wrong_way {
                throttle = 0.0;
                brake = 1.0;
            }
        }
        // Прицеп, пока его тянут, на ручник не встаёт. У оригинала встаёт (`_KeepThrottle`: стоял — ручник, а
        // `SetThrottle(0)` прицепа его не снимает), и прицеп всю дорогу «тормозит на ходу» — стоп-сигналы и дым
        // `_BRAKE` (`AT_MOVE2`); момента у него нет, так что ручник ничего не держит. Решение пользователя 03.11.2026, #78.
        if towed {
            car.brake_hold = BrakeHold::Off;
        } else if car.brake_hold == BrakeHold::Off && rough_sign(throttle) == 0.0 && velocity.norm() < 0.5 {
            car.brake_hold = BrakeHold::Parking;
        }
        match car.brake_hold {
            BrakeHold::Parking => {
                throttle = 0.0;
                brake = 1.0;
            }
            BrakeHold::Handbrake if pedal == 0.0 => {
                // LP_GLOW включается только от общего тормоза. Самоторможение здесь заменяет ручник.
                brake = 0.0;
            }
            BrakeHold::Off | BrakeHold::Handbrake => {}
        }
        car.brake = brake;
        let real_throttle = throttle - rough_sign(car.rpm) * brake * 10.0;

        // `_KeepGearBox`: момент по педали, отсечка на предельной скорости, автомат по оборотам.
        let engine_torque = car.forced_torque.unwrap_or(e.max_torque);
        let mut torque = engine_torque * real_throttle.abs();
        car.turbo.0 = (car.turbo.0 - STEP).max(0.0);
        let turbo = if car.turbo.0 > 0.0 { car.turbo.1 } else { 1.0 };
        torque *= turbo;
        let top = turbo * if piloted {
            car.cruise
        } else if player && car.fuel <= 0.0 && e.max_fuel > 0.0 {
            car.top_speed.min(NO_FUEL_SPEED)
        } else {
            car.top_speed
        };
        if wheel_spin.abs() * etalon - top > 0.1 && brake <= e.self_braking + 0.0001 {
            torque = 0.0;
        }
        if car.rpm < e.low_shift && car.gear > 0 {
            car.gear -= 1;
        }
        if car.rpm > e.high_shift && car.gear < GEAR_RATIOS.len() - 1 {
            car.gear += 1;
        }
        car.hear_gear();
        let target_rpm = if throttle > 0.000_001 {
            e.max_rpm
        } else if throttle < -0.000_001 {
            -4000.0
        } else {
            0.0
        } * turbo;
        let driven = present.len().max(1) as f32;

        // `_KeepSteer`: колёса доворачиваются со скоростью руля, к середине — быстрее.
        let target = match car.towed_by.filter(|_| towed) {
            // `_AdjustTrailer`: колёса прицепа поворачивают к тягачу.
            Some(tractor) => {
                let to = rotation.inverse() * (self.bodies[tractor].translation() - self.bodies[car.body].translation());
                to.x.atan2(to.z).clamp(-FULL_STEER, FULL_STEER)
            }
            None if live => input.steer.clamp(-1.0, 1.0) * FULL_STEER,
            None => 0.0,
        };
        let target = car.script_steer.take().unwrap_or(target);
        car.requested_steer = target;
        car.steer = keep_steer(car.steer, target, car.steering_speed);

        if own {
            if let Some(tractor) = car.towed_by {
                let velocity = self.own_updates.get(&tractor).map_or(Vec3::ZERO, |v| v.velocity);
                self.own_updates.get_mut(&car.body).unwrap().velocity = velocity;
                return;
            }
            self.update_point_vehicle(car, real_throttle);
            return;
        }

        // Колёса: руль поворачивает рамку шарнира вокруг «вверх» корпуса; мотор (`_KeepGearBox`: у оригинала все колёса
        // ведущие) гонит колесо к оборотам двигателя с моментом передачи; тормоз — тот же мотор к нулю. Сопротивление
        // качению по грунту (`CollideWheelAndLandscape`) — против хода колеса, по массе колеса на радиус; касания
        // колёс — для прижима и доворота (`m_numWheelsTouchingGround`).
        car.on_ground = 0;
        let handbrake = car.brake_hold == BrakeHold::Handbrake && !car.is_braking();
        let handbrake_torque = engine_torque * (HANDBRAKE * 10.0) * turbo;
        let mut drags = Vec::new();
        let wheel_list: Vec<_> = self
            .car_wheels
            .get(&car.body)
            .map_or(Vec::new(), |ws| ws.iter().enumerate().filter_map(|(i, w)| w.as_ref().map(|w| (i, w.body, w.collider, w.joint, w.mount, w.toe))).collect());
        for (i, wb, collider, joint, mount, toe) in wheel_list {
            let (radius, wheel_mass, _) = car.wheel_props[i];
            let steering = car.wheels[i].1;
            let steer_angle = car.steer * steering + toe;
            let mount_pos = mount.w_axis.truncate();
            let gear_ratio = GEAR_RATIOS[car.gear] * e.diff_ratio * radius;
            // Решение пользователя 04.12.2026: газ продолжает крутить колёса вне ручника.
            let handbraked = handbrake && steering == 0.0;
            let (wheel_torque, wheel_rpm) = if handbraked {
                (handbrake_torque, 0.0)
            } else {
                (torque, target_rpm)
            };
            let max_torque = gear_ratio * wheel_torque * 1.8 / (driven * etalon) * MASS_SCALE;
            let spin = wheel_rpm * etalon * std::f32::consts::TAU / (gear_ratio * 108.0);
            if let Some(j) = self.wheel_joint(joint) {
                j.set_local_frame1(iso(mount_pos, Quat::from_rotation_y(steer_angle)));
                j.set_motor_velocity(JointAxis::AngX, spin, f32::INFINITY);
                j.set_motor_max_force(JointAxis::AngX, max_torque);
            }
            // Ось колеса в мире (`Wheel::GetDirection`): ось X корпуса, повёрнутая рулём.
            self.wheel_axles.insert(collider, rotation * (UnitQuaternion::from_axis_angle(&Vector3::y_axis(), steer_angle) * Vector3::x()));
            // Сцепление турбо: значение, а больше 1 — его квадрат (порог времени `0.0000099999997` оригинала).
            let terrain_grip = if car.turbo.0 > 0.000_01 { if car.turbo.1 <= 1.0 { car.turbo.1 } else { car.turbo.1 * car.turbo.1 } } else { 1.0 };
            let grip = WheelGrip {
                oil: car.on_oil,
                turbo: terrain_grip,
                // 09.12.2026: подтюнил значения для исправления чрезмерного скольжения
                side: if handbraked { HANDBRAKE_SIDE_GRIP } else { 1.25 },
            };
            if grip != WheelGrip::NORMAL {
                self.wheel_grip.insert(collider, grip);
            } else {
                self.wheel_grip.remove(&collider);
            }
            let mut touching = false;
            for pair in self.narrow.contact_pairs_with(collider).filter(|p| p.has_any_active_contact) {
                touching = true;
                let other = if pair.collider1 == collider { pair.collider2 } else { pair.collider1 };
                if Some(other) == self.terrain {
                    if let Some(m) = pair.manifolds.iter().find(|m| !m.data.solver_contacts.is_empty()) {
                        let (_, resistance) = self.ground(Some(other), m.data.solver_contacts[0].point);
                        drags.push((wb, resistance * wheel_mass / radius));
                    }
                }
            }
            if touching {
                car.on_ground += 1;
            }
        }
        for (wb, k) in drags {
            let b = &mut self.bodies[wb];
            let v = *b.linvel();
            b.apply_impulse(-v * (k * STEP * MASS_SCALE), !car.dead);
        }
        let body = &mut self.bodies[car.body];
        // `_ApplyStabilizingForces`: на скорости машину прижимает к земле, а руль доворачивает
        // корпус (назад — в другую сторону), тем сильнее, чем быстрее машина и чем сильнее газ.
        if car.on_ground > 0 && !car.dead {
            let horizontal = velocity.x.hypot(velocity.z);
            if horizontal > 5.0 {
                body.apply_impulse(Vector3::new(0.0, -mass * e.pressing * horizontal * 0.1962 * STEP, 0.0), true);
            }
            let sign = if along < 0.0 { -1.0 } else { 1.0 };
            let control = 1.5 - e.control * 0.01;
            let turn = car.steer * mass * velocity.norm() * e.drift * control * sign * (throttle.abs() * 0.5 + 0.5);
            body.apply_torque_impulse(rotation * Vector3::new(0.0, turn * STEP, 0.0), true);
        }
        // Топливо (`Vehicle::Update`): расход растёт с массой и оборотами.
        if player && !car.dead && e.max_fuel > 0.0 {
            car.fuel = (car.fuel - car.game_mass * car.rpm.abs() * e.fuel_consumption * STEP * 0.000_001).max(0.0);
        }
        // Гвозди (`Vehicle::Update`, `m_stoppageMode`): в конце хода — `SetLinearVelocity(0)` (корпус и колёса) и
        // `SetAngularVelocity(0)`; за шаг физики мотор успевает чуть сдвинуть машину — она ползёт.
        if car.stopped {
            self.stop_body(car.body);
        }
    }

    /// Скорость корпуса и колёс в ноль (`Vehicle::SetLinearVelocity(ZeroVector)` передаёт её колёсам), вращение — у
    /// корпуса.
    fn stop_body(&mut self, chassis: RigidBodyHandle) {
        for wb in self.wheel_bodies(chassis) {
            self.bodies[wb].set_linvel(Vector3::zeros(), true);
        }
        let body = &mut self.bodies[chassis];
        body.set_linvel(Vector3::zeros(), true);
        body.set_angvel(Vector3::zeros(), true);
    }

    /// Деревья запросов по нынешнему миру: подвижное — всегда, неподвижное — когда сменился неподвижный мир (или
    /// `force`).
    pub fn refresh_queries(&mut self, force: bool) {
        let sig = (self.bodies.get(self.world_body).map_or(0, |b| b.colliders().len()), self.static_version);
        if force || sig != self.static_sig {
            self.query.update_with_generator(FixedAabbs { bodies: &self.bodies, colliders: &self.colliders, pass: self.pass_body });
            self.static_sig = sig;
        }
        self.query_moving.update_with_generator(MovingAabbs { bodies: &self.bodies, colliders: &self.colliders });
    }

    /// Ближайшее касание луча в обоих деревьях запросов.
    fn q_cast_ray(&self, ray: &Ray, max: f32, solid: bool, filter: QueryFilter) -> Option<(ColliderHandle, f32)> {
        if !ray_ok(ray, max) {
            return None;
        }
        let fixed = self.query.cast_ray(&self.bodies, &self.colliders, ray, max, solid, filter);
        let moving = self.query_moving.cast_ray(&self.bodies, &self.colliders, ray, fixed.map_or(max, |h| h.1), solid, filter);
        moving.or(fixed)
    }

    /// Все касания луча в обоих деревьях (по одному на коллайдер).
    fn q_intersections_with_ray(&self, ray: &Ray, max: f32, solid: bool, filter: QueryFilter, mut f: impl FnMut(ColliderHandle, RayIntersection) -> bool) {
        if !ray_ok(ray, max) {
            return;
        }
        let mut go = true;
        self.query.intersections_with_ray(&self.bodies, &self.colliders, ray, max, solid, filter, |h, i| {
            go = f(h, i);
            go
        });
        if go {
            self.query_moving.intersections_with_ray(&self.bodies, &self.colliders, ray, max, solid, filter, f);
        }
    }

    /// Все коллайдеры, задетые формой, в обоих деревьях.
    fn q_intersections_with_shape(&self, at: &Isometry3<f32>, shape: &dyn Shape, filter: QueryFilter, mut f: impl FnMut(ColliderHandle) -> bool) {
        let mut go = true;
        self.query.intersections_with_shape(&self.bodies, &self.colliders, at, shape, filter, |h| {
            go = f(h);
            go
        });
        if go {
            self.query_moving.intersections_with_shape(&self.bodies, &self.colliders, at, shape, filter, f);
        }
    }

    pub fn set_gravity(&mut self, mode: Gravity) {
        let y = -mode.acceleration();
        if self.gravity.y == y {
            return;
        }
        self.gravity.y = y;
        if mode == Gravity::Original {
            for (&body, wheels) in &self.car_wheels {
                self.bodies[body].set_gravity_scale(1.0, false);
                for wheel in wheels.iter().flatten() {
                    self.bodies[wheel.body].set_gravity_scale(1.0, false);
                }
            }
        }
    }

    pub fn gravity(&self) -> f32 {
        -self.gravity.y
    }

    /// Сохраняем вес на опирающихся колёсах, чтобы при ComRem пружины не проседали сильнее.
    /// В воздухе весь узел падает с ускорением мира. Параметры шарниров берутся из прототипов.
    fn supported_gravity_scale(narrow: &NarrowPhase, wheels: &[Option<WheelBody>]) -> f32 {
        let supported = wheels.iter().flatten().any(|wheel| {
            narrow.contact_pairs_with(wheel.collider).any(|pair| {
                let sign = if pair.collider2 == wheel.collider { 1.0 } else { -1.0 };
                pair.has_any_active_contact && pair.manifolds.iter().any(|m| {
                    // Нормаль к колесу направлена вверх на опоре. Стены и потолки не держат подвеску.
                    sign * m.data.normal.y > 0.5 && !m.data.solver_contacts.is_empty()
                })
            })
        });
        if supported { 0.5 } else { 1.0 }
    }

    pub fn car_gravity(&self, car: &Car) -> f32 {
        let g = self.gravity();
        if g == ORIGINAL_GRAVITY {
            return g;
        }
        g * self.car_wheels.get(&car.body).map_or(1.0, |wheels| Self::supported_gravity_scale(&self.narrow, wheels))
    }

    /// Rapier пишет последнюю скорость связи в generalized_velocity, а в тела — с предпоследнего подшага.
    /// В свободном полёте переносим итоговую вертикальную скорость, иначе `sync_wheel_joints` на следующем
    /// шаге отбросит часть ускорения падения. Одинаковая поправка всех тел сохраняет скорости хода подвески.
    fn finish_car_fall(&mut self, ram: &Ram) {
        let Some(wheels) = self.car_wheels.get(&ram.body) else { return };
        let Some(link) = self.multibody_joints.rigid_body_link(ram.body).filter(|link| link.id == 0) else { return };
        let body = &self.bodies[ram.body];
        let touches = |c| self.narrow.contact_pairs_with(c).any(|pair| pair.has_any_active_contact);
        if !body.is_dynamic() || !body.is_enabled() || body.is_sleeping()
            || wheels.iter().flatten().any(|w| touches(w.collider)) || body.colliders().iter().copied().any(touches)
        {
            return;
        }
        let Some(multibody) = self.multibody_joints.get_multibody(link.multibody) else { return };
        let Some(&solved_y) = multibody.generalized_velocity().as_slice().get(1) else { return };
        let delta = solved_y - body.linvel().y;
        for b in std::iter::once(ram.body).chain(wheels.iter().flatten().map(|w| w.body)) {
            let body = &mut self.bodies[b];
            body.set_linvel(*body.linvel() + Vector3::new(0.0, delta, 0.0), false);
        }
    }

    /// Шаг мира и разбор того, что сбили машины (игроки и ИИ). Первые `players` из `rams` — машины игроков.
    fn advance(&mut self, rams: &[Ram], players: usize) {
        static DEBUG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let debug_stages = *DEBUG.get_or_init(|| std::env::var_os("EXM_DEBUG_RAPIER").is_some());
        if debug_stages && !self.pipeline.counters.enabled() {
            self.pipeline.counters.enable();
        }
        // Коллайдеры машин игроков (корпус и колёса): их одних держат невидимые стены. Машина одна — берётся готовый список.
        let merged: Vec<ColliderHandle>;
        let player: &[ColliderHandle] = match &rams[..players.min(rams.len())] {
            [] => &[],
            [one] => &one.colliders,
            many => {
                merged = many.iter().flat_map(|r| r.colliders.iter().copied()).collect();
                &merged
            }
        };
        self.sync_wheel_joints();
        if self.gravity() != ORIGINAL_GRAVITY {
            for (&body, wheels) in &self.car_wheels {
                if !self.bodies[body].is_dynamic() || !self.bodies[body].is_enabled() {
                    continue;
                }
                let scale = Self::supported_gravity_scale(&self.narrow, wheels);
                self.bodies[body].set_gravity_scale(scale, false);
                for wheel in wheels.iter().flatten() {
                    self.bodies[wheel.body].set_gravity_scale(scale, false);
                }
            }
        }
        let t = std::time::Instant::now();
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
            &Hooks { belongs: &self.belongs, spaces: &self.spaces, flyers: &self.flyers, passable: &self.passable, wheel_axles: &self.wheel_axles, wheel_grip: &self.wheel_grip, terrain: self.terrain, soil: &self.soil, soil_side: self.soil_side, soil_cell: self.soil_cell, pass_body: self.pass_body, player, pivots: &self.breakable_pivots },
            &(),
        );
        for ram in rams {
            self.finish_car_fall(ram);
        }
        // `EXM_DEBUG_RAPIER`: стадии долгого шага rapier (широкая и узкая фаза, решатель, CCD).
        if debug_stages && (t.elapsed().as_secs_f64() > 0.010 || self.advances == 300) {
            println!("долгий шаг rapier {:.1} мс (шаг {}): {}", t.elapsed().as_secs_f64() * 1000.0, self.advances, self.pipeline.counters);
        }
        self.advances += 1;
        self.settle_breakables();
        self.refresh_queries(false);

        // Во что машина упёрлась на этом шаге (`CollideVehicleAndBreakableObject`): энергия удара — масса машины на
        // квадрат скорости сближения по нормали касания (без половины), скорость — в точке касания до шага. Сильнее порога
        // объект срывается. У оригинала удар разбирается до шага, и касание с сорванным объектом решает тот же шаг; здесь
        // шаг уже упёр машину в неподвижный объект, поэтому её скорость возвращается к той, что до шага: неуничтожимый
        // объект встретит её подвижным телом на следующем шаге, а сквозь уничтожимый она проезжает (касания нет).
        let mut hit = Vec::new();
        for ram in rams {
            let com = *self.bodies[ram.body].center_of_mass();
            let mut rammed = false;
            // Корпус и колёса (`obj1` — часть машины или колесо).
            for (pair, own) in ram.colliders.iter().flat_map(|&c| self.narrow.contact_pairs_with(c).map(move |p| (p, c))) {
                if !pair.has_any_active_contact {
                    continue;
                }
                let other = if pair.collider1 == own { pair.collider2 } else { pair.collider1 };
                let index = self.breakable_colliders.get(&other).copied();
                let scripted = self.scripted_breakable_colliders.get(&other).copied();
                if let Some((id, threshold, true)) = scripted {
                    let (Some(manifold), Some(first)) = (pair.manifolds.iter().find(|m| !m.points.is_empty()), self.colliders.get(pair.collider1)) else { continue };
                    let point = first.position() * manifold.points[0].local_p1;
                    let speed = (ram.velocity + ram.spin.cross(&(point - com))).dot(&manifold.data.normal);
                    if ram.mass * speed * speed > threshold {
                        if !self.scripted_rams.contains(&id) {
                            self.scripted_rams.push(id);
                        }
                        rammed = true;
                    }
                    continue;
                }
                let Some(index) = index else { continue };
                let b = &self.breakables[index];
                if b.broken || b.removed || hit.contains(&index) {
                    continue;
                }
                let (Some(manifold), Some(first)) = (pair.manifolds.iter().find(|m| !m.points.is_empty()), self.colliders.get(pair.collider1)) else { continue };
                let point = first.position() * manifold.points[0].local_p1;
                let at_point = ram.velocity + ram.spin.cross(&(point - com));
                let hit_velocity = at_point.dot(&manifold.data.normal).abs();
                if ram.mass * hit_velocity * hit_velocity > b.critical_energy {
                    hit.push(index);
                    rammed = true;
                }
            }
            if rammed {
                let body = &mut self.bodies[ram.body];
                body.set_linvel(ram.velocity, true);
                body.set_angvel(ram.spin, true);
            }
        }
        for index in hit {
            self.break_loose(index, true);
            self.broken_now.push((self.breakables[index].placement, true));
        }
    }

    /// Ломаемый объект сорван (`BreakableObject::SetState(ENABLED)`). Уничтожимый уходит из мира (`Remove`: на его
    /// месте бой ставит обломки). Коллайдер неуничтожимого уходит с тела «мир» на своё подвижное тело полной массы
    /// прототипа, которое держится шарниром `Universal` за мир у основания — на половину своей толщины над землёй:
    /// клонится по X и Z мира, не вертится (`SetJointAnchor`). `fresh` — сорван сейчас, а не встал сорванным из сейва
    /// (у того шарнира уже нет: `DoTouch`).
    fn break_loose(&mut self, index: usize, fresh: bool) {
        let (place, half, mass, hinge) = {
            let b = &self.breakables[index];
            if b.broken || b.removed {
                return;
            }
            if b.destroyable {
                let placement = b.placement;
                self.remove_breakable(placement);
                return;
            }
            (b.place, b.half, b.mass, b.hinge)
        };
        // Масса — как у оригинала (№251). Центр масс — на половине высоты середины первой формы
        // (`BreakableObject::_Construct`: `m_collisionInfos.front().m_relTranslation.y * 0.5`): у дуба ствол серединой на
        // 8,3 м — центр масс на 4,15 м. Инерция тела с геомами модели — шар радиусом в половину большей стороны первой
        // формы (`GenericBody::SetMass`: `dMassSetSphereTotal`), у коробки `Size` — коробка (`BoxyBody`). До №251 центр
        // масс стоял в середине коробки `Size` (у дуба 17 м — выше шара кроны): упавшее дерево качелями на кроне
        // переваливалось стволом вверх. Формы — без своей массы.
        let m = mass.max(1e-3) * MASS_SCALE;
        let first = self.breakables[index].colliders[0];
        let local = place.inverse() * *self.colliders[first].position();
        let center = Point3::new(0.0, local.translation.y * 0.5, 0.0);
        let props = if self.breakables[index].model_shapes {
            let aabb = self.colliders[first].shape().compute_aabb(&local);
            let r = (aabb.extents().max() * 0.5).max(1e-3);
            MassProperties::from_ball(m / (4.0 / 3.0 * std::f32::consts::PI * r * r * r), r)
        } else {
            MassProperties::from_cuboid(m / (8.0 * half.x * half.y * half.z).max(1e-6), half)
        };
        let props = MassProperties::new(center, props.mass(), props.principal_inertia());
        let body = self.bodies.insert(
            RigidBodyBuilder::dynamic()
                .position(place)
                .linear_damping(LINEAR_DAMPING)
                .angular_damping(ANGULAR_DAMPING)
                .additional_mass_properties(props),
        );
        let inverse = place.inverse();
        for &c in &self.breakables[index].colliders.clone() {
            let world = *self.colliders[c].position();
            // Rapier при смене родителя сразу рассчитывает мировую позу и радиус CCD из локальной позы.
            // У тела «мир» она в координатах карты. Переводим её в оси нового тела до смены родителя.
            self.colliders[c].set_position_wrt_parent(inverse * world);
            self.colliders.set_parent(c, Some(body), &mut self.bodies);
        }
        let b = &mut self.breakables[index];
        b.broken = true;
        b.body = Some(body);
        if fresh {
            let base = place.translation.vector + Vector3::new(0.0, hinge, 0.0);
            let frame = Mat4::from_cols(glam::Vec4::Y, glam::Vec4::Z, glam::Vec4::X, glam::Vec4::new(base.x, base.y, base.z, 1.0));
            let now = self.body_transform(body);
            let joint = self.universal_joint(self.world_body, body, frame, now, None);
            self.breakables[index].joint = Some(joint);
            // «Стопа» — дальний от оси нижний угол форм ниже шарнира: ближе него касания с неподвижным миром гасятся
            // (`Hooks::pivots`, №251).
            let mut foot: f32 = 0.0;
            for &c in &self.breakables[index].colliders {
                let co = &self.colliders[c];
                let Some(local) = co.position_wrt_parent() else { continue };
                let aabb = co.shape().compute_aabb(local);
                if aabb.mins.y < hinge {
                    for (x, z) in [(aabb.mins.x, aabb.mins.z), (aabb.mins.x, aabb.maxs.z), (aabb.maxs.x, aabb.mins.z), (aabb.maxs.x, aabb.maxs.z)] {
                        foot = foot.max(Vector3::new(x, aabb.mins.y - hinge, z).norm());
                    }
                }
                self.colliders[c].set_active_hooks(ActiveHooks::MODIFY_SOLVER_CONTACTS);
            }
            self.breakable_pivots.insert(body, (Point3::from(base), foot));
            // На шарнире весь удар уходит во вращение: верхушка бьёт в землю быстро и без этого прошивает рельеф.
            self.bodies[body].enable_ccd(true);
        }
    }

    /// Сорванные на этих шагах объекты (номера расстановок) и сбиты ли машиной — бою, сменить их состояние
    /// (`BreakableObject::SetState(ENABLED)`: обломки, эффект, провода).
    pub fn take_broken(&mut self) -> Vec<(usize, bool)> {
        std::mem::take(&mut self.broken_now)
    }

    pub fn take_scripted_rams(&mut self) -> Vec<i32> {
        std::mem::take(&mut self.scripted_rams)
    }

    /// Где ломаемый объект расстановки (начало модели — на земле): сорванный — где его тело, убранный — где был убран.
    pub fn breakable_place(&self, placement: usize) -> Option<Mat4> {
        let b = self.breakables.iter().find(|b| b.placement == placement)?;
        let iso = b.body.filter(|_| !b.removed).map_or(b.place, |body| *self.bodies[body].position());
        let (t, q) = (iso.translation.vector, iso.rotation.coords);
        Some(Mat4::from_rotation_translation(Quat::from_xyzw(q.x, q.y, q.z, q.w), Vec3::new(t.x, t.y, t.z)))
    }

    /// Тело сорванного ломаемого объекта расстановки (к нему цепляется оборванный провод).
    pub fn breakable_body(&self, placement: usize) -> Option<RigidBodyHandle> {
        self.breakables.iter().find(|b| b.placement == placement && !b.removed).and_then(|b| b.body)
    }

    /// Живые тела ломаемых объектов одним проходом; для покадрового снимка Lua.
    pub fn breakable_bodies(&self) -> impl Iterator<Item = (usize, RigidBodyHandle)> + '_ {
        self.breakables.iter().filter(|b| !b.removed).filter_map(|b| b.body.map(|body| (b.placement, body)))
    }

    /// `BreakableObject::DoTouch`: сорванный объект на шарнире улёгся (почти не движется) — шарнир снимается, тело
    /// засыпает.
    fn settle_breakables(&mut self) {
        // `EXM_DEBUG_BREAK`: раз в 15 шагов — каждый сорванный неспящий объект: основание, «верх» модели, скорости, шарнир.
        if self.advances % 15 == 0 && std::env::var_os("EXM_DEBUG_BREAK").is_some() {
            for b in self.breakables.iter().filter(|b| b.broken && !b.removed) {
                let Some(rb) = b.body.and_then(|h| self.bodies.get(h)) else { continue };
                if rb.is_sleeping() {
                    continue;
                }
                let (t, up) = (rb.translation(), rb.rotation() * Vector3::y());
                let ground = self.ground.surface(t.x, t.z);
                println!(
                    "ломаемый {}: основание ({:.2} {:.2} {:.2}), над рельефом {:.2}, верх ({:.2} {:.2} {:.2}), v {:.2}, w {:.2}, шарнир {}",
                    b.placement, t.x, t.y, t.z, t.y - ground, up.x, up.y, up.z, rb.linvel().norm(), rb.angvel().norm(), b.joint.is_some()
                );
            }
        }
        for i in 0..self.breakables.len() {
            let b = &mut self.breakables[i];
            let (Some(joint), Some(body)) = (b.joint, b.body) else { continue };
            b.loose_steps += 1;
            if b.loose_steps < 30 {
                continue;
            }
            let rb = &self.bodies[body];
            if rb.linvel().norm_squared() >= 0.01 || rb.angvel().norm_squared() >= 0.2 {
                continue;
            }
            self.breakables[i].joint = None;
            self.breakable_pivots.remove(&body);
            // Без побудки: тело тут же засыпает до касания (`DisablePhysicsWithAutoEnable`). Снятый с побудкой шарнир
            // будил его на следующем шаге, и низ ствола, ушедший в землю у оси, выталкивало — дерево подскакивало
            // на 1,5–2,8 м (№251).
            self.impulse_joints.remove(joint, false);
            self.bodies[body].sleep();
        }
    }

    /// Состояния ломаемых объектов для сейва (`BreakableObject::m_state`): номер расстановки, 0 — стоит,
    /// 1 — сорван (с положением тела), 2 — убран.
    pub fn breakable_states(&self) -> Vec<(usize, u8, Option<(Vec3, Quat)>)> {
        self.breakables
            .iter()
            .map(|b| {
                let state = if b.removed { 2 } else if b.broken { 1 } else { 0 };
                let pose = b.body.filter(|_| state == 1).map(|body| {
                    let (t, q) = (self.bodies[body].translation(), self.bodies[body].rotation().coords);
                    (Vec3::new(t.x, t.y, t.z), Quat::from_xyzw(q.x, q.y, q.z, q.w))
                });
                (b.placement, state, pose)
            })
            .collect()
    }

    /// Сорванные объекты, которые ещё двигаются: номер расстановки и положение в мире.
    pub fn moving_breakables(&self) -> impl Iterator<Item = (usize, Mat4)> + '_ {
        self.breakables.iter().filter(|b| b.broken && !b.removed).filter_map(|b| {
            let body = &self.bodies[b.body?];
            if body.is_sleeping() {
                return None;
            }
            let (t, q) = (body.translation(), body.rotation().coords);
            Some((b.placement, Mat4::from_rotation_translation(Quat::from_xyzw(q.x, q.y, q.z, q.w), Vec3::new(t.x, t.y, t.z))))
        })
    }

    /// Место и радиус ломаемых объектов для поиска свободной позиции.
    pub fn breakable_obstacles(&self) -> impl Iterator<Item = (Vec3, f32)> + '_ {
        self.breakables.iter().filter(|b| !b.removed && b.radius > 0.01).map(|b| {
            let t = b.body.map_or(&b.place.translation.vector, |body| self.bodies[body].translation());
            (Vec3::new(t.x, t.y, t.z), b.radius)
        })
    }

    pub fn body_velocity(&self, body: RigidBodyHandle) -> Vec3 {
        if let Some(v) = self.own_updates.get(&body).filter(|v| v.active) { return v.velocity; }
        let v = self.bodies[body].linvel();
        Vec3::new(v.x, v.y, v.z)
    }

    /// Сколько в мире коллайдеров, тел и пар столкновений (`EXM_PROFILE`).
    pub fn counters(&self) -> String {
        let pairs: Vec<_> = self.narrow.contact_pairs().collect();
        let big = |h: ColliderHandle| Some(h) == self.terrain || self.colliders.get(h).is_some_and(|c| c.compute_aabb().extents().x > 500.0);
        let with_big = pairs.iter().filter(|p| big(p.collider1) || big(p.collider2)).count();
        let fixed = |h: ColliderHandle| self.colliders.get(h).and_then(|c| c.parent()).map_or(true, |b| !self.bodies[b].is_dynamic());
        let static_static = pairs.iter().filter(|p| fixed(p.collider1) && fixed(p.collider2)).count();
        // Неспящие подвижные — то, что решает шаг rapier (№146); машины не засыпают, как у оригинала (автоотключения нет).
        let awake = self.bodies.iter().filter(|(_, b)| b.is_dynamic() && !b.is_sleeping()).count();
        let own = self.own_updates.values().filter(|v| v.active).count();
        format!("коллайдеров {}, тел {} (неспящих подвижных {awake}), упрощённых машин {own}, пар {} (с телами на всю карту {}, неподвижных с неподвижными {})", self.colliders.len(), self.bodies.len(), pairs.len(), with_big, static_static)
    }

    pub fn broken_count(&self) -> usize {
        self.breakables.iter().filter(|b| b.broken).count()
    }

    /// Положение корпуса в мире.
    /// Коробки корпуса машины (без шаров орудий): коллайдер, часть, середина и полуразмеры в осях машины.
    pub fn car_boxes<'a>(&'a self, car: &'a Car) -> impl Iterator<Item = (ColliderHandle, usize, glam::Vec3, glam::Vec3)> + 'a {
        car.colliders
            .iter()
            .filter_map(move |&(h, part)| {
                let c = self.colliders.get(h)?;
                let b = c.shape().as_cuboid()?;
                let t = c.position_wrt_parent()?.translation;
                Some((h, part, glam::Vec3::new(t.x, t.y, t.z), glam::Vec3::new(b.half_extents.x, b.half_extents.y, b.half_extents.z)))
            })
    }

    /// Коробка корпуса заново (вмятины, `deform.rs`). Масса тела та же: плотность коробок корпуса нулевая.
    pub fn set_car_box(&mut self, collider: ColliderHandle, center: glam::Vec3, half: glam::Vec3) {
        if let Some(c) = self.colliders.get_mut(collider) {
            c.set_shape(SharedShape::cuboid(half.x.max(0.01), half.y.max(0.01), half.z.max(0.01)));
            c.set_translation_wrt_parent(Vector3::new(center.x, center.y, center.z));
        }
    }

    pub fn car_transform(&self, car: &Car) -> Mat4 {
        let iso = self.pose(car.body);
        let (t, q) = (iso.translation.vector, iso.rotation.coords);
        Mat4::from_rotation_translation(Quat::from_xyzw(q.x, q.y, q.z, q.w), Vec3::new(t.x, t.y, t.z))
    }

    /// Скорость вдоль корпуса, м/с.
    pub fn car_speed(&self, car: &Car) -> f32 {
        let body = &self.bodies[car.body];
        if let Some(v) = self.own_updates.get(&car.body).filter(|v| v.active) {
            let d = body.rotation()*Vector3::z();
            return v.velocity.dot(Vec3::new(d.x,d.y,d.z));
        }
        (body.rotation() * Vector3::z()).dot(body.linvel())
    }

    /// Положения колёс в мире — тел колёс (снятое — на точке крепления).
    pub fn wheel_transforms(&self, car: &Car) -> Vec<Mat4> {
        let chassis = self.car_transform(car);
        let ws = self.car_wheels.get(&car.body);
        car.wheels
            .iter()
            .enumerate()
            .map(|(i, (mount, _))| match ws.and_then(|ws| ws.get(i)).and_then(Option::as_ref) {
                Some(w) => self.body_transform(w.body),
                None => chassis * *mount,
            })
            .collect()
    }

    /// Крепление для модели в мастерской с учётом смятия и схождения.
    pub fn wheel_model_mount(&self, car: &Car, index: usize) -> Option<Mat4> {
        let wheel = self.car_wheels.get(&car.body)?.get(index)?.as_ref()?;
        let (scale, rot, at) = wheel.mount.to_scale_rotation_translation();
        Some(Mat4::from_scale_rotation_translation(scale, Quat::from_rotation_y(wheel.toe) * rot, at))
    }

    /// Ход колёс вверх от точки крепления в осях машины.
    pub fn wheel_rise(&self, car: &Car, places: &[Mat4]) -> Vec<f32> {
        let inv = self.car_transform(car).inverse();
        places.iter().zip(&car.wheels).map(|(w, (mount, _))| inv.transform_point3(w.w_axis.truncate()).y - mount.w_axis.y).collect()
    }

    pub fn wheels_on_ground(&self, car: &Car) -> usize {
        car.on_ground
    }

    /// Для отладки: касание и ход каждого колеса.
    pub fn wheel_debug(&self, car: &Car) -> String {
        let ws = self.car_wheels.get(&car.body);
        self.wheel_rise(car, &self.wheel_transforms(car))
            .iter()
            .enumerate()
            .map(|(i, rise)| {
                let touch = ws.and_then(|ws| ws.get(i)).and_then(Option::as_ref).is_some_and(|w| self.narrow.contact_pairs_with(w.collider).any(|p| p.has_any_active_contact));
                format!("{}{rise:.2}", if touch { "+" } else { "-" })
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Шаг слышимой передачи (`Car::hear_gear`): сглаженная передача `(среднее, слышимая)` за 0,3 с; щелчок — когда среднее
/// ушло от слышимой больше чем на 0,7.
fn heard_shift((avg, heard): &mut (f32, usize), gear: usize) -> bool {
    *avg += (gear as f32 - *avg) * (1.0 - (-STEP / 0.3).exp());
    if *avg > *heard as f32 + 0.7 {
        *heard += 1;
    } else if *avg < *heard as f32 - 0.7 && *heard > 0 {
        *heard -= 1;
    } else {
        return false;
    }
    true
}

/// У сетки с наружным обходом согласуем нормали соседних треугольников (`FIX_INTERNAL_EDGES`).
/// Так колесо на стыке трубы получает опору от поверхности, как и на сетке дороги (#133).
/// Плоская сетка, обратный обход (у некоторых мостов) и расходящиеся нормали сохраняют двусторонние контакты.
fn solid_mesh_flags(points: &[Point3<f32>], triangles: &[[u32; 3]]) -> TriMeshFlags {
    let Some(&origin) = points.first() else { return TriMeshFlags::empty() };
    let mut vertex_ids = HashMap::new();
    let vertices: Vec<_> = points.iter().enumerate().map(|(i, point)| {
        let key = [point.x, point.y, point.z].map(|v| if v == 0.0 { 0 } else { v.to_bits() });
        *vertex_ids.entry(key).or_insert(i)
    }).collect();
    let mut oriented_edges = HashSet::new();
    let mut signed_volume = 0.0f64;
    for &[a, b, c] in triangles {
        let [a, b, c] = [a, b, c].map(|i| vertices[i as usize]);
        let area = (points[b] - points[a]).cross(&(points[c] - points[a]));
        if area.norm_squared() == 0.0 {
            continue;
        }
        for edge in [(a, b), (b, c), (c, a)] {
            if !oriented_edges.insert(edge) {
                return TriMeshFlags::empty();
            }
        }
        signed_volume += f64::from((points[a] - origin).dot(&area));
    }
    if signed_volume > 0.0 { TriMeshFlags::FIX_INTERNAL_EDGES } else { TriMeshFlags::empty() }
}

#[cfg(test)]
mod tests {
    #[test]
    fn gravity_modes_change_free_fall_without_changing_suspension_sag() {
        use super::*;
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        for prototype in ["Sml301", "MolokovozTrailer"] {
            let spec = crate::vehicle::build(&game, prototype).unwrap();
            let run = |mode: Gravity| {
                let mut world = Physics::new(&terrain);
                world.set_gravity(mode);
                let mut car = world.add_car(&spec, Vec3::new(100.0, 10.0, 100.0), Quat::IDENTITY);
                let body = world.bodies.insert(RigidBodyBuilder::dynamic().translation(Vector3::new(120.0, 10.0, 100.0)).additional_mass(1.0));
                world.step(&mut [], &mut [&mut car]);
                let car_accel = -world.car_velocity(&car).y / STEP;
                let body_accel = -world.bodies[body].linvel().y / STEP;
                assert!((car_accel - mode.acceleration()).abs() < 0.05, "{prototype} {mode:?}: {car_accel}");
                assert!((body_accel - mode.acceleration()).abs() < 0.05, "{mode:?}: {body_accel}");
                for _ in 0..360 {
                    world.step(&mut [], &mut [&mut car]);
                }
                assert_eq!(world.car_gravity(&car), ORIGINAL_GRAVITY);
                let rest = (world.car_transform(&car).w_axis.y, world.wheel_rise(&car, &world.wheel_transforms(&car)));
                world.set_gravity(Gravity::Original);
                assert_eq!(world.bodies[car.body].gravity_scale(), 1.0);
                assert!(world.wheel_bodies(car.body).iter().all(|&w| world.bodies[w].gravity_scale() == 1.0));
                eprintln!("{prototype} {mode:?}: a={car_accel:.3}, h={:.4}, suspension={:?}", rest.0, rest.1);
                rest
            };
            let (comrem_height, comrem_rise) = run(Gravity::ComRem);
            let (original_height, original_rise) = run(Gravity::Original);
            assert!((comrem_height - original_height).abs() < 0.005, "{prototype}");
            assert!(comrem_rise.iter().zip(original_rise).all(|(comrem, original)| (comrem - original).abs() < 0.005), "{prototype}");
        }
    }

    /// №280: луч с NaN или нулевым направлением parry роняет паникой в `clip_aabb_line`; лучи физики его пропускают.
    #[test]
    fn bad_rays_find_nothing_instead_of_panicking() {
        use super::*;
        let nan = f32::NAN;
        // Сама причина: у parry 0.17 такой луч по коробке — паника.
        let cuboid = Cuboid::new(Vector3::new(1.0, 1.0, 1.0));
        let bad = Ray::new(Point3::new(0.0, nan, 0.0), -Vector3::y());
        assert!(std::panic::catch_unwind(|| cuboid.cast_local_ray_and_get_normal(&bad, 10.0, true)).is_err());
        let zero = Ray::new(Point3::new(0.0, 0.0, 0.0), Vector3::zeros());
        assert!(std::panic::catch_unwind(|| cuboid.cast_local_ray_and_get_normal(&zero, 10.0, true)).is_err());

        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        let mut p = Physics::new(&terrain);
        p.refresh_queries(true);
        let from = Vec3::new(100.0, 10.0, 100.0);
        assert!(p.static_ray(from, -Vec3::Y, 50.0).is_some());
        assert!(p.static_ray(Vec3::new(100.0, nan, 100.0), -Vec3::Y, 50.0).is_none());
        assert!(p.static_ray(from, Vec3::new(nan, nan, nan), 50.0).is_none());
        assert!(p.static_ray(from, Vec3::ZERO, 50.0).is_none());
        // Нулевое направление из точки внутри коробки рельефа — как раз то, что parry роняет.
        assert!(p.static_ray(Vec3::new(100.0, 0.0, 100.0), Vec3::ZERO, 50.0).is_none());
        assert!(p.static_ray(Vec3::new(3.0e10, 10.0, 100.0), Vec3::new(-1.0, -0.1, 0.0), 50.0).is_none());
        assert!(p.static_ray(from, -Vec3::Y, nan).is_none());
        assert!(p.ground_for_vehicle(nan, nan).is_none());
    }

    /// `CollideWheelAndWater`/`CollideVehicleAndWater`: колесо, пересекающее воду, вода подталкивает по ходу (от 1 м/с),
    /// коробку корпуса — тормозит; целиком под водой касаний нет.
    #[test]
    fn water_pushes_wheels_and_drags_hull_only_at_surface() {
        use super::*;
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        let mut p = Physics::new(&terrain);
        let mut car = p.add_car(&crate::vehicle::build(&game, "Sml301").unwrap(), Vec3::new(100.0, 2.0, 100.0), Quat::IDENTITY);
        p.refresh_queries(true);
        for _ in 0..120 {
            p.step(&mut [], &mut [&mut car]);
        }
        let water = |p: &mut Physics, metres: f32| {
            let level = (metres / crate::level::WATER_STEP).round() as u16;
            p.water_surface = Some(crate::level::Water { side: 16, levels: vec![level; 16 * 16] });
        };
        let wheels = p.wheel_bodies(car.body);
        let go = |p: &mut Physics, speed: f32| {
            for &h in std::iter::once(&car.body).chain(wheels.iter()) {
                p.bodies[h].set_linvel(Vector3::new(0.0, 0.0, speed), true);
            }
        };
        let (radius, wheel_y) = (car.wheel_props[0].0, p.bodies[wheels[0]].translation().y);

        // Вода по нижнюю половину колёс: колёса в ней, корпус (поднят над землёй) — нет.
        water(&mut p, wheel_y - radius * 0.5);
        go(&mut p, 5.0);
        let (boxes, touched) = p.water_forces(&car, Vec3::ONE);
        assert_eq!(boxes, 0);
        assert_eq!(touched, wheels.len(), "колёса на уровне воды");
        assert!(p.bodies[wheels[0]].linvel().z > 5.0, "вода подталкивает колесо по ходу");
        // Медленнее 1 м/с — силы нет.
        go(&mut p, 0.5);
        assert_eq!(p.water_forces(&car, Vec3::ONE).1, 0);
        assert_eq!(p.bodies[wheels[0]].linvel().z, 0.5);

        // Вода по верх колёс и выше — корпус пересекает её и тормозится.
        water(&mut p, wheel_y + radius + 0.3);
        go(&mut p, 5.0);
        let (boxes, _) = p.water_forces(&car, Vec3::new(2.0, 1.5, 4.0));
        assert!(boxes > 0, "корпус в воде");
        assert!(p.bodies[car.body].linvel().z < 5.0, "вода тормозит корпус");

        // Целиком под водой — касаний нет ни у чего.
        water(&mut p, 40.0);
        go(&mut p, 5.0);
        assert_eq!(p.water_forces(&car, Vec3::ONE), (0, 0));
        assert_eq!(p.bodies[car.body].linvel().z, 5.0);

        // Даже коллайдер с ошибочными габаритами обходит только существующие тайлы.
        let collider = car.colliders[0].0;
        p.colliders[collider].set_shape(SharedShape::cuboid(1.0e12, 1.0e12, 1.0e12));
        let chassis_y = p.bodies[car.body].translation().y;
        water(&mut p, chassis_y);
        let (boxes, _) = p.water_forces(&car, Vec3::ONE);
        assert!(boxes >= 16 * 16);
    }

    #[test]
    fn script_body_properties_keep_geometry_and_reset_motion_on_return() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let level = Level::load(&game, "r1m1").unwrap();
        let mut p = Physics::new(&level.terrain);
        let body = p.spawn_member(Mat4::from_translation(Vec3::new(200.0, 400.0, 200.0)), Vec3::ONE, 3.0);
        let colliders = p.bodies[body].colliders().to_vec();
        p.set_body_angular_velocity(body, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(p.body_velocities(body).1, Vec3::new(1.0, 2.0, 3.0));
        p.set_body_game_mass(body, 7.0);
        p.bodies[body].recompute_mass_properties_from_colliders(&p.colliders);
        assert!((p.bodies[body].mass() - 7.0 * MASS_SCALE).abs() < 0.01);
        p.set_body_updating(body, false);
        assert!(p.bodies[body].is_fixed() && p.bodies[body].is_enabled());
        assert!(colliders.iter().all(|c| p.colliders[*c].is_enabled()));
        p.set_body_updating(body, true);
        assert!(p.bodies[body].is_dynamic());
        assert_eq!(p.body_velocities(body), (Vec3::ZERO, Vec3::ZERO));
    }
    use super::*;

    /// Приминание травы корпусом (№193, решение пользователя 08.11.2026): у стоящей на колёсах
    /// машины коробки корпуса земли не касаются (`hull_touches` пуст), у лежащей на боку —
    /// касаются с шириной поперёк хода.
    #[test]
    fn hull_touching_ground_presses_grass() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let level = Level::load(&game, "r1m1").unwrap();
        let mut p = Physics::new(&level.terrain);
        let spec = crate::vehicle::build(&game, "Bug").unwrap();
        let (x, z) = (3200.0, 3400.0);
        let ground = level.terrain.height(x, z);
        let mut car = p.add_car(&spec, Vec3::new(x, ground + 1.0, z), Quat::IDENTITY);
        for _ in 0..180 {
            p.step(&mut [], &mut [&mut car]);
        }
        assert!(p.wheel_touches(&car).iter().any(|t| !t.road), "машина стоит на колёсах");
        assert!(p.hull_touches(&car).is_empty(), "корпус стоящей машины земли не касается");
        // Машина на боку низко над землёй: коробки корпуса сразу ложатся на землю (тяжёлые колёса
        // потом ставят её обратно на колёса, поэтому касания смотрим сразу).
        p.place_car(car.body(), Vec3::new(x, ground + 0.3, z), Some(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)));
        let mut touches = Vec::new();
        for _ in 0..30 {
            p.step(&mut [], &mut [&mut car]);
            touches = p.hull_touches(&car);
            if !touches.is_empty() {
                break;
            }
        }
        let touches = p.hull_touches(&car);
        assert!(!touches.is_empty(), "корпус на боку касается земли");
        assert!(touches.iter().all(|t| t.width > 0.1 && (t.point.y - ground).abs() < 2.0), "касания у земли с шириной: {touches:?}");
        println!("касаний корпуса: {}, ширины: {:?}", touches.len(), touches.iter().map(|t| (t.width * 10.0).round() / 10.0).collect::<Vec<_>>());
    }

    /// Дрожь автомата между двумя передачами каждый шаг не щёлкает; передача, державшаяся 0,5 с, — один щелчок, и
    /// возврат — ещё один.
    #[test]
    fn gear_dither_is_silent() {
        let mut s = (0.0, 0);
        let clicks = (0..600).filter(|i| heard_shift(&mut s, i % 2)).count();
        assert_eq!(clicks, 0, "дрожь 0↔1");
        let clicks = (0..30).filter(|_| heard_shift(&mut s, 1)).count();
        assert_eq!((clicks, s.1), (1, 1), "держится первая");
        let clicks = (0..60).filter(|i| heard_shift(&mut s, 1 + i % 2)).count();
        assert_eq!(clicks, 0, "дрожь 1↔2");
        let clicks = (0..60).filter(|_| heard_shift(&mut s, 0)).count();
        assert_eq!((clicks, s.1), (1, 0), "обратно на нейтраль");
    }

    /// Руль в покое стоит ровно в нуле, доходит до цели и не перелетает её.
    #[test]
    fn steer_rests_at_target() {
        let mut s = 0.0;
        for _ in 0..10 {
            s = keep_steer(s, 0.0, 0.8);
            assert_eq!(s, 0.0);
        }
        for _ in 0..120 {
            s = keep_steer(s, 0.5, 0.8);
        }
        assert_eq!(s, 0.5);
        for _ in 0..120 {
            s = keep_steer(s, 0.0, 0.8);
        }
        assert_eq!(s, 0.0);
    }

    /// Ратуша (`townhall`): сетка столкновений закрывает только часть дома, остальное — коробки модели; ставятся и то,
    /// и другое (`LinkNodeCollisionGeomsToCell`), иначе в пристройку можно въехать.
    #[test]
    fn townhall_collides_by_mesh_and_boxes() {
        let root = Game::locate(None).expect("папка игры");
        let model = gam::Model::load(&root.join("data/models/buildings/region1/townhall.gam")).expect("модель ратуши");
        let mesh = model.collision.as_ref().expect("сетка столкновений");
        let boxes = geom_shapes(&model, Vec3::ONE);
        println!("ратуша: сетка {} треугольников, примитивов {}", mesh.triangles.len(), boxes.len());
        assert!(!boxes.is_empty());
    }

    /// Марецция с `NumCollisionLayersBelowVehicle=0`: при постановке машины луч пропускает модель города,
    /// а не ставит её на крышу (`TraceLine` с `smartCollideWithTowns`, issue #45).
    #[test]
    fn town_without_collision_layers_is_not_roof() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let level = Level::load(&game, "r2m2").expect("карта");
        let mut physics = Physics::new(&level.terrain);
        physics.add_statics(&game, &level);
        physics.refresh_queries(true);
        let (x, z) = (1829.361, 3300.456);
        let ground = physics.ground_for_vehicle(x, z).expect("опора");
        let terrain = level.terrain.height(x, z);
        println!("Марецция: опора {ground}, рельеф {terrain}");
        assert!(ground <= terrain + 2.0, "модель города стала крышей под машиной: {ground} при рельефе {terrain}");
    }

    /// Город Минин на `r1m3` (`TownMinin`, модель `minintown`): твёрдый — луч сверху на центр упирается в него.
    #[test]
    fn minin_town_is_solid() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let level = Level::load(&game, "r1m3").expect("карта");
        let p = level.placements.iter().find(|p| p.model.eq_ignore_ascii_case("minintown")).expect("расстановка minintown");
        let model = gam::Model::load(&game.model_file("minintown").expect("файл")).expect("модель");
        println!(
            "minintown в {} (масштаб {}): сетка {:?} треугольников, примитивов {} {:?}, иерархических {}",
            p.pos,
            p.scale,
            model.collision.as_ref().map(|c| c.triangles.len()),
            model.geoms.len(),
            model.geoms.iter().map(|g| g.kind).collect::<Vec<_>>(),
            model.hier_geoms.len()
        );
        let mut physics = Physics::new(&level.terrain);
        physics.add_statics(&game, &level);
        physics.refresh_queries(true);
        const TOP: f32 = 3000.0;
        // Луч сверху на самый высокий треугольник сетки столкновений: упирается в него, а не в землю.
        let mesh = model.collision.as_ref().expect("сетка");
        let top = mesh.triangles.iter().map(|t| t.map(|i| Vec3::from(mesh.points[i as usize]))).max_by(|a, b| (a[0].y + a[1].y + a[2].y).total_cmp(&(b[0].y + b[1].y + b[2].y))).expect("треугольник");
        let at = p.pos + p.rot * ((top[0] + top[1] + top[2]) / 3.0);
        let ground = level.terrain.height(at.x, at.z);
        let hit = physics.static_ray(Vec3::new(at.x, TOP, at.z), -Vec3::Y, TOP + 100.0).map(|d| TOP - d).expect("попадание");
        println!("луч сверху в {at} упёрся на {hit:.1}, земля {ground:.1}");
        assert!(hit > ground + 2.0, "город проходим: {hit} при земле {ground}");
    }

    /// Ратуша Южного на `r1m1` (1956, 804): луч сверху на башню (её закрывает только коробка, сетки там нет) упирается в
    /// крышу, а не в землю.
    #[test]
    fn townhall_tower_is_solid() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let level = Level::load(&game, "r1m1").expect("карта");
        let mut physics = Physics::new(&level.terrain);
        physics.add_statics(&game, &level);
        physics.refresh_queries(true);
        let p = level.placements.iter().filter(|p| p.model.eq_ignore_ascii_case("townhall")).min_by(|a, b| a.pos.distance(Vec3::new(1956.0, a.pos.y, 804.0)).total_cmp(&b.pos.distance(Vec3::new(1956.0, b.pos.y, 804.0)))).expect("ратуша");
        let tower = p.pos + p.rot * (Vec3::new(0.122, 8.235, 3.407) * p.scale);
        const TOP: f32 = 3000.0;
        let hit = physics.static_ray(Vec3::new(tower.x, TOP, tower.z), -Vec3::Y, TOP + 100.0).map(|d| TOP - d).expect("попадание");
        let ground = level.terrain.height(tower.x, tower.z);
        println!("ратуша в {}, башня: луч упёрся на {hit:.1}, земля {ground:.1}", p.pos);
        assert!(hit > ground + 8.0, "башня проходима: {hit} над землёй {ground}");
    }

    /// Сектор бокового орудия смотрит наружу (`ComplexPhysicObj::GetGunHorizontalStopAngles`, `Gun::_GetOffsetAngles`):
    /// правое гнездо кабины Урала (`CABIN_BIG_GUN_1`, x > 0) — серединой вправо, а не через кабину.
    #[test]
    fn side_gun_sector_faces_outward() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let spec = crate::vehicle::build(&game, "Ural01").expect("Урал");
        let g = spec.guns.iter().find(|g| g.slot.eq_ignore_ascii_case("CABIN_BIG_GUN_1")).expect("правое орудие");
        let (_, r, t) = g.mount.to_scale_rotation_translation();
        let fwd = r * Vec3::Z;
        assert!(t.x > 0.5 && fwd.x > 0.3, "гнездо в {t:?} смотрит на курс {:.0}°", fwd.x.atan2(fwd.z).to_degrees());
    }

    /// Снимок для Lua видит сорванное тело и перестаёт видеть удалённое.
    #[test]
    fn lua_breakable_snapshot_tracks_broken_and_removed_bodies() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let level = Level::load(&game, "r3m1").unwrap();
        let mut physics = Physics::new(&level.terrain);
        physics.add_statics(&game, &level);
        let placement = physics.breakables.iter().find(|b| b.body.is_none() && !b.removed).unwrap().placement;
        assert!(!physics.breakable_bodies().any(|(p, _)| p == placement));
        physics.break_placement(placement);
        let body = physics.breakable_body(placement).expect("сорванное тело");
        assert!(physics.breakable_bodies().any(|v| v == (placement, body)));
        for (p, b) in physics.breakable_bodies() {
            assert_eq!(physics.breakable_body(p), Some(b));
        }
        physics.remove_breakable(placement);
        assert!(!physics.breakable_bodies().any(|(p, _)| p == placement));
    }

    /// Ломаемые объекты садятся на землю при постановке (`BreakableObject::SetPositionSelf`): на `r3m1` пальма, записанная
    /// в сцене на 25 м выше рельефа, встаёт на рельеф, а коробки завода — на постройки, не под них.
    #[test]
    fn breakables_sit_on_ground() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let level = Level::load(&game, "r3m1").expect("карта");
        let mut physics = Physics::new(&level.terrain);
        physics.add_statics(&game, &level);
        let at = |name: &str| {
            let i = level.placements.iter().position(|p| p.object == name).unwrap_or_else(|| panic!("нет {name}"));
            (physics.breakable_place(i).expect("место").w_axis.truncate(), level.placements[i].pos)
        };
        // Пальма на скале: остаётся на ней (в сцене — на метр ниже верха скалы).
        let (palm, was) = at("r3_tropicpalma1170");
        assert!((palm.y - was.y).abs() < 2.0 && palm.y > level.terrain.height(palm.x, palm.z) + 10.0, "пальма на {} (в сцене {})", palm.y, was.y);
        let (box2, was) = at("factory_box2");
        assert!(box2.y > level.terrain.height(box2.x, box2.z) + 2.0, "коробка ушла под постройку: {box2} (в сцене {was})");
        let mut moved: Vec<(f32, &str, Vec3)> = physics
            .grounded
            .iter()
            .map(|&i| (physics.breakable_place(i).unwrap().w_axis.y - level.placements[i].pos.y, level.placements[i].object.as_str(), level.placements[i].pos))
            .collect();
        moved.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
        println!("сели {} из ломаемых; сильнее всего: {:?}", moved.len(), &moved[..moved.len().min(12)]);
    }

    /// Ломаемые не садятся друг на друга (`TraceLine` с `dontCollideWithDynamic` — только статика и поселения): на `r4m2`
    /// у машины отца поддоны и ящики записаны трижды в одну точку и должны совпасть, а не встать столбиком (№131).
    #[test]
    fn breakables_ignore_each_other_when_grounded() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let level = Level::load(&game, "r4m2").expect("карта");
        let mut physics = Physics::new(&level.terrain);
        physics.add_statics(&game, &level);
        let y = |name: &str| {
            let i = level.placements.iter().position(|p| p.object == name).unwrap_or_else(|| panic!("нет {name}"));
            physics.breakable_place(i).expect("место").w_axis.y
        };
        for same in [["poddon236", "poddon266", "poddon536"], ["factory_box237", "factory_box267", "factory_box538"], ["factory_box238", "factory_box268", "factory_box539"]] {
            let ys = same.map(y);
            assert!(ys.iter().all(|&v| (v - ys[0]).abs() < 0.01), "{same:?} на разной высоте: {ys:?}");
        }
    }

    /// №278: ломаемый на дороге садится на полотно (`GetGroundPos` видит дороги), а не на рельеф под ним. Луч посадки
    /// шёл до того, как дороги вставали в мир, — бочки и ящики на дорогах стояли в полотне на его толщину.
    #[test]
    fn breakables_on_roads_stand_on_the_road() {
        let game = Game::open(Game::locate(None).expect("папка игры")).expect("игра");
        let level = Level::load(&game, "r3m1").expect("карта");
        let mut physics = Physics::new(&level.terrain);
        physics.add_statics(&game, &level);
        let road_only = |h: ColliderHandle, _: &Collider| physics.roads.contains(&h);
        let (mut on_road, mut sunk) = (0, Vec::new());
        for (i, p) in level.placements.iter().enumerate().filter(|(_, p)| p.breakable.is_some() && !p.loose) {
            let Some(place) = physics.breakable_place(i) else { continue };
            let at = place.w_axis.truncate();
            let ray = Ray::new(Point3::new(at.x, at.y + 3.0, at.z), Vector3::new(0.0, -1.0, 0.0));
            let Some((_, t)) = physics.q_cast_ray(&ray, 6.0, true, QueryFilter::default().predicate(&road_only)) else { continue };
            let road = at.y + 3.0 - t;
            // Полотно выше рельефа — объект над дорогой, а не дорога под мостом или в стороне.
            if road < level.terrain.height(at.x, at.z) + 0.05 || (road - p.pos.y).abs() > 1.0 {
                continue;
            }
            on_road += 1;
            if at.y < road - 0.02 {
                sunk.push((p.object.clone(), road - at.y));
            }
        }
        assert!(on_road > 0, "на r3m1 нет ломаемых на дорогах — тест ничего не проверяет");
        assert!(sunk.is_empty(), "из {on_road} ломаемых на дорогах в полотне стоят: {sunk:?}");
    }

    /// Невидимые стены `player_passmap.bin` на `r1m1`: читаются, держат машину игрока, а чужую пропускают. Машина ставится
    /// на проходимую клетку у стены и разгоняется в неё.
    #[test]
    fn player_passmap_walls_hold_player_only() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let level = Level::load(&game, "r1m1").expect("карта");
        assert!(level.pass_walls.len() > 100, "стен {}", level.pass_walls.len());
        let walls: HashSet<(u32, u32)> = level.pass_walls.iter().copied().collect();
        // Ровная стена: клетка-стена, а на 3 клетки к −X — проезд, и по Z рядом такие же стены (не угол).
        let flat = |x: u32, z: u32| {
            let (px, pz) = ((x as f32 + 0.5) * 16.0, (z as f32 + 0.5) * 16.0);
            (level.terrain.height(px, pz) - level.terrain.height(px - 40.0, pz)).abs() < 1.5 && level.water.level_at(px - 40.0, pz) <= 0.0
        };
        let &(x, z) = level
            .pass_walls
            .iter()
            .find(|&&(x, z)| x > 6 && (1..=3).all(|d| !walls.contains(&(x - d, z))) && walls.contains(&(x, z + 1)) && walls.contains(&(x, z - 1)) && flat(x, z))
            .expect("ровная стена");
        let wall_x = x as f32 * 16.0;
        let start = Vec3::new(wall_x - 30.0, 0.0, (z as f32 + 0.5) * 16.0);
        let run = |player: bool| {
            let mut physics = Physics::new(&level.terrain);
            physics.add_statics(&game, &level);
            physics.refresh_queries(true);
            let spec = crate::vehicle::build(&game, "Bug").expect("машина");
            let at = Vec3::new(start.x, level.terrain.height(start.x, start.z) + 1.5, start.z);
            let far = Vec3::new(start.x - 300.0, level.terrain.height(start.x - 300.0, start.z) + 1.5, start.z);
            let east = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
            let (mut me, mut other) = if player {
                (physics.add_car(&spec, at, east), physics.add_car(&spec, far, east))
            } else {
                (physics.add_car(&spec, far, east), physics.add_car(&spec, at, east))
            };
            let mover = if player { me.body } else { other.body };
            for _ in 0..240 {
                let vy = physics.bodies[mover].linvel().y;
                physics.bodies[mover].set_linvel(Vector3::new(12.0, vy, 0.0), true);
                physics.step(&mut [(&mut me, Input::default())], &mut [&mut other]);
            }
            physics.bodies[mover].translation().x
        };
        let (held, passed) = (run(true), run(false));
        println!("стена x {wall_x}: игрок встал на {held:.1}, чужая доехала до {passed:.1}");
        assert!(held < wall_x + 1.0, "игрок прошёл стену: {held}");
        assert!(passed > wall_x + 10.0, "чужую машину стена держит: {passed}");
    }

    /// Пуля видит колесо и подрезанный низ шасси (решение пользователя 25.10.2026: урон по ним проходит): луч сбоку на
    /// высоте оси переднего колеса упирается в колесо этой машины, луч между осями ниже пола корпуса — в корпус.
    #[test]
    fn bullet_sees_wheel_and_chassis_bottom() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let level = Level::load(&game, "r1m1").expect("карта");
        let mut physics = Physics::new(&level.terrain);
        let spec = crate::vehicle::build(&game, "Sml301").expect("машина");
        let at = Vec3::new(3000.0, level.terrain.height(3000.0, 1400.0) + 50.0, 1400.0);
        let car = physics.add_car(&spec, at, Quat::IDENTITY);
        physics.refresh_queries(true);
        let wheel = spec.wheels[0].mount.w_axis.truncate();
        let (_, hit) = physics.bullet_ray(None, &[], at + Vec3::new(-6.0, wheel.y, wheel.z), Vec3::X, 20.0).expect("луч в колесо");
        let Hit::Car(c) = hit else { panic!("луч в колесо попал не в машину") };
        assert_eq!(physics.wheel_owner(c), Some(car.body), "колесо не своей машины");
        let floor = spec.wheels.iter().map(|w| w.mount.w_axis.y + w.radius * HULL_FLOOR).fold(f32::MIN, f32::max);
        let (_, hit) = physics.bullet_ray(None, &[], at + Vec3::new(-6.0, floor - 0.05, 0.0), Vec3::X, 20.0).expect("луч в низ шасси");
        let Hit::Car(c) = hit else { panic!("луч в низ шасси попал не в машину") };
        // У Sml301 кабина шире шасси и тоже уходит ниже пола: сбоку первой встречается она.
        assert!(car.part_of(c).is_some(), "низ корпуса — не часть машины");
    }

    /// №271: оторванные взрывом колёса делят связь rapier, корень остатка до шага закреплён (0 степеней свободы).
    /// Перенос скоростей перед шагом не должен выходить за вектор связи, а корпус — терять скорость.
    #[test]
    fn dropped_wheels_keep_multibody_consistent() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        let mut p = Physics::new(&terrain);
        let mut car = p.add_car(&spec, Vec3::new(100.0, 2.0, 100.0), Quat::IDENTITY);
        p.refresh_queries(true);
        // Машина побывала дальней (кинематика, №182) и вернулась в полную физику.
        p.set_body_updating(car.body, false);
        p.step(&mut [], &mut [&mut car]);
        p.set_body_updating(car.body, true);
        for _ in 0..30 {
            p.step(&mut [], &mut [&mut car]);
        }
        let n = spec.wheels.len();
        for dropped in 0..n {
            p.bodies[car.body].set_linvel(Vector3::new(0.0, 0.0, 15.0), true);
            p.drop_wheel(&mut car, dropped);
            let stale = |p: &Physics| p.islands.active_kinematic_bodies().iter().chain(p.islands.active_dynamic_bodies()).any(|&b| p.bodies.get(b).is_none());
            assert!(!stale(&p), "удалённое колесо {dropped} осталось в активных телах rapier");
            p.step(&mut [], &mut [&mut car]);
            let v = p.bodies[car.body].linvel().z;
            assert!(v > 10.0, "корпус потерял скорость после отрыва колеса {dropped}: {v}");
        }
        for _ in 0..30 {
            p.step(&mut [], &mut [&mut car]);
        }
    }

    #[test]
    fn damaged_mount_moves_physical_wheel_and_survives_reattachment() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        let mut physics = Physics::new(&terrain);
        let mut car = physics.add_car(&spec, Vec3::new(100.0, 2.0, 100.0), Quat::IDENTITY);
        let original = spec.wheels[0].mount.w_axis.truncate();
        let anchor = original + Vec3::new(0.15, 0.0, -0.44);
        physics.set_wheel_mount(&mut car, 0, anchor, 0.13);
        physics.set_body_updating(car.body, false);
        physics.set_body_updating(car.body, true);
        for _ in 0..12 { physics.step(&mut [], &mut [&mut car]); }
        let wheel = &physics.car_wheels[&car.body][0].as_ref().unwrap();
        let relative = physics.car_transform(&car).inverse().transform_point3(physics.body_transform(wheel.body).w_axis.truncate());
        assert!((relative.x - anchor.x).abs() < 0.02 && (relative.z - anchor.z).abs() < 0.02, "{relative:?}");
        let collider = wheel.collider;
        let joint = wheel.joint;
        let axle = physics.wheel_axles[&collider];
        assert!(axle.z.abs() > 0.06, "{axle:?}");
        physics.set_wheel_mount(&mut car, 0, original, 0.0);
        assert_eq!(physics.wheel_joint(joint).unwrap().local_anchor1(), Point3::from(original.to_array()));
    }

    /// После №270 (колёса — звенья связи): всё, что делает с машиной бой и скрипты, не роняет шаг rapier и не
    /// разносит машину — спрятать и вернуть, телепорт, перенос хода с колёсами, сцепка и отцепка, заморозка и
    /// закрепление вперемешку, гибель, разнос корпуса, удаление.
    #[test]
    fn car_lifecycle_with_multibody_wheels() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let trailer_spec = crate::vehicle::build(&game, "MolokovozTrailer").unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        let mut p = Physics::new(&terrain);
        let mut a = p.add_car(&spec, Vec3::new(100.0, 2.0, 100.0), Quat::IDENTITY);
        let mut b = p.add_car(&spec, Vec3::new(120.0, 2.0, 100.0), Quat::IDENTITY);
        let mut t = p.add_car(&trailer_spec, Vec3::new(100.0, 2.0, 90.0), Quat::IDENTITY);
        p.refresh_queries(true);
        let run = |p: &mut Physics, cars: &mut [&mut Car], n: usize| {
            for _ in 0..n {
                p.step(&mut [], cars);
            }
        };
        run(&mut p, &mut [&mut a, &mut b, &mut t], 120);
        let rest = p.bodies[a.body].translation().y;
        p.disable_car(&a);
        run(&mut p, &mut [&mut a, &mut b, &mut t], 20);
        p.enable_car(&a);
        p.place_car(a.body, Vec3::new(140.0, 2.0, 100.0), Some(Quat::from_rotation_y(1.0)));
        p.pin_car(&b, true);
        p.set_body_updating(a.body, false);
        run(&mut p, &mut [&mut a, &mut b, &mut t], 20);
        p.set_body_updating(a.body, true);
        p.pin_car(&b, false);
        p.set_body_updating(a.body, false);
        run(&mut p, &mut [&mut a, &mut b, &mut t], 10);
        p.set_body_updating(a.body, true);
        run(&mut p, &mut [&mut a, &mut b, &mut t], 60);
        let m = p.motion(&a);
        p.set_motion(&mut a, &m, true);
        run(&mut p, &mut [&mut a, &mut b, &mut t], 120);
        let y = p.bodies[a.body].translation().y;
        assert!((y - rest).abs() < 0.3, "машина после всего не стоит на колёсах: {rest} -> {y}");
        for c in [&a, &b, &t] {
            let v = p.bodies[c.body].linvel().norm();
            assert!(v.is_finite() && v < 5.0, "машину разнесло: {v} м/с");
        }
        p.kill_car(&mut b, 1.0);
        run(&mut p, &mut [&mut a, &mut b, &mut t], 10);
        p.vanish_car(&mut b);
        run(&mut p, &mut [&mut a, &mut b, &mut t], 10);
        p.remove_car(&a);
        run(&mut p, &mut [&mut b, &mut t], 10);
    }

    #[test]
    fn wreck_can_settle_and_wake_after_impact() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        let mut p = Physics::new(&terrain);
        let mut car = p.add_car(&spec, Vec3::new(100.0, 2.0, 100.0), Quat::IDENTITY);
        p.kill_car(&mut car, 4.0);
        for _ in 0..600 {
            p.step(&mut [], &mut [&mut car]);
        }
        assert!(p.bodies[car.body].is_sleeping(), "остов не успокоился");
        assert!(p.wheel_bodies(car.body).iter().all(|&b| p.bodies[b].is_sleeping()));
        p.push_car(car.body, Vec3::new(0.0, p.car_mass(&car), 0.0));
        p.step(&mut [], &mut [&mut car]);
        assert!(!p.bodies[car.body].is_sleeping(), "толчок не разбудил остов");
    }

    /// #113: хост в сети закрепляет свою машину (`pin_car`) у выезда, пока ждёт гостей, и у ворот города. С колёсами —
    /// звеньями связи (№270) кинематическое колесо роняло шаг rapier («not at the root of a multibody must be dynamic»).
    /// Закреплённая стоит, отпущенная едет на колёсах.
    #[test]
    fn pinned_car_steps_and_rejoins_wheels() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        let mut p = Physics::new(&terrain);
        let mut car = p.add_car(&spec, Vec3::new(100.0, 2.0, 100.0), Quat::IDENTITY);
        p.refresh_queries(true);
        for _ in 0..240 {
            p.step(&mut [], &mut [&mut car]);
        }
        let at = p.bodies[car.body].translation().y;
        p.pin_car(&car, true);
        for _ in 0..30 {
            p.step(&mut [], &mut [&mut car]);
        }
        assert!((p.bodies[car.body].translation().y - at).abs() < 1e-4, "закреплённая сдвинулась");
        p.pin_car(&car, false);
        for _ in 0..60 {
            p.step(&mut [], &mut [&mut car]);
        }
        assert!(p.car_wheels[&car.body].iter().flatten().all(|w| w.joint.is_some()), "колёса не вернулись в связь");
        let y = p.bodies[car.body].translation().y;
        assert!((y - at).abs() < 0.05, "отпущенная провалилась или подлетела: {at} -> {y}");
    }

    /// №281/№283: призрак сети, возникший внутри другой машины, проходим (`set_car_solid(false)`) — коллайдеры выключены,
    /// а масса колеса — его коллайдера. Без добавочной массы колёса-звенья связи становились невесомыми, и машина уходила в
    /// NaN на первых шагах (у хоста — призрак гостя на старте: глох звук, гость пропадал для зон и ИИ).
    #[test]
    fn passable_car_keeps_finite_multibody() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let spec = crate::vehicle::build(&game, "Ural01").unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        let mut p = Physics::new(&terrain);
        let at = Vec3::new(100.0, 2.0, 100.0);
        let mut car = p.add_car(&spec, at, Quat::IDENTITY);
        p.refresh_queries(true);
        for _ in 0..120 {
            p.step(&mut [], &mut [&mut car]);
        }
        let chassis = car.body;
        let finite = |p: &Physics| std::iter::once(chassis).chain(p.wheel_bodies(chassis)).all(|b| p.bodies[b].translation().iter().all(|v| v.is_finite()));
        p.set_car_solid(&car, false);
        for _ in 0..120 {
            p.drive_remote(&car, at, Quat::IDENTITY, Vec3::ZERO, Vec3::ZERO, false);
            p.step(&mut [], &mut [&mut car]);
            assert!(finite(&p), "проходимая машина ушла в NaN");
        }
        p.set_car_solid(&car, true);
        for _ in 0..120 {
            p.step(&mut [], &mut [&mut car]);
        }
        assert!(finite(&p), "твёрдая снова машина ушла в NaN");
        assert!(p.bodies[car.body].translation().y > 0.3, "снова твёрдая провалилась сквозь землю");
    }

    /// №286: проходимое тело (остов, ящик в сети) лежит на земле, а машина проезжает сквозь него и не толкает его.
    #[test]
    fn passable_rests_on_ground_and_lets_cars_through() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let spec = crate::vehicle::build(&game, "Ural01").unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        let run = |passable: bool| {
            let mut p = Physics::new(&terrain);
            // Как остов поперёк пути: выше днища машины (корпус поднят над землёй на ход колёс).
            let chest = p.spawn_debris(Mat4::from_translation(Vec3::new(100.0, 1.6, 108.0)), Vec3::ZERO, Vec3::new(2.0, 1.5, 0.6), Vec3::ZERO, Vec3::ZERO, 150.0);
            let mut car = p.add_car(&spec, Vec3::new(100.0, 2.0, 100.0), Quat::IDENTITY);
            if passable {
                p.set_passable(chest);
            }
            p.refresh_queries(true);
            // Машина катится на ящик на север.
            for i in 0..240 {
                if i >= 60 {
                    let v = *p.bodies[car.body].linvel();
                    p.bodies[car.body].set_linvel(Vector3::new(0.0, v.y, 10.0), true);
                }
                p.step(&mut [], &mut [&mut car]);
            }
            let c = *p.bodies[chest].translation();
            (Vec3::new(c.x, c.y, c.z), p.bodies[car.body].translation().z)
        };
        let (solid_chest, solid_z) = run(false);
        assert!(solid_chest.distance(Vec3::new(100.0, 1.5, 108.0)) > 1.0, "твёрдый ящик машина должна сдвинуть: {solid_chest}, машина z {solid_z}");
        let (chest, car_z) = run(true);
        assert!(chest.distance(Vec3::new(100.0, 1.5, 108.0)) < 0.2, "проходимый ящик сдвинут: {chest}");
        assert!(chest.y > 1.3, "проходимый ящик провалился под землю: {chest}");
        assert!(car_z > 110.0, "машина не проехала сквозь ящик: z {car_z}");
    }

    #[test]
    fn ccd_respects_passable_contacts() {
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        for substeps in [1, 2] {
            let run = |passable| {
                let mut p = Physics::new(&terrain);
                p.params.max_ccd_substeps = substeps;
                let wall = p.bodies.insert(RigidBodyBuilder::kinematic_position_based().translation(Vector3::new(102.0, 10.0, 100.0)));
                p.colliders.insert_with_parent(ColliderBuilder::cuboid(0.1, 1.0, 1.0), wall, &mut p.bodies);
                let body = p.bodies.insert(RigidBodyBuilder::dynamic().translation(Vector3::new(100.0, 10.0, 100.0))
                    .linvel(Vector3::new(240.0, 0.0, 0.0)).ccd_enabled(true));
                p.colliders.insert_with_parent(ColliderBuilder::ball(0.2), body, &mut p.bodies);
                if passable {
                    p.set_passable(body);
                }
                p.refresh_queries(true);
                p.advance(&[], 0);
                p.bodies[body].translation().x
            };
            assert!(run(false) < 102.0);
            assert!(run(true) > 103.0);
        }
    }

    /// #133: прямой проезд через стыки и поворот в Т-образной секции труб на Игнотте.
    #[test]
    fn scout_wheels_stay_outside_r3m2_pipe_walls() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let level = Level::load(&game, "r3m2").unwrap();
        let spec = crate::vehicle::build(&game, "ArcadeScout01").unwrap();
        let mut physics = Physics::new(&level.terrain);
        let maze = Vec3::new(2660.0, 258.0, 2960.0);
        let mut meshes = Vec::new();
        for (index, place) in level.placements.iter().enumerate().filter(|(_, place)| {
            place.model.starts_with("concrete_tube") && place.pos.distance(maze) < 180.0
        }) {
            let model = gam::Model::load(&game.model_file(&place.model).unwrap()).unwrap();
            physics.add_model_solid(&model, place.pos, place.rot, place.scale, Some(index));
            let mesh = model.collision.as_ref().unwrap();
            let points = mesh.points.iter().map(|&point| {
                let point = Vec3::from(point) * place.scale;
                Point3::new(point.x, point.y, point.z)
            }).collect();
            let faces = mesh.triangles.iter().map(|t| t.map(u32::from)).collect();
            // Отдельная копия сетки определяет, с какой стороны грани оказался центр колеса.
            meshes.push((place, TriMesh::with_flags(points, faces, TriMeshFlags::ORIENTED)));
        }
        for (x, throttle, steer, travel) in [(2685.445, 1.0, -0.55, 5.0), (2661.981, 0.8, 0.0, 90.0)] {
            let (start, mesh) = meshes.iter().find(|(place, _)| {
                place.model == "concrete_tube_t" && (place.pos.x - x).abs() < 0.01
            }).unwrap();
            let ray = Ray::new(Point3::new(0.0, 6.5, 0.0), -Vector3::y());
            let hit = mesh.cast_local_ray(&ray, 15.0, false).unwrap();
            let pos = start.pos + start.rot * Vec3::new(0.0, 6.5 - hit + 1.18, 0.0);
            let mut car = physics.add_car(&spec, pos, start.rot);
            physics.refresh_queries(true);
            let input = Input { throttle, steer, ..Default::default() };
            let mut deepest = 0.0f32;
            for _ in 0..420 {
                physics.step(&mut [(&mut car, input)], &mut []);
                for wheel in physics.car_wheels[&car.body].iter().flatten() {
                    let world = *physics.bodies[wheel.body].translation();
                    let world = Vec3::new(world.x, world.y, world.z);
                    for (place, mesh) in &meshes {
                        let at = place.rot.inverse() * (world - place.pos);
                        let at = Point3::new(at.x, at.y, at.z);
                        if mesh.local_aabb().contains_local_point(&at) {
                            let projection = mesh.project_local_point(&at, false);
                            if projection.is_inside {
                                deepest = deepest.max((projection.point - at).norm());
                            }
                        }
                    }
                }
            }
            let distance = physics.car_transform(&car).w_axis.truncate().distance(pos);
            assert!(distance > travel, "Скаут застрял в трубе у x={x}: проехал {distance:.2} м");
            assert!(deepest < 0.1, "центр колеса ушёл в стенку у x={x} на {deepest:.2} м");
            physics.remove_car(&car);
        }
    }

    /// №278 на настоящем просёлке r3m2 (место из жалобы): колёса с номерами коллайдеров ниже дорог (после переезда
    /// так выходит, когда скрипты убрали что-то из обстановки) не должны проседать в полотно сильнее обычного. До
    /// правки широкой фазы колесо в такой паре было первым, rapier разворачивал касание, и в игре колёса уходили в
    /// полотно до 0,18 м против 0,02.
    #[test]
    fn wheels_hold_r3m2_road_with_low_collider_numbers() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let level = Level::load(&game, "r3m2").unwrap();
        let ural = crate::vehicle::build(&game, "UralForSale").unwrap();
        let run = |free_low: bool| {
            let mut p = Physics::new(&level.terrain);
            p.add_statics(&game, &level);
            let first_road = p.roads.iter().map(|r| r.into_raw_parts().0).min().unwrap();
            if free_low {
                let mut low: Vec<ColliderHandle> = p.solid_colliders.keys().copied().filter(|c| c.into_raw_parts().0 < first_road).collect();
                low.sort_by_key(|c| c.into_raw_parts());
                for c in low.into_iter().rev().take(20) {
                    p.solid_colliders.remove(&c);
                    p.colliders.remove(c, &mut p.islands, &mut p.bodies, false);
                }
                p.refresh_queries(true);
            }
            let (x, z) = (2894.2, 186.4);
            let ground = p.static_ray(Vec3::new(x, 1000.0, z), -Vec3::Y, 2000.0).map(|d| 1000.0 - d).unwrap();
            let mut car = p.add_car(&ural, Vec3::new(x, ground + 1.6, z), Quat::from_xyzw(0.0, -0.799, 0.0, 0.602));
            let below = p.car_wheels[&car.body].iter().flatten().filter(|w| w.collider.into_raw_parts().0 < first_road).count();
            p.refresh_queries(true);
            let input = Input { throttle: 0.5, ..Default::default() };
            let mut deepest = 0.0f32;
            for i in 0..420 {
                p.step(&mut [(&mut car, input)], &mut []);
                if i < 120 {
                    continue;
                }
                for w in p.car_wheels[&car.body].iter().flatten() {
                    for pair in p.narrow.contact_pairs_with(w.collider).filter(|c| c.has_any_active_contact) {
                        for pt in pair.manifolds.iter().flat_map(|m| m.points.iter()) {
                            deepest = deepest.min(pt.dist);
                        }
                    }
                }
            }
            (below, deepest)
        };
        let (fresh, low) = (run(false), run(true));
        println!("как после загрузки: колёс ниже дорог {}, глубже всего {:.3} м", fresh.0, fresh.1);
        println!("как после переезда: колёс ниже дорог {}, глубже всего {:.3} м", low.0, low.1);
        assert!(low.0 > 0, "колёса не встали номерами ниже дорог — тест ничего не проверяет");
        assert!((low.1 - fresh.1).abs() < 0.005, "проседание колёс в дорогу зависит от номеров: {:.3} против {:.3} м", low.1, fresh.1);
    }

    /// №271: машины банды появляются дальними (кинематика, №182), потом подъезжают — и взрыв отрывает колёса. rapier
    /// оставлял колёса в списке кинематических тел (номер `active_set_id` один на оба списка), удалённое колесо
    /// оставалось там, и следующий шаг падал (`interpolate_kinematic_velocities`).
    #[test]
    fn wheels_of_returned_far_cars_leave_kinematic_set() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        let mut p = Physics::new(&terrain);
        let mut cars: Vec<Car> = (0..3).map(|i| p.add_car(&spec, Vec3::new(100.0 + 10.0 * i as f32, 2.0, 100.0), Quat::IDENTITY)).collect();
        p.refresh_queries(true);
        for c in &cars {
            p.set_body_updating(c.body, false);
        }
        for _ in 0..3 {
            p.step(&mut [], &mut cars.iter_mut().collect::<Vec<_>>());
        }
        for i in 0..cars.len() {
            p.set_body_updating(cars[i].body, true);
            p.step(&mut [], &mut cars.iter_mut().collect::<Vec<_>>());
        }
        for _ in 0..10 {
            p.step(&mut [], &mut cars.iter_mut().collect::<Vec<_>>());
        }
        let stale = |p: &Physics| p.islands.active_kinematic_bodies().iter().any(|&b| p.bodies.get(b).map_or(true, |b| !b.is_kinematic()));
        assert!(!stale(&p), "в списке кинематических — не кинематические тела");
        for c in cars.iter_mut() {
            for w in 0..spec.wheels.len() {
                p.drop_wheel(c, w);
            }
        }
        for _ in 0..5 {
            p.step(&mut [], &mut cars.iter_mut().collect::<Vec<_>>());
        }
    }

    /// Ручник действует при зажатых педалях и сохраняет тягу на управляемых колёсах.
    #[test]
    fn handbrake_brakes_fixed_wheels_and_keeps_drive_torque() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        let mut physics = Physics::new(&terrain);
        let mut spec = crate::vehicle::build(&game, "r1m1_bug01").expect("машина");
        spec.wheels.iter_mut().find(|w| w.steering != 0.0).unwrap().steering = -1.0;
        let mut car = physics.add_car(&spec, Vec3::new(100.0, 50.0, 100.0), Quat::IDENTITY);
        let wheels: Vec<_> = physics.car_wheels[&car.body].iter().flatten().map(|w| (w.body, w.joint, w.collider)).collect();
        let motor = |physics: &mut Physics, joint| {
            *physics.wheel_joint(joint).unwrap().motor(JointAxis::AngX).unwrap()
        };
        for pedal in [-1.0, 1.0] {
            for steer in [-1.0, 0.0, 1.0] {
                physics.bodies[car.body].set_linvel(Vector3::new(0.0, 0.0, pedal * 12.0), true);
                for &(body, _, _) in &wheels {
                    physics.bodies[body].set_angvel(Vector3::new(pedal * 12.0, 0.0, 0.0), true);
                }
                let input = Input { throttle: pedal, steer, handbrake: false, auto_brake: false };
                car.gear = 0;
                physics.control(&mut car, Input { throttle: -pedal, ..input }, true);
                assert!(car.is_braking(), "педаль тормоза включает стоп-сигналы");
                let full: Vec<_> = wheels.iter().map(|&(_, joint, _)| motor(&mut physics, joint).max_force).collect();
                car.gear = 0;
                physics.control(&mut car, input, true);
                let drive: Vec<_> = wheels.iter().map(|&(_, joint, _)| motor(&mut physics, joint)).collect();
                car.gear = 0;
                physics.control(&mut car, Input { handbrake: true, ..input }, true);
                assert_eq!(car.brake_hold, BrakeHold::Handbrake);
                assert!(!car.is_braking(), "ручник не включает стоп-сигналы");
                for (i, &(_, joint, collider)) in wheels.iter().enumerate() {
                    let motor = motor(&mut physics, joint);
                    let side = physics.wheel_grip.get(&collider).unwrap_or(&WheelGrip::NORMAL).side;
                    if spec.wheels[i].steering == 0.0 {
                        assert_eq!(side, HANDBRAKE_SIDE_GRIP);
                        let expected = full[i] * HANDBRAKE;
                        assert!(expected > 0.0);
                        assert_eq!(motor.target_vel, 0.0);
                        assert!((motor.max_force - expected).abs() <= expected * 0.000_001, "колесо {i}: момент {}, ожидалось {expected}", motor.max_force);
                    } else {
                        assert_eq!(side, WheelGrip::NORMAL.side);
                        assert!(drive[i].max_force > 0.0 && drive[i].target_vel * pedal > 0.0);
                        assert_eq!(motor.max_force, drive[i].max_force);
                        assert_eq!(motor.target_vel, drive[i].target_vel);
                    }
                }
                car.gear = 0;
                physics.control(&mut car, Input { throttle: -pedal, handbrake: true, ..input }, true);
                assert!(car.is_braking(), "педаль тормоза и ручник вместе включают стоп-сигналы");
                for (i, &(_, joint, collider)) in wheels.iter().enumerate() {
                    assert_eq!(motor(&mut physics, joint).max_force, full[i]);
                    assert!(!physics.wheel_grip.contains_key(&collider));
                }
                physics.control(&mut car, input, true);
                assert_eq!(car.brake_hold, BrakeHold::Off, "после отпускания ручника педаль возвращает полный привод");
                assert_eq!(car.brake, 0.0);
            }
        }
        physics.control(&mut car, Input { handbrake: true, ..Input::default() }, true);
        physics.control(&mut car, Input::default(), true);
        assert_eq!(car.brake_hold, BrakeHold::Handbrake, "без педалей ручник остаётся включён, как в оригинале");
        physics.control(&mut car, Input { throttle: 1.0, ..Input::default() }, true);
        assert!(wheels.iter().all(|&(_, _, collider)| !physics.wheel_grip.contains_key(&collider)));
    }

    /// #78: прицеп на сцепке стоя на ручник не встаёт и не «тормозит на ходу» (решение пользователя); отцепленный —
    /// как любая стоящая машина без педалей.
    #[test]
    fn towed_trailer_never_handbrakes() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let level = Level::load(&game, "r1m1").expect("карта");
        let mut physics = Physics::new(&level.terrain);
        let tractor_spec = crate::vehicle::build(&game, "Molokovoz01").expect("тягач");
        let trailer_spec = crate::vehicle::build(&game, "MolokovozTrailer").expect("прицеп");
        let at = Vec3::new(3000.0, level.terrain.height(3000.0, 1400.0) + 50.0, 1400.0);
        let tractor = physics.add_car(&tractor_spec, at, Quat::IDENTITY);
        let mut trailer = physics.add_car(&trailer_spec, at - Vec3::Z * 10.0, Quat::IDENTITY);
        physics.attach_trailer(&tractor, &mut trailer, tractor_spec.hitch_basket.unwrap_or(Vec3::ZERO), trailer_spec.hitch_chassis.unwrap_or(Vec3::ZERO), true);
        for _ in 0..3 {
            physics.control(&mut trailer, Input::default(), false);
            assert_eq!(trailer.brake_hold, BrakeHold::Off, "прицеп на сцепке заторможен");
            assert_eq!(trailer.brake, 0.0);
        }
        physics.detach_trailer(&mut trailer);
        physics.control(&mut trailer, Input::default(), false);
        assert_eq!(trailer.brake_hold, BrakeHold::Parking, "отцепленный прицеп удерживается на месте");
        assert_eq!(trailer.brake, 1.0);
    }

    /// Машина ИИ срывает ломаемый объект, как и игрок (`CollideVehicleAndBreakableObject` — для любой машины): на `r1m1`
    /// не игрок на 20 м/с въезжает в неуничтожимый объект, игрок стоит в стороне.
    #[test]
    fn ai_car_breaks_object() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let level = Level::load(&game, "r1m1").expect("карта");
        let mut physics = Physics::new(&level.terrain);
        physics.add_statics(&game, &level);
        physics.refresh_queries(true);
        let spec = crate::vehicle::build(&game, "Bug").expect("машина");
        // Объект, который такая машина на 20 м/с точно срывает, на ровном месте и без соседей в 25 м.
        let energy = 20.0 * 20.0 * spec.mass;
        let flat = |p: Vec3| [(8.0, 0.0), (-8.0, 0.0), (0.0, 8.0), (0.0, -8.0)].iter().all(|(dx, dz)| (level.terrain.height(p.x + dx, p.z + dz) - p.y).abs() < 1.0);
        let (placement, p) = level
            .placements
            .iter()
            .enumerate()
            .filter(|(_, p)| p.breakable.is_some_and(|b| !b.destroyable && b.critical_energy < energy * 0.3))
            .find(|(i, p)| flat(p.pos) && !level.placements.iter().enumerate().any(|(j, q)| j != *i && q.pos.distance(p.pos) < 25.0))
            .expect("ломаемый объект");
        let start = p.pos + Vec3::new(-9.0, 1.0, 0.0);
        let mut player = physics.add_car(&spec, p.pos + Vec3::new(300.0, 2.0, 300.0), Quat::IDENTITY);
        let mut ai = physics.add_car(&spec, Vec3::new(start.x, level.terrain.height(start.x, start.z) + 1.0, start.z), Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2));
        physics.bodies[ai.body].set_linvel(Vector3::new(20.0, 0.0, 0.0), true);
        let mut broken = Vec::new();
        for _ in 0..60 {
            physics.step(&mut [(&mut player, Input::default())], &mut [&mut ai]);
            broken.extend(physics.take_broken());
        }
        println!("объект {placement} «{}» в {}, порог {:.0}, сорвано {broken:?}", p.prototype, p.pos, p.breakable.unwrap().critical_energy);
        assert!(broken.contains(&(placement, true)), "машина ИИ не сорвала объект: {broken:?}");
    }

    #[test]
    fn universal_joint_sets_anchor_before_adjusting_rest_axes() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let level = Level::load(&game, "r1m1").unwrap();
        let mut physics = Physics::new(&level.terrain);
        let parent_pose = Mat4::from_translation(Vec3::new(60.0, 15.0, 40.0));
        let child_pose = Mat4::from_translation(Vec3::new(60.5, 15.0, 48.0));
        let rest_rot = Quat::from_rotation_y(0.5);
        let child_rest = Mat4::from_rotation_translation(rest_rot, Vec3::new(60.5, 15.0, 42.0));
        let anchor = Vec3::new(60.0, 15.0, 48.0);
        let parent = physics.spawn_member(parent_pose, Vec3::ONE, 1.0);
        let child = physics.spawn_member(child_pose, Vec3::ONE, 1.0);
        let handle = physics.universal_joint(parent, child, Mat4::from_translation(anchor), child_rest, None);
        let joint = &physics.impulse_joints.get(handle).unwrap().data;
        let parent_anchor = physics.bodies[parent].position() * joint.local_anchor1();
        let child_anchor = physics.bodies[child].position() * joint.local_anchor2();
        assert!((parent_anchor - child_anchor).norm() < 1e-4, "{parent_anchor:?} != {child_anchor:?}");
        assert!((iso(Vec3::ZERO, rest_rot).rotation * joint.local_frame2.rotation).angle() < 1e-4);
    }

    #[test]
    fn reattaching_wire_keeps_its_world_anchor() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let level = Level::load(&game, "r1m1").unwrap();
        let mut physics = Physics::new(&level.terrain);
        let pole = physics.spawn_member(Mat4::from_translation(Vec3::new(60.0, 10.0, 40.0)), Vec3::ONE, 20.0);
        let wire = physics.spawn_member(Mat4::from_translation(Vec3::new(61.0, 15.0, 40.0)), Vec3::ONE, 1.0);
        let anchor = Vec3::new(60.0, 15.0, 40.0);
        let fixed = physics.ball_joint(None, wire, anchor);
        let transferred = physics.reattach_ball_joint(fixed, pole).unwrap();
        assert!(physics.impulse_joints.get(fixed).is_none());
        let joint = physics.impulse_joints.get(transferred).unwrap();
        assert_eq!((joint.body1, joint.body2), (pole, wire));
        let position = physics.bodies[pole].position() * joint.data.local_anchor1();
        assert_eq!(position, Point3::new(anchor.x, anchor.y, anchor.z));
    }

    /// №251: сорванное дерево на шарнире у основания падает, а не бьётся о землю. Шарнир — на половине толщины ствола, и
    /// низ ствола при наклоне уходит в землю: жёсткий шарнир rapier с ней боролся, дуб `dub21` на `r1m2` стоял и бился
    /// со скоростью верхушки до 70 м/с. Центр масс — как у оригинала (`BreakableObject::_Construct`): упавшее дерево
    /// не переваливается на кроне стволом вверх, а засыпает лёжа, без подскока при снятии шарнира.
    #[test]
    fn broken_tree_falls_and_settles() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let level = Level::load(&game, "r1m2").unwrap();
        let mut physics = Physics::new(&level.terrain);
        physics.add_statics(&game, &level);
        physics.refresh_queries(true);
        let placement = level.placements.iter().position(|p| p.object == "dub21").expect("dub21");
        let mut player = physics.add_car(&crate::vehicle::build(&game, "Bug").unwrap(), level.placements[placement].pos + Vec3::new(300.0, 2.0, 300.0), Quat::IDENTITY);
        for (k, dir) in [Vector3::new(0.0, 0.0, 1.0), Vector3::new(1.0, 0.0, 0.0), Vector3::new(-0.6, 0.0, -0.8)].into_iter().enumerate() {
            if k > 0 {
                // Каждый раз — с целого дерева на месте.
                let mut fresh = Physics::new(&level.terrain);
                fresh.add_statics(&game, &level);
                fresh.refresh_queries(true);
                player = fresh.add_car(&crate::vehicle::build(&game, "Bug").unwrap(), level.placements[placement].pos + Vec3::new(300.0, 2.0, 300.0), Quat::IDENTITY);
                physics = fresh;
            }
            let tree = physics.breakables.iter().find(|b| b.placement == placement).unwrap();
            let shapes: Vec<_> = tree.colliders.iter().map(|&c| (c, *physics.colliders[c].position())).collect();
            physics.break_placement(placement);
            let body = physics.breakable_body(placement).expect("тело");
            for (c, before) in shapes {
                let collider = &physics.colliders[c];
                assert_eq!(collider.parent(), Some(body));
                assert!((collider.position().translation.vector - before.translation.vector).norm() < 0.01,
                    "при срыве форма дерева сместилась до шага физики");
            }
            physics.bodies[body].set_angvel(dir * 0.8, true);
            let mut late_spin: f32 = 0.0;
            let mut highest: f32 = f32::MIN;
            for s in 0..480 {
                physics.step(&mut [(&mut player, Input::default())], &mut []);
                let rb = &physics.bodies[body];
                let t = rb.translation();
                highest = highest.max(t.y - physics.ground.surface(t.x, t.z));
                if s >= 240 {
                    late_spin = late_spin.max(rb.angvel().norm());
                }
            }
            let rb = &physics.bodies[body];
            let (t, up) = (rb.translation(), rb.rotation() * Vector3::y());
            let ground = physics.ground.surface(t.x, t.z);
            let b = physics.breakables.iter().find(|b| b.placement == placement).unwrap();
            println!("толчок {dir:?}: верх {up:?}, основание над рельефом {:.2} (выше всего {highest:.2}), вращение после 4 с до {late_spin:.2}, шарнир {}, спит {}", t.y - ground, b.joint.is_some(), rb.is_sleeping());
            assert!(up.y.abs() < 0.7, "дерево не упало: верх {up:?}");
            assert!(b.joint.is_none() && rb.is_sleeping(), "дерево не улеглось за 8 с");
            assert!(late_spin < 0.5, "дерево бьётся после 4 с: {late_spin:.2} рад/с");
            assert!(highest < 1.2 && t.y - ground > -0.3, "основание ушло от земли: выше всего {highest:.2}, сейчас {:.2}", t.y - ground);
        }
    }
}
