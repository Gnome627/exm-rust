//! Машина как набор частей: что из чего собрано и какими числами описано.
//!
//! Прототип машины (`vehicles.xml`) задаёт дерево частей — шасси, на нём кабина и кузов, на них
//! орудия — и список колёс. Каждая часть садится в точку крепления родителя (`LP_CAB01`…),
//! колёса — в `LP_WHL<ось><L|R>` шасси. Числа берутся с наследованием по `ParentPrototype`.
//! Орудия описаны по `guns/gun.cpp` и его наследникам в оригинале.

use crate::formats::{gam, xml};
use crate::game::{Blast, Game};
use anyhow::{bail, Context, Result};
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::f32::consts::PI;

/// Виды урона, как `DamageType` оригинала: по ним выбирается число из `DurCoeffsForDamageTypes`.
pub const PIERCING: usize = 0;
pub const BLAST: usize = 1;
pub const ENERGY: usize = 2;
pub const WATER: usize = 3;

/// Тип урона прототипа для боя и описания предмета. Значение XML переопределяет тип класса.
pub fn weapon_damage_type(game: &Game, prototype: &str) -> usize {
    match game.prototype_attr(prototype, "DamageType").map(str::trim) {
        Some("PIERCING") => PIERCING,
        Some("BLAST") => BLAST,
        Some("ENERGY") => ENERGY,
        Some("WATER") => WATER,
        _ => match game.prototype_attr(prototype, "Class") {
            Some("RocketLauncher" | "RocketVolleyLauncher" | "Mortar" | "MortarVolleyLauncher" | "MinePusher") => BLAST,
            Some("PlasmaBunchLauncher" | "ThunderboltLauncher") => ENERGY,
            _ => PIERCING,
        },
    }
}

/// Что это за часть: от этого зависит, как она участвует в уроне.
#[derive(Clone, Copy, PartialEq)]
pub enum Role {
    Chassis,
    Cabin,
    Basket,
    Gun,
    /// Ствол орудия, подвеска — своей прочности нет, живут вместе с хозяином.
    Detail,
    /// Часть босса (`Boss03Part`, `Boss04Part`, `Boss04StationPart`): своя прочность, на нуле отлетает.
    Part,
}

/// Неподвижная относительно корпуса часть.
pub struct Part {
    /// id модели из `animmodels.xml`.
    pub model: String,
    /// Имя прототипа части (по нему орудие потом попадёт в ящик).
    pub prototype: String,
    /// Положение в осях машины (начало — модель шасси).
    pub local: Mat4,
    /// На какой части стоит: у шасси родителя нет.
    pub parent: Option<usize>,
    pub role: Role,
    /// Прочность (`Durability`) и её коэффициенты против видов урона.
    pub durability: f32,
    pub coeffs: [f32; 4],
    pub mass: f32,
    /// Орудие, которое может выпасть из убитой машины (`VisibleInEncyclopedia`).
    pub droppable: bool,
    /// Гнездо, в котором стоит часть (`m_vehicleParts`); у деталей — пусто.
    pub slot: String,
    /// Составное орудие (`CompoundGun`, `hailSideGun`), половинка которого эта часть: в гнезде и в реестре стоит оно,
    /// а не половинка. У прочих частей — пусто.
    pub compound: String,
}

impl Part {
    /// Прототип того, что стоит в гнезде: составное орудие для его половинки, иначе сама часть.
    pub fn slot_prototype(&self) -> &str {
        if self.compound.is_empty() { &self.prototype } else { &self.compound }
    }
}

/// Как орудие стреляет.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum GunKind {
    /// Пуля-луч (`BulletLauncher`): пулемёты, дробовики, пушки.
    Bullet,
    /// Ракета (`RocketLauncher`); `volley` — залповая установка, сама выбирает цели.
    Rocket { volley: bool },
    /// Снаряд по навесной траектории (`Mortar`, `MortarVolleyLauncher`).
    Mortar,
    /// Сгусток плазмы или луч лазера (`PlasmaBunchLauncher`): летит прямо и разгоняется.
    Plasma,
    /// Молния (`ThunderboltLauncher`): бьёт сразу по врагам в радиусе.
    Thunderbolt,
    /// Дымовая завеса (`LocationPusher` со снарядом `SmokeScreenLocation`): ставит облако позади машины (`smoke.rs`).
    Smoke,
    /// Минный укладчик (`MinePusher`): мина ложится позади машины (`Flight::Mine`).
    Mine,
    /// Масло и гвозди (`LocationPusher` со снарядом `EngineOilLocation`, `NailLocation`): зона позади машины (`traps.rs`).
    Oil,
    Nails,
    /// Турбоускоритель (`TurboAccelerationPusher`): разгон своей машины.
    Turbo,
    /// Остальное — наводится, но не стреляет.
    Idle,
}

/// Снаряд орудия (`BulletPrototype`).
#[derive(Clone)]
pub struct Shell {
    pub size: Vec3,
    /// Прототип снаряда (у дымовой завесы — её локация с `TTL`, `ActivateTime`, `Effect`).
    pub prototype: String,
    pub model: Option<String>,
    /// Наибольшая скорость, разгон, время полёта, наименьший радиус разворота.
    pub velocity: f32,
    pub acceleration: f32,
    pub fly_time: f32,
    pub turning_radius: f32,
    /// Взрывная волна самого снаряда (у ракет и мин).
    pub blast: Option<Blast>,
    /// Урон молнии записан у неё самой.
    pub damage: f32,
}

#[derive(Clone)]
/// Орудие: основание поворачивается вокруг вертикали своего гнезда, ствол — отдельная модель
/// `<модель>Gun` в точке `LP_GUN` основания — качается вверх-вниз.
pub struct GunSpec {
    /// Гнездо (`CABIN_SMALL_GUN`…) и прототип орудия.
    pub slot: String,
    pub prototype: String,
    /// Номера основания и ствола в `parts`.
    pub base: usize,
    pub barrel: usize,
    /// Гнездо орудия в осях машины и место ствола в осях основания.
    pub mount: Mat4,
    pub barrel_at: Vec3,
    /// Скорость наведения, рад/с.
    pub turning_speed: f32,
    /// Пределы поворота основания (от середины сектора) и подъёма ствола, радианы. Берутся из
    /// костей моделей: сектор — у гнезда на родителе, подъём — у `LP_GUN` основания.
    pub left_stop: f32,
    pub right_stop: f32,
    pub low_stop: f32,
    pub high_stop: f32,
    /// Стрелять можно, даже если цель вне сектора (`IgnoreStopAnglesWhenFire`).
    pub ignore_stops: bool,
    /// Залп из всех дул разом за один выстрел (`MortarVolleyLauncher::Fire`).
    pub salvo: bool,
    /// Дула в осях ствола (`LP_FIRE01`, `LP_FIRE02`…): точка и направление выстрела — ось Y
    /// кости, как в `GetMatrixForShot` оригинала. Стреляют по очереди.
    pub muzzles: Vec<(Vec3, Vec3)>,
    pub kind: GunKind,
    /// Числа прототипа: выстрелов в минуту, дальность, половина угла разброса в радианах.
    pub firing_rate: f32,
    pub firing_range: f32,
    pub grouping_angle: f32,
    /// Обойма, время перезарядки, запас снарядов (если он ограничен), нужна ли перезарядка.
    pub charge_size: u32,
    pub recharging_time: f32,
    pub pool: Option<u32>,
    pub with_charging: bool,
    /// Урон одного снаряда и его вид; пуль в выстреле (у дробовика их несколько).
    pub damage: f32,
    pub damage_type: usize,
    pub pellets: u32,
    /// Сила отдачи.
    pub recoil: f32,
    /// Взрывная волна в точке попадания (`BlastWavePrototype` орудия).
    pub blast: Option<Blast>,
    pub shell: Shell,
    /// Начальная скорость мины миномёта.
    pub initial_velocity: f32,
    /// Радиус, в котором залповые установки и молния ищут врагов.
    pub action_dist: f32,
    /// Ракета бросает цель, развернувшись больше чем на ~143° (`WithAngleLimit`).
    pub angle_limit: bool,
    /// Трассер (`TracerEffect`, `TracerRange`): эффект и каждая какая пуля его оставляет. Без эффекта или с нулём —
    /// трассеров нет (`BulletLauncher::_Fire`); у большей части огнестрела оригинала их нет.
    pub tracer: Option<(String, u32)>,
}

pub struct WheelSpec {
    pub model: String,
    /// Положение точки крепления на шасси: у правых колёс она развёрнута зеркально.
    pub mount: Mat4,
    pub radius: f32,
    /// 1 — колесо поворачивает вместе с рулём, -1 — в противоход, 0 — не рулевое.
    pub steering: f32,
    /// Ход подвески из прототипа колеса.
    pub suspension_range: f32,
    /// Деталь подвески колеса (`SuspensionModelFile` в `LP_SSP<ось><сторона>`): номер в `parts`.
    pub suspension: Option<usize>,
    /// Масса колеса, мягкость и упругость подвески (`SuspensionCFM`, `SuspensionERP` шарнира ODE).
    pub mass: f32,
    pub cfm: f32,
    pub erp: f32,
    /// Тип колеса для брызг и дыма (`EffectType` прототипа колеса, без него — `BIG`): `ET_PS_<тип>…SPLASH`.
    pub effect_type: String,
    /// Эффект взрыва колеса (`BlowEffect` прототипа, по умолчанию `ET_PS_HARD_BLOW` — `Wheel::Wheel`).
    pub blow_effect: String,
    /// Ширина колеса для следа (`Wheel::GetWidth`: X первой формы столкновений — `Size` прототипа, иначе геома модели;
    /// без них — ширина модели).
    pub width: f32,
}

/// Двигатель и ходовая — числа прототипа машины, кабины и шасси (`Vehicle::_KeepGearBox`).
#[derive(Clone, Copy, Default)]
pub struct Engine {
    /// Момент двигателя (`MaxTorque` кабины), главная передача, обороты.
    pub max_torque: f32,
    pub diff_ratio: f32,
    pub max_rpm: f32,
    pub low_shift: f32,
    pub high_shift: f32,
    /// Торможение двигателем при отпущенных педалях.
    pub self_braking: f32,
    /// Прижим на скорости и доворот корпуса рулём.
    pub pressing: f32,
    pub drift: f32,
    /// `Control` кабины, 0..100.
    pub control: f32,
    /// Топливо: запас шасси и расход кабины.
    pub max_fuel: f32,
    pub fuel_consumption: f32,
}

#[derive(Default)]
pub struct VehicleSpec {
    pub prototype: String,
    pub parts: Vec<Part>,
    pub wheels: Vec<WheelSpec>,
    /// Сумма масс частей и колёс в единицах оригинала.
    pub mass: f32,
    /// Габариты и смещение ящика, которым оригинал задаёт распределение массы.
    pub mass_size: Vec3,
    pub mass_offset: Vec3,
    /// Максимальная скорость, км/ч (из кабины).
    pub max_speed: f32,
    pub steering_speed: f32,
    pub camera_height: f32,
    pub camera_max_dist: f32,
    /// Коробки корпуса в осях машины: номер части, центр и полуразмеры (шасси, кабина, кузов).
    pub hull: Vec<(usize, Vec3, Vec3)>,
    /// Коробка машины по частям, как `Vehicle::_AdjustSizeAndBumperPoint`: место каждой части ±
    /// половина размера её модели, начало координат — всегда внутри. Из неё — размер машины
    /// оригинала и точка бамперной камеры.
    pub parts_box: (Vec3, Vec3),
    /// Самая передняя точка видимых частей машины (по +Z): бампер, поручни, лестницы торчат за
    /// корпус столкновений.
    pub front: f32,
    /// Шары орудий: номер части, центр, радиус. Корпусу они не мешают, но пули в них попадают.
    pub gun_balls: Vec<(usize, Vec3, f32)>,
    pub guns: Vec<GunSpec>,
    /// Здоровье машины — `MaxHealth` шасси (`Vehicle::GetMaxHealth` оригинала).
    pub max_health: f32,
    /// Взрывная волна при гибели (`BlastWave` прототипа машины).
    pub blast: Option<Blast>,
    pub engine: Engine,
    /// Сцепка `LP_TRAIL01` в осях машины: у тягача — на кузове, у прицепа — на шасси.
    pub hitch_basket: Option<Vec3>,
    pub hitch_chassis: Option<Vec3>,
}

impl VehicleSpec {
    /// Габариты корпуса: ширина, высота, длина.
    pub fn size(&self) -> Vec3 {
        let (mut min, mut max) = (Vec3::MAX, Vec3::MIN);
        for (_, center, half) in &self.hull {
            min = min.min(*center - *half);
            max = max.max(*center + *half);
        }
        if self.hull.is_empty() { self.mass_size } else { max - min }
    }
}

fn vec3(text: Option<&str>) -> Option<Vec3> {
    let v: Vec<f32> = text?.split_whitespace().filter_map(|s| s.parse().ok()).collect();
    (v.len() >= 3).then(|| Vec3::new(v[0], v[1], v[2]))
}

fn flag(text: Option<&str>) -> Option<bool> {
    let t = text?.trim();
    Some(t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("yes") || t == "1")
}

/// Собрать дерево частей прототипа (`MainPartDescription` + `Parts`); возвращает и модель
/// главной части — на ней ищутся точки крепления колёс.
fn assemble(game: &Game, prototype: &str, refit: &[(String, String)]) -> Result<(VehicleSpec, std::sync::Arc<gam::Model>)> {
    let chain = game.prototype_chain(prototype);
    if chain.is_empty() {
        bail!("нет прототипа {prototype}");
    }

    // Какой прототип стоит в каждом гнезде: потомок перекрывает предка.
    let mut slots: HashMap<String, String> = HashMap::new();
    for proto in chain.iter().rev() {
        for parts in proto.children_named("Parts") {
            for part in parts.children_named("Part") {
                if let (Some(id), Some(p)) = (part.attr("id"), part.attr("Prototype")) {
                    slots.insert(id.to_string(), p.to_string());
                }
            }
        }
    }

    // Переоснащение: в гнездо ставится другой прототип, пустой — часть снимается.
    for (slot, proto) in refit {
        if proto.is_empty() {
            slots.remove(slot);
        } else {
            slots.insert(slot.clone(), proto.clone());
        }
    }

    let layout = chain.iter().find_map(|p| p.child("MainPartDescription")).context("нет MainPartDescription")?;
    let mut spec = VehicleSpec {
        prototype: prototype.to_string(),
        parts: Vec::new(),
        wheels: Vec::new(),
        mass: 0.0,
        mass_size: vec3(game.prototype_attr(prototype, "MassSize")).unwrap_or(Vec3::new(3.0, 2.0, 8.0)),
        parts_box: (Vec3::ZERO, Vec3::ZERO),
        front: f32::MIN,
        mass_offset: vec3(game.prototype_attr(prototype, "MassTranslation")).unwrap_or(Vec3::ZERO),
        max_speed: 80.0,
        steering_speed: game.prototype_f32(prototype, "SteeringSpeed").unwrap_or(1.0),
        camera_height: game.prototype_f32(prototype, "CameraHeight").filter(|h| *h > 0.0).unwrap_or(5.0),
        camera_max_dist: game.prototype_f32(prototype, "CameraMaxDist").unwrap_or(25.0),
        hull: Vec::new(),
        gun_balls: Vec::new(),
        guns: Vec::new(),
        max_health: 0.0,
        blast: game.prototype_attr(prototype, "BlastWave").and_then(|b| game.blast(b)),
        engine: Engine {
            max_torque: 0.0,
            diff_ratio: game.prototype_f32(prototype, "DiffRatio").unwrap_or(3.0),
            max_rpm: game.prototype_f32(prototype, "MaxEngineRpm").unwrap_or(6000.0),
            low_shift: game.prototype_f32(prototype, "LowGearShiftLimit").unwrap_or(3000.0),
            high_shift: game.prototype_f32(prototype, "HighGearShiftLimit").unwrap_or(3300.0),
            self_braking: game.prototype_f32(prototype, "SelfBrakingCoeff").unwrap_or(0.006),
            pressing: game.prototype_f32(prototype, "PressingForce").unwrap_or(1.0),
            drift: game.prototype_f32(prototype, "DriftCoeff").unwrap_or(1.0),
            control: 50.0,
            max_fuel: 0.0,
            fuel_consumption: 0.0,
        },
        hitch_basket: None,
        hitch_chassis: None,
    };
    let chassis = attach(game, layout, Mat4::IDENTITY, None, None, &slots, &mut spec, 0)?.context("нет главной части")?;
    Ok((spec, chassis))
}

/// Неподвижные части составного объекта без колёс — турели: дот и орудие на нём.
pub fn static_parts(game: &Game, prototype: &str) -> Result<VehicleSpec> {
    Ok(assemble(game, prototype, &[])?.0)
}

pub fn build(game: &Game, prototype: &str) -> Result<VehicleSpec> {
    build_with(game, prototype, &[])
}

/// Собрать машину, поставив в названные гнёзда другие прототипы частей.
pub fn build_with(game: &Game, prototype: &str, refit: &[(String, String)]) -> Result<VehicleSpec> {
    let (mut spec, chassis) = assemble(game, prototype, refit)?;
    let chain = game.prototype_chain(prototype);

    // Колёса перечислены по осям, слева направо: 0 и 1 — первая ось, 2 и 3 — вторая. Точка крепления опущена на
    // `AdditionalWheelsHover` прототипа (`initPos.y -= m_additionalWheelsHover`).
    let wheels = chain.iter().find_map(|p| p.child("Wheels"));
    let hover = chain.iter().find_map(|p| p.attr("AdditionalWheelsHover")).and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(0.0);
    for (i, wheel) in wheels.into_iter().flat_map(|w| w.children_named("Wheel")).enumerate() {
        let Some(proto) = wheel.attr("Prototype") else { continue };
        let (axle, side) = (i / 2 + 1, if i % 2 == 0 { 'L' } else { 'R' });
        let Some(mut mount) = chassis.load_point(&format!("LP_WHL{axle:02}{side}")) else { continue };
        mount.w_axis.y -= hover;
        let Some(model_id) = game.prototype_model(proto) else { continue };
        let Some(model) = game.model_file(model_id).and_then(|f| gam::Model::shared(&f).ok()) else { continue };
        spec.mass += game.prototype_f32(proto, "Mass").unwrap_or(0.0);
        // Подвеска — деталь шасси; её анимацию ведёт ход колеса (`Wheel::CreateSuspensionNode`).
        let mut suspension = None;
        if let (Some(susp), Some(at)) = (game.prototype_attr(proto, "SuspensionModelFile"), chassis.load_point(&format!("LP_SSP{axle:02}{side}"))) {
            if game.model_file(susp).is_some() {
                suspension = Some(spec.parts.len());
                spec.parts.push(detail(susp, at, 0));
            }
        }
        spec.wheels.push(WheelSpec {
            model: model_id.to_ascii_lowercase(),
            mount,
            radius: ((model.bbox_max[1] - model.bbox_min[1]) * 0.5).max(0.1),
            steering: match wheel.attr("steering") {
                Some("correct") => 1.0,
                Some("inverse") => -1.0,
                _ => 0.0,
            },
            suspension_range: game.prototype_f32(proto, "SuspensionRange").unwrap_or(1.0),
            suspension,
            mass: game.prototype_f32(proto, "Mass").unwrap_or(10.0).max(0.1),
            cfm: game.prototype_f32(proto, "SuspensionCFM").unwrap_or(0.1).max(0.000_01),
            erp: game.prototype_f32(proto, "SuspensionERP").unwrap_or(0.8).clamp(0.01, 1.0),
            effect_type: game.prototype_attr(proto, "EffectType").map(str::trim).filter(|t| !t.is_empty()).unwrap_or("BIG").to_string(),
            blow_effect: game.prototype_attr(proto, "BlowEffect").unwrap_or("ET_PS_HARD_BLOW").trim().to_string(),
            width: game
                .prototype_attr(proto, "Size")
                .and_then(|v| v.split_whitespace().next()?.parse::<f32>().ok())
                .or_else(|| model.geoms.first().map(|g| g.sizes[0]))
                .unwrap_or(model.bbox_max[0] - model.bbox_min[0])
                .max(0.05),
        });
    }
    if spec.wheels.is_empty() {
        bail!("у машины {prototype} не нашлось колёс");
    }
    Ok(spec)
}

fn detail(model: &str, local: Mat4, parent: usize) -> Part {
    Part { model: model.to_ascii_lowercase(), prototype: String::new(), local, parent: Some(parent), role: Role::Detail, durability: 0.0, coeffs: [0.0; 4], mass: 0.0, droppable: false, slot: String::new(), compound: String::new() }
}

/// Поставить часть из описания `desc` и все вложенные в неё; возвращает модель этой части.
fn attach(game: &Game, desc: &xml::Element, parent: Mat4, parent_model: Option<&gam::Model>, parent_index: Option<usize>, slots: &HashMap<String, String>, spec: &mut VehicleSpec, depth: usize) -> Result<Option<std::sync::Arc<gam::Model>>> {
    let Some(slot) = desc.attr("id") else { return Ok(None) };
    let Some(proto) = slots.get(slot) else { return Ok(None) };
    let points: Vec<&str> = desc.attr("lpName").unwrap_or("").split(',').map(str::trim).filter(|p| !p.is_empty()).collect();

    // Составное орудие (`CompoundGun`) — несколько орудий, каждое в своей точке гнезда
    // (боковые установки: левая и правая).
    if game.prototype_attr(proto, "Class") == Some("CompoundGun") {
        let children: Vec<&str> = game
            .prototype_chain(proto)
            .iter()
            .flat_map(|p| p.children_named("Part").chain(p.children_named("Parts").flat_map(|ps| ps.children_named("Part"))))
            .filter_map(|p| p.attr("Prototype"))
            .collect();
        for (i, child) in children.iter().enumerate() {
            if let (Some(point), Some(pm), Some(pi)) = (points.get(i), parent_model, parent_index) {
                if let Some((index, ..)) = place(game, child, slot, Some(point), parent, Some(pm), Some(pi), spec, depth)? {
                    spec.parts[index].compound = proto.clone();
                }
            }
        }
        return Ok(None);
    }

    let Some((index, model, local)) = place(game, proto, slot, points.first().copied(), parent, parent_model, parent_index, spec, depth)? else { return Ok(None) };
    for child in desc.children_named("PartDescription") {
        attach(game, child, local, Some(&*model), Some(index), slots, spec, depth + 1)?;
    }
    Ok(Some(model))
}

/// Поставить одну часть прототипа `proto` в точку `point` родителя; возвращает её номер, модель
/// и положение.
fn place(game: &Game, proto: &str, slot: &str, point: Option<&str>, parent: Mat4, parent_model: Option<&gam::Model>, parent_index: Option<usize>, spec: &mut VehicleSpec, depth: usize) -> Result<Option<(usize, std::sync::Arc<gam::Model>, Mat4)>> {
    let Some(model_id) = game.prototype_model(proto) else { return Ok(None) };
    let Some(file) = game.model_file(model_id) else { return Ok(None) };
    let model = gam::Model::shared(&file)?;
    let barrel_id = format!("{model_id}Gun");
    let barrel_model = game.model_file(&barrel_id).and_then(|f| gam::Model::shared(&f).ok());
    let class = game.prototype_attr(proto, "Class").unwrap_or("");
    let kind = match class {
        "BulletLauncher" => Some(GunKind::Bullet),
        "RocketLauncher" => Some(GunKind::Rocket { volley: false }),
        "RocketVolleyLauncher" => Some(GunKind::Rocket { volley: true }),
        "Mortar" | "MortarVolleyLauncher" => Some(GunKind::Mortar),
        "PlasmaBunchLauncher" => Some(GunKind::Plasma),
        "ThunderboltLauncher" => Some(GunKind::Thunderbolt),
        "LocationPusher" => match game.prototype_attr(proto, "BulletPrototype").and_then(|s| game.prototype_attr(s, "Class")) {
            Some("SmokeScreenLocation") => Some(GunKind::Smoke),
            Some("EngineOilLocation") => Some(GunKind::Oil),
            Some("NailLocation") => Some(GunKind::Nails),
            _ => Some(GunKind::Idle),
        },
        "MinePusher" => Some(GunKind::Mine),
        "TurboAccelerationPusher" => Some(GunKind::Turbo),
        _ if barrel_model.is_some() => Some(GunKind::Idle),
        _ => None,
    }
    .filter(|_| barrel_model.is_some());

    let mut mount = match (point, parent_model) {
        (Some(lp), Some(pm)) => pm.load_point(lp).unwrap_or(Mat4::IDENTITY),
        _ => Mat4::IDENTITY,
    };
    // Гнездо орудия сохраняет место, а смотрит в середину своего сектора; упоры считаются от неё
    // (`ComplexPhysicObj::_ConstructPart` и `Gun::SetHorizontalStopAngles`).
    let (mut left_stop, mut right_stop) = (0.0, 0.0);
    if kind.is_some() {
        let (min, max) = match (point, parent_model) {
            (Some(lp), Some(pm)) => pm.load_point_limits(lp),
            _ => ([-std::f32::consts::TAU; 3], [std::f32::consts::TAU; 3]),
        };
        // У оригинала упоры `L = −MaxRot.y`, `R = −MinRot.y` и середина `(L + R) / 2` — в его знаке угла; желаемый угол
        // `atan2(x, z) + середина` (`_GetOffsetAngles`) сравнивается с `[L − середина, R − середина]`, то есть курс цели в
        // осях машины лежит в `[MinRot.y, MaxRot.y]`, а гнездо смотрит в его середину. Раньше здесь середина была
        // `(L + R) / 2` в нашем знаке курса — сектор боковых орудий отражался (правое орудие Урала смотрело через кабину).
        let (left, right) = (min[1], max[1]);
        let middle = (left + right) * 0.5;
        mount = Mat4::from_translation(mount.w_axis.truncate()) * Mat4::from_rotation_y(middle);
        left_stop = (left - middle).clamp(-3.1425927, 0.0);
        right_stop = (right - middle).clamp(0.0, 3.1425927);
    }
    let local = parent * mount;

    let role = match (depth, kind.is_some()) {
        (0, _) => Role::Chassis,
        (_, true) => Role::Gun,
        _ if slot.eq_ignore_ascii_case("CABIN") => Role::Cabin,
        _ if slot.eq_ignore_ascii_case("BASKET") => Role::Basket,
        _ if matches!(class, "Boss03Part" | "Boss04Part" | "Boss04StationPart") => Role::Part,
        _ => Role::Detail,
    };
    let mut coeffs = [0.0; 4];
    if let Some(text) = game.prototype_attr(proto, "DurCoeffsForDamageTypes") {
        for (c, t) in coeffs.iter_mut().zip(text.split(|ch: char| "(), ;\t".contains(ch)).filter(|t| !t.is_empty())) {
            *c = t.parse().unwrap_or(0.0);
        }
    }
    let mass = game.prototype_f32(proto, "Mass").unwrap_or(0.0);
    spec.parts.push(Part {
        model: model_id.to_ascii_lowercase(),
        prototype: proto.to_string(),
        local,
        parent: parent_index,
        role,
        durability: game.prototype_f32(proto, "Durability").unwrap_or(0.0),
        coeffs,
        mass,
        droppable: kind.is_some() && flag(game.prototype_attr(proto, "VisibleInEncyclopedia")).unwrap_or(true),
        slot: slot.to_string(),
        compound: String::new(),
    });
    let index = spec.parts.len() - 1;

    // Часть без мешей геометрии не имеет: у оригинала коробки столкновений части — по каждому мешу модели
    // (`VehiclePartPrototypeInfo::_InitModelMeshes`), а у модели без мешей их нет. Её `bbox` бывает «пустой» рамкой
    // наизнанку (±10000 у `ammo\plasma01.gam` — модели `point`, кузов `fodderCargo01` мода Ex Machina Revision): по ней
    // корпус выходил коробкой на всю карту, машину выбрасывало на 10 км, а шаг физики рос до 30 мс (№162).
    let bounds = model.visible_bounds().or_else(|| (model.meshes.iter().any(|m| !m.vertices.is_empty()) && model.bbox_min.iter().zip(&model.bbox_max).all(|(a, b)| a <= b)).then_some((model.bbox_min, model.bbox_max)));
    if let Some((lo, hi)) = bounds {
        let half = (Vec3::from(model.bbox_max) - Vec3::from(model.bbox_min)) * 0.5;
        let at = local.w_axis.truncate();
        spec.parts_box = (spec.parts_box.0.min(at - half), spec.parts_box.1.max(at + half));
        for i in 0..8 {
            let corner = Vec3::new(if i & 1 == 0 { lo[0] } else { hi[0] }, if i & 2 == 0 { lo[1] } else { hi[1] }, if i & 4 == 0 { lo[2] } else { hi[2] });
            spec.front = spec.front.max(local.transform_point3(corner).z);
        }
    }
    let (lo, hi) = bounds.map_or((Vec3::ZERO, Vec3::ZERO), |(lo, hi)| (Vec3::from(lo), Vec3::from(hi)));
    if bounds.is_none() {
        // Ни корпуса, ни шара орудия: сталкиваться нечему.
    } else if kind.is_some() {
        spec.gun_balls.push((index, local.transform_point3((lo + hi) * 0.5), ((hi - lo).max_element() * 0.5).clamp(0.3, 2.0)));
    } else if depth <= 1 {
        // Корпус для столкновений — габариты шасси и того, что стоит прямо на нём.
        let (mut min, mut max) = (Vec3::MAX, Vec3::MIN);
        for i in 0..8 {
            let corner = Vec3::new(if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z });
            let p = local.transform_point3(corner);
            min = min.min(p);
            max = max.max(p);
        }
        spec.hull.push((index, (min + max) * 0.5, (max - min) * 0.5));
    }

    if let (Some(kind), Some(barrel)) = (kind, &barrel_model) {
        let barrel_at = model.load_point("LP_GUN").map(|m| m.w_axis.truncate()).unwrap_or(Vec3::ZERO);
        // Подъём ствола ограничен костью `LP_GUN`; прототип может задать упоры сам.
        let (min, max) = model.load_point_limits("LP_GUN");
        let mut low_stop = game.prototype_f32(proto, "LowStop").map_or(-max[0], f32::to_radians);
        let mut high_stop = game.prototype_f32(proto, "HighStop").map_or(-min[0], f32::to_radians);
        if low_stop < -PI {
            low_stop = -1.0461504;
        }
        if high_stop > PI {
            high_stop = 1.0461504;
        }
        let mut muzzles = Vec::new();
        while let Some(m) = barrel.load_point(&format!("LP_FIRE{:02}", muzzles.len() + 1)) {
            muzzles.push((m.w_axis.truncate(), m.y_axis.truncate().try_normalize().unwrap_or(Vec3::Z)));
        }
        if muzzles.is_empty() {
            muzzles.push((Vec3::ZERO, Vec3::Y));
        }
        let number = |name: &str| game.prototype_f32(proto, name);
        let shell_proto = game.prototype_attr(proto, "BulletPrototype").unwrap_or("");
        let shell_number = |name: &str| game.prototype_f32(shell_proto, name);
        let pool = number("ShellsPoolSize").filter(|p| *p >= 1.0);
        let pellets = number("NumBulletsInShot").unwrap_or(1.0).max(1.0);
        spec.guns.push(GunSpec {
            slot: slot.to_string(),
            prototype: proto.to_string(),
            base: index,
            barrel: spec.parts.len(),
            mount: local,
            barrel_at,
            turning_speed: number("TurningSpeed").unwrap_or(180.0).to_radians(),
            left_stop,
            right_stop,
            low_stop,
            high_stop,
            ignore_stops: flag(game.prototype_attr(proto, "IgnoreStopAnglesWhenFire")).unwrap_or(false),
            salvo: class == "MortarVolleyLauncher",
            muzzles,
            kind,
            firing_rate: number("FiringRate").unwrap_or(1.0).max(0.01),
            firing_range: number("FiringRange").unwrap_or(1.0),
            grouping_angle: crate::cpp::clamp(number("GroupingAngle").unwrap_or(0.0).to_radians() * 0.5, 0.0, game.death.max_grouping_angle),
            charge_size: number("ChargeSize").unwrap_or(20.0).max(1.0) as u32,
            recharging_time: number("RechargingTime").unwrap_or(1.0),
            // Запас ограничен, если он задан; `WithShellsPoolLimit` может это отменить.
            pool: pool.filter(|_| flag(game.prototype_attr(proto, "WithShellsPoolLimit")).unwrap_or(true)).map(|p| p as u32),
            with_charging: flag(game.prototype_attr(proto, "WithCharging")).unwrap_or(true),
            damage: number("Damage").unwrap_or(1.0) / if kind == GunKind::Bullet { pellets } else { 1.0 },
            damage_type: weapon_damage_type(game, proto),
            pellets: if kind == GunKind::Bullet { pellets as u32 } else { 1 },
            recoil: number("RecoilForce").unwrap_or(0.0),
            blast: game.prototype_attr(proto, "BlastWavePrototype").and_then(|b| game.blast(b)),
            shell: Shell {
                size: vec3(game.prototype_attr(shell_proto, "Size")).unwrap_or(Vec3::ZERO),
                prototype: shell_proto.to_string(),
                model: game.prototype_model(shell_proto).filter(|m| game.model_file(m).is_some()).map(str::to_ascii_lowercase),
                velocity: shell_number("Velocity").unwrap_or(0.0),
                acceleration: shell_number("Acceleration").unwrap_or(0.0),
                fly_time: shell_number("FlyTime").unwrap_or(5.0),
                turning_radius: shell_number("MinTurningRadius").unwrap_or(20.0).max(0.1),
                blast: game.prototype_attr(shell_proto, "BlastWavePrototype").and_then(|b| game.blast(b)),
                damage: shell_number("Damage").unwrap_or(0.0),
            },
            initial_velocity: number("InitialVelocity").unwrap_or(0.0),
            action_dist: number("ActionDist").unwrap_or(0.0),
            angle_limit: flag(game.prototype_attr(proto, "WithAngleLimit")).unwrap_or(true),
            tracer: game
                .prototype_attr(proto, "TracerEffect")
                .map(str::trim)
                .filter(|e| !e.is_empty())
                .map(|e| (e.to_string(), number("TracerRange").unwrap_or(1.0) as i32))
                .filter(|&(_, r)| r > 0)
                .map(|(e, r)| (e, r as u32)),
        });
        spec.parts.push(detail(&barrel_id, local * Mat4::from_translation(barrel_at), index));
    }
    spec.mass += mass;
    if depth == 0 {
        spec.max_health = game.prototype_f32(proto, "MaxHealth").unwrap_or(0.0);
        spec.engine.max_fuel = game.prototype_f32(proto, "MaxFuel").unwrap_or(0.0);
    }
    if let Some(lp) = model.load_point("LP_TRAIL01") {
        let at = local.transform_point3(lp.w_axis.truncate());
        match role {
            Role::Chassis => spec.hitch_chassis = Some(at),
            Role::Basket => spec.hitch_basket = Some(at),
            _ => {}
        }
    }
    if role == Role::Cabin {
        spec.engine.max_torque = game.prototype_f32(proto, "MaxTorque").unwrap_or(0.0);
        // `Cabin::Cabin`: объект — всегда 50, `Control` прототипа — только база правок (№326); правки — `apply_part_values`.
        spec.engine.control = crate::affix::CABIN_CONTROL;
        spec.engine.fuel_consumption = game.prototype_f32(proto, "FuelConsumption").unwrap_or(0.0);
    }
    if let Some(speed) = game.prototype_f32(proto, "MaxSpeed") {
        spec.max_speed = speed;
    }
    Ok(Some((index, model, local)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Имена прототипов — с учётом регистра, как `m_prototypeNamesToIds` (№166): машина `Tank01` (`vehicles.xml`) и
    /// пушка `tank01` (`bigguns.xml`) — разные прототипы. Без регистра машина находила пушку и не собиралась
    /// («нет MainPartDescription»): танки волн базы безумцев r4m2 не появлялись.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn tank_vehicle_and_tank_gun_are_distinct() {
        let root = crate::test_snapshot();
        let game = Game::open(root).expect("игра");
        assert_eq!(game.prototype_attr("Tank01", "Class"), Some("Vehicle"));
        assert_eq!(game.prototype_attr("tank01", "Class"), Some("BulletLauncher"));
        assert_ne!(game.prototype_id("Tank01"), game.prototype_id("tank01"));
        // Запасной путь: имя в другом регистре находит прототип, как раньше.
        assert!(game.prototype("BUGCHASSIS").is_some());
        let spec = build(&game, "Tank01").expect("Tank01");
        let mut guns: Vec<&str> = spec.guns.iter().map(|g| g.prototype.as_str()).collect();
        guns.sort();
        assert_eq!(guns, ["specter01", "tank01"]);
        assert_eq!(spec.wheels.len(), 6);
    }

    /// Спецоружие в гнезде `BASKET_SPECIAL_WEAPON` Жука (кузов `bugCargo02`) стреляет своим видом (issue #69): мины, масло, гвозди,
    /// турбо и дым — по классу орудия и классу его снаряда.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn special_weapons_have_their_kinds() {
        let root = crate::test_snapshot();
        let game = Game::open(root).expect("игра");
        for (proto, kind) in [("minePusher", GunKind::Mine), ("engineOilPusher", GunKind::Oil), ("nailsPusher", GunKind::Nails), ("someTurboAccelerationPusher", GunKind::Turbo), ("Smoke", GunKind::Smoke)] {
            let spec = build_with(&game, "r1m1_bug01", &[("BASKET".to_string(), "bugCargo02".to_string()), ("BASKET_SPECIAL_WEAPON".to_string(), proto.to_string())]).expect("Bug");
            let gun = spec.guns.iter().find(|g| g.slot == "BASKET_SPECIAL_WEAPON").unwrap_or_else(|| panic!("{proto} не встал: {:?}", spec.guns.iter().map(|g| (&g.slot, &g.prototype)).collect::<Vec<_>>()));
            assert_eq!(gun.kind, kind, "{proto}");
            if kind == GunKind::Mine {
                assert_eq!(gun.damage_type, BLAST);
                assert!(gun.shell.blast.is_some(), "волна мины");
                assert_eq!(gun.shell.model.as_deref(), Some("mine02"));
            }
        }
    }
}
