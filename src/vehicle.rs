//! Машина как набор частей: что из чего собрано и какими числами описано.
//!
//! Прототип машины (`vehicles.xml`) задаёт дерево частей — шасси, на нём кабина и кузов, на них
//! орудия — и список колёс. Каждая часть садится в точку крепления родителя (`LP_CAB01`…),
//! колёса — в `LP_WHL<ось><L|R>` шасси. Числа берутся с наследованием по `ParentPrototype`.

use crate::formats::{gam, xml};
use crate::game::Game;
use anyhow::{bail, Context, Result};
use glam::{Mat4, Vec3};
use std::collections::HashMap;

/// Неподвижная относительно корпуса часть.
pub struct Part {
    /// id модели из `animmodels.xml`.
    pub model: String,
    /// Положение в осях машины (начало — модель шасси).
    pub local: Mat4,
    /// На какой части стоит: у шасси родителя нет.
    pub parent: Option<usize>,
}

/// Орудие: основание поворачивается вокруг вертикали своего гнезда, ствол — отдельная модель
/// `<модель>Gun` в точке `LP_GUN` основания — качается вверх-вниз (как в `gun.cpp` оригинала).
pub struct GunSpec {
    /// Номера основания и ствола в `parts`.
    pub base: usize,
    pub barrel: usize,
    /// Гнездо орудия в осях машины и место ствола в осях основания.
    pub mount: Mat4,
    pub barrel_at: Vec3,
    /// Скорость наведения, рад/с.
    pub turning_speed: f32,
    /// Дуло в осях ствола (`LP_FIRE01`) и направление выстрела — ось Y этой кости, как в
    /// `GetMatrixForShot` оригинала.
    pub fire_at: Vec3,
    pub fire_dir: Vec3,
    /// Числа прототипа: выстрелов в минуту, дальность, разброс в градусах, обойма, перезарядка в секундах.
    pub firing_rate: f32,
    pub firing_range: f32,
    pub grouping_angle: f32,
    pub charge_size: u32,
    pub recharging_time: f32,
    /// Пулевое оружие (`BulletLauncher`); остальные виды пока не стреляют.
    pub bullets: bool,
    /// Урон одного выстрела.
    pub damage: f32,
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
}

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
    pub guns: Vec<GunSpec>,
    /// Здоровье машины — `MaxHealth` шасси (`Vehicle::GetMaxHealth` оригинала).
    pub max_health: f32,
    /// Прочность кабины и кузова (`Durability`) и их коэффициент против пуль
    /// (первое число `DurCoeffsForDamageTypes`): ими режется входящий урон.
    pub durability: f32,
    pub piercing_coeff: f32,
}

fn vec3(text: Option<&str>) -> Option<Vec3> {
    let v: Vec<f32> = text?.split_whitespace().filter_map(|s| s.parse().ok()).collect();
    (v.len() >= 3).then(|| Vec3::new(v[0], v[1], v[2]))
}

/// Собрать дерево частей прототипа (`MainPartDescription` + `Parts`); возвращает и модель
/// главной части — на ней ищутся точки крепления колёс.
fn assemble(game: &Game, prototype: &str) -> Result<(VehicleSpec, gam::Model)> {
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

    let layout = chain.iter().find_map(|p| p.child("MainPartDescription")).context("нет MainPartDescription")?;
    let mut spec = VehicleSpec {
        prototype: prototype.to_string(),
        parts: Vec::new(),
        wheels: Vec::new(),
        mass: 0.0,
        mass_size: vec3(game.prototype_attr(prototype, "MassSize")).unwrap_or(Vec3::new(3.0, 2.0, 8.0)),
        mass_offset: vec3(game.prototype_attr(prototype, "MassTranslation")).unwrap_or(Vec3::ZERO),
        max_speed: 80.0,
        steering_speed: game.prototype_f32(prototype, "SteeringSpeed").unwrap_or(1.0),
        camera_height: game.prototype_f32(prototype, "CameraHeight").filter(|h| *h > 0.0).unwrap_or(5.0),
        camera_max_dist: game.prototype_f32(prototype, "CameraMaxDist").unwrap_or(25.0),
        hull: Vec::new(),
        guns: Vec::new(),
        max_health: 0.0,
        durability: 0.0,
        piercing_coeff: 0.0,
    };
    let chassis = attach(game, layout, Mat4::IDENTITY, None, None, &slots, &mut spec, 0)?.context("нет главной части")?;
    Ok((spec, chassis))
}

/// Неподвижные части составного объекта без колёс — турели: дот и орудие на нём.
pub fn static_parts(game: &Game, prototype: &str) -> Result<VehicleSpec> {
    Ok(assemble(game, prototype)?.0)
}

pub fn build(game: &Game, prototype: &str) -> Result<VehicleSpec> {
    let (mut spec, chassis) = assemble(game, prototype)?;
    let chain = game.prototype_chain(prototype);

    // Колёса перечислены по осям, слева направо: 0 и 1 — первая ось, 2 и 3 — вторая.
    let wheels = chain.iter().find_map(|p| p.child("Wheels"));
    for (i, wheel) in wheels.into_iter().flat_map(|w| w.children_named("Wheel")).enumerate() {
        let Some(proto) = wheel.attr("Prototype") else { continue };
        let (axle, side) = (i / 2 + 1, if i % 2 == 0 { 'L' } else { 'R' });
        let Some(mount) = chassis.load_point(&format!("LP_WHL{axle:02}{side}")) else { continue };
        let Some(model_id) = game.prototype_model(proto) else { continue };
        let Some(model) = game.model_file(model_id).and_then(|f| gam::Model::load(&f).ok()) else { continue };
        spec.mass += game.prototype_f32(proto, "Mass").unwrap_or(0.0);
        // Подвеска пока рисуется неподвижной деталью шасси.
        if let (Some(susp), Some(at)) = (game.prototype_attr(proto, "SuspensionModelFile"), chassis.load_point(&format!("LP_SSP{axle:02}{side}"))) {
            if game.model_file(susp).is_some() {
                spec.parts.push(Part { model: susp.to_ascii_lowercase(), local: at, parent: Some(0) });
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
        });
    }
    if spec.wheels.is_empty() {
        bail!("у машины {prototype} не нашлось колёс");
    }
    Ok(spec)
}

/// Поставить часть из описания `desc` и все вложенные в неё; возвращает модель этой части.
fn attach(game: &Game, desc: &xml::Element, parent: Mat4, parent_model: Option<&gam::Model>, parent_index: Option<usize>, slots: &HashMap<String, String>, spec: &mut VehicleSpec, depth: usize) -> Result<Option<gam::Model>> {
    let Some(proto) = desc.attr("id").and_then(|id| slots.get(id)) else { return Ok(None) };
    let Some(model_id) = game.prototype_model(proto) else { return Ok(None) };
    let Some(file) = game.model_file(model_id) else { return Ok(None) };
    let model = gam::Model::load(&file)?;
    let mount = match (desc.attr("lpName"), parent_model) {
        (Some(lp), Some(pm)) => pm.load_point(lp).unwrap_or(Mat4::IDENTITY),
        _ => Mat4::IDENTITY,
    };
    let local = parent * mount;
    spec.parts.push(Part { model: model_id.to_ascii_lowercase(), local, parent: parent_index });
    let index = spec.parts.len() - 1;
    // Корпус для столкновений — габариты шасси и того, что стоит прямо на нём; орудия не в счёт.
    if depth <= 1 {
        let (lo, hi) = model.visible_bounds().unwrap_or((model.bbox_min, model.bbox_max));
        let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
        let (mut min, mut max) = (Vec3::MAX, Vec3::MIN);
        for i in 0..8 {
            let corner = Vec3::new(if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z });
            let p = local.transform_point3(corner);
            min = min.min(p);
            max = max.max(p);
        }
        spec.hull.push((index, (min + max) * 0.5, (max - min) * 0.5));
    }
    // У орудия есть вторая модель — ствол; без наведения он смотрит прямо.
    let barrel_id = format!("{model_id}Gun");
    if game.model_file(&barrel_id).is_some() {
        let fire = game.model_file(&barrel_id).and_then(|f| gam::Model::load(&f).ok()).and_then(|m| m.load_point("LP_FIRE01"));
        let barrel_at = model.load_point("LP_GUN").map(|m| m.w_axis.truncate()).unwrap_or(Vec3::ZERO);
        spec.guns.push(GunSpec {
            base: spec.parts.len() - 1,
            barrel: spec.parts.len(),
            mount: local,
            barrel_at,
            turning_speed: game.prototype_f32(proto, "TurningSpeed").unwrap_or(180.0).to_radians(),
            fire_at: fire.map(|m| m.w_axis.truncate()).unwrap_or(Vec3::ZERO),
            fire_dir: fire.and_then(|m| m.y_axis.truncate().try_normalize()).unwrap_or(Vec3::Z),
            firing_rate: game.prototype_f32(proto, "FiringRate").unwrap_or(60.0).max(1.0),
            firing_range: game.prototype_f32(proto, "FiringRange").unwrap_or(300.0),
            grouping_angle: game.prototype_f32(proto, "GroupingAngle").unwrap_or(0.0),
            charge_size: game.prototype_f32(proto, "ChargeSize").unwrap_or(1.0).max(1.0) as u32,
            recharging_time: game.prototype_f32(proto, "RechargingTime").unwrap_or(1.0),
            bullets: game.prototype_attr(proto, "Class") == Some("BulletLauncher"),
            damage: game.prototype_f32(proto, "Damage").unwrap_or(0.0),
        });
        spec.parts.push(Part { model: barrel_id.to_ascii_lowercase(), local: local * Mat4::from_translation(barrel_at), parent: Some(index) });
    }
    spec.mass += game.prototype_f32(proto, "Mass").unwrap_or(0.0);
    if depth == 0 {
        spec.max_health = game.prototype_f32(proto, "MaxHealth").unwrap_or(0.0);
    } else if depth == 1 {
        spec.durability += game.prototype_f32(proto, "Durability").unwrap_or(0.0);
        spec.piercing_coeff += game
            .prototype_attr(proto, "DurCoeffsForDamageTypes")
            .and_then(|s| s.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).find(|t| !t.is_empty())?.parse::<f32>().ok())
            .unwrap_or(0.0);
    }
    if let Some(speed) = game.prototype_f32(proto, "MaxSpeed") {
        spec.max_speed = speed;
    }
    for child in desc.children_named("PartDescription") {
        attach(game, child, local, Some(&model), Some(index), slots, spec, depth + 1)?;
    }
    Ok(Some(model))
}
