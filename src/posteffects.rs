//! Постэффекты (`PostEffectManager`, `PostEffectModel`, `PostEffect` оригинала): переменные экрана, которые меняются по
//! моделям `data/PostEffects.xml`, и последовательности моделей. Рисует их `render/post.rs` по снимку переменных кадра
//! (`Frame`); здесь — только числа, без видеокарты.
//!
//! Переменная — три числа, как `float[3]` оригинала: значение, сохранённое (`Action="Save"`) и флаг «сохранено».
//! Модель — юниты (переменная, начальное значение, закон изменения `Param1..4`, сохранить/вернуть) и условия выхода;
//! последовательность — модели по очереди: модель кончилась — запускается следующая (`UnRegistedMe`). Кто просит:
//! погода (`UpdateDayTime` — `Reload` и последовательность времени суток), город и меню игры (`BWFadeIn` + `Shift`,
//! `BWFadeOut`), урон машины игрока (`IgrokaMochatWnd` — `Damage`), гибель (`Dead`), консоль и скрипты
//! (`g_postEffect…`, `RuleConsole`). Просьбы копятся очередью (`Ask`) там, где их делает оригинал, и разбираются перед
//! кадром — порядок тот же, что у вызовов оригинала.
//!
//! Часы — настоящее время в целых миллисекундах (`GetCurTimeUnscaled`: идут и в паузе).

use crate::formats::xml::{self, Element};
use std::collections::HashMap;
use std::path::Path;

/// Переменные менеджера и их начальные значения (`PostEffectManager::Initialize`).
const VARS: [(&str, f32); 25] = [
    ("Sepia", 0.0),
    ("SepiaIntensity", 0.0),
    ("SepiaColorR", 0.0),
    ("SepiaColorG", 0.0),
    ("SepiaColorB", 0.0),
    ("Bloom", 0.0),
    ("BloomOrigTerm", 1.0),
    ("BloomBlurTerm", 0.0),
    ("BloomIntensity", 0.4),
    ("BloomWidth", 3.0),
    ("BloomThreshold", 0.8),
    ("MotionBlur", 1.0),
    ("MotionBlurAlpha", 0.0),
    ("ScreenWidth", 0.0),
    ("ScreenHeight", 0.0),
    ("Time", 0.0),
    ("Mask", 0.0),
    ("MaskIntensity", 0.0),
    ("MaskColorR", 1.0),
    ("MaskColorG", 0.5),
    ("MaskColorB", 0.8),
    ("Film", 0.0),
    ("FilmIntensity", 0.0),
    ("FilmSpeed", 0.0),
    ("FilmShift", 0.0),
];
const SEPIA: usize = 0;
const SEPIA_INTENSITY: usize = 1;
const SEPIA_R: usize = 2;
const BLOOM: usize = 5;
const BLOOM_ORIG: usize = 6;
const BLOOM_BLUR: usize = 7;
const BLOOM_INTENSITY: usize = 8;
const BLOOM_WIDTH: usize = 9;
const BLOOM_THRESHOLD: usize = 10;
const MOTION_BLUR: usize = 11;
const MOTION_BLUR_ALPHA: usize = 12;
const MASK: usize = 16;
const MASK_INTENSITY: usize = 17;
const MASK_R: usize = 18;
const FILM: usize = 21;
const FILM_INTENSITY: usize = 22;
const FILM_SPEED: usize = 23;
const FILM_SHIFT: usize = 24;
/// `FilmFrameVis` — последняя: у оригинала она заведена после `FilmShift` (начальное 1).
const FILM_FRAME_VIS: usize = 25;

/// Места `float[3]` переменной.
const VALUE: usize = 0;
const SAVED: usize = 1;
const SAVED_FLAG: usize = 2;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    None,
    Save,
    Restore,
}

#[derive(Clone, Debug)]
struct Unit {
    /// Номер переменной; `None` — имени нет среди переменных (у оригинала — пустой указатель и падение).
    var: Option<usize>,
    init: f32,
    /// `Param1..4`: множитель, линейный, квадратичный член, сдвиг.
    params: [f32; 4],
    action: Action,
    /// Условие выхода по той же переменной (`m_condItor`).
    cond: Option<usize>,
}

#[derive(Clone, Debug)]
struct Cond {
    var: Option<usize>,
    /// -1 — «к сохранённому значению».
    limit: f32,
    /// Куда идёт переменная: считается при запуске модели (`PostEffect::PostEffect`), а не из `Condition` файла.
    increase: bool,
}

#[derive(Clone, Debug)]
struct Model {
    name: String,
    and: bool,
    units: Vec<Unit>,
    conds: Vec<Cond>,
    /// Юниты с ненулевым законом изменения (`m_dynamicUnits`).
    dynamic: Vec<usize>,
    instant: bool,
    /// `VariableValue`: юнит и место (0 — `InitVal`, 1..4 — `Param1..4`), куда запуск пишет свой параметр.
    var_val: Option<(usize, usize)>,
}

#[derive(Clone, Debug)]
struct Sequence {
    list: Vec<usize>,
    looped: bool,
    in_use: bool,
}

/// Запущенная модель (`PostEffect`).
#[derive(Debug)]
struct Effect {
    id: u64,
    model: usize,
    start: u32,
    number: usize,
    name: String,
}

/// Просьба к постэффектам: из места, где её делает оригинал, — в очередь кадра.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// `AddPostEffect(имя, параметр)`.
    Add(String, f32),
    /// `KillPostEffect(имя)`.
    Kill(String),
    /// `SetPostEffectParam(переменная, значение)`.
    Set(String, f32),
    /// `ReloadPostEffects`: всё заново из файла, переменные — начальные.
    Reload,
    /// Сеть, плавная смена времени суток (`weather.rs`, решение пользователя 27.10.2026): последовательность погоды
    /// без `Reload` (идущие удары не гаснут), а переменные её первой модели кадр показывает переходом от прежних
    /// значений за столько миллисекунд.
    Glide(String, u32),
    /// Смена времени суток на весь цикл (issue #72): доля идущего перехода `Glide` задана часами игры, а не временем.
    GlideAt(f32),
}

/// Сепия и лист в плавном переходе: флажок прохода, доля сведения с нейтральным значением и цвет.
/// У выключенной стороны доля нулевая и цвет берётся у включённой (№54).
const GLIDE_GROUPS: [(usize, &[(usize, f32)], &[usize]); 2] = [
    (SEPIA, &[(SEPIA_INTENSITY, 0.0)], &[SEPIA_R, SEPIA_R + 1, SEPIA_R + 2]),
    (MASK, &[(MASK_INTENSITY, 0.0)], &[MASK_R, MASK_R + 1, MASK_R + 2]),
];

/// Плавный переход переменных к новой погоде: прежние значения (номер, значение), начало и длительность, мс.
struct Glide {
    from: Vec<(usize, f32)>,
    start: u32,
    duration: u32,
    /// Доля, заданная извне (`Ask::GlideAt`): переход идёт по ней и сам не кончается.
    at: Option<f32>,
}

/// Блум кадра (`post_downsample`, `post_blur` ×4, `post_composite`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bloom {
    /// Доля готового свечения в кадре: 0 без блума, 1 у полностью включённого эффекта.
    pub weight: f32,
    pub threshold: f32,
    pub width: f32,
    pub orig: f32,
    pub blur: f32,
    pub intensity: f32,
}

/// Плёнка кадра (`post_film_vs11`/`post_film_ps11`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Film {
    /// Мерцание: треугольная волна 0,875…1.
    pub flicker: f32,
    /// `FilmShift` — прокат кадра по `frac`.
    pub shift: f32,
    /// Доля рамки: `(FilmFrameVis + 1) / 2`.
    pub frame: f32,
}

/// Что рисовать в этом кадре — снимок переменных после хода моделей (`PostEffectManager::Render`).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Frame {
    pub bloom: Option<Bloom>,
    /// `MotionBlur`: кадр копируется в историю, история ложится на следующий с альфой `blur_alpha`.
    pub motion_blur: bool,
    pub blur_alpha: f32,
    /// Цветной лист поверх кадра: цвет и альфа (байтами, как `D3DCOLOR`).
    pub mask: Option<[f32; 4]>,
    /// Цвет и доля сепии (`post_bw_ps11` без плёнки, у плёнки — свой проход).
    pub sepia: Option<([f32; 3], f32)>,
    pub sepia_film: ([f32; 3], f32),
    pub film: Option<Film>,
    /// Часы снимка, мс: по ним проход знает время между кадрами (размытие движения).
    pub now: u32,
}

impl Frame {
    /// Нужен ли проход постэффектов вообще: без него кадр сводится прямо в цель.
    pub fn any(&self) -> bool {
        self.bloom.is_some() || self.motion_blur || self.mask.is_some() || self.sepia.is_some() || self.film.is_some()
    }
}

/// Байт цвета `D3DCOLOR` (`ToColorByte`): через 64-битное целое с отбрасыванием дробной части и младший байт — значения
/// за 0…1 не насыщаются, а заворачиваются (1,2 → 50, −0,004 → 255), как у оригинала.
fn color_byte(v: f32) -> f32 {
    (((v * 255.0) as i64 as u64) & 0xFF) as f32 / 255.0
}

/// Константа пиксельного шейдера ps_1_1 — в пределах −1…1.
fn ps11(v: f32) -> f32 {
    v.clamp(-1.0, 1.0)
}

pub struct PostEffects {
    /// Модели и последовательности, как их прочёл файл: `Reload` берёт их отсюда (модели меняются на ходу).
    pristine: (Vec<Model>, HashMap<String, Sequence>),
    vars: Vec<[f32; 3]>,
    models: Vec<Model>,
    sequences: HashMap<String, Sequence>,
    effects: Vec<Effect>,
    /// Удары, которые держат переменную (по номеру), и её значение до первого из них (`base`). №33 (пользователь
    /// 26.10.2026): у оригинала удары делят с меню и катсценами один флаг сохранения на переменную, а данные ударов
    /// кривые — `DamageBlast` сохраняет блум и не возвращает, `DamagePiercing` возвращает блум, которого не сохранял.
    /// Удар без обидчика поверх пробития оставлял двоение (`MotionBlurAlpha`) навсегда. Явное правило: удар — область;
    /// первая его модель, тронувшая переменную, запоминает базу (если её не держит другой удар), а кончился, погашен или
    /// перезапущен — всё, что он трогал и больше никто не держит, возвращается к базе. `Save`/`Restore` внутри удара флаг
    /// оригинала не трогают; постоянный эффект (меню, катсцена) на переменной удара сперва гасит удар.
    scopes: Vec<Vec<String>>,
    base: Vec<f32>,
    unreg: Vec<u64>,
    next_id: u64,
    /// Часы кадра, мс.
    now: u32,
    glide: Option<Glide>,
}

/// Последовательность удара (`DamageWatch`: `DamageStatic`, `DamageBlast`, `DamagePiercing`…) — временная: всё, что она
/// трогает, после неё возвращается (`PostEffects::scopes`).
fn transient(name: &str) -> bool {
    name.starts_with("Damage")
}

fn var_index(name: &str) -> Option<usize> {
    if name == "FilmFrameVis" {
        return Some(FILM_FRAME_VIS);
    }
    VARS.iter().position(|(n, _)| *n == name)
}

/// `PostEffectModel::LoadFromXml`.
fn load_model(node: &Element) -> Model {
    let name = node.attr("Name").unwrap_or_default().to_string();
    let and = node.attr("ExitConditionsUnite") == Some("And");
    let mut model = Model { name, and, units: Vec::new(), conds: Vec::new(), dynamic: Vec::new(), instant: true, var_val: None };
    // Как у оригинала, юнит и условие — одни на весь цикл: не заданный атрибут остаётся от предыдущего.
    let mut unit = Unit { var: None, init: 0.0, params: [0.0; 4], action: Action::None, cond: None };
    for (i, u) in node.children_named("Unit").enumerate() {
        let var_name = u.attr("VarName").unwrap_or_default();
        unit.var = var_index(var_name);
        if unit.var.is_none() {
            println!("постэффекты: в модели {} нет переменной «{var_name}»", model.name);
        }
        if let Some(v) = u.attr_f32("InitVal") {
            unit.init = v;
        }
        for (j, p) in ["Param1", "Param2", "Param3", "Param4"].iter().enumerate() {
            if let Some(v) = u.attr_f32(p) {
                unit.params[j] = v;
            }
        }
        unit.action = match u.attr("Action") {
            Some("Save") => Action::Save,
            Some("Restore") => Action::Restore,
            _ => Action::None,
        };
        model.units.push(unit.clone());
        if unit.params.iter().any(|&p| p != 0.0) {
            model.dynamic.push(i);
            model.instant = false;
        }
    }
    let mut cond = Cond { var: None, limit: 0.0, increase: true };
    for c in node.children_named("ExitConditions") {
        cond.var = var_index(c.attr("VarName").unwrap_or_default());
        if let Some(v) = c.attr_f32("LimitVal") {
            cond.limit = v;
        }
        // `Condition` файла оригинал читает и выбрасывает: направление считает запуск модели.
        cond.increase = true;
        model.conds.push(cond.clone());
    }
    // Юнит — к условию по той же переменной (первый такой юнит).
    for (ci, c) in model.conds.iter().enumerate() {
        if let Some(u) = model.units.iter_mut().find(|u| u.var == c.var) {
            u.cond = Some(ci);
        }
    }
    if let Some(v) = node.child("VariableValue") {
        let unit = v.attr("UnitNumb").and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(0);
        let slot = match v.attr("ParamName").unwrap_or_default() {
            "InitVal" => Some(0),
            "Param1" => Some(1),
            "Param2" => Some(2),
            "Param3" => Some(3),
            "Param4" => Some(4),
            _ => None,
        };
        model.var_val = slot.filter(|_| unit < model.units.len()).map(|s| (unit, s));
    }
    model
}

/// `PostEffectManager::LoadFromXml`: модели, потом последовательности из имён моделей.
fn load(root: &Element) -> (Vec<Model>, HashMap<String, Sequence>) {
    let models: Vec<Model> = root.children_named("Model").map(load_model).collect();
    let mut sequences = HashMap::new();
    for s in root.children_named("Sequence") {
        let looped = matches!(s.attr("Loop").map(str::trim), Some("true") | Some("1"));
        let mut list = Vec::new();
        for u in s.children_named("Unit") {
            let name = u.attr("Name").unwrap_or_default();
            match models.iter().position(|m| m.name == name) {
                Some(i) => list.push(i),
                None => println!("постэффекты: в последовательности {} нет модели {name}", s.attr("Name").unwrap_or_default()),
            }
        }
        sequences.insert(s.attr("Name").unwrap_or_default().to_string(), Sequence { list, looped, in_use: false });
    }
    (models, sequences)
}

fn initial_vars() -> Vec<[f32; 3]> {
    let mut v: Vec<[f32; 3]> = VARS.iter().map(|&(_, x)| [x, 0.0, 0.0]).collect();
    v.push([1.0, 0.0, 0.0]);
    v
}

impl PostEffects {
    /// `PostEffectManager::Initialize`: `data/PostEffects.xml`; нет файла — постэффектов нет, переменные начальные.
    pub fn load(root: &Path) -> PostEffects {
        let path = root.join("data/PostEffects.xml");
        let pristine = match xml::load(&path) {
            Ok(doc) => {
                let effects = if doc.name.eq_ignore_ascii_case("Effects") { Some(&doc) } else { doc.child("Effects") };
                effects.map(load).unwrap_or_default()
            }
            Err(e) => {
                println!("постэффекты: нет {}: {e:#}", path.display());
                Default::default()
            }
        };
        Self::from_parts(pristine)
    }

    fn from_parts(pristine: (Vec<Model>, HashMap<String, Sequence>)) -> PostEffects {
        let (models, sequences) = pristine.clone();
        let n = VARS.len() + 1;
        PostEffects { pristine, vars: initial_vars(), models, sequences, effects: Vec::new(), scopes: vec![Vec::new(); n], base: vec![0.0; n], unreg: Vec::new(), next_id: 0, now: 0, glide: None }
    }

    #[cfg(test)]
    fn from_text(text: &str) -> PostEffects {
        let doc = xml::parse(text).unwrap();
        Self::from_parts(load(&doc))
    }

    /// `PostEffectManager::Reload`: запущенное — прочь, переменные и модели — как после загрузки.
    pub fn reload(&mut self) {
        (self.models, self.sequences) = self.pristine.clone();
        self.vars = initial_vars();
        self.effects.clear();
        self.scopes.iter_mut().for_each(Vec::clear);
        self.unreg.clear();
        self.glide = None;
    }

    /// Просьбы кадра — по порядку. Ответ на каждую: удалось ли (для консоли).
    pub fn ask(&mut self, ask: &Ask) -> bool {
        match ask {
            Ask::Add(name, param) => self.add(name, *param, 0),
            Ask::Kill(name) => self.kill(name),
            Ask::Set(name, v) => self.set(name, *v),
            Ask::Reload => {
                self.reload();
                true
            }
            Ask::Glide(name, ms) => self.glide_to(name, *ms),
            Ask::GlideAt(t) => match self.glide.as_mut() {
                Some(g) => {
                    g.at = Some(t.clamp(0.0, 1.0));
                    true
                }
                None => false,
            },
        }
    }

    /// `Ask::Glide`: прежние значения переменных первой модели последовательности — и сама последовательность.
    fn glide_to(&mut self, name: &str, ms: u32) -> bool {
        let Some(&mi) = self.sequences.get(name).and_then(|s| s.list.first()) else { return false };
        let from = self.models[mi].units.iter().filter_map(|u| u.var).map(|vi| {
            let shown = if vi == BLOOM && self.glide.is_none() { (self.vars[vi][VALUE] != 0.0) as u8 as f32 } else { self.shown(vi) };
            (vi, shown)
        }).collect();
        if !self.add(name, 0.0, 0) {
            return false;
        }
        self.glide = Some(Glide { from, start: self.now, duration: ms.max(1), at: None });
        true
    }

    /// Значение переменной, как его видно в кадре (в плавном переходе — смешанное).
    fn shown(&self, vi: usize) -> f32 {
        let v = self.vars[vi][VALUE];
        let Some(g) = self.glide.as_ref() else { return v };
        let t = g.at.unwrap_or_else(|| (self.now.wrapping_sub(g.start) as f32 / g.duration as f32).min(1.0));
        let from = |i: usize| g.from.iter().find(|(j, _)| *j == i).map_or(self.vars[i][VALUE], |&(_, f)| f);
        let to = |i: usize| self.vars[i][VALUE];
        let (mut a, mut b) = (from(vi), v);
        match vi {
            BLOOM => {
                let a = g.from.iter().find(|(i, _)| *i == BLOOM).map_or((b != 0.0) as u8 as f32, |&(_, weight)| weight);
                let b = (b != 0.0) as u8 as f32;
                return a + (b - a) * t;
            }
            BLOOM_ORIG | BLOOM_BLUR | BLOOM_INTENSITY | BLOOM_WIDTH | BLOOM_THRESHOLD => {
                // У шейдера SDP Orig — показатель степени. Единица у выключенной стороны засвечивает кадр,
                // если подставить её в шейдер. Смешиваем готовый результат с исходным кадром по весу BLOOM.
                if from(BLOOM) == 0.0 {
                    return b;
                }
                if to(BLOOM) == 0.0 {
                    return a;
                }
            }
            _ => {}
        }
        for (flag, terms, shape) in GLIDE_GROUPS {
            // Сепию без своего флажка показывает и плёнка (`sepia_film`).
            let on = |val: &dyn Fn(usize) -> f32| val(flag) != 0.0 || (flag == SEPIA && val(FILM) != 0.0);
            let (on_a, on_b) = (on(&from), on(&to));
            if vi == flag {
                // Проход идёт весь переход, если включён хоть с одной стороны.
                return if t >= 1.0 || !(on_a || on_b) { a + (b - a) * t } else if on_b { b } else { a };
            }
            if let Some(&(_, empty)) = terms.iter().find(|(i, _)| *i == vi) {
                if !on_a {
                    a = empty;
                }
                if !on_b {
                    b = empty;
                }
            } else if shape.contains(&vi) {
                if !on_a {
                    a = b;
                } else if !on_b {
                    b = a;
                }
            }
        }
        a + (b - a) * t
    }

    /// `GetParam`.
    pub fn get(&self, name: &str) -> Option<f32> {
        var_index(name).map(|i| self.vars[i][VALUE])
    }

    /// `SetParam`.
    pub fn set(&mut self, name: &str, v: f32) -> bool {
        match var_index(name) {
            Some(i) => {
                self.vars[i][VALUE] = v;
                true
            }
            None => false,
        }
    }

    /// Часы просьб: запуск модели берёт время отсюда (`m_startTime`).
    pub fn set_clock(&mut self, now: u32) {
        self.now = now;
    }

    /// `PostEffectManager::AddEffect`.
    fn add(&mut self, name: &str, param: f32, mut number: usize) -> bool {
        let Some(seq) = self.sequences.get(name) else { return false };
        // Запуск с начала гасит идущую последовательность того же имени.
        let restart = seq.in_use && number == 0;
        if restart {
            self.kill(name);
        }
        let seq = self.sequences.get_mut(name).expect("последовательность есть");
        seq.in_use = true;
        if number >= seq.list.len() {
            if !seq.looped {
                seq.in_use = false;
                self.release(name);
                return false;
            }
            number = 0;
        }
        let model = seq.list[number];
        self.start(model, param, number, name);
        true
    }

    /// `PostEffect::PostEffect` и `push_back` в `AddEffect`: юниты ставят значения сразу; модель без хода тут же
    /// уступает следующей — та встаёт в список раньше неё (у оригинала конструктор идёт до `push_back`).
    fn start(&mut self, mi: usize, param: f32, number: usize, name: &str) {
        let id = self.next_id;
        self.next_id += 1;
        if let Some((u, slot)) = self.models[mi].var_val {
            let unit = &mut self.models[mi].units[u];
            if slot == 0 {
                unit.init = param;
            } else {
                unit.params[slot - 1] = param;
            }
        }
        let touched: Vec<usize> = self.models[mi].units.iter().filter_map(|u| u.var).collect();
        let scoped = transient(name);
        if scoped {
            for &vi in &touched {
                if !self.scopes[vi].iter().any(|n| n == name) {
                    if self.scopes[vi].is_empty() {
                        self.base[vi] = self.vars[vi][VALUE];
                    }
                    self.scopes[vi].push(name.to_string());
                }
            }
        } else {
            // Постоянный эффект на переменной удара: удар гаснет и возвращает её, иначе `Save` взял бы ударное значение.
            let mut hits: Vec<String> = touched.iter().flat_map(|&vi| self.scopes[vi].clone()).collect();
            hits.dedup();
            for h in hits {
                if !self.kill(&h) {
                    self.release(&h);
                }
            }
        }
        for ui in 0..self.models[mi].units.len() {
            let unit = self.models[mi].units[ui].clone();
            let Some(vi) = unit.var else { continue };
            if scoped {
                // Удар: `Restore` — к базе, если переменную не держит другой удар (тогда юнит не трогает её вовсе).
                let mine = self.scopes[vi].len() == 1;
                let var = &mut self.vars[vi];
                if unit.action == Action::Restore {
                    if mine {
                        var[VALUE] = self.base[vi];
                    }
                } else if unit.init != -1.0 {
                    var[VALUE] = unit.init;
                }
                if let Some(ci) = unit.cond {
                    let c = &self.models[mi].conds[ci];
                    let limit = if c.limit == -1.0 { self.base[vi] } else { c.limit };
                    self.models[mi].conds[ci].increase = var[VALUE] < limit;
                }
                continue;
            }
            let var = &mut self.vars[vi];
            // Решение пользователя 26.10.2026: вернуть нечего — переменная не трогается. У оригинала юнит `Restore` без
            // сохранённого ставил `InitVal`, а потом «сохранённое» — ноль после `Reload`: выезд из города (`UpdateDayTime`
            // до `BWFadeOut`), закрытие меню после загрузки, `cinematicEnd` после смены погоды гасили тонировку погоды.
            if unit.action == Action::Restore && var[SAVED_FLAG] == 0.0 {
                continue;
            }
            if var[SAVED_FLAG] == 0.0 && unit.action == Action::Save {
                var[SAVED_FLAG] = 1.0;
                var[SAVED] = var[VALUE];
            }
            if unit.init != -1.0 {
                var[VALUE] = unit.init;
            }
            if unit.action == Action::Restore {
                var[SAVED_FLAG] = 0.0;
                var[VALUE] = var[SAVED];
            }
            if let Some(ci) = unit.cond {
                let limit = limit_of(var, self.models[mi].conds[ci].limit);
                self.models[mi].conds[ci].increase = var[VALUE] < limit;
            }
        }
        if self.models[mi].instant {
            self.unreg.push(id);
            self.add(name, 0.0, number + 1);
        }
        self.effects.push(Effect { id, model: mi, start: self.now, number, name: name.to_string() });
    }

    /// `PostEffectManager::KillEffect`: первая запущенная модель последовательности уходит (в конце кадра).
    fn kill(&mut self, name: &str) -> bool {
        // Отработавшая в этом кадре модель ещё в списке (уйдёт в конце кадра) — гасится живая, следующая за ней.
        let Some(e) = self.effects.iter().find(|e| e.name == name && !self.unreg.contains(&e.id)) else { return false };
        let id = e.id;
        if let Some(s) = self.sequences.get_mut(name) {
            s.in_use = false;
        }
        self.unreg.push(id);
        self.release(name);
        true
    }

    /// Удар кончился (погашен, перезапущен, отработал): кого он держал один — к базе (`scopes`).
    fn release(&mut self, name: &str) {
        for vi in 0..self.scopes.len() {
            let had = self.scopes[vi].len();
            self.scopes[vi].retain(|n| n != name);
            if self.scopes[vi].len() < had && self.scopes[vi].is_empty() {
                self.vars[vi][VALUE] = self.base[vi];
            }
        }
    }

    /// `PostEffect::DoFrame`: ход (`ApplyDynamic`), условия выхода (`CheckExit`), конец — следующая модель.
    fn do_frame(&mut self, index: usize) {
        let (mi, start) = (self.effects[index].model, self.effects[index].start);
        let time = self.now.wrapping_sub(start) as f64 as f32 * 0.001;
        self.effects[index].start = self.now;
        let model = &self.models[mi];
        // `PostEffect::LimitOf`: затухание идёт к тому же сохранённому состоянию, что и Restore.
        // У ударов оно в base, отдельно от SAVED меню и погоды; чужое сохранение не меняем.
        let scoped = transient(&self.effects[index].name);
        for &ui in &model.dynamic {
            let unit = &model.units[ui];
            let Some(vi) = unit.var else { continue };
            let [scale, mut linear, quadratic, offset] = unit.params;
            let var = &mut self.vars[vi][VALUE];
            if let Some(ci) = unit.cond {
                // С условием выхода переменная всегда идёт к нему: знак линейного члена — по направлению, квадратичный
                // не берётся.
                linear = if model.conds[ci].increase { linear.abs() } else { -linear.abs() };
            } else if quadratic != 0.0 {
                *var = *var * scale + time.powi(2) * quadratic + linear * time + offset;
                continue;
            }
            *var = *var * scale + linear * time + offset;
        }
        let exit = if model.and {
            // Все условия; выполненные прижимают переменную точно к пределу.
            let mut all = true;
            for c in &model.conds {
                let Some(vi) = c.var else { continue };
                let mut var = self.vars[vi];
                if scoped { var[SAVED] = self.base[vi]; }
                if met(&var, c) {
                    self.vars[vi][VALUE] = limit_of(&var, c.limit);
                } else {
                    all = false;
                }
            }
            all
        } else {
            // Первое выполненное, без прижима.
            model.conds.iter().any(|c| c.var.is_some_and(|vi| {
                let mut var = self.vars[vi];
                if scoped { var[SAVED] = self.base[vi]; }
                met(&var, c)
            }))
        };
        if exit {
            let (id, name, number) = (self.effects[index].id, self.effects[index].name.clone(), self.effects[index].number);
            self.unreg.push(id);
            self.add(&name, 0.0, number + 1);
        }
    }

    #[cfg(test)]
    pub fn frame(&mut self, now: u32, bloom_on: bool) -> Frame {
        self.game_frame(now, bloom_on, false)
    }

    /// `PostEffectManager::Render` без рисования: ход всех запущенных (и тех, что запустились по ходу, — у оригинала
    /// `std::list` обходится до нового конца), уход отработавших, побочные записи в переменные и снимок для кадра.
    /// `bloom_on` — `g_postEffectBloom` не 0.
    pub fn game_frame(&mut self, now: u32, bloom_on: bool, death_screen: bool) -> Frame {
        self.now = now;
        let mut i = 0;
        while i < self.effects.len() {
            // Погашенная (`KillEffect`, перезапуск) хода не делает: у оригинала она шла до конца кадра и, дойдя до выхода,
            // запускала следующую модель — гашение «прорастало» дальше, а удар после перезапуска снимал область нового.
            if !self.unreg.contains(&self.effects[i].id) {
                self.do_frame(i);
            }
            i += 1;
        }
        // Экран гибели оставляет сепию и плёнку (решения пользователя 26.10.2026 и 25.11.2026, #138).
        // Гасим Dead при первом сдвиге до снимка кадра: иначе уже виден рывок, а в конце набирается белая маска.
        if death_screen && self.vars[FILM_SHIFT][VALUE] != 0.0 && self.kill("Dead") {
            self.vars[FILM_SHIFT][VALUE] = 0.0;
        }
        for id in std::mem::take(&mut self.unreg) {
            if let Some(p) = self.effects.iter().position(|e| e.id == id) {
                self.effects.remove(p);
            }
        }
        // Плавный переход к новой погоде: кадр видит смешанные значения, сами переменные — новые.
        if self.glide.as_ref().is_some_and(|g| g.at.is_none() && now.wrapping_sub(g.start) >= g.duration) {
            self.glide = None;
        }
        let real: Vec<(usize, f32)> = self.glide.as_ref().map(|g| g.from.iter().map(|&(vi, _)| (vi, self.vars[vi][VALUE])).collect()).unwrap_or_default();
        // Сперва все смешанные, потом запись: `shown` смотрит и на соседние переменные группы.
        let shown: Vec<(usize, f32)> = real.iter().map(|&(vi, _)| (vi, self.shown(vi))).collect();
        for (vi, v) in shown {
            self.vars[vi][VALUE] = v;
        }
        let frame = self.snapshot(now, bloom_on);
        for (vi, v) in real {
            self.vars[vi][VALUE] = v;
        }
        frame
    }

    /// Снимок переменных для кадра (`PostEffectManager::Render`).
    fn snapshot(&mut self, now: u32, bloom_on: bool) -> Frame {
        let v = |i: usize| self.vars[i][VALUE];
        let bloom = (v(BLOOM) != 0.0 && bloom_on).then(|| Bloom {
            weight: if self.glide.as_ref().is_some_and(|g| g.from.iter().any(|&(i, _)| i == BLOOM)) { v(BLOOM) } else { 1.0 },
            threshold: v(BLOOM_THRESHOLD),
            width: v(BLOOM_WIDTH),
            orig: ps11(v(BLOOM_ORIG)),
            blur: ps11(v(BLOOM_BLUR)),
            intensity: ps11(v(BLOOM_INTENSITY)),
        });
        let motion_blur = v(MOTION_BLUR) != 0.0;
        let blur_alpha = color_byte(v(MOTION_BLUR_ALPHA));
        let mask = (v(MASK) != 0.0).then(|| [color_byte(v(MASK_R)), color_byte(v(MASK_R + 1)), color_byte(v(MASK_R + 2)), color_byte(v(MASK_INTENSITY))]);
        let film_on = v(FILM) != 0.0;
        // Сепия и плёнка прижимают долю сепии к 0…1 в самой переменной.
        if (v(SEPIA) != 0.0 && !film_on) || film_on {
            let s = &mut self.vars[SEPIA_INTENSITY][VALUE];
            *s = s.clamp(0.0, 1.0);
        }
        let v = |i: usize| self.vars[i][VALUE];
        let color = [ps11(v(SEPIA_R)), ps11(v(SEPIA_R + 1)), ps11(v(SEPIA_R + 2))];
        let sepia = (v(SEPIA) != 0.0 && !film_on).then_some((color, v(SEPIA_INTENSITY)));
        let film = film_on.then(|| {
            let time = (now as f64 * 0.001) as f32;
            // Странность оригинала: к сдвигу прибавляется не шаг кадра, а время с запуска — растёт квадратично
            // (`FilmSpeed` данные не трогают).
            self.vars[FILM_SHIFT][VALUE] += self.vars[FILM_SPEED][VALUE] * time;
            Film {
                flicker: ((time * self.vars[FILM_INTENSITY][VALUE]) % 1.0 * 0.25 - 0.125).abs() + 0.875,
                shift: self.vars[FILM_SHIFT][VALUE],
                frame: (self.vars[FILM_FRAME_VIS][VALUE] + 1.0) * 0.5,
            }
        });
        Frame { bloom, motion_blur, blur_alpha, mask, sepia, sepia_film: (color, ps11(self.vars[SEPIA_INTENSITY][VALUE])), film, now }
    }

    /// Запущенные последовательности (для консоли и проверок).
    pub fn running(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.effects.iter().map(|e| e.name.as_str()).collect();
        v.dedup();
        v
    }
}

fn limit_of(var: &[f32; 3], limit: f32) -> f32 {
    if limit == -1.0 {
        var[SAVED]
    } else {
        limit
    }
}

fn met(var: &[f32; 3], c: &Cond) -> bool {
    let limit = limit_of(var, c.limit);
    if c.increase {
        !(var[VALUE] < limit)
    } else {
        !(limit < var[VALUE])
    }
}

/// Постэффекты урона из окна индикатора урона (`IgrokaMochatWnd::OnPlayerVehicleDamaged`, `OnNewFrame`): удар без
/// обидчика (кроме воды) больше 5 — `DamageStatic`; урон до 100 копится и раз в 10 кадров, если набралось больше 40, —
/// `DamageIntegrated`; больше 100 — по виду урона `DamageBlast`, `DamageEnergy`, `DamageWater` (пробивной — ничего).
#[derive(Default)]
pub struct DamageWatch {
    integrated: f32,
    frames: u32,
    seen: u64,
}

impl DamageWatch {
    /// Удары машины игрока с номера `seen` и ход кадра окна. `hits` — (номер, вид урона, урон, есть ли обидчик).
    pub fn frame(&mut self, hits: impl Iterator<Item = (u64, usize, f32, bool)>, asks: &mut Vec<Ask>) {
        let hits: Vec<_> = hits.collect();
        // Новая карта — новый счёт ударов: номера пошли заново.
        if hits.last().is_some_and(|h| h.0 + 1 < self.seen) {
            self.seen = 0;
        }
        let from = self.seen;
        for &(seq, kind, damage, attacker) in hits.iter().filter(|h| h.0 >= from) {
            self.seen = seq + 1;
            let amount = damage as i32;
            if !attacker && kind != crate::vehicle::WATER {
                if amount > 5 {
                    asks.push(Ask::Add("DamageStatic".into(), amount as f32));
                }
            } else if amount <= 100 {
                self.integrated += amount as f32;
            } else {
                let name = match kind {
                    crate::vehicle::BLAST => "DamageBlast",
                    crate::vehicle::ENERGY => "DamageEnergy",
                    crate::vehicle::WATER => "DamageWater",
                    _ => continue,
                };
                asks.push(Ask::Add(name.into(), amount as f32));
            }
        }
        self.frames += 1;
        if self.frames == 10 {
            self.frames = 0;
            if self.integrated > 40.0 {
                asks.push(Ask::Add("DamageIntegrated".into(), self.integrated));
            }
            self.integrated = 0.0;
        }
    }
}

/// Последовательности, которые зовёт сам движок (`TruxxUiManager`, `Vehicle::_SetDeadStatus`).
pub fn fade_in() -> [Ask; 3] {
    [Ask::Kill("BWFadeOut".into()), Ask::Add("BWFadeIn".into(), 0.0), Ask::Add("Shift".into(), 0.0)]
}

pub fn fade_out() -> [Ask; 3] {
    [Ask::Kill("BWFadeIn".into()), Ask::Kill("Shift".into()), Ask::Add("BWFadeOut".into(), 0.0)]
}

pub fn dead() -> [Ask; 5] {
    [Ask::Kill("DamageStatic".into()), Ask::Kill("DamageBlast".into()), Ask::Kill("DamageIntegrated".into()), Ask::Kill("DamageEnergy".into()), Ask::Add("Dead".into(), 0.0)]
}

/// Погода (`WeatherManager::UpdateDayTime`): постэффекты заново и последовательность времени суток погоды.
pub fn weather(name: &str) -> [Ask; 2] {
    [Ask::Reload, Ask::Add(name.to_string(), 0.0)]
}

/// Сеть, плавная смена времени суток: последовательность погоды переходом за `seconds`.
pub fn weather_glide(name: &str, seconds: f32) -> Ask {
    Ask::Glide(name.to_string(), (seconds * 1000.0) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAMAGE: &str = r#"<Effects>
        <Model Name="On" ExitConditionsUnite="And">
            <Unit VarName="MotionBlur" InitVal="1" Param1="0" Param2="0" Param3="0" Param4="0" Action="Save" />
            <Unit VarName="MotionBlurAlpha" InitVal="-1" Param1="1" Param2="5" Param3="0" Param4="0" Action="Save" />
            <ExitConditions VarName="MotionBlurAlpha" LimitVal="0.99" />
        </Model>
        <Model Name="On2" ExitConditionsUnite="Or">
            <Unit VarName="MotionBlurAlpha" InitVal="-1" Param1="1" Param2="-0.5" Param3="0" Param4="0" Action="none" />
            <ExitConditions VarName="MotionBlurAlpha" LimitVal="0" />
        </Model>
        <Model Name="Off" ExitConditionsUnite="Or">
            <Unit VarName="MotionBlur" InitVal="0" Param1="0" Param2="0" Param3="0" Param4="0" Action="Restore" />
            <Unit VarName="MotionBlurAlpha" InitVal="0" Action="Restore" />
        </Model>
        <Model Name="Sep">
            <Unit VarName="Sepia" InitVal="1" Param1="0" Param2="0" Param3="0" Param4="0" Action="none" />
            <Unit VarName="SepiaIntensity" InitVal="0.3" Action="none" />
        </Model>
        <Model Name="Film" ExitConditionsUnite="Or">
            <Unit VarName="Film" InitVal="1" Param1="0" Param2="0" Param3="0" Param4="0" Action="none" />
            <Unit VarName="FilmIntensity" InitVal="3" Param1="1" Param2="0" Param3="0" Param4="0" Action="none" />
            <Unit VarName="Sepia" InitVal="1" Param1="0" Param2="0" Param3="0" Param4="0" Action="Save" />
        </Model>
        <Model Name="FilmOff">
            <Unit VarName="Film" InitVal="0" Param1="0" Param2="0" Param3="0" Param4="0" Action="none" />
            <Unit VarName="Sepia" InitVal="0" Action="Restore" />
        </Model>
        <Sequence Name="DamageStatic" Loop="false"><Unit Name="On" /><Unit Name="On2" /><Unit Name="Off" /></Sequence>
        <Sequence Name="Weather"><Unit Name="Sep" /></Sequence>
        <Sequence Name="BWFadeIn"><Unit Name="Film" /></Sequence>
        <Sequence Name="BWFadeOut"><Unit Name="FilmOff" /></Sequence>
        <Sequence Name="Shift"></Sequence>
    </Effects>"#;

    /// Урон без обидчика: размытие нарастает 5/с до 0,99 (условие «и» прижимает), спадает 0,5/с до 0, затем
    /// `Off` возвращает сохранённое — последовательность кончилась.
    #[test]
    fn damage_blur_rises_falls_and_restores() {
        let mut p = PostEffects::from_text(DAMAGE);
        assert!(p.ask(&Ask::Add("DamageStatic".into(), 30.0)));
        let mut t = 0;
        let mut peak = 0.0f32;
        let mut frames = Vec::new();
        while t < 4000 {
            t += 20;
            let f = p.frame(t, true);
            peak = peak.max(p.get("MotionBlurAlpha").unwrap());
            frames.push(f.blur_alpha);
        }
        assert_eq!(peak, 0.99);
        assert_eq!(p.get("MotionBlurAlpha"), Some(0.0));
        assert_eq!(p.get("MotionBlur"), Some(1.0), "MotionBlur вернулся к сохранённой 1");
        assert!(p.running().is_empty());
        assert!(frames.iter().all(|&a| a <= 0.99 + 1e-6), "отрицательный хвост не попал в кадр");
    }

    /// Возврат к ненулевой базе должен завершаться без скачка, даже если SAVED принадлежит меню.
    #[test]
    fn damage_fades_to_its_own_base() {
        for unite in ["And", "Or"] {
            for base in [0.3, 1.3] {
                let text = DAMAGE.replace("LimitVal=\"0\"", "LimitVal=\"-1\"")
                    .replace("Name=\"On2\" ExitConditionsUnite=\"Or\"", &format!("Name=\"On2\" ExitConditionsUnite=\"{unite}\""));
                let mut p = PostEffects::from_text(&text);
                p.vars[MOTION_BLUR_ALPHA] = [base, 0.7, 1.0];
                p.ask(&Ask::Add("DamageStatic".into(), 30.0));
                p.frame(200, true); // Нарастание кончилось; проверяем именно фазу затухания.
                let mut previous = p.get("MotionBlurAlpha").unwrap();
                for t in (220..5000).step_by(20) {
                    p.frame(t, true);
                    let value = p.get("MotionBlurAlpha").unwrap();
                    assert!((value - previous).abs() <= 0.101, "{unite}: скачок {previous} -> {value}");
                    previous = value;
                }
                assert_eq!(previous, base);
                assert!(p.running().is_empty());
                assert_eq!(p.vars[MOTION_BLUR_ALPHA][SAVED], 0.7);
                assert_eq!(p.vars[MOTION_BLUR_ALPHA][SAVED_FLAG], 1.0);
            }
        }
    }

    /// Сепия погоды переживает меню (`BWFadeIn` сохраняет, `BWFadeOut` возвращает) и выезд из города (`Reload` погодой
    /// до `BWFadeOut`: возвращать нечего — остаётся погода; у оригинала пропадала).
    #[test]
    fn fade_keeps_weather_sepia_even_after_reload() {
        let mut p = PostEffects::from_text(DAMAGE);
        for a in weather("Weather") {
            p.ask(&a);
        }
        assert_eq!(p.get("Sepia"), Some(1.0));
        assert_eq!(p.frame(10, true).sepia.map(|s| s.1), Some(0.3));
        for a in fade_in() {
            p.ask(&a);
        }
        let f = p.frame(20, true);
        assert!(f.film.is_some() && f.sepia.is_none());
        for a in fade_out() {
            p.ask(&a);
        }
        assert_eq!(p.frame(30, true).sepia.map(|s| s.1), Some(0.3));
        for a in fade_in() {
            p.ask(&a);
        }
        p.frame(40, true);
        for a in weather("Weather").into_iter().chain(fade_out()) {
            p.ask(&a);
        }
        assert_eq!(p.get("Sepia"), Some(1.0));
        let f = p.frame(50, true);
        assert!(f.film.is_none());
        assert_eq!(f.sepia.map(|s| s.1), Some(0.3));
    }

    /// Последовательность без моделей (`Shift`) не запускается; повторный запуск идущей гасит прежнюю.
    #[test]
    fn empty_and_restarted_sequences() {
        let mut p = PostEffects::from_text(DAMAGE);
        assert!(!p.ask(&Ask::Add("Shift".into(), 0.0)));
        p.ask(&Ask::Add("BWFadeIn".into(), 0.0));
        p.ask(&Ask::Add("BWFadeIn".into(), 0.0));
        p.frame(10, true);
        assert_eq!(p.running(), vec!["BWFadeIn"]);
        assert!(p.ask(&Ask::Kill("BWFadeIn".into())));
        p.frame(20, true);
        assert!(p.running().is_empty());
        assert!(!p.ask(&Ask::Kill("BWFadeIn".into())));
    }

    /// Сеть: ночь → день переходом — сепия кадра на полпути через половину срока, переменная сразу дневная, удар не
    /// гаснет (без `Reload`), после срока кадр ровно дневной.
    #[test]
    fn weather_glide_blends_frame() {
        let root = crate::game::Game::locate(None).expect("папка игры");
        let mut pe = PostEffects::load(&root);
        pe.set_clock(0);
        for a in weather("wNight_r1m1") {
            pe.ask(&a);
        }
        let night = pe.frame(10, true).sepia.expect("сепия ночи");
        pe.ask(&Ask::Add("DamageStatic".into(), 0.0));
        pe.set_clock(1000);
        assert!(pe.ask(&weather_glide("wDay_r1m1", 30.0)));
        assert_eq!(pe.get("SepiaIntensity"), Some(0.08));
        assert!(pe.running().contains(&"DamageStatic"), "удар идёт: {:?}", pe.running());
        let half = pe.frame(16_000, true).sepia.expect("сепия");
        assert!((half.1 - (night.1 + 0.08) / 2.0).abs() < 1e-3, "{} {}", half.1, night.1);
        assert_eq!(pe.get("SepiaIntensity"), Some(0.08), "переменная не тронута смешиванием");
        let day = pe.frame(31_500, true).sepia.expect("сепия");
        assert!((day.1 - 0.08).abs() < 1e-6 && (day.0[1] - 0.52).abs() < 1e-6);
    }

    /// Смена суток на весь цикл (issue #72): переход идёт по доле часов (`GlideAt`), а не по времени, и сам не кончается.
    #[test]
    fn weather_glide_at_follows_clock() {
        let root = crate::game::Game::locate(None).expect("папка игры");
        let mut pe = PostEffects::load(&root);
        pe.set_clock(0);
        for a in weather("wNight_r1m1") {
            pe.ask(&a);
        }
        let night = pe.frame(10, true).sepia.expect("сепия ночи");
        pe.set_clock(1000);
        assert!(pe.ask(&Ask::Glide("wDay_r1m1".into(), u32::MAX)));
        assert!(pe.ask(&Ask::GlideAt(0.0)));
        let start = pe.frame(9_000_000, true).sepia.expect("сепия");
        assert!((start.1 - night.1).abs() < 1e-6, "время перехода не двигает");
        assert!(pe.ask(&Ask::GlideAt(0.5)));
        let half = pe.frame(9_000_016, true).sepia.expect("сепия");
        assert!((half.1 - (night.1 + 0.08) / 2.0).abs() < 1e-3, "{} {}", half.1, night.1);
        assert!(pe.ask(&Ask::GlideAt(1.0)));
        let day = pe.frame(9_000_032, true).sepia.expect("сепия");
        assert!((day.1 - 0.08).abs() < 1e-6);
    }

    /// №54: от выключенных блума и сепии к восходу r3m2. Настройки берутся у восхода, растёт доля эффекта.
    #[test]
    fn weather_glide_from_off_pass() {
        let root = crate::game::Game::locate(None).expect("папка игры");
        let mut pe = PostEffects::load(&root);
        pe.set_clock(0);
        pe.ask(&Ask::Reload);
        assert!(pe.frame(10, true).bloom.is_none() && pe.frame(10, true).sepia.is_none());
        pe.set_clock(1000);
        assert!(pe.ask(&weather_glide("wr3m2_rise", 30.0)));
        for ms in [1_500, 8_000, 16_000, 24_000, 30_900] {
            let f = pe.frame(ms, true);
            let b = f.bloom.expect("блум идёт весь переход");
            assert!(b.intensity == 0.0 && b.threshold == 0.0 && b.width == 0.0 && b.orig == 1.0, "{ms}: {} {} {} {}", b.intensity, b.threshold, b.width, b.orig);
            assert!((b.blur - 0.19).abs() < 1e-6);
            assert!((b.weight - (ms - 1000) as f32 / 30_000.0).abs() < 1e-6);
            let (color, share) = f.sepia.expect("сепия идёт весь переход");
            assert!((color[1] - 0.69).abs() < 1e-6 && share <= 0.14 + 1e-6, "{ms}: {color:?} {share}");
        }
        assert!(pe.frame(31_500, true).bloom.is_some_and(|b| (b.blur - 0.19).abs() < 1e-6));
    }

    #[test]
    fn bloom_glide_keeps_the_active_preset() {
        let mut p = PostEffects::from_text(r#"<Effects>
            <Model Name="On"><Unit VarName="Bloom" InitVal="1"/>
                <Unit VarName="BloomOrigTerm" InitVal="0.13"/>
                <Unit VarName="BloomThreshold" InitVal="0.38"/>
            </Model>
            <Model Name="Off"><Unit VarName="Bloom" InitVal="0"/>
                <Unit VarName="BloomOrigTerm" InitVal="0"/>
                <Unit VarName="BloomThreshold" InitVal="0"/>
            </Model>
            <Sequence Name="On"><Unit Name="On"/></Sequence>
            <Sequence Name="Off"><Unit Name="Off"/></Sequence>
        </Effects>"#);
        for (from, to, weight) in [("Off", "On", 0.75), ("On", "Off", 0.25)] {
            for ask in weather(from) {
                p.ask(&ask);
            }
            assert!(p.ask(&Ask::Glide(to.into(), u32::MAX)));
            assert!(p.ask(&Ask::GlideAt(0.75)));
            let bloom = p.frame(0, true).bloom.unwrap();
            assert_eq!((bloom.weight, bloom.orig, bloom.threshold), (weight, 0.13, 0.38));
            assert!(p.ask(&Ask::GlideAt(1.0)));
            assert_eq!(p.frame(0, true).bloom.map(|b| b.weight), (to == "On").then_some(1.0));
        }
    }

    #[test]
    fn color_byte_wraps_like_original() {
        assert_eq!(color_byte(1.0), 1.0);
        assert_eq!(color_byte(1.2), 50.0 / 255.0);
        assert_eq!(color_byte(-0.004), 1.0);
    }

    /// Урон: без обидчика больше 5 — `DamageStatic`; от врага до 100 копится и раз в 10 кадров больше 40 —
    /// `DamageIntegrated`; больше 100 — по виду.
    #[test]
    fn damage_watch_picks_sequences() {
        let mut w = DamageWatch::default();
        let mut asks = Vec::new();
        w.frame([(0, crate::vehicle::BLAST, 7.5, false), (1, crate::vehicle::WATER, 3.0, false), (2, crate::vehicle::PIERCING, 30.0, true)].into_iter(), &mut asks);
        assert_eq!(asks, vec![Ask::Add("DamageStatic".into(), 7.0)]);
        asks.clear();
        w.frame([(3, crate::vehicle::PIERCING, 20.0, true), (4, crate::vehicle::ENERGY, 150.0, true)].into_iter(), &mut asks);
        assert_eq!(asks, vec![Ask::Add("DamageEnergy".into(), 150.0)]);
        asks.clear();
        for _ in 0..8 {
            w.frame(std::iter::empty(), &mut asks);
        }
        assert_eq!(asks, vec![Ask::Add("DamageIntegrated".into(), 53.0)]);
    }

    /// №33: удары всех видов вперемешку — с перекрытием, перезапуском с середины, разной силой, поверх затемнения меню —
    /// после затишья все переменные возвращаются к началу, ничего не идёт и никто ничего не держит. Раньше один флаг
    /// сохранения на переменную: удар без обидчика поверх пробития оставлял двоение навсегда.
    #[test]
    fn overlapping_damage_always_settles() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        if !root.join("data/PostEffects.xml").exists() {
            return;
        }
        const SEQS: [&str; 6] = ["DamageStatic", "DamageWater", "DamageIntegrated", "DamagePiercing", "DamageBlast", "DamageEnergy"];
        let mut p = PostEffects::load(&root);
        let mut clean = PostEffects::load(&root);
        let mut seed = 12345u64;
        let mut rnd = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let mut t = 0u32;
        for round in 0..400 {
            let menu = rnd(5) == 0;
            for _ in 0..1 + rnd(6) {
                if menu && rnd(3) == 0 {
                    for a in fade_in() {
                        p.ask(&a);
                    }
                }
                let name = SEQS[rnd(SEQS.len() as u64) as usize];
                p.ask(&Ask::Add(name.into(), 1.0 + rnd(400) as f32));
                for _ in 0..rnd(90) {
                    t += 16;
                    p.frame(t, true);
                }
            }
            if menu {
                for a in fade_out() {
                    p.ask(&a);
                }
            }
            for _ in 0..1500 {
                t += 16;
                p.frame(t, true);
            }
            assert!(p.running().is_empty(), "круг {round}: идут {:?}", p.running());
            // Видно то же, что без всяких эффектов. Переменные — исходные, кроме хвостов меню оригинала, которых не
            // видно: `OldFilmOff` гасит плёнку (`Film` 0), а её силу и сдвиг не трогает.
            t += 16;
            assert_eq!(p.frame(t, true), clean.frame(t, true), "круг {round}: кадр не вернулся");
            for (i, v) in p.vars.iter().enumerate() {
                let want = VARS.get(i).map_or(1.0, |x| x.1);
                if ![FILM_INTENSITY, FILM_SPEED, FILM_SHIFT, FILM_FRAME_VIS].contains(&i) {
                    assert!((v[VALUE] - want).abs() < 1e-4, "круг {round}: {} = {}, а не {want}", VARS.get(i).map_or("FilmFrameVis", |x| x.0), v[VALUE]);
                }
            }
            assert!(p.scopes.iter().all(Vec::is_empty), "круг {round}: удары держат {:?}", p.scopes);
        }
    }

    /// Файл игры читается целиком: все последовательности находят свои модели.
    #[test]
    fn game_file_loads() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        if !root.join("data/PostEffects.xml").exists() {
            return;
        }
        let mut p = PostEffects::load(&root);
        assert!(p.sequences.len() > 90, "последовательностей {}", p.sequences.len());
        assert!(p.ask(&Ask::Add("Dead".into(), 0.0)));
        let mut t = 0;
        let mut film = false;
        while t < 30_000 {
            t += 16;
            film |= p.frame(t, true).film.is_some();
        }
        let f = p.frame(t + 16, true);
        assert!(film, "гибель показывает плёнку");
        assert_eq!(f.mask, Some([1.0; 4]), "гибель кончается белым листом");
    }

    #[test]
    fn death_screen_keeps_film_without_rolling_or_white_mask() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        if !root.join("data/PostEffects.xml").exists() {
            return;
        }
        let mut post = PostEffects::load(&root);
        assert!(post.ask(&Ask::Add("Dead".into(), 0.0)));
        for now in (16..60_000).step_by(16) {
            let frame = post.game_frame(now, true, true);
            assert!(frame.film.is_none_or(|film| film.shift == 0.0));
            assert_ne!(frame.mask, Some([1.0; 4]));
        }
        let frame = post.game_frame(60_000, true, true);
        assert!(frame.film.is_some());
        assert!(frame.sepia_film.1 > 0.0);
        assert!(post.running().is_empty());
    }
}
