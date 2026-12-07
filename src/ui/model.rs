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
use glam::{Mat4, Quat, Vec3};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Что рисует окно в этот кадр: ключ текстуры для спрайта и модели с матрицами.
#[derive(Clone, Debug)]
pub struct WndModel {
    pub key: PathBuf,
    pub items: Vec<crate::render::ViewItem>,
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

/// Модели `.gam` окон: читаются с диска один раз (сервер моделей оригинала); файлы моделей — из `animmodels.xml`
/// (`register` при создании интерфейса).
static MODELS: Mutex<Option<HashMap<String, Option<Arc<gam::Model>>>>> = Mutex::new(None);
static FILES: Mutex<Option<HashMap<String, PathBuf>>> = Mutex::new(None);

pub fn register(game: &Game) {
    if let Ok(mut f) = FILES.lock() {
        if f.is_none() {
            *f = Some(game.model_files().into_iter().collect());
        }
    }
}

/// Модели, которые уже разбираются фоном (`prefetch`).
static PENDING: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);

/// Разобрать модели окон заранее, в потоке чтения (`render::loader`): окно возьмёт готовую из кэша, а не прочитает её
/// в кадре (первое открытие бара — три модели людей, наведение на предмет — его модель). Только в окне: снимок ждёт.
pub fn prefetch(models: impl IntoIterator<Item = String>) {
    if !crate::render::loader::is_async() {
        return;
    }
    for model in models {
        let key = model.to_ascii_lowercase();
        let cached = MODELS.lock().ok().is_some_and(|mut m| m.get_or_insert_with(HashMap::new).contains_key(&key));
        if cached {
            continue;
        }
        let Some(file) = FILES.lock().ok().and_then(|f| f.as_ref()?.get(&key).cloned()) else { continue };
        if !PENDING.lock().ok().is_some_and(|mut p| p.get_or_insert_with(Default::default).insert(key.clone())) {
            continue;
        }
        crate::render::loader::spawn(move || {
            let m = gam::Model::load(&file).ok().map(Arc::new);
            if let Ok(mut c) = MODELS.lock() {
                c.get_or_insert_with(HashMap::new).entry(key).or_insert(m);
            }
        });
    }
}

pub fn load(model: &str) -> Option<Arc<gam::Model>> {
    let key = model.to_ascii_lowercase();
    if let Some(m) = MODELS.lock().ok()?.get_or_insert_with(HashMap::new).get(&key) {
        return m.clone();
    }
    let file = FILES.lock().ok()?.as_ref()?.get(&key).cloned();
    let m = file.and_then(|f| gam::Model::load(&f).ok()).map(Arc::new);
    MODELS.lock().ok()?.get_or_insert_with(HashMap::new).insert(key, m.clone());
    m
}

/// Габариты модели: по всей модели (`m_box`) и по видимой геометрии.
type Bounds = (Vec3, Vec3);

fn bounds(model: &str) -> Option<(Bounds, Bounds)> {
    let m = load(model)?;
    let all = (Vec3::from(m.bbox_min), Vec3::from(m.bbox_max));
    let seen = m.visible_bounds().map_or(all, |(lo, hi)| (Vec3::from(lo), Vec3::from(hi)));
    Some((all, seen))
}

/// Габариты части машины для окна (`m_pGeoms[0]->GetAabb()` в `ComplexModelWnd::SetupForVehicle`): у модели без
/// мешей геометрии нет, и в габариты она не входит. Её `bbox` бывает рамкой ±10000 наизнанку (`ammo\plasma01.gam` —
/// модель `point`, кузов `fodderCargo01` мода Ex Machina Revision): окно ставило камеру за 10 км, и машина в
/// мастерской, снаряжении и энциклопедии не рисовалась (№163). Правило — как у корпуса машины (`vehicle.rs`, №162).
fn geom_bounds(model: &str) -> Option<Bounds> {
    let m = load(model)?;
    m.visible_bounds()
        .or_else(|| (m.meshes.iter().any(|x| !x.vertices.is_empty()) && m.bbox_min.iter().zip(&m.bbox_max).all(|(a, b)| a <= b)).then_some((m.bbox_min, m.bbox_max)))
        .map(|(lo, hi)| (Vec3::from(lo), Vec3::from(hi)))
}

/// Анимация модели окна (`ModelWnd::m_Animation`): ведёт её окно, рендер двигает вершины по позе.
struct WndAnim {
    model: Arc<gam::Model>,
    clips: crate::anim::Clips,
    info: crate::anim::AnimInfo,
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

/// Модель окна: модель, скин, конфигурация, место в осях сборки, вмятины и декали части машины.
struct Node {
    model: String,
    skin: usize,
    cfg: usize,
    belong: Option<i32>,
    at: Mat4,
    dents: Option<Arc<crate::deform::Dents>>,
    decals: Option<Arc<crate::decals::Local>>,
}

impl Node {
    fn plain(model: String, skin: usize, cfg: usize, at: Mat4) -> Node {
        Node { model, skin, cfg, belong: None, at, dents: None, decals: None }
    }
}

/// Окно с моделью: что в нём и как оно вращается.
pub struct ModelWnd {
    pub wnd: usize,
    key: PathBuf,
    /// Модели в осях сборки (у одной модели — единичная матрица).
    nodes: Vec<Node>,
    /// Анимация одной модели (портреты); дробные миллисекунды шага.
    anim: Option<WndAnim>,
    anim_ms: f32,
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
    /// Поворот и сдвиг модели (`m_Rotation`, `m_Translation`): из образца, пересчитываются `UpdateCamera`, пока
    /// модель вращается.
    rot: Quat,
    trans: Vec3,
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
    /// Цвет, с которым выводится текстура модели (`m_curClr`): приглушить портрет.
    pub fn set_color(&mut self, color: u32) {
        self.color = color;
    }

    fn new(wnd: usize, framing: Framing, hand_velocity: f32, full: bool, color: u32) -> ModelWnd {
        ModelWnd {
            wnd,
            key: new_key(),
            nodes: Vec::new(),
            anim: None,
            anim_ms: 0.0,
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
            rot: Quat::IDENTITY,
            trans: Vec3::ZERO,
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
        // `ModelWnd::ReadFromXmlNode`: `ModelTranslation`, `ModelRotation`, `ModelScale` образца.
        let nums = |k: &str| -> Vec<f32> { w.attr(k).map(|v| v.split_whitespace().filter_map(|s| s.parse().ok()).collect()).unwrap_or_default() };
        if let [x, y, z, ..] = nums("ModelTranslation")[..] {
            m.default_translation = Vec3::new(x, y, z);
            m.trans = m.default_translation;
        }
        if let [x, y, z, ..] = nums("ModelScale")[..] {
            m.scale = Vec3::new(x, y, z);
        }
        // Поворот записан рыском, тангажом и креном (`rotYPR(rot.y, rot.x, rot.z)`: рыск * тангаж * крен строками
        // D3D — крен * тангаж * рыск столбцами).
        if let [x, y, z, ..] = nums("ModelRotation")[..] {
            m.rot = Quat::from_rotation_z(z) * Quat::from_rotation_x(x) * Quat::from_rotation_y(y);
        }
        m
    }

    /// `CinemaPanel::SetupPortrait`: тангаж поворота — наклон окна (подогнанная модель) или 0, рыск и крен прежние
    /// (`getYPR`, `rotYPR`).
    pub fn set_pitch(&mut self, pitch: f32) {
        let (roll, _, yaw) = self.rot.to_euler(glam::EulerRot::ZXY);
        self.rot = Quat::from_rotation_z(roll) * Quat::from_rotation_x(pitch) * Quat::from_rotation_y(yaw);
    }

    /// `ItemModelWnd::SetAutosized`: сдвиг по габаритам или из образца.
    pub fn set_autosized(&mut self, on: bool) {
        self.autosized = on;
        if self.framing == Framing::Item {
            self.trans = self.framing_translation();
        }
    }

    pub fn default_pitch(&self) -> f32 {
        self.default_x
    }

    /// `NpcModelWnd` (портреты людей в баре и разговоре) из образца `ModelWnd`: не вращается ни сама, ни мышью,
    /// наклона нет, стоит в сдвиге и повороте образца.
    pub fn npc(ui: &Ui, wnd: usize) -> ModelWnd {
        let mut m = ModelWnd::item(ui, wnd);
        m.rotate = false;
        m.hand_y = false;
        m.default_x = 0.0;
        m.angle = (0.0, 0.0);
        m.autosized = false;
        m
    }

    /// `ItemModelWnd::UpdateCamera`, `ComplexModelWnd::UpdateCamera`: поворот — наклон и рыск окна, сдвиг — по
    /// габаритам (или из образца).
    fn update_camera(&mut self) {
        self.trans = self.framing_translation();
        self.rot = Quat::from_rotation_x(self.angle.0) * Quat::from_rotation_y(self.angle.1);
    }

    fn framing_translation(&self) -> Vec3 {
        match self.framing {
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
        }
    }

    /// Новая модель (`OnBeforeAddToWndStation`, `SetupModel`): у одной модели сдвиг по габаритам или из образца,
    /// у сборки — `UpdateCamera`.
    fn placed(&mut self) {
        match self.framing {
            Framing::Item => self.trans = self.framing_translation(),
            _ => self.update_camera(),
        }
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
        self.anim = None;
        self.angle = (self.default_x, 0.0);
        self.drag = None;
        ui.wnds[self.wnd].model = None;
    }

    /// `ItemModelWnd::SetModelByName`: одна модель со скином.
    pub fn set_model(&mut self, model: &str, skin: usize) -> bool {
        self.set_model_look(model, skin, 0)
    }

    /// То же с конфигурацией мешей (`SetModelByName(имя, скин, cfg)`): анимация — с позы покоя, пока её не
    /// зададут (`ModelWnd::SetModel` → `AnimInfo::CreateFor`).
    pub fn set_model_look(&mut self, model: &str, skin: usize, cfg: usize) -> bool {
        let (Some((all, _)), Some(m)) = (bounds(model), load(model)) else {
            self.nodes.clear();
            self.anim = None;
            return false;
        };
        self.framing = Framing::Item;
        self.hand_velocity = ITEM_HAND_VELOCITY;
        self.aabb = all;
        self.nodes = vec![Node::plain(model.to_string(), skin, cfg, Mat4::IDENTITY)];
        self.anim = crate::anim::AnimInfo::new(&m).map(|info| WndAnim { clips: crate::anim::Clips::new(&m), model: m, info });
        self.placed();
        true
    }

    /// `AnimInfo::SetAnimation` модели окна: нет такой анимации — `false`.
    pub fn set_action(&mut self, action: usize) -> bool {
        self.anim.as_mut().is_some_and(|a| a.info.set_action(&a.model, &a.clips, action))
    }

    /// `AnimInfo::MoveFrame` вне кадра (`RandomizeAnimationFrame`).
    pub fn move_frame(&mut self, ms: u32) {
        if let Some(a) = self.anim.as_mut() {
            a.info.move_frame(&a.model, &a.clips, ms);
        }
    }

    /// Есть ли у модели анимация действия.
    pub fn has_action(&self, action: usize) -> bool {
        self.anim.as_ref().is_some_and(|a| a.clips.has(action))
    }

    /// Действие текущей анимации, её кадр и число кадров (`GetCurAnimation`, `CurAnimFrame`).
    pub fn anim_state(&self) -> Option<(Option<usize>, usize, usize)> {
        let a = self.anim.as_ref()?;
        let cur = a.info.current()?;
        let action = a.clips.remap.iter().position(|&r| r == cur as i32);
        Some((action, a.info.frame(), a.model.animations.get(cur).map_or(0, |x| x.frames)))
    }

    /// `AnimatedModel::SetNextForAnimation`: после анимации действия `action` — анимация действия `next`.
    pub fn set_next(&mut self, action: usize, next: Option<usize>) {
        if let Some(a) = self.anim.as_mut() {
            a.clips.set_next(action, next);
        }
    }

    /// `ComplexModelWnd::SetupForVehicle`: части и колёса машины относительно середины их габаритов; орудия —
    /// без своего поворота (`AddOneNode(..., false, ...)`), колёса — в повороте крепления. `look` — вид самой машины
    /// (оригинал берёт её узлы): разбитые варианты групп, вмятины, сдвиг на мятой точке крепления; без него — прототип.
    pub fn set_vehicle(&mut self, game: &Game, prototype: &str, refit: &[(String, String)], skin: i32, belong: i32, look: Option<&crate::drive::VehicleLook>) -> bool {
        let Ok(spec) = crate::vehicle::build_with(game, prototype, refit) else {
            self.nodes.clear();
            return false;
        };
        // Скин машины частям и колёсам — если их модель его носит (`Vehicle::SetSkin`, `HasPartSkin`).
        let mut parts: crate::skins::PartModels = spec.parts.iter().filter(|p| !p.slot.is_empty()).map(|p| (p.slot.to_ascii_uppercase(), p.model.to_ascii_lowercase())).collect();
        parts.sort();
        let part_skin = crate::skins::part_skin(game, &parts, crate::skins::set(game, &parts, skin));
        let skin_of = |m: &str| -> usize {
            if !crate::skins::has_part_skin(game, m, part_skin) {
                0
            } else if part_skin == crate::skins::WRECK {
                crate::render::SKIN_WRECK
            } else {
                part_skin as usize
            }
        };
        let guns: Vec<usize> = spec.guns.iter().flat_map(|g| [g.base, g.barrel]).collect();
        let mut nodes: Vec<Node> = Vec::new();
        let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
        let mut embrace = |m: &str, at: Mat4| {
            if let Some((a, b)) = geom_bounds(m) {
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
            // Часть машины на том же месте сборки и той же модели — её вид.
            let seen = look.and_then(|l| l.parts.get(i)).filter(|l| l.model.eq_ignore_ascii_case(&p.model));
            let local = seen.map_or(p.local, |l| l.local);
            let at = if gun { Mat4::from_translation(local.w_axis.truncate()) } else { local };
            let at = Mat4::from_translation(seen.map_or(Vec3::ZERO, |l| l.shift)) * at;
            // Габариты — по частям (`m_pGeoms[0]`) и орудиям со стволами; подвеска и прочие детали без своего тела
            // в них не входят.
            if p.role != crate::vehicle::Role::Detail || gun {
                embrace(&p.model, at);
            }
            // Декали — у обычных частей: орудие окно берёт без детей (`AddOneNode(gun->m_Node, …, false, false)`).
            let decals = seen.filter(|_| !gun).and_then(|l| l.decals.clone());
            nodes.push(Node { model: p.model.clone(), skin: skin_of(&p.model), cfg: seen.map_or(0, |l| l.cfg), belong: Some(belong), at, dents: seen.and_then(|l| l.dents.clone()), decals });
        }
        for (i, w) in spec.wheels.iter().enumerate() {
            let at = look.and_then(|look| look.wheel_mounts.get(i).copied().flatten()).unwrap_or(w.mount);
            embrace(&w.model, at);
            nodes.push(Node { belong: Some(belong), ..Node::plain(w.model.clone(), skin_of(&w.model), 0, at) });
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
        self.nodes = nodes.into_iter().map(|n| Node { at: inv * n.at, ..n }).collect();
        self.anim = None;
        self.placed();
        true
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
            let Some(((_, _), (a, b))) = bounds(model) else { continue };
            lo = lo.min(a);
            hi = hi.max(b);
            nodes.push((model.to_string(), Mat4::IDENTITY));
            let barrel = format!("{model}Gun");
            let lp = load(model).and_then(|m| m.load_point("LP_GUN")).map_or(Vec3::ZERO, |m| m.w_axis.truncate());
            if let Some(((ba, bb), _)) = bounds(&barrel) {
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
        self.nodes = nodes.into_iter().map(|(m, at)| Node::plain(m, 0, 0, inv * at)).collect();
        self.anim = None;
        self.placed();
        true
    }

    /// `ContextModelWnd::ShowImageByPrototypeId0`: кабина и кузов — моделью (скин 0), машина и орудие — сборкой,
    /// гаджет — моделью со своим скином (`SkinNum`), товар и квестовый предмет — моделью. Прочее не показывается.
    pub fn show_prototype(&mut self, game: &Game, prototype: &str) -> bool {
        self.show_painted(game, prototype, 0)
    }

    /// То же со скином машины (`ShowImageByObjId0`: машина — своим, кабина и кузов — машины, на которой стоят,
    /// снятые — машины игрока).
    pub fn show_painted(&mut self, game: &Game, prototype: &str, skin: i32) -> bool {
        self.angle = (self.default_x, 0.0);
        let class = game.prototype_attr(prototype, "Class").unwrap_or("");
        let model = game.prototype_model(prototype);
        let ok = match class {
            "Cabin" | "Basket" => model.is_some_and(|m| self.set_model(m, if skin == crate::skins::WRECK { crate::render::SKIN_WRECK } else { skin.max(0) as usize })),
            "Vehicle" => self.set_vehicle(game, prototype, &[], skin, -1, None),
            "CompoundGun" => self.set_gun(game, prototype),
            c if is_gun_class(c) => self.set_gun(game, prototype),
            "Gadget" => {
                let skin = game.prototype_attr(prototype, "SkinNum").and_then(|s| s.trim().parse().ok()).unwrap_or(0);
                model.is_some_and(|m| self.set_model(m, skin))
            }
            "Ware" | "QuestItem" => model.is_some_and(|m| self.set_model(m, 0)),
            _ => false,
        };
        if !ok {
            self.nodes.clear();
        }
        ok
    }

    /// Вид части машины на модели окна с одной моделью (кабина, кузов — `ShowImageByObjId0` по самой части):
    /// вариант групп, вмятины и декали (у оригинала — модель по имени, чистая; как и вмятины #73, — отступление,
    /// чтобы часть в окне не расходилась с той же частью на машине).
    pub fn set_part_look(&mut self, look: &crate::drive::PartLook) {
        if let [node] = self.nodes.as_mut_slice() {
            if node.model.eq_ignore_ascii_case(&look.model) {
                node.cfg = look.cfg;
                node.dents = look.dents.clone();
                node.decals = look.decals.clone();
            }
        }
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
        // `OnNewFrame`: вращается сама, пока не крутят мышью.
        if self.rotate && self.drag.is_none() && !disabled {
            self.angle.1 += dt * self.velocity;
            self.update_camera();
        }
        let yaw180 = Mat4::from_scale(Vec3::new(-1.0, 1.0, -1.0));
        let wnd = Mat4::from_translation(self.trans) * Mat4::from_quat(self.rot) * Mat4::from_scale(self.scale) * yaw180;
        // `ModelWnd::OnPaint`: анимация идёт настоящим временем с прошлого кадра окна.
        let bones = self.anim.as_mut().filter(|a| a.info.current().is_some()).map(|a| {
            self.anim_ms += dt * 1000.0;
            let ms = self.anim_ms.floor();
            self.anim_ms -= ms;
            a.info.move_frame(&a.model, &a.clips, ms as u32);
            Arc::new(a.info.pose(&a.model).to_vec())
        });
        let items = self
            .nodes
            .iter()
            .map(|n| crate::render::ViewItem { model: n.model.clone(), skin: n.skin, cfg: n.cfg, belong: n.belong, matrix: wnd * n.at, bones: bones.clone(), dents: n.dents.clone(), decals: n.decals.clone() })
            .collect();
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
        self.update_camera();
    }
}

fn inside(r: &super::Rect, x: f32, y: f32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}

/// Стоячие анимации портрета (`GetAllStandAnimations`) и «жесты» на реплику (`GetAllMoveAnimations`).
const STAND_ANIMS: [usize; 3] = [crate::anim::STAND1, crate::anim::STAND2, crate::anim::MOVE1];
const MOVE_ANIMS: [usize; 4] = [10, 11, crate::anim::DEATH1, crate::anim::DEATH2];

impl ModelWnd {
    /// `NpcModelWnd::SetUpForNpc`: модель человека со скином и конфигурацией, случайная стоячая анимация
    /// (нет такой — `STAND1`), сдвинутая на случайное время до секунды (`RandomizeAnimationFrame`).
    pub fn npc_setup(&mut self, model: &str, skin: usize, cfg: usize, rand: &mut crate::combat::Rand) -> bool {
        if !self.set_model_look(model, skin, cfg) {
            return false;
        }
        let stand = STAND_ANIMS[rand.next() as usize % STAND_ANIMS.len()];
        if !self.set_action(stand) {
            self.set_action(crate::anim::STAND1);
        }
        self.move_frame(rand.next() % 1000);
        true
    }

    /// `OnNpcReplyShown`: человек сказал реплику — случайный «жест» (нет такого — `MOVE1`).
    pub fn npc_reply(&mut self, rand: &mut crate::combat::Rand) {
        let mv = MOVE_ANIMS[rand.next() as usize % MOVE_ANIMS.len()];
        if !self.set_action(mv) {
            self.set_action(crate::anim::MOVE1);
        }
    }

    /// `CinemaPanel::UpdateAnimation`: к концу анимации следующим назначается случайный «жест».
    pub fn talk_update(&mut self, rand: &mut crate::combat::Rand) {
        let Some((action, frame, frames)) = self.anim_state() else { return };
        if frames != 0 && frame + 2 < frames {
            return;
        }
        if let Some(a) = action {
            let next = MOVE_ANIMS[rand.next() as usize % MOVE_ANIMS.len()];
            self.set_next(a, Some(next));
        }
    }

    /// `NpcModelWnd::UpdateAnimation`: к концу анимации следующей назначается случайная стоячая.
    pub fn npc_update(&mut self, rand: &mut crate::combat::Rand) {
        let Some((action, frame, frames)) = self.anim_state() else { return };
        if frames != 0 && frame + 2 < frames {
            return;
        }
        if let Some(a) = action {
            let next = STAND_ANIMS[rand.next() as usize % STAND_ANIMS.len()];
            self.set_next(a, Some(next));
        }
    }
}

/// Классы орудий (`ai::Gun` и потомки).
pub fn is_gun_class(class: &str) -> bool {
    matches!(class, "Gun" | "BulletLauncher" | "RocketLauncher" | "RocketVolleyLauncher" | "Mortar" | "MortarVolleyLauncher" | "PlasmaBunchLauncher" | "ThunderboltLauncher" | "TurboAccelerationPusher" | "MinePusher" | "LocationPusher")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_weapon_previews_load_real_models() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        register(&game);
        for prototype in ["minePusher", "minePusher_1", "minePusher_2", "Smoke", "engineOilPusher", "someTurboAccelerationPusher"] {
            let mut view = ModelWnd::new(0, Framing::Item, ITEM_HAND_VELOCITY, false, 0xffffffff);
            assert!(view.show_prototype(&game, prototype), "{prototype}: модель предпросмотра не выбрана");
            assert!(!view.nodes.is_empty());
            assert!(view.aabb.0.is_finite() && view.aabb.1.is_finite(), "{prototype}: габариты модели");
        }
    }
}
