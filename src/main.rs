//! exm — новый движок для ресурсов Ex Machina / Hard Truck Apocalypse.
//!
//! Этап 1: просмотр карты. Грузит уровень из оригинальной папки `data` и показывает
//! ландшафт, воду и расставленные модели со свободной камерой.

mod camera;
mod formats;
mod game;
mod grass;
mod level;
mod physics;
mod render;
mod roads;
mod vehicle;

use anyhow::{bail, Context, Result};
use camera::Camera;
use game::Game;
use glam::{Mat4, Vec3};
use level::Level;
use render::Renderer;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

const USAGE: &str = "\
exm [карта] [параметры]

  карта                 имя из data/maps (по умолчанию r1m1)
  --game <путь>         папка игры (где лежит data); иначе ищется от текущей папки
  --cam x y z рыск танг камера: позиция и углы в градусах (рыск 0 — на север)
  --shot <файл.png>     нарисовать один кадр без окна и сохранить
  --size <ШxВ>          размер окна или снимка (по умолчанию 1600x900)
  --fog <начало> <конец> туман в метрах (по умолчанию как в игре: 256 1434)
  --info                напечатать сводку по карте и выйти
  --drive <сек>         вместе с --shot: проехать на машине игрока столько секунд и снять
  --car x z рыск        поставить машину игрока в другое место карты
  --throttle <-1..1>    газ для --drive (по умолчанию 1)
  --brake <с>           с этой секунды --drive газ меняется на обратный (тормоз)
  --fire                в --drive держать гашетку
  --look <рыск> <тангаж>  куда смотрит камера следования в --drive (туда наводятся орудия)
  --steer <-1..1>       руль для --drive (по умолчанию 0)

Управление машиной: W/S — газ и тормоз/задний ход, A/D — руль, пробел — ручной тормоз.
Камера как в игре: щелчок в окне забирает мышь, она вращает камеру вокруг машины, колесо
меняет дистанцию; Tab отпускает мышь. F — свободная камера и обратно. Свободная камера: WASD — движение, Q/E — вниз/вверх,
правая кнопка мыши — обзор, Shift — быстрее, колесо — скорость. Esc — выход.";

struct Args {
    map: String,
    game: Option<PathBuf>,
    cam: Option<[f32; 5]>,
    shot: Option<PathBuf>,
    size: (u32, u32),
    fog: (f32, f32),
    info: bool,
    drive: Option<f32>,
    car: Option<[f32; 3]>,
    throttle: f32,
    brake: Option<f32>,
    look: Option<(f32, f32)>,
    fire: bool,
    steer: f32,
}

fn parse_args() -> Result<Args> {
    let mut args = Args { map: "r1m1".into(), game: None, cam: None, shot: None, size: (1600, 900), fog: (render::FOG_START, render::FOG_END), info: false, drive: None, car: None, throttle: 1.0, brake: None, look: None, fire: false, steer: 0.0 };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = |name: &str| it.next().with_context(|| format!("после {name} нужно значение"));
        match a.as_str() {
            "--help" | "-h" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "--game" => args.game = Some(value("--game")?.into()),
            "--shot" => args.shot = Some(value("--shot")?.into()),
            "--info" => args.info = true,
            "--drive" => args.drive = Some(value("--drive")?.parse().context("--drive ждёт число секунд")?),
            "--car" => {
                let mut car = [0.0; 3];
                for c in &mut car {
                    *c = value("--car")?.parse().context("--car ждёт три числа")?;
                }
                args.car = Some(car);
            }
            "--throttle" => args.throttle = value("--throttle")?.parse().context("--throttle ждёт число")?,
            "--brake" => args.brake = Some(value("--brake")?.parse().context("--brake ждёт секунды")?),
            "--fire" => args.fire = true,
            "--look" => {
                let yaw = value("--look")?.parse().context("--look ждёт рыск и тангаж")?;
                let pitch = value("--look")?.parse().context("--look ждёт рыск и тангаж")?;
                args.look = Some((yaw, pitch));
            }
            "--steer" => args.steer = value("--steer")?.parse().context("--steer ждёт число")?,
            "--fog" => {
                let start: f32 = value("--fog")?.parse().context("--fog ждёт два числа")?;
                let end: f32 = value("--fog")?.parse().context("--fog ждёт два числа")?;
                args.fog = (start, end.max(start + 1.0));
            }
            "--size" => {
                let v = value("--size")?;
                let (w, h) = v.split_once(['x', 'X']).context("--size ждёт ШxВ")?;
                args.size = (w.parse()?, h.parse()?);
            }
            "--cam" => {
                let mut cam = [0.0; 5];
                for c in &mut cam {
                    *c = value("--cam")?.parse().context("--cam ждёт пять чисел")?;
                }
                args.cam = Some(cam);
            }
            other if other.starts_with("--") => bail!("неизвестный параметр {other}\n\n{USAGE}"),
            other => args.map = other.to_string(),
        }
    }
    Ok(args)
}

/// Показать машины сцены без физики, там, где они записаны: для кадра без езды и для карт без
/// машины игрока.
fn show_standing(game: &Game, level: &Level, renderer: &mut Renderer, with_player: bool) {
    let player = level.player.iter().filter(|_| with_player);
    for car in level.vehicles.iter().chain(player) {
        let spec = match vehicle::build(game, &car.prototype) {
            Ok(spec) => spec,
            Err(e) => {
                eprintln!("машина {}: {e:#}", car.prototype);
                continue;
            }
        };
        let base = Mat4::from_rotation_translation(car.rot, car.pos);
        let parts = spec.parts.iter().map(|p| (&p.model, p.local));
        let wheels = spec.wheels.iter().map(|w| (&w.model, w.mount));
        for (model, local) in parts.chain(wheels) {
            if let Some(handle) = renderer.add_dynamic(game, model) {
                renderer.set_dynamic(handle, base * local);
            }
        }
    }
}

fn start_camera(args: &Args, level: &Level) -> Camera {
    if let Some([x, y, z, yaw, pitch]) = args.cam {
        return Camera::new(Vec3::new(x, y, z), yaw, pitch);
    }
    // По умолчанию — над серединой карты, взгляд на север с наклоном.
    let c = level.terrain.world_size() / 2.0;
    let (x, z) = level.camera.map(|(p, _, _)| (p.x, p.z)).unwrap_or((c, c));
    Camera::new(Vec3::new(x, level.terrain.height(x, z) + 60.0, z), 0.0, -15.0)
}

/// Машина игрока: физика плюс её модели в рендере.
struct Drive {
    physics: physics::Physics,
    car: physics::Car,
    /// Номера моделей в рендере: неподвижные части с их местом на корпусе и колёса.
    parts: Vec<(usize, Mat4)>,
    wheels: Vec<usize>,
    guns: Vec<Gun>,
    /// Точка в мире, куда смотрит камера: туда наводятся орудия.
    aim: Vec3,
    /// Гашетка нажата.
    pub firing: bool,
    /// Трассеры: от дула до попадания и сколько им ещё светиться.
    tracers: Vec<(Vec3, Vec3, f32)>,
    pub shots: u32,
    pub hits: u32,
    seed: u32,
    /// Здоровье турелей (по `Level::targets`) и чужих машин.
    target_health: Vec<f32>,
    parked_health: Vec<CarHealth>,
    kills: Vec<Kill>,
    /// Счётчики уничтоженного: турели, машины, объекты.
    pub destroyed: [u32; 3],
    turrets: Vec<Turret>,
    /// Группировка игрока, его здоровье и след последних положений.
    belong: i32,
    health: CarHealth,
    pub dead: bool,
    trail: std::collections::VecDeque<Vec3>,
    pub enemy_shots: u32,
    pub enemy_hits: u32,
    /// Попадания по видам: мир, турели, ломаемые объекты, машины.
    pub hit_kinds: [u32; 4],
    /// Чужие машины из сцены: стоят на тормозе, их можно толкать.
    parked: Vec<physics::Car>,
    parked_models: Vec<(Vec<(usize, Mat4)>, Vec<usize>)>,
    /// Камера следования, как в оригинале: висит на луче взгляда позади точки над машиной,
    /// углы задаёт мышь, дистанцию — колесо.
    camera_height: f32,
    camera_max_dist: f32,
    orbit_yaw: f32,
    orbit_pitch: f32,
    /// Текущая дистанция и та, к которой она идёт.
    rho: f32,
    desired: f32,
}

/// Орудие машины игрока: основание крутится по горизонту, ствол качается по вертикали.
struct Gun {
    base: Option<usize>,
    barrel: Option<usize>,
    mount: Mat4,
    barrel_at: Vec3,
    turning_speed: f32,
    /// Текущие углы: поворот основания и подъём ствола, радианы.
    alpha: f32,
    beta: f32,
    fire_at: Vec3,
    fire_dir: Vec3,
    /// Секунд между выстрелами, дальность, разброс в радианах, обойма, время перезарядки.
    interval: f32,
    range: f32,
    spread: f32,
    charge: u32,
    recharge: f32,
    bullets: bool,
    damage: f32,
    /// Сколько ждать до следующего выстрела и сколько патронов осталось в обойме.
    wait: f32,
    shells: u32,
}

/// Состояние чужой машины под огнём, как в `Vehicle::InflictDamage` оригинала.
struct CarHealth {
    health: f32,
    durability: f32,
    max_durability: f32,
    piercing_coeff: f32,
}

impl CarHealth {
    fn new(spec: &vehicle::VehicleSpec) -> Self {
        CarHealth { health: spec.max_health.max(1.0), durability: spec.durability, max_durability: spec.durability, piercing_coeff: spec.piercing_coeff }
    }

    /// Попадание пули: прочность кабины и кузова срезает часть урона и сама изнашивается,
    /// остаток снимается со здоровья. Возвращает `true`, если машина погибла.
    fn inflict(&mut self, damage: f32, coeff: f32) -> bool {
        let soak = if self.durability > 0.0001 { ((self.max_durability + self.durability) * 0.05 + self.piercing_coeff) * 0.01 } else { 0.0 };
        let dealt = (1.0 - soak) * coeff * damage;
        if dealt < 0.01 || self.health <= 0.0 {
            return false;
        }
        self.durability = (self.durability - (100.0 - self.piercing_coeff) * dealt * 0.0005).max(0.0);
        self.health -= dealt;
        self.health <= 0.0
    }
}

/// Что уничтожено выстрелами с прошлой синхронизации — рендеру надо сменить модели.
enum Kill {
    Turret(usize),
    Car(usize),
    Breakable(usize),
}

/// Дальность луча прицела.
const AIM_REACH: f32 = 600.0;
/// Сколько секунд виден трассер.
const TRACER_LIFE: f32 = 0.06;

impl Gun {
    fn new(g: &vehicle::GunSpec, base: Option<usize>, barrel: Option<usize>) -> Self {
        Gun {
            base,
            barrel,
            mount: g.mount,
            barrel_at: g.barrel_at,
            turning_speed: g.turning_speed,
            alpha: 0.0,
            beta: 0.0,
            fire_at: g.fire_at,
            fire_dir: g.fire_dir,
            interval: 60.0 / g.firing_rate,
            range: g.firing_range,
            spread: g.grouping_angle.to_radians(),
            charge: g.charge_size,
            recharge: g.recharging_time,
            bullets: g.bullets,
            damage: g.damage,
            wait: 0.0,
            shells: g.charge_size,
        }
    }

    /// Довернуть орудие к точке мира со своей скоростью; `owner` — положение носителя.
    fn aim_at(&mut self, owner: Mat4, point: Vec3) {
        let to = (owner * self.mount).inverse().transform_point3(point) - self.barrel_at;
        let alpha = to.x.atan2(to.z);
        let beta = to.y.atan2(to.x.hypot(to.z)).clamp(GUN_LOW, GUN_HIGH);
        let rate = self.turning_speed * physics::STEP;
        // По горизонту — кратчайшей дугой.
        let turn = (alpha - self.alpha + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        self.alpha += turn.clamp(-rate, rate);
        self.beta += (beta - self.beta).clamp(-rate, rate);
    }

    /// Положение основания и ствола в мире.
    fn base_matrix(&self, owner: Mat4) -> Mat4 {
        owner * self.mount * Mat4::from_rotation_y(self.alpha)
    }

    fn barrel(&self, owner: Mat4) -> Mat4 {
        self.base_matrix(owner) * Mat4::from_translation(self.barrel_at) * Mat4::from_rotation_x(-self.beta)
    }

    /// Шаг орудия: темп, обойма, перезарядка. Если на этом шаге вылетает пуля — её начало и
    /// направление (ось дула с разбросом в конусе).
    fn shoot(&mut self, firing: bool, owner: Mat4, seed: &mut u32) -> Option<(Vec3, Vec3)> {
        self.wait = (self.wait - physics::STEP).max(0.0);
        if !(firing && self.bullets && self.wait <= 0.0) {
            return None;
        }
        self.shells -= 1;
        self.wait = if self.shells == 0 { self.recharge } else { self.interval };
        if self.shells == 0 {
            self.shells = self.charge;
        }
        let mut random = || {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (*seed >> 8) as f32 / 16_777_216.0 * 2.0 - 1.0
        };
        let across = self.fire_dir.any_orthonormal_vector();
        let local = self.fire_dir + (across * random() + self.fire_dir.cross(across) * random()) * self.spread.tan();
        let barrel = self.barrel(owner);
        Some((barrel.transform_point3(self.fire_at), barrel.transform_vector3(local).normalize()))
    }
}

/// Турель сцены: цель со здоровьем, которая сама высматривает врага и стреляет.
struct Turret {
    target: usize,
    gun: Gun,
    /// Номера расстановок основания и ствола — их двигает рендер.
    base: usize,
    barrel: usize,
    world: Mat4,
    /// Все расстановки этой турели: свои пули сквозь них проходят.
    own: Vec<usize>,
    belong: i32,
    look_radius: f32,
    /// Секунд до следующего поиска врага.
    timer: f32,
    enemy: bool,
}

/// Сколько шагов хранится след машины игрока: по нему враги целятся с запаздыванием.
const TRAIL_STEPS: usize = 120;

/// Пределы подъёма ствола, пока они не читаются из костей модели (в оригинале — у `LP_GUN`).
const GUN_LOW: f32 = -0.35;
const GUN_HIGH: f32 = 1.05;

/// Дистанция камеры по умолчанию и скорость, с которой она меняется (как в оригинале).
const CAMERA_DISTANCE: f32 = 25.0;
const CAMERA_DISTANCE_SPEED: f32 = 20.0;
/// Ближе этого к преграде и к воде камера не подходит.
const CAMERA_RADIUS: f32 = 0.6;
/// Градусов поворота камеры на единицу движения мыши (0.003 рад в оригинале).
const MOUSE_SENSITIVITY: f32 = 0.172;

impl Drive {
    fn new(game: &Game, level: &Level, renderer: &mut Renderer, place: Option<[f32; 3]>) -> Option<Self> {
        let start = level.player.as_ref()?;
        let (start_pos, start_rot) = match place {
            Some([x, z, yaw]) => (Vec3::new(x, f32::MIN, z), glam::Quat::from_rotation_y(yaw.to_radians())),
            None => (start.pos, start.rot),
        };
        let spec = match vehicle::build(game, &start.prototype) {
            Ok(spec) => spec,
            Err(e) => {
                eprintln!("машина игрока: {e:#}");
                return None;
            }
        };
        let mut physics = physics::Physics::new(&level.terrain);
        let solids = physics.add_statics(game, level);
        // Сцена хранит высоту машины приблизительно; ставим её над землёй, дальше сядет сама.
        let ground = level.terrain.height(start_pos.x, start_pos.z);
        let pos = Vec3::new(start_pos.x, start_pos.y.max(ground + 1.2), start_pos.z);
        let car = physics.add_car(&spec, pos, start_rot);
        let handles: Vec<Option<usize>> = spec.parts.iter().map(|p| renderer.add_dynamic(game, &p.model)).collect();
        let guns: Vec<Gun> = spec.guns.iter().map(|g| Gun::new(g, handles[g.base], handles[g.barrel])).collect();
        let turrets = level
            .targets
            .iter()
            .enumerate()
            .filter_map(|(target, t)| {
                let (g, base, barrel) = t.gun.as_ref()?;
                Some(Turret {
                    target,
                    gun: Gun::new(g, None, None),
                    base: *base,
                    barrel: *barrel,
                    world: Mat4::from_rotation_translation(t.rot, t.pos),
                    own: level.placements.iter().enumerate().filter(|(_, p)| p.owner == Some(target)).map(|(i, _)| i).collect(),
                    belong: t.belong,
                    look_radius: t.look_radius,
                    timer: 0.1,
                    enemy: false,
                })
            })
            .collect();
        // Части орудий двигаются сами, остальные жёстко стоят на корпусе.
        let moving: Vec<usize> = spec.guns.iter().flat_map(|g| [g.base, g.barrel]).collect();
        let parts = spec.parts.iter().zip(&handles).enumerate().filter(|(i, _)| !moving.contains(i)).filter_map(|(_, (p, h))| Some(((*h)?, p.local))).collect();
        let wheels = spec.wheels.iter().filter_map(|w| renderer.add_dynamic(game, &w.model)).collect();
        let (mut parked, mut parked_models) = (Vec::new(), Vec::new());
        let mut parked_health = Vec::new();
        for other in &level.vehicles {
            match vehicle::build(game, &other.prototype) {
                Ok(spec) => {
                    let ground = level.terrain.height(other.pos.x, other.pos.z);
                    let pos = Vec3::new(other.pos.x, other.pos.y.max(ground + 1.2), other.pos.z);
                    parked.push(physics.add_car(&spec, pos, other.rot));
                    parked_health.push(CarHealth::new(&spec));
                    parked_models.push((
                        spec.parts.iter().filter_map(|p| Some((renderer.add_dynamic(game, &p.model)?, p.local))).collect(),
                        spec.wheels.iter().filter_map(|w| renderer.add_dynamic(game, &w.model)).collect(),
                    ));
                }
                Err(e) => eprintln!("машина {}: {e:#}", other.prototype),
            }
        }
        println!("твёрдых тел обстановки: {solids}, чужих машин: {}", parked.len());
        println!(
            "машина {}: частей {}, колёс {}, масса {:.0}, предел {:.0} км/ч",
            spec.prototype,
            spec.parts.len(),
            spec.wheels.len(),
            spec.mass,
            spec.max_speed
        );
        // Сначала камера смотрит вдоль машины, чуть сверху.
        let forward = start_rot * Vec3::Z;
        let distance = CAMERA_DISTANCE.min(spec.camera_max_dist);
        Some(Self {
            physics,
            car,
            parts,
            wheels,
            guns,
            aim: start_pos + forward * 300.0,
            firing: false,
            tracers: Vec::new(),
            shots: 0,
            hits: 0,
            seed: 0x2545_f491,
            target_health: level.targets.iter().map(|t| t.max_health).collect(),
            parked_health,
            kills: Vec::new(),
            destroyed: [0; 3],
            turrets,
            belong: start.belong,
            health: CarHealth::new(&spec),
            dead: false,
            trail: std::collections::VecDeque::new(),
            enemy_shots: 0,
            enemy_hits: 0,
            hit_kinds: [0; 4],
            parked,
            parked_models,
            camera_height: spec.camera_height,
            camera_max_dist: spec.camera_max_dist,
            orbit_yaw: forward.x.atan2(forward.z).to_degrees(),
            orbit_pitch: -12.0,
            rho: distance,
            desired: distance,
        })
    }

    fn step(&mut self, input: physics::Input, game: &Game, level: &Level) {
        // Уничтоженная машина игрока не едет и не стреляет.
        let input = if self.dead { physics::Input { handbrake: true, ..Default::default() } } else { input };
        self.physics.step(&mut self.car, input, &mut self.parked);
        self.tracers.retain_mut(|t| {
            t.2 -= physics::STEP;
            t.2 > 0.0
        });
        let chassis = self.physics.car_transform(&self.car);
        let player_at = chassis.w_axis.truncate();
        self.trail.push_back(player_at);
        if self.trail.len() > TRAIL_STEPS {
            self.trail.pop_front();
        }

        // Орудия игрока: доворот к прицелу и огонь по гашетке.
        for i in 0..self.guns.len() {
            let gun = &mut self.guns[i];
            gun.aim_at(chassis, self.aim);
            let Some((from, dir)) = gun.shoot(self.firing && !self.dead, chassis, &mut self.seed) else { continue };
            let (range, damage) = (gun.range, gun.damage);
            let hit = self.physics.bullet_ray(Some(&self.car), &[], from, dir, range);
            self.shots += 1;
            self.hits += hit.is_some() as u32;
            self.tracers.push((from, from + dir * hit.map_or(range, |h| h.0), TRACER_LIFE));
            if let Some((_, kind)) = hit {
                self.hit_kinds[match kind {
                    physics::Hit::World => 0,
                    physics::Hit::Placement(_) => 1,
                    physics::Hit::Breakable(_) => 2,
                    physics::Hit::Car(_) => 3,
                }] += 1;
            }
            match hit.map(|h| h.1) {
                // Турель: весь урон идёт в здоровье (`StaticAutoGun::InflictDamage`); по своим и
                // союзникам урон не проходит.
                Some(physics::Hit::Placement(index)) => {
                    if let Some(target) = level.placements[index].owner {
                        let health = &mut self.target_health[target];
                        if *health > 0.0 && game.tolerance(self.belong, level.targets[target].belong) < game::ALLY {
                            *health -= damage;
                            if *health <= 0.0 {
                                self.kills.push(Kill::Turret(target));
                            }
                        }
                    }
                }
                // Разрушаемый объект снаряд уничтожает; остальным пуля не вредит.
                Some(physics::Hit::Breakable(index)) => {
                    if level.placements[index].breakable.is_some_and(|b| b.destroyable) {
                        self.physics.remove_breakable(index);
                        self.kills.push(Kill::Breakable(index));
                    }
                }
                Some(physics::Hit::Car(collider)) => {
                    if let Some(k) = self.parked.iter().position(|c| c.collider() == collider && !c.dead) {
                        if game.tolerance(self.belong, level.vehicles[k].belong) < game::ALLY && self.parked_health[k].inflict(damage, 1.0) {
                            self.physics.remove_car(&mut self.parked[k]);
                            self.kills.push(Kill::Car(k));
                        }
                    }
                }
                _ => {}
            }
        }

        // Турели (`StaticAutoGun::Update`): раз в 1–1,5 с высматривают врага в радиусе обзора,
        // между проверками целятся туда, где он был `EnemyShootingDelay` секунд назад, и
        // стреляют, пока до этой точки есть прямой выстрел.
        let delayed = (game.difficulty.enemy_shooting_delay / physics::STEP) as usize;
        let seen_at = self.trail[self.trail.len().saturating_sub(1 + delayed)];
        for i in 0..self.turrets.len() {
            let turret = &mut self.turrets[i];
            if self.target_health[turret.target] <= 0.0 {
                continue;
            }
            turret.timer -= physics::STEP;
            if turret.timer <= 0.0 {
                self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                turret.timer = 1.0 + (self.seed >> 8) as f32 / 16_777_216.0 * 0.5;
                let near = player_at.distance(turret.world.w_axis.truncate()) <= turret.look_radius;
                turret.enemy = near && !self.dead && game.tolerance(self.belong, turret.belong) <= game::ENEMY;
            }
            let mut fire = false;
            if turret.enemy {
                let muzzle = turret.gun.barrel(turret.world).transform_point3(turret.gun.fire_at);
                let to = seen_at - muzzle;
                let distance = to.length();
                // Точка достижима: в пределах дальности, и на пути ничего, кроме самой цели.
                let clear = match self.physics.bullet_ray(None, &turret.own, muzzle, to / distance.max(0.001), distance) {
                    None => true,
                    Some((_, physics::Hit::Car(c))) => c == self.car.collider(),
                    Some(_) => false,
                };
                if distance <= turret.gun.range && clear {
                    turret.gun.aim_at(turret.world, seen_at);
                    fire = true;
                }
            }
            let Some((from, dir)) = turret.gun.shoot(fire, turret.world, &mut self.seed) else { continue };
            let (range, damage) = (turret.gun.range, turret.gun.damage);
            let hit = self.physics.bullet_ray(None, &self.turrets[i].own, from, dir, range);
            self.tracers.push((from, from + dir * hit.map_or(range, |h| h.0), TRACER_LIFE));
            self.enemy_shots += 1;
            if matches!(hit, Some((_, physics::Hit::Car(c))) if c == self.car.collider()) && !self.dead {
                self.enemy_hits += 1;
                // По игроку оружие врагов бьёт с коэффициентом сложности.
                if self.health.inflict(damage, game.difficulty.enemy_weapon_coeff) {
                    self.dead = true;
                    println!("машина игрока уничтожена");
                }
            }
        }
    }

    /// Передать рендеру текущие положения корпуса и колёс.
    fn sync(&mut self, game: &Game, level: &Level, renderer: &mut Renderer) {
        // Уничтоженное меняет вид: у турели пропадает орудие, а дот сменяется обломками
        // (`DestroyedModel`); разрушаемый объект — своими обломками; машина пока просто исчезает.
        let hidden = Mat4::from_scale(Vec3::ZERO);
        for kill in self.kills.drain(..) {
            let wreck = match kill {
                Kill::Turret(target) => {
                    self.destroyed[0] += 1;
                    for (index, _) in level.placements.iter().enumerate().filter(|(_, p)| p.owner == Some(target)) {
                        renderer.set_placement(index, hidden);
                    }
                    let t = &level.targets[target];
                    t.wreck.as_ref().map(|m| (m, Mat4::from_rotation_translation(t.rot, t.pos)))
                }
                Kill::Breakable(index) => {
                    self.destroyed[2] += 1;
                    renderer.set_placement(index, hidden);
                    let p = &level.placements[index];
                    p.wreck.as_ref().map(|m| (m, Mat4::from_rotation_translation(p.rot, p.pos)))
                }
                Kill::Car(k) => {
                    self.destroyed[1] += 1;
                    let (parts, wheels) = &self.parked_models[k];
                    for handle in parts.iter().map(|p| p.0).chain(wheels.iter().copied()) {
                        renderer.set_dynamic(handle, hidden);
                    }
                    None
                }
            };
            if let Some((model, at)) = wreck {
                if let Some(handle) = renderer.add_dynamic(game, model) {
                    renderer.set_dynamic(handle, at);
                }
            }
        }
        let chassis = self.physics.car_transform(&self.car);
        for (handle, local) in &self.parts {
            renderer.set_dynamic(*handle, chassis * *local);
        }
        for (handle, transform) in self.wheels.iter().zip(self.physics.wheel_transforms(&self.car)) {
            renderer.set_dynamic(*handle, transform);
        }
        renderer.set_tracers(self.tracers.iter().map(|t| (t.0, t.1)));
        for gun in &self.guns {
            if let Some(handle) = gun.base {
                renderer.set_dynamic(handle, gun.base_matrix(chassis));
            }
            if let Some(handle) = gun.barrel {
                renderer.set_dynamic(handle, gun.barrel(chassis));
            }
        }
        for turret in self.turrets.iter().filter(|t| self.target_health[t.target] > 0.0) {
            renderer.set_placement(turret.base, turret.gun.base_matrix(turret.world));
            renderer.set_placement(turret.barrel, turret.gun.barrel(turret.world));
        }
        for (car, (parts, wheels)) in self.parked.iter().zip(&self.parked_models).filter(|(c, _)| !c.dead) {
            let chassis = self.physics.car_transform(car);
            for (handle, local) in parts {
                renderer.set_dynamic(*handle, chassis * *local);
            }
            for (handle, transform) in wheels.iter().zip(self.physics.wheel_transforms(car)) {
                renderer.set_dynamic(*handle, transform);
            }
        }
        for (placement, transform) in self.physics.moving_breakables() {
            renderer.set_placement(placement, transform);
        }
    }

    fn turn_camera(&mut self, dx: f32, dy: f32) {
        self.orbit_yaw = (self.orbit_yaw + dx * MOUSE_SENSITIVITY).rem_euclid(360.0);
        self.orbit_pitch = (self.orbit_pitch - dy * MOUSE_SENSITIVITY).clamp(-80.0, 35.0);
    }

    fn zoom_camera(&mut self, steps: f32) {
        self.desired = (self.desired - steps * 2.0).clamp(3.0, self.camera_max_dist);
    }

    /// Куда встать камере следования и куда смотреть. Камера стоит на луче взгляда позади
    /// точки над машиной; если между ними преграда — подтягивается к машине, в воду не уходит.
    fn chase(&mut self, dt: f32, level: &Level) -> (Vec3, Vec3) {
        let car = self.physics.car_transform(&self.car).w_axis.truncate();
        let target = car + Vec3::Y * self.camera_height;
        let step = CAMERA_DISTANCE_SPEED * dt;
        self.rho += (self.desired - self.rho).clamp(-step, step);
        let back = -render::look_dir(self.orbit_yaw, self.orbit_pitch);
        let clear = match self.physics.ray_distance(&self.car, target, back, self.rho + CAMERA_RADIUS) {
            Some(hit) => (hit - CAMERA_RADIUS).max(0.5),
            None => self.rho,
        };
        let mut pos = target + back * clear;
        let water = level.water.level_at(pos.x, pos.z);
        if water > 0.0 {
            pos.y = pos.y.max(water + CAMERA_RADIUS + 0.1);
        }
        // Прицел — то, во что упирается луч взгляда камеры; в небе — точка вдалеке.
        let reach = self.physics.ray_distance(&self.car, target, -back, AIM_REACH).unwrap_or(AIM_REACH);
        self.aim = target - back * reach;
        (pos, target)
    }
}

fn print_info(level: &Level, renderer: Option<&Renderer>) {
    let t = &level.terrain;
    let (min, max) = t.heights.iter().fold((f32::MAX, f32::MIN), |(a, b), &h| (a.min(h), b.max(h)));
    println!("карта {}: {}x{} вершин, мир {} м, высоты {min:.1}..{max:.1}", level.name, t.n, t.n, t.world_size());
    println!("тайлов в палитре: {}, тайлов воды: {}", level.tiles.palette.len(), level.water.levels.iter().filter(|&&l| l != 0).count());
    println!("лайтмап: {}", level.lightmap.as_ref().map(|p| p.display().to_string()).unwrap_or("нет".into()));
    println!("расставлено моделей: {}", level.placements.len());
    if let Some(r) = renderer {
        let s = &r.stats;
        println!("загружено: {} моделей ({} экземпляров), {} текстур", s.models, s.instances, s.textures);
        println!("дороги: {} треугольников, трава: {} кустиков", s.road_triangles, s.grass);
        for (title, list) in [("не найдены текстуры", &s.missing_textures), ("не загружены модели", &s.failed_models)] {
            if !list.is_empty() {
                println!("{title}: {}", list.len());
                for item in list.iter().take(12) {
                    println!("  {item}");
                }
            }
        }
    }
}

fn main() -> Result<()> {
    let args = parse_args()?;
    let started = Instant::now();
    let game = Game::open(Game::locate(args.game.as_deref())?)?;
    let level = Level::load(&game, &args.map).with_context(|| format!("карта {}", args.map))?;
    println!("уровень прочитан за {:.2} с", started.elapsed().as_secs_f32());

    if args.info && args.shot.is_none() {
        print_info(&level, None);
        return Ok(());
    }
    if let Some(path) = &args.shot {
        return shot(&args, &game, &level, path);
    }

    let event_loop = EventLoop::new()?;
    let mut app = App { args, game, level, state: None, keys: HashSet::new(), looking: false, captured: false, fire: false, speed: 80.0, last: Instant::now() };
    event_loop.run_app(&mut app)?;
    Ok(())
}

/// Один кадр в файл, без окна: проверка картинки, не отбирая у человека экран.
fn shot(args: &Args, game: &Game, level: &Level, path: &std::path::Path) -> Result<()> {
    let (width, height) = args.size;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let (_, device, queue) = pollster::block_on(render::create_device(&instance, None))?;
    let started = Instant::now();
    let mut renderer = Renderer::new(device, queue, format, width, height, game, level, args.fog)?;
    println!("ресурсы загружены за {:.2} с", started.elapsed().as_secs_f32());
    print_info(level, Some(&renderer));

    let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shot"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut camera = start_camera(args, level);
    if let Some(seconds) = args.drive {
        match Drive::new(game, level, &mut renderer, args.car) {
            Some(mut drive) => {
                let mut input = physics::Input { throttle: args.throttle, steer: args.steer, handbrake: false };
                let steps = (seconds / physics::STEP) as usize;
                for i in 0..=steps {
                    if i % 60 == 0 {
                        let p = drive.physics.car_transform(&drive.car).w_axis;
                        // Высота опоры под машиной: рельеф, дорога или настил моста.
                        let support = drive.physics.ray_distance(&drive.car, p.truncate() + Vec3::Y * 3.0, -Vec3::Y, 50.0).map(|d| p.y + 3.0 - d);
                        println!(
                            "t={:>4.1} с  x={:.1} y={:.2} z={:.1} (опора {:.2})  скорость {:.1} км/ч  колёс на земле {}",
                            i as f32 * physics::STEP,
                            p.x,
                            p.y,
                            p.z,
                            support.unwrap_or(f32::NAN),
                            drive.physics.car_speed(&drive.car) * 3.6,
                            drive.physics.wheels_on_ground(&drive.car)
                        );
                    }
                    if args.brake.is_some_and(|t| i as f32 * physics::STEP >= t) {
                        input.throttle = -args.throttle;
                    }
                    if let Some((yaw, pitch)) = args.look {
                        drive.orbit_yaw = yaw;
                        drive.orbit_pitch = pitch;
                    }
                    drive.chase(physics::STEP, level);
                    drive.firing = args.fire && i >= 60;
                    // Первую секунду машина просто садится на подвеску.
                    drive.step(if i < 60 { physics::Input::default() } else { input }, game, level);
                    // Сбитые объекты доезжают до покоя между снимками, поэтому двигаем их каждый шаг.
                    drive.sync(game, level, &mut renderer);
                }
                println!("сбито объектов: {}", drive.physics.broken_count());
                println!(
                    "здоровье игрока {:.0}, прочность {:.1}; по нему стреляли {} раз, попали {}",
                    drive.health.health, drive.health.durability, drive.enemy_shots, drive.enemy_hits
                );
                if args.fire {
                    println!("выстрелов: {}, попаданий: {}", drive.shots, drive.hits);
                    println!("уничтожено: турелей {}, машин {}, объектов {}", drive.destroyed[0], drive.destroyed[1], drive.destroyed[2]);
                    let k = drive.hit_kinds;
                    println!("попадания: мир {}, обстановка {}, ломаемые {}, машины {}", k[0], k[1], k[2], k[3]);
                    for (i, h) in drive.parked_health.iter().enumerate() {
                        let at = if drive.parked[i].dead { Vec3::ZERO } else { drive.physics.car_transform(&drive.parked[i]).w_axis.truncate() };
                        println!("  чужая машина {i}: здоровье {:.0}, прочность {:.1} из {:.1}, место {:.1} {:.1} {:.1}", h.health, h.durability, h.max_durability, at.x, at.y, at.z);
                    }
                }
                drive.sync(game, level, &mut renderer);
                if args.cam.is_none() {
                    let (pos, target) = drive.chase(0.0, level);
                    camera.pos = pos;
                    camera.look_at(target);
                }
            }
            None => {
                println!("на карте нет машины игрока");
                show_standing(game, level, &mut renderer, false);
            }
        }
    } else {
        show_standing(game, level, &mut renderer, true);
    }
    renderer.render(&target.create_view(&Default::default()), &camera);

    // Строки в буфере выровнены на 256 байт.
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = renderer.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("shot"),
        size: (row * height) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = renderer.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: &target, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(height) },
        },
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
    );
    renderer.queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.expect("чтение кадра"));
    renderer.device.poll(wgpu::Maintain::Wait);
    let data = slice.get_mapped_range();
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for line in data.chunks_exact(row as usize) {
        pixels.extend_from_slice(&line[..(width * 4) as usize]);
    }
    image::save_buffer(path, &pixels, width, height, image::ColorType::Rgba8)?;
    println!("снимок: {}", path.display());
    Ok(())
}

struct State {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    camera: Camera,
    drive: Option<Drive>,
    /// Свободная камера вместо вождения.
    free: bool,
    /// Непрожитое физикой время кадра.
    pending: f32,
}

struct App {
    args: Args,
    game: Game,
    level: Level,
    state: Option<State>,
    keys: HashSet<KeyCode>,
    looking: bool,
    fire: bool,
    /// Мышь захвачена окном: её движение вращает камеру без зажатой кнопки.
    captured: bool,
    speed: f32,
    last: Instant,
}

impl App {
    fn init(&mut self, event_loop: &ActiveEventLoop) -> Result<State> {
        let (width, height) = self.args.size;
        let window = Arc::new(event_loop.create_window(
            Window::default_attributes()
                .with_title(format!("exm — {}", self.level.name))
                .with_inner_size(winit::dpi::PhysicalSize::new(width, height)),
        )?);
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let surface = instance.create_surface(window.clone())?;
        let (adapter, device, queue) = pollster::block_on(render::create_device(&instance, Some(&surface)))?;
        let caps = surface.get_capabilities(&adapter);
        // Цвет считается в гамма-пространстве, поэтому нужна поверхность без sRGB-преобразования.
        let format = caps.formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(caps.formats[0]);
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);
        let mut renderer = Renderer::new(device, queue, format, config.width, config.height, &self.game, &self.level, self.args.fog)?;
        print_info(&self.level, Some(&renderer));
        let drive = Drive::new(&self.game, &self.level, &mut renderer, self.args.car);
        let mut camera = start_camera(&self.args, &self.level);
        let mut drive = drive;
        if let Some(drive) = &mut drive {
            let (pos, target) = drive.chase(0.0, &self.level);
            camera.pos = pos;
            camera.look_at(target);
        }
        if drive.is_none() {
            show_standing(&self.game, &self.level, &mut renderer, false);
        }
        let free = drive.is_none() || self.args.cam.is_some();
        Ok(State { window, surface, config, renderer, camera, drive, free, pending: 0.0 })
    }

    /// Забрать мышь под камеру или вернуть её системе.
    fn capture(&mut self, on: bool) {
        let Some(state) = &self.state else { return };
        if on == self.captured {
            return;
        }
        if on {
            use winit::window::CursorGrabMode;
            let grabbed = state.window.set_cursor_grab(CursorGrabMode::Confined).or_else(|_| state.window.set_cursor_grab(CursorGrabMode::Locked));
            if grabbed.is_err() {
                return;
            }
        } else {
            let _ = state.window.set_cursor_grab(winit::window::CursorGrabMode::None);
        }
        state.window.set_cursor_visible(!on);
        self.captured = on;
    }

    fn update(&mut self, dt: f32) {
        let Some(state) = &mut self.state else { return };
        let held = |key: KeyCode| self.keys.contains(&key) as u8 as f32;
        if let Some(drive) = &mut state.drive {
            // Физика идёт своим ровным шагом, сколько бы ни длился кадр.
            let input = if state.free {
                physics::Input::default()
            } else {
                physics::Input {
                    throttle: held(KeyCode::KeyW) - held(KeyCode::KeyS),
                    steer: held(KeyCode::KeyD) - held(KeyCode::KeyA),
                    handbrake: self.keys.contains(&KeyCode::Space),
                }
            };
            state.pending += dt;
            drive.firing = self.fire && !state.free;
            while state.pending >= physics::STEP {
                drive.step(input, &self.game, &self.level);
                state.pending -= physics::STEP;
            }
            drive.sync(&self.game, &self.level, &mut state.renderer);
            if !state.free {
                let (pos, target) = drive.chase(dt, &self.level);
                state.camera.pos = pos;
                state.camera.look_at(target);
                return;
            }
        }
        let cam = &mut state.camera;
        let (forward, right) = (cam.forward(), cam.right());
        let mut dir = Vec3::ZERO;
        for (key, v) in [
            (KeyCode::KeyW, forward),
            (KeyCode::KeyS, -forward),
            (KeyCode::KeyD, right),
            (KeyCode::KeyA, -right),
            (KeyCode::KeyE, Vec3::Y),
            (KeyCode::KeyQ, -Vec3::Y),
        ] {
            if self.keys.contains(&key) {
                dir += v;
            }
        }
        let boost = if self.keys.contains(&KeyCode::ShiftLeft) { 5.0 } else { 1.0 };
        cam.pos += dir.normalize_or_zero() * self.speed * boost * dt;
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_none() {
            match self.init(event_loop) {
                Ok(state) => {
                    self.last = Instant::now();
                    self.state = Some(state);
                }
                Err(e) => {
                    eprintln!("запуск окна: {e:#}");
                    event_loop.exit();
                }
            }
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: winit::event::DeviceId, event: DeviceEvent) {
        let DeviceEvent::MouseMotion { delta } = event else { return };
        let Some(state) = &mut self.state else { return };
        if !(self.looking || self.captured) {
            return;
        }
        let (dx, dy) = (delta.0 as f32, delta.1 as f32);
        match &mut state.drive {
            Some(drive) if !state.free => drive.turn_camera(dx, dy),
            _ => state.camera.turn(dx * MOUSE_SENSITIVITY, -dy * MOUSE_SENSITIVITY),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    if code == KeyCode::Escape {
                        event_loop.exit();
                    } else if code == KeyCode::Tab && event.state == ElementState::Pressed {
                        self.capture(false);
                    } else if code == KeyCode::KeyF && event.state == ElementState::Pressed && !event.repeat {
                        if let Some(state) = &mut self.state {
                            state.free = !state.free || state.drive.is_none();
                        }
                    } else if event.state == ElementState::Pressed {
                        self.keys.insert(code);
                    } else {
                        self.keys.remove(&code);
                    }
                }
            }
            WindowEvent::Focused(false) => {
                self.keys.clear();
                self.looking = false;
                self.capture(false);
            }
            // Щелчок в окне забирает мышь под управление камерой, как в игре; Tab отпускает.
            // Пока мышь захвачена, левая кнопка — гашетка.
            WindowEvent::MouseInput { button: MouseButton::Left, state, .. } => {
                let pressed = state == ElementState::Pressed;
                self.fire = pressed && self.captured;
                if pressed {
                    self.capture(true);
                }
            }
            WindowEvent::MouseInput { button: MouseButton::Right, state, .. } => {
                self.looking = state == ElementState::Pressed;
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let steps = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 60.0,
                };
                match self.state.as_mut().and_then(|s| if s.free { None } else { s.drive.as_mut() }) {
                    Some(drive) => drive.zoom_camera(steps),
                    None => self.speed = (self.speed * 1.25f32.powf(steps)).clamp(5.0, 2000.0),
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(state) = &mut self.state {
                    if size.width > 0 && size.height > 0 {
                        state.config.width = size.width;
                        state.config.height = size.height;
                        state.surface.configure(&state.renderer.device, &state.config);
                        state.renderer.resize(size.width, size.height);
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let dt = (now - self.last).as_secs_f32().min(0.1);
                self.last = now;
                self.update(dt);
                let Some(state) = &mut self.state else { return };
                match state.surface.get_current_texture() {
                    Ok(frame) => {
                        let view = frame.texture.create_view(&Default::default());
                        state.renderer.render(&view, &state.camera);
                        frame.present();
                    }
                    // Поверхность устарела (свёрнутое окно, смена режима) — пересоздать.
                    Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                        state.surface.configure(&state.renderer.device, &state.config);
                    }
                    Err(e) => eprintln!("кадр: {e}"),
                }
                state.window.request_redraw();
            }
            _ => {}
        }
    }
}
