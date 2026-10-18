//! Окна с моделями (`ModelWnd` и его классы): модель рисуется в текстуру окна (`render::ModelView`), окно
//! выводит текстуру спрайтом.
//!
//! - `ItemModelWnd` — одна модель, поставленная перед камерой по своим габаритам (`CalcAutosizeTranslation`),
//!   наклонена на -30° и вращается вокруг вертикали 10°/с; мышью — по вертикали.
//! - `ComplexModelWnd` — машина или орудие, собранные из частей (`SetupForVehicle`, `SetupForGun`,
//!   `SetupForCompoundGun`), отнесены от камеры по размеру сборки (`UpdateCamera`).
//! - `ContextModelWnd` — выбирает одно из двух по классу прототипа (`ShowImageByPrototypeId`) или
//!   показывает картинку (`Show2dImage`).
//!
//! Матрица окна (`ModelWnd::OnPaint`, `SgNodeArrayWnd::OnPaint`) — `yaw(180) * scale * поворот * сдвиг` в
//! записи D3D (строка-вектор), то есть `сдвиг * поворот * scale * yaw(180)` для столбцов glam.

use super::{Ui, WS_DISABLE};
use crate::formats::gam;
use crate::game::Game;
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

/// Что рисует окно в этот кадр: ключ текстуры для спрайта и модели с матрицами.
#[derive(Clone, Debug)]
pub struct WndModel {
    pub key: PathBuf,
    pub items: Vec<(String, usize, Mat4)>,
    /// Текстура во всё окно (дочернее окно `ContextModelWnd` размером с хозяина) или в его клиент.
    pub full: bool,
    /// Цвет, с которым выводится текстура (`m_curClr`).
    pub color: u32,
}

/// Ключи текстур окон: у каждого окна с моделью свой.
static NEXT_KEY: AtomicUsize = AtomicUsize::new(0);

fn new_key() -> PathBuf {
    PathBuf::from(format!("$model:{}", NEXT_KEY.fetch_add(1, Ordering::Relaxed)))
}

/// Габариты моделей из `.gam`: по всей модели (`m_box`) и по видимой геометрии.
type Bounds = (Vec3, Vec3);
static BOUNDS: Mutex<Option<HashMap<String, Option<(Bounds, Bounds)>>>> = Mutex::new(None);

fn bounds(game: &Game, model: &str) -> Option<(Bounds, Bounds)> {
    let key = model.to_ascii_lowercase();
    if let Some(b) = BOUNDS.lock().ok()?.get_or_insert_with(HashMap::new).get(&key) {
        return *b;
    }
    let b = game.model_file(model).and_then(|f| gam::Model::load(&f).ok()).map(|m| {
        let all = (Vec3::from(m.bbox_min), Vec3::from(m.bbox_max));
        let seen = m.visible_bounds().map_or(all, |(lo, hi)| (Vec3::from(lo), Vec3::from(hi)));
        (all, seen)
    });
    BOUNDS.lock().ok()?.get_or_insert_with(HashMap::new).insert(key, b);
    b
}

/// Как ставится модель перед камерой.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Framing {
    /// `ItemModelWnd::CalcAutosizeTranslation` по габаритам модели.
    Item,
    /// `ComplexModelWnd::UpdateCamera`: машина и орудие отодвигаются по-разному.
    Vehicle,
    Gun,
}

/// Окно с моделью: что в нём и как оно вращается.
pub struct ModelWnd {
    pub wnd: usize,
    key: PathBuf,
    /// Модели в осях сборки (у одной модели — единичная матрица).
    nodes: Vec<(String, usize, Mat4)>,
    framing: Framing,
    /// Габариты: модели (`m_box`) или сборки (`m_aabb`).
    aabb: Bounds,
    /// Углы вокруг X и Y (`m_rotationAngle`), наклон по умолчанию.
    angle: (f32, f32),
    default_x: f32,
    pub rotate: bool,
    pub hand_x: bool,
    pub hand_y: bool,
    velocity: f32,
    hand_velocity: f32,
    /// Ставить по габаритам (`m_bAutosized`) или в `default_translation`.
    pub autosized: bool,
    pub default_translation: Vec3,
    pub scale: Vec3,
    /// Вращение мышью (`m_bInRotationByHandMode`): где была мышь.
    drag: Option<(f32, f32)>,
    last: Option<Instant>,
    full: bool,
    color: u32,
}

/// Наклон по умолчанию (-30°), скорость вращения (10°/с) и вращения мышью у `ItemModelWnd` и `ComplexModelWnd`.
const DEFAULT_X: f32 = -0.523_598_8;
const VELOCITY: f32 = 0.174_532_94;
const ITEM_HAND_VELOCITY: f32 = 0.174_532_94;
const COMPLEX_HAND_VELOCITY: f32 = 0.017_453_292;

impl ModelWnd {
    fn new(wnd: usize, framing: Framing, hand_velocity: f32, full: bool, color: u32) -> ModelWnd {
        ModelWnd {
            wnd,
            key: new_key(),
            nodes: Vec::new(),
            framing,
            aabb: (Vec3::ZERO, Vec3::ZERO),
            angle: (DEFAULT_X, 0.0),
            default_x: DEFAULT_X,
            rotate: true,
            hand_x: false,
            hand_y: true,
            velocity: VELOCITY,
            hand_velocity,
            autosized: true,
            default_translation: Vec3::ZERO,
            scale: Vec3::ONE,
            drag: None,
            last: None,
            full,
            color,
        }
    }

    /// `ItemModelWnd` из окна-образца класса `ModelWnd` (портреты): выводится в клиент окна его цветом.
    pub fn item(ui: &Ui, wnd: usize) -> ModelWnd {
        let w = &ui.wnds[wnd];
        let mut m = ModelWnd::new(wnd, Framing::Item, ITEM_HAND_VELOCITY, false, ui.resolve(w.color));
        // `ModelWnd::ReadFromXmlNode`: `Translation`, `Scale` образца.
        let v = |k: &str| -> Option<Vec3> {
            let n: Vec<f32> = w.attr(k)?.split_whitespace().filter_map(|s| s.parse().ok()).collect();
            (n.len() >= 3).then(|| Vec3::new(n[0], n[1], n[2]))
        };
        if let Some(t) = v("Translation") {
            m.default_translation = t;
        }
        if let Some(s) = v("Scale") {
            m.scale = s;
        }
        m
    }

    /// `ComplexModelWnd` из образца `SgNodeArrayWnd` (машина в окнах характеристик): в клиент окна его цветом.
    pub fn complex(ui: &Ui, wnd: usize) -> ModelWnd {
        ModelWnd::new(wnd, Framing::Vehicle, COMPLEX_HAND_VELOCITY, false, ui.resolve(ui.wnds[wnd].color))
    }

    /// `ContextModelWnd` (через `ItemModelWnd`/`ComplexModelWnd`, созданные кодом во всё окно): белым цветом
    /// окна по умолчанию.
    pub fn context(wnd: usize) -> ModelWnd {
        ModelWnd::new(wnd, Framing::Item, ITEM_HAND_VELOCITY, true, 0xFFFF_FFFF)
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Ничего не показывать (`ClearCurrentModelWnd`, `GameDataClear`).
    pub fn clear(&mut self, ui: &mut Ui) {
        self.nodes.clear();
        self.angle = (self.default_x, 0.0);
        self.drag = None;
        ui.wnds[self.wnd].model = None;
    }

    /// `ItemModelWnd::SetModelByName`: одна модель со скином.
    pub fn set_model(&mut self, game: &Game, model: &str, skin: usize) -> bool {
        let Some((all, _)) = bounds(game, model) else {
            self.nodes.clear();
            return false;
        };
        self.framing = Framing::Item;
        self.hand_velocity = ITEM_HAND_VELOCITY;
        self.aabb = all;
        self.nodes = vec![(model.to_string(), skin, Mat4::IDENTITY)];
        true
    }

    /// `ComplexModelWnd::SetupForVehicle`: части и колёса машины относительно середины их габаритов; орудия —
    /// без своего поворота (`AddOneNode(..., false, ...)`), колёса — в повороте крепления.
    pub fn set_vehicle(&mut self, game: &Game, prototype: &str, refit: &[(String, String)]) -> bool {
        let Ok(spec) = crate::vehicle::build_with(game, prototype, refit) else {
            self.nodes.clear();
            return false;
        };
        let guns: Vec<usize> = spec.guns.iter().flat_map(|g| [g.base, g.barrel]).collect();
        let mut nodes: Vec<(String, Mat4)> = Vec::new();
        let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
        let mut embrace = |m: &str, at: Mat4| {
            if let Some((_, (a, b))) = bounds(game, m) {
                for i in 0..8 {
                    let c = Vec3::new(if i & 1 == 0 { a.x } else { b.x }, if i & 2 == 0 { a.y } else { b.y }, if i & 4 == 0 { a.z } else { b.z });
                    let p = at.transform_point3(c);
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
        };
        for (i, p) in spec.parts.iter().enumerate() {
            let gun = guns.contains(&i);
            let at = if gun { Mat4::from_translation(p.local.w_axis.truncate()) } else { p.local };
            // Габариты — по частям (`m_pGeoms[0]`) и орудиям со стволами; подвеска и прочие детали без своего тела
            // в них не входят.
            if p.role != crate::vehicle::Role::Detail || gun {
                embrace(&p.model, at);
            }
            nodes.push((p.model.clone(), at));
        }
        for w in &spec.wheels {
            embrace(&w.model, w.mount);
            nodes.push((w.model.clone(), w.mount));
        }
        if nodes.is_empty() || lo.x > hi.x {
            self.nodes.clear();
            return false;
        }
        let center = (lo + hi) * 0.5;
        let inv = Mat4::from_translation(-center);
        self.framing = Framing::Vehicle;
        self.hand_velocity = COMPLEX_HAND_VELOCITY;
        self.aabb = (lo - center, hi - center);
        self.nodes = nodes.into_iter().map(|(m, at)| (m, 0, inv * at)).collect();
        true
    }

    /// Машина реестра (`ComplexModelWnd::SetObjId` → `SetupModel`): прототип и части в гнёздах, пустое гнездо —
    /// без части, как пересборка машины игрока. Возвращает, что показано (сменилось — поставить заново).
    pub fn show_vehicle(&mut self, game: &Game, world: &crate::world::World, vehicle: i32, shown: &mut String) {
        let Some(proto) = world.get(vehicle).map(|e| e.prototype.clone()) else {
            if !shown.is_empty() {
                shown.clear();
                self.nodes.clear();
            }
            return;
        };
        let parts = world.parts_of(vehicle);
        let refit: Vec<(String, String)> = crate::generator::slots(game, &proto)
            .iter()
            .filter(|s| s.parent.is_some())
            .map(|s| (s.id.clone(), parts.get(&s.id).and_then(|&o| world.get(o)).map_or(String::new(), |e| e.prototype.clone())))
            .collect();
        let key = format!("{vehicle}:{proto}:{refit:?}");
        if *shown != key {
            *shown = key;
            self.set_vehicle(game, &proto, &refit);
        }
    }

    /// `ComplexModelWnd::SetupForGun` (тело и ствол в точке `LP_GUN` относительно середины их габаритов) и
    /// `SetupForCompoundGun` (все орудия установки — в начале координат, без сдвига к середине).
    pub fn set_gun(&mut self, game: &Game, prototype: &str) -> bool {
        let compound = game.prototype_attr(prototype, "Class") == Some("CompoundGun");
        let guns: Vec<String> = if compound {
            game.prototype_chain(prototype)
                .iter()
                .flat_map(|p| p.children_named("Part").chain(p.children_named("Parts").flat_map(|ps| ps.children_named("Part"))))
                .filter_map(|p| p.attr("Prototype").map(str::to_string))
                .collect()
        } else {
            vec![prototype.to_string()]
        };
        let mut nodes: Vec<(String, Mat4)> = Vec::new();
        let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
        for g in &guns {
            let Some(model) = game.prototype_model(g) else { continue };
            let Some(((_, _), (a, b))) = bounds(game, model) else { continue };
            lo = lo.min(a);
            hi = hi.max(b);
            nodes.push((model.to_string(), Mat4::IDENTITY));
            let barrel = format!("{model}Gun");
            let lp = game.model_file(model).and_then(|f| gam::Model::load(&f).ok()).and_then(|m| m.load_point("LP_GUN")).map_or(Vec3::ZERO, |m| m.w_axis.truncate());
            if let Some(((ba, bb), _)) = bounds(game, &barrel) {
                lo = lo.min(ba + lp);
                hi = hi.max(bb + lp);
                nodes.push((barrel, Mat4::from_translation(lp)));
            }
        }
        if nodes.is_empty() {
            self.nodes.clear();
            return false;
        }
        let center = if compound { Vec3::ZERO } else { (lo + hi) * 0.5 };
        let inv = Mat4::from_translation(-center);
        self.framing = Framing::Gun;
        self.hand_velocity = COMPLEX_HAND_VELOCITY;
        self.aabb = (lo - center, hi - center);
        self.nodes = nodes.into_iter().map(|(m, at)| (m, 0, inv * at)).collect();
        true
    }

    /// `ContextModelWnd::ShowImageByPrototypeId0`: кабина и кузов — моделью (скин 0), машина и орудие — сборкой,
    /// гаджет — моделью со своим скином (`SkinNum`), товар и квестовый предмет — моделью. Прочее не показывается.
    pub fn show_prototype(&mut self, game: &Game, prototype: &str) -> bool {
        self.angle = (self.default_x, 0.0);
        let class = game.prototype_attr(prototype, "Class").unwrap_or("");
        let model = game.prototype_model(prototype);
        let ok = match class {
            "Cabin" | "Basket" => model.is_some_and(|m| self.set_model(game, m, 0)),
            "Vehicle" => self.set_vehicle(game, prototype, &[]),
            "CompoundGun" => self.set_gun(game, prototype),
            c if is_gun_class(c) => self.set_gun(game, prototype),
            "Gadget" => {
                let skin = game.prototype_attr(prototype, "SkinNum").and_then(|s| s.trim().parse().ok()).unwrap_or(0);
                model.is_some_and(|m| self.set_model(game, m, skin))
            }
            "Ware" | "QuestItem" => model.is_some_and(|m| self.set_model(game, m, 0)),
            _ => false,
        };
        if !ok {
            self.nodes.clear();
        }
        ok
    }

    /// `ItemModelWnd::CalcAutosizeTranslation`.
    fn autosize(&self) -> Vec3 {
        let (a, b) = self.aabb;
        let c = (a + b) * 0.5;
        let s = b - a;
        let max = s.x.max(s.y).max(s.z);
        let depth = if s.y <= s.x.max(s.z) { 2.2 } else { 3.0 };
        Vec3::new(-c.x, -c.y + s.y * 0.1, -c.z + (depth * max + 2.5 / max))
    }

    /// Шаг кадра (`OnNewFrame`/`UpdateOnNewFrame` → `UpdateRotationAngle`, `UpdateCamera`) и что рисовать.
    pub fn tick(&mut self, ui: &mut Ui) {
        let now = Instant::now();
        let dt = self.last.map_or(0.0, |l| now.duration_since(l).as_secs_f32());
        self.last = Some(now);
        let w = &ui.wnds[self.wnd];
        let disabled = w.style & (WS_DISABLE | 0x80000) != 0;
        if self.nodes.is_empty() {
            ui.wnds[self.wnd].model = None;
            return;
        }
        if self.rotate && self.drag.is_none() && !disabled {
            self.angle.1 += dt * self.velocity;
        }
        let translation = match self.framing {
            Framing::Item if self.autosized => self.autosize(),
            Framing::Item => self.default_translation,
            Framing::Vehicle | Framing::Gun => {
                let s = self.aabb.1 - self.aabb.0;
                let max = s.z.max(s.x);
                if self.framing == Framing::Vehicle {
                    Vec3::new(0.0, s.y * 0.2, max * 1.8)
                } else {
                    Vec3::new(0.0, s.y * 0.1, 2.0 / max + max * 2.0)
                }
            }
        };
        let yaw180 = Mat4::from_scale(Vec3::new(-1.0, 1.0, -1.0));
        let wnd = Mat4::from_translation(translation) * Mat4::from_rotation_x(self.angle.0) * Mat4::from_rotation_y(self.angle.1) * Mat4::from_scale(self.scale) * yaw180;
        let items = self.nodes.iter().map(|(m, skin, at)| (m.clone(), *skin, wnd * *at)).collect();
        ui.wnds[self.wnd].model = Some(WndModel { key: self.key.clone(), items, full: self.full, color: self.color });
    }

    /// Кнопка мыши над окном (`OnMouseButton0`): вращение мышью, если оно разрешено.
    pub fn press(&mut self, ui: &Ui, x: f32, y: f32) -> bool {
        if self.nodes.is_empty() || !(self.hand_x || self.hand_y) || !inside(&ui.screen_rect(self.wnd), x, y) {
            return false;
        }
        self.drag = Some((x, y));
        true
    }

    pub fn release(&mut self) {
        self.drag = None;
    }

    /// `OnMouseMove` при вращении мышью: по горизонтали — вокруг вертикали, по вертикали — наклон.
    pub fn motion(&mut self, x: f32, y: f32) {
        let Some((px, py)) = self.drag else { return };
        let (dx, dy) = (if self.hand_y { -(x - px) } else { 0.0 }, if self.hand_x { -(y - py) } else { 0.0 });
        self.angle.0 += dy * self.hand_velocity;
        self.angle.1 += dx * self.hand_velocity;
        self.drag = Some((x, y));
    }
}

fn inside(r: &super::Rect, x: f32, y: f32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}

/// Классы орудий (`ai::Gun` и потомки).
pub fn is_gun_class(class: &str) -> bool {
    matches!(class, "Gun" | "BulletLauncher" | "RocketLauncher" | "RocketVolleyLauncher" | "Mortar" | "MortarVolleyLauncher" | "PlasmaBunchLauncher" | "ThunderboltLauncher" | "TurboAccelerationPusher")
}
