//! Интерфейс (`m3d::ui` оригинала: `Wnd`, `WndStation`, `GfxServer`). Окна — дерево из XML-заготовок
//! (`<Prefabs><Node name class org …>`), координаты ребёнка — от родителя, всё в пространстве
//! интерфейса (`layout`: 1920×1080 у CR из `dialogs_16_9`, 1024×768 у оригинала из `dialogs`), которое
//! растягивается на экран. Рисуется
//! как `WndStation::DispatchPaint`: окно, потом его дети с последнего к первому (первый — сверху),
//! обрезанные по родителю. Фон окна — `backimage`, у `ImageWnd` — `image`; цвет окна, меньший
//! 0xFF при нулевой альфе, — номер цвета схемы (`uiSchema2.xml`).
//!
//! Здесь — окна и их рисование списком спрайтов; что показывать и как обновлять окна игры —
//! `ui::hud`.

pub mod bar;
pub mod cinema;
pub mod combo;
pub mod garage;
pub mod help;
pub mod hud;
pub mod inventory;
pub mod iteminfo;
pub mod journal;
pub mod layout;
pub mod map;
pub mod menu;
pub mod model;
pub mod vehicle;
pub mod msgbox;
pub mod shop;
pub mod slots;
pub mod scroll;
pub mod splash;
pub mod text;

use crate::formats::xml;
use crate::game::Game;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Стили окна (`ui.h`).
pub const WS_NODRAW: u32 = 1;
pub const WS_DISABLE: u32 = 2;
pub const WS_NOFRAME: u32 = 64;
pub const WS_IS_VISIBLE: u32 = 512;
pub const WS_GRAYED: u32 = 0x80000;

/// Ширина обычной рамки (`m_barUsedWidth`) по имени панели — из `frames.xml`, общая для всех интерфейсов.
static PANE_BARS: std::sync::OnceLock<HashMap<String, f32>> = std::sync::OnceLock::new();

/// Прямоугольник: левый верх и размер.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }

    fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    /// Пересечение (`BoundsBase::Intersect`).
    fn intersect(&self, o: &Rect) -> Rect {
        let (x0, y0) = (self.x.max(o.x), self.y.max(o.y));
        let (x1, y1) = ((self.x + self.w).min(o.x + o.w), (self.y + self.h).min(o.y + o.h));
        Rect { x: x0, y: y0, w: (x1 - x0).max(0.0), h: (y1 - y0).max(0.0) }
    }
}

/// Спрайт интерфейса: прямоугольник экрана интерфейса, текстура (`None` — белая), координаты в
/// текстуре и цвет ARGB, на который она умножается.
#[derive(Clone, Debug)]
pub struct Sprite {
    pub texture: Option<PathBuf>,
    pub rect: Rect,
    pub uv: [f32; 4],
    pub color: u32,
    /// Повёрнутый спрайт (`PutSpriteRelRot`): углы вместо `rect` — левый верхний, правый верхний,
    /// правый нижний, левый нижний.
    pub quad: Option<[[f32; 2]; 4]>,
}

/// Полоса прогресса (`ProgressBarWnd`).
#[derive(Clone, Debug)]
pub struct Progress {
    pub min: f32,
    pub max: f32,
    pub cur: f32,
    pub steps: i32,
    /// 0 — сверху вниз, 1 — снизу вверх, 2 — слева направо, 3 — справа налево.
    pub orientation: i32,
    pub texture: Option<PathBuf>,
    pub color: u32,
    /// 0 — растянуть, 1 — обрезать по заполнению, 2 — повторять.
    pub texture_style: i32,
}

impl Progress {
    fn horizontal(&self) -> bool {
        self.orientation == 2 || self.orientation == 3
    }

    fn inversed(&self) -> bool {
        self.orientation == 3 || self.orientation == 1
    }

    pub fn set_max(&mut self, max: f32) {
        self.max = max;
        self.cur = self.cur.max(self.min).min(self.max);
    }

    pub fn set_cur(&mut self, cur: f32) {
        self.cur = cur.max(self.min).min(self.max);
    }

    /// `GetCurNumOfSteps`: значение чуть выше нуля даёт один шаг; округление к ближайшему.
    fn cur_steps(&self) -> i32 {
        if self.min == self.max {
            return 0;
        }
        let f = (self.cur - self.min) / ((self.max - self.min) / self.steps as f32);
        if f <= 0.001 {
            return 0;
        }
        (f.round_ties_even() as i32).max(1)
    }

    /// Заполненная часть (`GetBarRect`) в клиентской части `client` и координаты текстуры
    /// (`CalcTexCoordinates`); `tex_len` — длина текстуры вдоль полосы, точек.
    fn bar(&self, client: Rect, tex_len: f32) -> (Rect, [f32; 4]) {
        let len = if self.horizontal() { client.w } else { client.h };
        let value = if self.steps > 1 {
            len / self.steps as f32 * self.cur_steps() as f32
        } else if self.min != self.max {
            ((self.cur - self.min) / (self.max - self.min)).clamp(0.0, 1.0) * len
        } else {
            0.0
        };
        let mut r = client;
        let inv = self.inversed();
        if self.horizontal() {
            if inv {
                r.x = r.w - value;
            }
            r.w = value;
        } else {
            if inv {
                r.y = r.h - value;
            }
            r.h = value;
        }
        let mut uv = [0.0, 0.0, 1.0, 1.0];
        let bar_len = if self.horizontal() { r.w } else { r.h };
        let end = match self.texture_style {
            1 if self.steps > 1 => self.cur_steps() as f32 / self.steps as f32,
            1 => (self.cur - self.min) / (self.max - self.min),
            2 if self.steps > 1 => self.cur_steps() as f32,
            2 => bar_len / tex_len.max(1.0),
            _ => 1.0,
        };
        let (s, e) = if inv { (1.0 - end, 1.0) } else { (0.0, end) };
        if self.horizontal() {
            (uv[0], uv[2]) = (s, e);
        } else {
            (uv[1], uv[3]) = (s, e);
        }
        (r, uv)
    }
}

/// Окно (`Wnd` и его классы).
#[derive(Clone, Debug)]
pub struct Wnd {
    pub name: String,
    pub class: String,
    pub bounds: Rect,
    pub style: u32,
    /// `wndColor`, `textColor`.
    pub color: u32,
    pub text_color: u32,
    pub caption: String,
    /// Подсказка (`tip`, `PROP_WND_TOOLTIP`): `^id^` подставляются при показе (`InitializeStringUsingIds`).
    pub tip: String,
    pub font: i32,
    pub format: i32,
    /// Панель окна (`paneName`) и что от неё рисовать (`paneFlags`: 1 — фон, 2 — полосы, 4 — углы).
    pub pane: String,
    pub pane_flags: i32,
    pub client_edges: [f32; 4],
    /// Фон (`backimage`) и картинка `ImageWnd` (`image`), путь от корня игры.
    pub back: Option<PathBuf>,
    pub image: Option<PathBuf>,
    /// Прочие атрибуты узла — их читают окна своих классов.
    pub attrs: HashMap<String, String>,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    /// Куда уехало окно анимацией показа или скрытия (пока без анимаций — на месте).
    pub offset: (f32, f32),
    /// Анимации показа и скрытия (`AnimationOnShow`, `AnimationOnHide`).
    pub show_anim: Option<Anim>,
    pub hide_anim: Option<Anim>,
    pub progress: Option<Progress>,
    /// Модель окна на этот кадр (`ModelWnd`): ставит `model::ModelWnd::tick`.
    pub model: Option<model::WndModel>,
}

/// Подсказка (`m_toolTipTimeOut`, `m_toolTipWnd`): окно под курсором, сколько ещё ждать или держать (мс),
/// показанное окно подсказки (рамка, строки текста).
struct Tooltip {
    wnd: usize,
    /// Часть окна из `Ui::tip_areas` (у оригинала — своё дочернее окно с подсказкой, у нас рисунок окна).
    area: Option<usize>,
    timer: f32,
    shown: Option<(Rect, Vec<text::Line>)>,
}

/// Отступы окна подсказки (`CreateTooltipWnd`: `SetClientEdges(12, 8, 12, 8)`), ширина переноса, цвет.
const TIP_EDGE: (f32, f32) = (12.0, 8.0);
const TIP_WRAP: f32 = 300.0;
const TIP_COLOR: u32 = 0xFF40_4040;

/// `Cursor::Create(scriptName)`: ини-файл курсора (`FACE`, `SIZE_X/Y`, `SPOT_X/Y`) и аппаратный ли курсор
/// (`r_dxcursor`, у оригинала по умолчанию — да).
fn load_cursor(game: &Game) -> Option<(PathBuf, (f32, f32), (f32, f32), bool)> {
    let doc = xml::load(&game.root.join("data/cursors/default.cursor")).ok()?;
    let sec = doc.children_named("Section").find(|s| s.attr("name") == Some("CURSOR"))?;
    let key = |k: &str| sec.children_named("Key").find(|e| e.attr("name") == Some(k)).map(|e| e.text.trim().to_string());
    let num = |k: &str| key(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    let face = game_path(game, &key("FACE")?)?;
    let dx = game.config_str("r_dxcursor").map_or(true, |v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "yes" | "1"));
    Some((face, (num("SIZE_X"), num("SIZE_Y")), (num("SPOT_X"), num("SPOT_Y")), dx))
}

/// Фон панели (`BackGround`): текстура и повторяется ли она по ширине и высоте (иначе растянута).
pub struct Background {
    name: String,
    texture: Option<PathBuf>,
    repeat: (bool, bool),
}

/// Рамка панели (`Frame`): полосы слева, сверху, справа, снизу и углы (лево-верх, право-верх,
/// лево-низ, право-низ); толщина полос, размер углов, повторяются ли полосы.
pub struct Frame {
    name: String,
    textures: [Option<PathBuf>; 8],
    bar_width: f32,
    /// Сколько полосы заходит на окно (`m_barUsedWidth`: ширина × `barUsedWidthRatio`).
    bar_used: f32,
    corner: f32,
    bar_repeat: bool,
}

/// Панель (`Pane`): фон и рамка для состояний окна (обычное, нажатое, под мышью, выключенное);
/// `inner_bg` — фон не заходит под рамку.
pub struct Pane {
    bg: [Option<usize>; 4],
    frame: [Option<usize>; 4],
    inner_bg: bool,
}

/// Анимация окна (`Wnd::AnimationInfo`): включена ли, откуда и куда едет окно (место в родителе).
#[derive(Clone, Debug)]
pub struct Anim {
    pub enabled: bool,
    /// Вид (`AnimationType`): 0 — `USER` (точки из атрибутов), 1…16 — `TO_LEFT`, `TO_BEYOND_LEFT`, `TO_RIGHT`, … по
    /// порядку оригинала; −1 — неизвестный (анимации нет).
    pub kind: i32,
    pub start: (f32, f32),
    pub end: (f32, f32),
    pub speed: f32,
    pub accel: f32,
    pub delay: f32,
    /// Звук движения (`soundMoveEnabled`, `soundMoveName`; по умолчанию `CONTROL_SOUND_ANIMATION_MOVE_DEFAULT`) и звук
    /// остановки (`soundStopEnabled`, `soundStopName`; по умолчанию `CONTROL_SOUND_ANIMATION_STOP_DEFAULT`).
    pub sound_move: Option<String>,
    pub sound_stop: Option<String>,
}

/// Просьба интерфейса к звуку (`GfxServer::PlayControlSound`, `StopChannel`): канал — свой номер интерфейса, окно
/// игры сопоставляет его с каналом звука.
#[derive(Clone, Debug, PartialEq)]
pub enum UiSound {
    /// Звук схемы по имени (`SoundInfo` в `uiSchema2.xml`); `looped` — вместо своего `Looped`.
    Control { key: u64, name: String, looped: Option<bool> },
    /// Файл двумерным звуком (`PlaySound2D`).
    File { key: u64, path: String, looped: bool },
    Stop(u64),
}

/// Классы кнопок (`ButtonWnd` и наследники): щелчок по ним звучит (`ButtonWnd::OnMouseButton0`).
const BUTTON_CLASSES: [&str; 17] = [
    "ButtonWnd", "CheckWnd", "GlyphButton", "MotherPanelTabButton", "WareItem", "WeaponGroupButton", "KeySetButton", "SaveButton", "OptionTabButton",
    "CheckButton", "NavPointButton", "QuestStatusBtn", "ReputationButton", "SaveSellButton", "StatsButton", "BuildingButton", "PlayerReplyButton",
];

/// Виды анимации окна по порядку `AnimationType` (с `USER`).
const ANIM_KINDS: [&str; 17] = [
    "USER", "TO_LEFT", "TO_BEYOND_LEFT", "TO_RIGHT", "TO_BEYOND_RIGHT", "TO_TOP", "TO_BEYOND_TOP", "TO_BOTTOM", "TO_BEYOND_BOTTOM", "TO_LEFTTOP", "TO_BEYOND_LEFTTOP", "TO_LEFTBOTTOM",
    "TO_BEYOND_LEFTBOTTOM", "TO_RIGHTTOP", "TO_BEYOND_RIGHTTOP", "TO_RIGHTBOTTOM", "TO_BEYOND_RIGHTBOTTOM",
];

/// Идущая анимация окна (`m_currentAnimation`): откуда, куда, скорость, ускорение, задержка, сколько прошло; у
/// скрытия окно по концу отцепляется (`m_bSuspendedUnlink`).
#[derive(Clone, Debug)]
struct Running {
    start: (f32, f32),
    end: (f32, f32),
    speed: f32,
    accel: f32,
    delay: f32,
    elapsed: f32,
    hide: bool,
    /// Канал звука движения и звук остановки.
    move_sound: Option<u64>,
    stop_sound: Option<String>,
}

impl Anim {
    fn read(e: &xml::Element) -> Anim {
        let num = |k: &str| e.attr(k).and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(0.0);
        let pt = |k: &str| {
            let v: Vec<f32> = e.attr(k).unwrap_or("").split_whitespace().filter_map(|t| t.parse().ok()).collect();
            (v.first().copied().unwrap_or(0.0), v.get(1).copied().unwrap_or(0.0))
        };
        let kind = ANIM_KINDS.iter().position(|&k| Some(k) == e.attr("animationType").map(str::trim)).map_or(-1, |i| i as i32);
        let sound = |on: &str, name: &str, default: &str| (num(on) != 0.0).then(|| e.attr(name).map(str::trim).filter(|v| !v.is_empty()).unwrap_or(default).to_string());
        Anim {
            enabled: num("animationEnabled") != 0.0,
            kind,
            start: pt("animationStartPt"),
            end: pt("animationEndPt"),
            speed: num("animationSpeed"),
            accel: num("animationAccel"),
            delay: num("animationDelayTime"),
            sound_move: sound("soundMoveEnabled", "soundMoveName", "CONTROL_SOUND_ANIMATION_MOVE_DEFAULT"),
            sound_stop: sound("soundStopEnabled", "soundStopName", "CONTROL_SOUND_ANIMATION_STOP_DEFAULT"),
        }
    }

    /// `AnimationInfo::CanAnimate`.
    pub fn can_animate(&self) -> bool {
        self.enabled && self.kind >= 0
    }
}

impl Wnd {
    pub fn visible(&self) -> bool {
        self.style & WS_IS_VISIBLE != 0
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(String::as_str)
    }

    /// Ширина рамки (`Wnd::GetFrameWidth`): `m_barUsedWidth` обычной рамки панели, если рамка рисуется — нет
    /// `WS_NOFRAME`, во флагах панели есть полосы, нет картинки фона.
    pub fn frame_width(&self) -> f32 {
        if self.style & WS_NOFRAME != 0 || self.pane_flags & 2 == 0 || self.back.is_some() {
            return 0.0;
        }
        PANE_BARS.get().and_then(|m| m.get(&self.pane)).copied().unwrap_or(0.0)
    }

    /// Клиентская часть (`GetClientBounds`): окно внутри рамки и без краёв.
    pub fn client(&self) -> Rect {
        let e = self.client_edges;
        let f = self.frame_width();
        let (mut x, mut y, mut w, mut h) = (e[0] + f, e[1] + f, self.bounds.w - 2.0 * f - (e[0] + e[2]), self.bounds.h - 2.0 * f - (e[1] + e[3]));
        // Слишком маленькое для своих краёв окно сжимается в середину (в координатах родителя,
        // как в оригинале).
        if w < 0.0 {
            (x, w) = (self.bounds.x + self.bounds.w * 0.5, 0.0);
        }
        if h < 0.0 {
            (y, h) = (self.bounds.y + self.bounds.h * 0.5, 0.0);
        }
        Rect { x, y, w, h }
    }
}

/// Путь файла игры из записи интерфейса (`data\if\...`).
pub fn game_path(game: &Game, name: &str) -> Option<PathBuf> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let path = game.root.join(name.replace('\\', "/"));
    Some(path)
}

/// `std::stoul(…, 16)`.
fn color(text: &str) -> Option<u32> {
    u32::from_str_radix(text.trim(), 16).ok()
}

/// `strToBounds`: «x y w h».
fn bounds(text: &str) -> Rect {
    let v: Vec<f32> = text.split_whitespace().filter_map(|t| t.parse().ok()).collect();
    match v.as_slice() {
        [x, y, w, h, ..] => Rect::new(*x, *y, *w, *h),
        _ => Rect::default(),
    }
}

/// Интерфейс: станция окон (`WndStation`) — корень на весь экран интерфейса.
pub struct Ui {
    pub wnds: Vec<Wnd>,
    /// Мышь над интерфейсом и кнопка, на которой она нажата (`ButtonWnd`: состояния «наведена», «нажата»).
    pointer: Option<(f32, f32)>,
    pressed_button: Option<usize>,
    /// Модальное окно станции (`WndStation::m_modalWnd`): пока оно есть, мышь — наведение, нажатие, щелчок — видит только
    /// его и его потомков. Иначе кнопки главного меню под открытыми настройками подсвечивались и нажимались.
    pub modal: Option<usize>,
    /// Подсказка под курсором (`Wnd::OnTick`, `CreateTooltipWnd`).
    tooltip: Option<Tooltip>,
    /// Подсказки частей окна, которые у оригинала — свои дочерние окна с `PROP_WND_TOOLTIP`, а у нас рисуются самим
    /// окном (метки квестов на карте — `NavPointMarkWnd`): окно, прямоугольник от его левого верхнего угла, текст.
    /// Ставит владелец рисунка; курсор над частью — подсказка части вместо подсказки окна.
    pub tip_areas: Vec<(usize, Rect, String)>,
    /// Курсор интерфейса (`data\\cursors\\default.cursor`): картинка, размер, горячая точка, аппаратный ли.
    pub cursor: Option<(PathBuf, (f32, f32), (f32, f32), bool)>,
    /// Иконки по имени (`InterfaceManager::GetIcoByName`, `uiicons.xml`).
    /// Рамки-панели окон (`ui_pathToFrames`): панели по имени, их фоны и рамки.
    pub panes: HashMap<String, Pane>,
    pub backgrounds: Vec<Background>,
    pub frames: Vec<Frame>,
    /// Иконки по имени: `file` и `file1`.
    pub icons: HashMap<String, [Option<PathBuf>; 2]>,
    /// Шрифты (`fonts.xml`) и строки по `id` (`UiStrings.xml` и строки карты).
    pub fonts: Vec<text::Font>,
    pub strings: HashMap<String, String>,
    /// Полные имена объектов карты (`object_names.xml`) и прототипов (`model_names.xml`).
    pub object_names: HashMap<String, String>,
    pub model_names: HashMap<String, String>,
    /// Форма имени прототипа (`locForm` в `model_names.xml`): какую форму аффикса ставить перед ним.
    pub model_forms: HashMap<String, u32>,
    /// Клавиши импульсов режима игры (`GetKeysForImpulse`) — для `%m` в строках.
    pub impulse_keys: HashMap<String, Vec<Vec<String>>>,
    /// Размеры текстур (для полос с повтором).
    pub texture_sizes: std::cell::RefCell<HashMap<PathBuf, (f32, f32)>>,
    pub root: usize,
    pub width: f32,
    pub height: f32,
    /// Цвета схемы (`m_colors`): обычный, выбранный, под мышью, выключенное окно, выключенный и
    /// обычный текст.
    colors: [u32; 6],
    /// Идущие анимации окон и их места без анимации (`m_baseOrigin`).
    running: HashMap<usize, Running>,
    base: HashMap<usize, (f32, f32)>,
    /// Потомок закончил скрытие, но ещё прикреплён к уезжающему окну.
    hidden_by_animation: HashSet<usize>,
    /// Окна, уезжающие анимацией скрытия и ждущие отцепления (`m_bSuspendedUnlink`).
    suspended: std::collections::HashSet<usize>,
    /// Анимации показа и скрытия «сразу» (`SetOnShowAnimationImmediate`, `SetOnHideAnimationImmediate`).
    immediate_show: std::collections::HashSet<usize>,
    immediate_hide: std::collections::HashSet<usize>,
    /// Просьбы к звуку с прошлого раза и следующий свой номер канала.
    pub sounds: Vec<UiSound>,
    next_sound: u64,
}

impl Ui {
    /// Станция и схема (`GfxServer::SetSchema`).
    pub fn new(game: &Game, level: &str, width: f32, height: f32) -> Self {
        let mut colors = [0x9080_8080, 0x90F0_F0F0, 0x90A0_A0A0, 0x8080_8080, 0xFF7F_7F7F, 0xFFFF_FFFF];
        if let Some(schema) = xml::load(&game.root.join("data/if/frames/uiSchema2.xml")).ok().and_then(|r| r.child("schema").cloned()) {
            // Цвет, которого нет в схеме, становится 0 (`SafeClrAttrib` в обнулённую переменную).
            for (i, name) in ["clrDefault", "clrSelected", "clrMouseover", "clrWndDisable", "clrTextDisable", "clrTextDefault"].iter().enumerate() {
                colors[i] = schema.attr(name).and_then(color).unwrap_or(0);
            }
        }
        let root = Wnd {
            name: "WndStation".into(),
            class: "WndStation".into(),
            bounds: Rect::new(0.0, 0.0, width, height),
            style: WS_IS_VISIBLE | WS_NODRAW,
            color: 0,
            text_color: 0,
            caption: String::new(),
            tip: String::new(),
            font: 0,
            format: text::TF_LEFT,
            pane: "defaultWnd".to_string(),
            pane_flags: 0,
            client_edges: [0.0; 4],
            back: None,
            image: None,
            attrs: HashMap::new(),
            parent: None,
            children: Vec::new(),
            offset: (0.0, 0.0),
            show_anim: None,
            hide_anim: None,
            progress: None,
            model: None,
        };
        model::register(game);
        let mut ui = Ui { pointer: None, pressed_button: None, modal: None, tooltip: None, tip_areas: Vec::new(), cursor: load_cursor(game), wnds: vec![root], icons: load_icons(game, level), panes: HashMap::new(), backgrounds: Vec::new(), frames: Vec::new(), fonts: text::load_fonts(game), strings: load_strings(game, level), object_names: load_names(&crate::level::map_file(&game.root.join("data/maps").join(level), "object_names.xml"), "Object", "Name", "FullName"), model_names: load_names(&game.root.join("data/if/diz/model_names.xml"), "Item", "id", "value"), model_forms: load_forms(&game.root.join("data/if/diz/model_names.xml")), impulse_keys: impulse_keys(game), texture_sizes: Default::default(), root: 0, width, height, colors, running: HashMap::new(), base: HashMap::new(), hidden_by_animation: Default::default(), suspended: Default::default(), immediate_show: Default::default(), immediate_hide: Default::default(), sounds: Vec::new(), next_sound: 1 };
        ui.load_frames(game);
        ui
    }

    /// Строка по `id` (`GetStringByStringId`); нет такой — пустая.
    pub fn string(&self, id: &str) -> String {
        self.strings.get(id).or_else(|| self.strings.get(&id.to_ascii_lowercase())).cloned().unwrap_or_default()
    }

    /// `^id^` в подписи — строка с этим `id` (`InitializeStringUsingIds`). В оригинале позиция
    /// второй и следующих меток считается от места поиска, а берётся как от начала строки, так что
    /// они портятся; так и здесь.
    pub fn init_string(&self, src: &str) -> String {
        let s: Vec<char> = src.chars().collect();
        let find = |from: usize| s.get(from..).and_then(|t| t.iter().position(|&c| c == '^'));
        let mut out = String::new();
        let mut pos = 0usize;
        loop {
            let Some(pos1) = find(pos) else {
                out.extend(s.get(pos..).unwrap_or(&[]));
                break;
            };
            let id_start = pos1 + 1;
            let Some(id_len) = find(id_start) else {
                out.extend(s.get(pos..).unwrap_or(&[]));
                break;
            };
            let id: String = s.get(id_start..(id_start + id_len).min(s.len())).unwrap_or(&[]).iter().collect();
            out.extend(s.get(pos..pos1.max(pos)).unwrap_or(&[]));
            out.push_str(&self.string(&id));
            pos = pos1 + id_len + 2;
            if pos >= s.len() {
                break;
            }
        }
        out
    }

    /// Подстановка параметров (`StringParser::FormatString`): `%<n><тип>` — параметр `n` по типу:
    /// `d` — число, `s` — строка, `b`/`l` — строка по `id`, `n` — имя объекта, `p` — имя прототипа;
    /// заменяется только первое вхождение каждого номера.
    pub fn format(&self, text: &str, params: &[crate::script::MsgParam]) -> String {
        use crate::script::MsgParam;
        let mut out = text.to_string();
        for (i, p) in params.iter().enumerate() {
            let point = format!("%{}", i + 1);
            let Some(pos) = out.find(&point) else { continue };
            let after = pos + point.len();
            let kind = out[after..].chars().next().unwrap_or(' ');
            let end = after + kind.len_utf8().min(out.len() - after);
            let mismatch = || match p {
                MsgParam::Num(n) => format!("PARAM_MISMATCH_{n}"),
                MsgParam::Str(s) | MsgParam::Proto(s) | MsgParam::Dyn(s, _) => format!("PARAM_MISMATCH_{s}"),
                MsgParam::Obj(o) => format!("PARAM_MISMATCH_{o}"),
            };
            let insert = match (kind, p) {
                ('d', MsgParam::Num(n)) => n.to_string(),
                ('s', MsgParam::Str(s)) => s.clone(),
                ('s', MsgParam::Dyn(s, inner)) => self.format(s, inner),
                // Имя предмета (`GetFullDescriptionWithAffixes`): полное имя прототипа с заглавной.
                ('s', MsgParam::Proto(s)) => {
                    let name = self.model_names.get(&s.to_ascii_lowercase()).cloned().unwrap_or_default();
                    let mut c = name.chars();
                    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
                }
                // Клавиши действия (`GetKeysForImpulse`): «"I", "E"», сочетание — через « + ».
                ('m', MsgParam::Str(s)) => {
                    let keys = self.impulse_keys.get(s).cloned().unwrap_or_default();
                    let text = keys.iter().map(|set| set.iter().map(|k| format!("\"{}\"", self.string(k))).collect::<Vec<_>>().join(" + ")).collect::<Vec<_>>().join(", ");
                    if text.is_empty() { String::from("VALUE_NOT_FOUND_") } else { text }
                }
                ('b', MsgParam::Str(s)) => Some(self.string(s)).filter(|v| !v.is_empty()).unwrap_or_else(|| format!("VALUE_NOT_FOUND_{s}")),
                ('l', MsgParam::Str(s)) => self.string(s),
                ('n', MsgParam::Str(s)) => self.object_names.get(&s.to_ascii_lowercase()).cloned().unwrap_or_else(|| format!("VALUE_NOT_FOUND_{s}")),
                ('p', MsgParam::Str(s)) => self.model_names.get(&s.to_ascii_lowercase()).cloned().unwrap_or_else(|| format!("VALUE_NOT_FOUND_{s}")),
                // Числовых имён (`o` — объект по номеру, `i` — прототип по номеру) интерфейсу пока
                // взять негде.
                ('o', MsgParam::Num(n)) => format!("OBJECT_NOT_FOUND_{n}"),
                ('i', MsgParam::Num(_)) => String::from("VALUE_NOT_FOUND_"),
                ('d' | 's' | 'b' | 'l' | 'n' | 'p' | 'o' | 'i' | 'm', _) => mismatch(),
                _ => out[pos..end].to_string(),
            };
            out = format!("{}{}{}", &out[..pos], insert, &out[end..]);
        }
        out
    }

    /// Клавиши импульса (`GetKeysForImpulse`): «"I", "E"», сочетание — через « + ».
    pub fn impulse_keys_text(&self, impulse: &str) -> String {
        let keys = self.impulse_keys.get(impulse).cloned().unwrap_or_default();
        keys.iter().map(|set| set.iter().map(|k| format!("\"{}\"", self.string(k))).collect::<Vec<_>>().join(" + ")).collect::<Vec<_>>().join(", ")
    }

    /// Подсказка кнопки действия (`CreateTooltipForImpulse`): «Клавиши: …».
    pub fn impulse_tip(&self, impulse: &str) -> String {
        format!("{}: {}", self.string("KeySet"), self.impulse_keys_text(impulse))
    }

    /// Иконка по имени.
    pub fn icon(&self, name: &str) -> Option<PathBuf> {
        self.icon_at(name, 0)
    }

    /// Иконка по имени и номеру файла (`GetIcoByName(name, mode)`): 0 — `file`, 1 — `file1`.
    /// Имя — с учётом регистра, как у оригинала; нет такого — то же имя в другом регистре (имена, которые движок
    /// составляет сам).
    pub fn icon_at(&self, name: &str, mode: usize) -> Option<PathBuf> {
        let icon = self.icons.get(name).or_else(|| self.icons.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v));
        icon.and_then(|i| i.get(mode).cloned().flatten())
    }

    /// Новое окно класса `class` по образцу (`CreateChildFromPattern`): свойства образца, без
    /// детей; встаёт в начало детей `parent` — поверх остальных.
    pub fn clone_under(&mut self, pattern: usize, class: &str, parent: usize) -> usize {
        let mut w = self.wnds[pattern].clone();
        w.class = class.to_string();
        w.children = Vec::new();
        let id = self.add(w, parent);
        self.move_first(parent, id);
        id
    }

    /// Новое окно в конце детей `parent` (`AddChild`).
    pub fn add(&mut self, mut wnd: Wnd, parent: usize) -> usize {
        let id = self.wnds.len();
        wnd.parent = Some(parent);
        self.wnds.push(wnd);
        self.wnds[parent].children.push(id);
        id
    }

    /// Убрать окно из детей родителя (`RemoveChild`); само окно остаётся в списке, но не рисуется.
    pub fn detach(&mut self, id: usize) {
        // Отцепленное сразу (`RemoveChildForce`) — без анимации, на своём месте; уезжавшие внутри него встают на место.
        self.stop_tree(id);
        if let Some(p) = self.wnds[id].parent.take() {
            self.wnds[p].children.retain(|&c| c != id);
        }
    }

    /// Анимации окна и всех потомков кончаются на месте, ожидание отцепления снимается.
    fn stop_tree(&mut self, id: usize) {
        self.stop_anim(id);
        self.suspended.remove(&id);
        for c in self.wnds[id].children.clone() {
            self.stop_tree(c);
        }
    }

    /// `GfxServer::PlayControlSound`: свой номер канала.
    pub fn play_control(&mut self, name: &str, looped: Option<bool>) -> u64 {
        let key = self.next_sound;
        self.next_sound += 1;
        if std::env::var_os("EXM_DEBUG_UI_SOUND").is_some() {
            println!("звук интерфейса {key}: {name}{}", if looped.unwrap_or(false) { " (петля)" } else { "" });
        }
        self.sounds.push(UiSound::Control { key, name: name.to_string(), looped });
        key
    }

    /// Файл двумерным звуком (`PlaySound2D` окна): свой номер канала.
    pub fn play_file(&mut self, path: &str, looped: bool) -> u64 {
        let key = self.next_sound;
        self.next_sound += 1;
        self.sounds.push(UiSound::File { key, path: path.to_string(), looped });
        key
    }

    pub fn stop_sound(&mut self, key: u64) {
        if std::env::var_os("EXM_DEBUG_UI_SOUND").is_some() {
            println!("звук интерфейса {key}: стоп");
        }
        self.sounds.push(UiSound::Stop(key));
    }

    /// Мышь над интерфейсом (`move`, `down`, `up`…): где она и на какой кнопке нажата — для вида кнопки; при нажатии
    /// кнопка щёлкает (`click_at`).
    pub fn pointer(&mut self, x: f32, y: f32, action: &str) {
        self.pointer = Some((x, y));
        match action {
            "down" => {
                self.click_at(x, y);
                self.pressed_button = self.window_under(x, y).filter(|&id| BUTTON_CLASSES.contains(&self.wnds[id].class.as_str()));
            }
            "up" => self.pressed_button = None,
            _ => {}
        }
    }

    /// `ButtonWnd::OnMouseButton0` при нажатии: кнопка под курсором щёлкает (`CONTROL_SOUND_BUTTON_CLICK_DEFAULT`).
    pub fn click_at(&mut self, x: f32, y: f32) {
        if let Some(id) = self.window_under(x, y) {
            if BUTTON_CLASSES.contains(&self.wnds[id].class.as_str()) {
                self.play_control("CONTROL_SOUND_BUTTON_CLICK_DEFAULT", None);
            }
        }
    }

    /// Анимация окна кончается: оно встаёт на своё место (и после уже доехавшего скрытия).
    fn stop_anim(&mut self, id: usize) {
        self.hidden_by_animation.remove(&id);
        if let Some(r) = self.running.remove(&id) {
            if let Some(k) = r.move_sound {
                self.stop_sound(k);
            }
        }
        if let Some(&(x, y)) = self.base.get(&id) {
            (self.wnds[id].bounds.x, self.wnds[id].bounds.y) = (x, y);
        }
    }

    /// Окно в станции (цепочка родителей доходит до корня).
    fn in_station(&self, mut id: usize) -> bool {
        loop {
            if id == self.root {
                return true;
            }
            match self.wnds[id].parent {
                Some(p) => id = p,
                None => return false,
            }
        }
    }

    /// Окно в станции (`IsChildOf(M3D_APP)`).
    pub fn in_tree(&self, id: usize) -> bool {
        self.in_station(id)
    }

    /// `id` — потомок `under` (или он сам).
    pub fn is_under(&self, mut id: usize, under: usize) -> bool {
        loop {
            if id == under {
                return true;
            }
            match self.wnds[id].parent {
                Some(p) => id = p,
                None => return false,
            }
        }
    }

    /// `IsWindowVisibleAndNotAnimating`: окно в станции и само сейчас не едет.
    pub fn shown_still(&self, id: usize) -> bool {
        self.in_station(id) && !self.running.contains_key(&id)
    }

    /// Окно уезжает (`m_bSuspendedUnlink`): ещё на экране, но уже скрыто.
    pub fn is_hiding(&self, id: usize) -> bool {
        self.suspended.contains(&id)
    }

    /// Окно сейчас едет (`IsAnimatingNow`).
    pub fn is_animating(&self, id: usize) -> bool {
        self.running.contains_key(&id) && self.in_station(id)
    }

    /// Предок окна ждёт отцепления (`m_bSuspendedParentUnlink`).
    fn parent_suspended(&self, id: usize) -> bool {
        std::iter::successors(self.wnds[id].parent, |&p| self.wnds[p].parent).any(|p| self.suspended.contains(&p))
    }

    /// Показ или скрытие окна «сразу» (`SetOnShowAnimationImmediate`, `SetOnHideAnimationImmediate`): окно встаёт в
    /// конец анимации без хода.
    pub fn set_immediate(&mut self, id: usize, show: bool, on: bool) {
        let set = if show { &mut self.immediate_show } else { &mut self.immediate_hide };
        if on {
            set.insert(id);
        } else {
            set.remove(&id);
        }
    }

    /// Показать окно (`Wnd::AddChild`). Уезжающее окно того же родителя остаётся и едет обратно с того места, где оно
    /// сейчас (с ним — уезжавшие потомки); новое встаёт в детях (`front` — первым, поверх) и, если родитель на экране,
    /// начинает анимации показа (`OnAfterAddToWndStation`: потомки раньше родителя).
    pub fn show_animated(&mut self, parent: usize, id: usize, front: bool) {
        if self.wnds[id].parent == Some(parent) {
            if self.suspended.remove(&id) {
                self.unhide_tree(id);
            }
            if front {
                self.move_first(parent, id);
            }
            return;
        }
        if self.wnds[id].parent.is_some() {
            self.detach(id);
        }
        self.base.entry(id).or_insert((self.wnds[id].bounds.x, self.wnds[id].bounds.y));
        self.wnds[id].parent = Some(parent);
        if front {
            self.wnds[parent].children.insert(0, id);
        } else {
            self.wnds[parent].children.push(id);
        }
        if self.in_station(id) {
            self.start_tree(id);
        }
    }

    /// Уезжавшее окно возвращается: анимация показа от того места, где оно сейчас, — у него и у уезжавших потомков.
    fn unhide_tree(&mut self, id: usize) {
        for c in self.wnds[id].children.clone() {
            if !self.suspended.contains(&c) {
                self.unhide_tree(c);
            }
        }
        let hiding = self.running.get(&id).is_some_and(|r| r.hide);
        let hidden = self.hidden_by_animation.remove(&id);
        if !hiding && !hidden {
            return;
        }
        let can = self.wnds[id].show_anim.as_ref().is_some_and(|a| a.can_animate());
        if can {
            self.start_anim(id, false, true);
        } else {
            self.stop_anim(id);
        }
    }

    /// `OnAfterAddToWndStation`: окно и все его потомки начинают свои анимации показа (дети — раньше родителя); уже
    /// едущее показом не начинает заново, едущее скрытием поворачивает с того места, где оно сейчас.
    fn start_tree(&mut self, id: usize) {
        for c in self.wnds[id].children.clone() {
            self.start_tree(c);
        }
        let can = self.wnds[id].show_anim.as_ref().is_some_and(|a| a.can_animate());
        let showing = self.running.get(&id).is_some_and(|r| !r.hide);
        if can && !showing {
            let animating = self.running.contains_key(&id);
            self.start_anim(id, false, animating);
        }
    }

    /// Скрыть окно (`Wnd::RemoveChild`): окно, у которого кто-то уезжает (`OnBeforeRemoveFromWndStation`), остаётся
    /// на экране и отцепляется, когда все доедут (`WndStation::OnEndAnimation`); иначе — сразу. Ответ — отцеплено ли
    /// окно сразу.
    pub fn hide_animated(&mut self, id: usize) -> bool {
        if self.wnds[id].parent.is_none() {
            return true;
        }
        if !self.in_station(id) || self.before_remove(id) {
            self.detach(id);
            return true;
        }
        self.suspended.insert(id);
        false
    }

    /// `OnBeforeRemoveFromWndStation`: потомки начинают свои анимации скрытия; окно со своей анимацией уезжает, если
    /// никто из потомков не уезжает (иначе ждёт их), без неё — ждёт уезжающих потомков. Ответ — можно ли отцепить
    /// сразу.
    fn before_remove(&mut self, id: usize) -> bool {
        let mut res = true;
        for c in self.wnds[id].children.clone() {
            res &= self.before_remove(c);
        }
        if self.hidden_by_animation.contains(&id) {
            return res;
        }
        let animating = self.running.contains_key(&id);
        if self.suspended.contains(&id) {
            return res && !animating;
        }
        if self.running.get(&id).is_some_and(|r| r.hide) {
            return false;
        }
        let can = self.wnds[id].hide_anim.as_ref().is_some_and(|a| a.can_animate());
        if self.parent_suspended(id) || !can {
            return res;
        }
        if !res {
            return false;
        }
        !self.start_anim(id, true, animating)
    }

    /// `Wnd::StartAnimation`: `TO_x` — въезд из-за края родителя на своё место, `TO_BEYOND_x` — выезд со своего
    /// места за край; `interpolate` — от того места, где окно сейчас. «Сразу» — окно встаёт в конец (у скрытия —
    /// анимация без хода, окно отцепится на следующем ходе). Ответ — началась ли анимация.
    fn start_anim(&mut self, id: usize, hide: bool, interpolate: bool) -> bool {
        let anim = if hide { self.wnds[id].hide_anim.clone() } else { self.wnds[id].show_anim.clone() };
        let Some(a) = anim.filter(|a| a.can_animate()) else { return false };
        let Some(parent) = self.wnds[id].parent.filter(|_| self.in_station(id)) else { return false };
        let base = *self.base.entry(id).or_insert((self.wnds[id].bounds.x, self.wnds[id].bounds.y));
        let (pw, ph) = (self.wnds[parent].bounds.w, self.wnds[parent].bounds.h);
        let b = self.wnds[id].bounds;
        let cur = (b.x, b.y);
        let (bl, bt, br, bb) = (-b.w, -b.h, pw, ph);
        let (x0, y0) = cur;
        let into = |from: (f32, f32)| (if interpolate { cur } else { from }, base);
        let out = |to: (f32, f32)| (if interpolate { cur } else { base }, to);
        let (start, end) = match a.kind {
            0 => (if interpolate { cur } else { a.start }, a.end),
            1 => into((br, y0)),
            2 => out((bl, y0)),
            3 => into((bl, y0)),
            4 => out((br, y0)),
            5 => into((x0, bb)),
            6 => out((x0, bt)),
            7 => into((x0, bt)),
            8 => out((x0, bb)),
            9 => into((br, bb)),
            10 => out((bl, bt)),
            11 => into((br, bt)),
            12 => out((bl, bb)),
            13 => into((bl, bb)),
            14 => out((br, bt)),
            15 => into((bl, bt)),
            _ => out((br, bb)),
        };
        // `StopAnimationMoveSound`.
        if let Some(k) = self.running.get(&id).and_then(|r| r.move_sound) {
            self.stop_sound(k);
        }
        let immediate = if hide { self.immediate_hide.contains(&id) } else { self.immediate_show.contains(&id) };
        if immediate {
            // `m_bImmediate`: сразу в конец; скрытие ещё держит окно до следующего хода (`OnEndAnimation` очередью).
            (self.wnds[id].bounds.x, self.wnds[id].bounds.y) = end;
            if hide {
                self.running.insert(id, Running { start: end, end, speed: 0.0, accel: 0.0, delay: 0.0, elapsed: 0.0, hide, move_sound: None, stop_sound: a.sound_stop.clone() });
            } else {
                self.running.remove(&id);
            }
            return true;
        }
        (self.wnds[id].bounds.x, self.wnds[id].bounds.y) = start;
        let move_sound = a.sound_move.as_deref().map(|n| self.play_control(n, None));
        self.running.insert(id, Running { start, end, speed: a.speed, accel: a.accel, delay: a.delay, elapsed: 0.0, hide, move_sound, stop_sound: a.sound_stop.clone() });
        true
    }

    /// Ход анимаций окон на `dt` мс (`Wnd::ProcessAnimation` окон на экране): после задержки окно едет к концу с
    /// растущей (убывающей) скоростью и встаёт в конец, когда проскочило его или почти доехало. Доехавшее
    /// (`OnEndAnimation`) отпускает уезжающих предков, у которых больше никто не едет (`WndStation::OnEndAnimation`):
    /// они отцепляются. Ответ — отцепленные так окна (их ждут те, кто держит панели).
    pub fn animate(&mut self, dt: f32) -> Vec<usize> {
        let ids: Vec<usize> = self.running.keys().copied().filter(|&id| self.in_station(id)).collect();
        let mut ended = Vec::new();
        for id in ids {
            let Some(r) = self.running.get_mut(&id) else { continue };
            r.elapsed += dt;
            if r.elapsed < r.delay {
                continue;
            }
            let eps = 1.192_092_9e-7f32;
            let (bx, by) = (self.wnds[id].bounds.x, self.wnds[id].bounds.y);
            let (ex, ey) = r.end;
            let (tx, ty) = (ex - bx, ey - by);
            r.speed += r.accel * dt * 0.001;
            let step = r.speed * dt * 0.001;
            let inv = 1.0 / (ty * ty + tx * tx + eps).sqrt();
            let mut cur = (inv * tx * step + bx, ty * inv * step + by);
            let (rx, ry) = (ex - cur.0, ey - cur.1);
            let ir = 1.0 / (ry * ry + rx * rx + eps).sqrt();
            let (dx, dy) = (ir * rx, ry * ir);
            let (px, py) = (ex - r.start.0, ey - r.start.1);
            let ip = 1.0 / (py * py + px * px + eps).sqrt();
            let (fx, fy) = (ip * px - dx, py * ip - dy);
            let overshot = fy * fy + fx * fx > 0.001;
            let arrived = dy * dy + dx * dx <= 0.001;
            let zero = r.start == r.end;
            if overshot || arrived || zero {
                cur = r.end;
                ended.push(id);
            }
            (self.wnds[id].bounds.x, self.wnds[id].bounds.y) = cur;
        }
        let mut removed = Vec::new();
        for id in ended {
            if let Some(r) = self.running.remove(&id) {
                if r.hide {
                    self.hidden_by_animation.insert(id);
                }
                // `OnEndAnimation`: звук движения стихает, звучит остановка (без петли).
                if let Some(k) = r.move_sound {
                    self.stop_sound(k);
                }
                if let Some(n) = r.stop_sound.as_deref() {
                    self.play_control(n, Some(false));
                }
            }
            // `WndStation::OnEndAnimation`: вверх по родителям — уезжающее окно, у которого больше никто не едет,
            // отцепляется; окно, у которого кто-то ещё едет, держит и всех выше.
            let mut cur = Some(id);
            while let Some(c) = cur {
                let parent = self.wnds[c].parent;
                if self.suspended.contains(&c) {
                    if self.descendant_animating(c) {
                        break;
                    }
                    self.detach(c);
                    removed.push(c);
                }
                cur = parent;
            }
        }
        removed
    }

    /// Поставить окно по раскладке (`AdjustWndToCells` сетки груза и т. п.): размер — сразу, место — тоже, а у окна,
    /// которое едет в анимации, место становится её концом (и базой), а не нынешним положением: раскладка каждый кадр
    /// иначе возвращала бы окно в конечную точку, и оно появлялось там раньше, чем приедет.
    pub fn place(&mut self, id: usize, rect: Rect) {
        let w = &mut self.wnds[id];
        (w.bounds.w, w.bounds.h) = (rect.w, rect.h);
        match self.running.get_mut(&id) {
            Some(r) if !r.hide => {
                r.end = (rect.x, rect.y);
                self.base.insert(id, (rect.x, rect.y));
            }
            Some(_) => {}
            None => (w.bounds.x, w.bounds.y) = (rect.x, rect.y),
        }
    }

    /// Кто-то из потомков окна едет.
    fn descendant_animating(&self, id: usize) -> bool {
        self.wnds[id].children.iter().any(|&c| self.running.contains_key(&c) || self.descendant_animating(c))
    }

    /// Перенести окно под `new_parent` в конец детей; место — от левого верха `new_parent`, как
    /// делают окна игры (`bounds -= parent.bounds`).
    pub fn reparent(&mut self, id: usize, new_parent: usize) {
        self.detach(id);
        let (px, py) = (self.wnds[new_parent].bounds.x, self.wnds[new_parent].bounds.y);
        self.wnds[id].bounds.x -= px;
        self.wnds[id].bounds.y -= py;
        self.wnds[id].parent = Some(new_parent);
        self.wnds[new_parent].children.push(id);
    }

    /// Поднять ребёнка первым — над всеми (`MoveChildToFirstPosition`).
    pub fn move_first(&mut self, parent: usize, child: usize) {
        let c = &mut self.wnds[parent].children;
        if let Some(i) = c.iter().position(|&x| x == child) {
            c.remove(i);
            c.insert(0, child);
        }
    }

    /// `MoveChildToLastPosition`: ребёнок — последним, т. е. под остальными детьми.
    pub fn move_last(&mut self, parent: usize, child: usize) {
        let c = &mut self.wnds[parent].children;
        if let Some(i) = c.iter().position(|&x| x == child) {
            c.remove(i);
            c.push(child);
        }
    }

    /// Окно класса `class` по образцу (`CreateFromPattern`): те же место, стиль, цвета, фон,
    /// картинка; встаёт в конец детей родителя образца, образец убирается.
    pub fn from_pattern(&mut self, pattern: usize, class: &str) -> usize {
        let mut w = self.wnds[pattern].clone();
        w.class = class.to_string();
        w.children = Vec::new();
        let parent = w.parent.unwrap_or(self.root);
        self.detach(pattern);
        self.add(w, parent)
    }

    /// Цвет схемы или сам цвет (`_ResolveColor`).
    pub fn resolve(&self, clr: u32) -> u32 {
        if clr & 0xFF00_0000 == 0 && clr < 0xFF {
            self.colors.get(clr as usize).copied().unwrap_or(0)
        } else {
            clr
        }
    }

    /// Загрузить заготовку окна (первый `Node` файла с детьми) под `parent`.
    pub fn load(&mut self, game: &Game, file: &str, parent: usize) -> Option<usize> {
        let path = game_path(game, file)?;
        let doc = match crate::perf::disk(crate::perf::Disk::Ui, || xml::load(&path)) {
            Ok(d) => d,
            Err(e) => {
                println!("интерфейс: {}: {e:#}", path.display());
                return None;
            }
        };
        let node = doc.children_named("Node").next()?;
        Some(self.add_node(game, node, parent))
    }

    fn add_node(&mut self, game: &Game, node: &xml::Element, parent: usize) -> usize {
        let a = |k: &str| node.attr(k).unwrap_or("");
        let int = |k: &str| node.attr(k).and_then(|v| v.trim().parse::<i64>().ok());
        let edges: Vec<f32> = a("clientEdges").split_whitespace().filter_map(|t| t.parse().ok()).collect();
        // `id` (`m_wndId`) остаётся в атрибутах: по нему справка узнаёт части схемы (`GetHelpIdByCtrlId`).
        let known = ["name", "class", "org", "style", "caption", "tip", "backimage", "image", "paneFlags", "format", "font", "clientEdges", "wndColor", "textColor"];
        let wnd = Wnd {
            name: a("name").to_string(),
            class: a("class").to_string(),
            bounds: bounds(a("org")),
            style: int("style").unwrap_or(0) as u32,
            color: node.attr("wndColor").and_then(color).unwrap_or(0),
            // Цвет текста по умолчанию — цвет схемы 0 (`GetColor(0)`).
            text_color: node.attr("textColor").and_then(color).unwrap_or(0),
            caption: a("caption").to_string(),
            tip: a("tip").to_string(),
            font: int("font").unwrap_or(0) as i32,
            // Без `format` — по левому краю (`Wnd::m_textFormat = TF_LEFT`).
            format: int("format").unwrap_or(text::TF_LEFT as i64) as i32,
            pane: "defaultWnd".to_string(),
            pane_flags: int("paneFlags").unwrap_or(0) as i32,
            client_edges: if edges.len() == 4 { [edges[0], edges[1], edges[2], edges[3]] } else { [0.0; 4] },
            back: node.attr("backimage").and_then(|b| game_path(game, b)),
            image: node.attr("image").and_then(|b| game_path(game, b)),
            attrs: node.attrs.iter().filter(|(k, _)| !known.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect(),
            parent: Some(parent),
            children: Vec::new(),
            offset: (0.0, 0.0),
            show_anim: node.children_named("Animations").flat_map(|a| a.children_named("AnimationOnShow")).next().map(Anim::read),
            hide_anim: node.children_named("Animations").flat_map(|a| a.children_named("AnimationOnHide")).next().map(Anim::read),
            model: None,
            // `ProgressBarWnd::ReadFromXmlNode`; цвет полосы по умолчанию — цвет схемы 1.
            progress: (a("class") == "ProgressBarWnd").then(|| Progress {
                min: 0.0,
                max: 100.0,
                cur: 0.0,
                steps: (int("numOfSteps").unwrap_or(0) as i32).max(1),
                orientation: int("orientation").unwrap_or(2) as i32,
                texture: node.attr("barTexture").and_then(|t| game_path(game, t)),
                color: node.attr("barColor").and_then(color).unwrap_or(1),
                texture_style: int("textureStyle").filter(|v| (0..=1).contains(v)).unwrap_or(0) as i32,
            }),
        };
        let mut wnd = wnd;
        wnd.caption = self.init_string(&wnd.caption);
        if let Some(p) = node.attr("paneName") {
            wnd.pane = p.to_string();
        }
        let id = self.wnds.len();
        self.wnds.push(wnd);
        self.wnds[parent].children.push(id);
        for child in node.children_named("Node") {
            self.add_node(game, child, id);
        }
        id
    }

    /// Окно по имени среди потомков `under` (`GetChildByName` в глубину), первое найденное.
    pub fn find(&self, under: usize, name: &str) -> Option<usize> {
        for &c in &self.wnds[under].children {
            if self.wnds[c].name.eq_ignore_ascii_case(name) {
                return Some(c);
            }
            if let Some(f) = self.find(c, name) {
                return Some(f);
            }
        }
        None
    }

    pub fn show(&mut self, id: usize, show: bool) {
        if let Some(w) = self.wnds.get_mut(id) {
            if show {
                w.style |= WS_IS_VISIBLE;
            } else {
                w.style &= !WS_IS_VISIBLE;
            }
        }
    }

    /// Где окно на экране интерфейса (`ToScreen`): сумма мест предков.
    pub fn screen_rect(&self, id: usize) -> Rect {
        let mut r = self.wnds[id].bounds;
        r.x = 0.0;
        r.y = 0.0;
        let mut cur = Some(id);
        while let Some(i) = cur {
            let w = &self.wnds[i];
            r.x += w.bounds.x + w.offset.0;
            r.y += w.bounds.y + w.offset.1;
            cur = w.parent;
        }
        r
    }

    /// Верхнее видимое окно под точкой (`FindWndUnderPoint`): дети над родителем, первый ребёнок — сверху;
    /// прозрачные для мыши и выключенные пропускаются.
    pub fn window_under(&self, x: f32, y: f32) -> Option<usize> {
        if let Some(m) = self.modal.filter(|&m| m < self.wnds.len()) {
            return self.window_under_in(m, x, y);
        }
        let root = &self.wnds[self.root];
        root.children.iter().find_map(|&c| self.window_under_in(c, x, y))
    }

    /// Окно под точкой внутри окна `id` и его детей — для модального окна, которому мышь отдана целиком.
    pub fn window_under_in(&self, id: usize, x: f32, y: f32) -> Option<usize> {
        fn walk(ui: &Ui, id: usize, x: f32, y: f32) -> Option<usize> {
            let w = &ui.wnds[id];
            if !w.visible() || w.bounds.is_empty() {
                return None;
            }
            let r = ui.screen_rect(id);
            if !(x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h) {
                return None;
            }
            for &c in &w.children {
                if let Some(hit) = walk(ui, c, x, y) {
                    return Some(hit);
                }
            }
            // `GetWndForMousePoint`: прозрачное для мыши (`WS_TRANSPARENT`) и выключенное окно — не попадание.
            (w.style & (256 | WS_DISABLE) == 0).then_some(id)
        }
        walk(self, id, x, y)
    }

    /// Окно на экране: видно оно и все его родители.
    pub fn on_screen(&self, id: usize) -> bool {
        std::iter::successors(Some(id), |&i| self.wnds.get(i).and_then(|w| w.parent)).all(|i| self.wnds.get(i).is_some_and(|w| w.visible()))
    }

    /// Окно получает мышь в точке (`FindWndUnderPoint`): оно на экране, точка в нём, а верхнее окно под точкой —
    /// оно само, его ребёнок или (у прозрачного для мыши) его родитель. Панель вкладки поверх (журнал, мастерская,
    /// разговор) его закрывает, хотя окно и осталось в дереве (issues #8, #28).
    pub fn takes_mouse(&self, id: usize, x: f32, y: f32) -> bool {
        let r = self.screen_rect(id);
        let inside = x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h;
        inside && self.on_screen(id) && self.window_under(x, y).is_some_and(|top| self.is_under(top, id) || self.is_under(id, top))
    }

    /// Ход подсказки за кадр (`Wnd::OnMouseIn` → 500 мс, `OnTick`: показать на 3000 мс, потом убрать;
    /// уход курсора с окна убирает её — `WndStation::OnMouseMove`).
    pub fn tick_tooltip(&mut self, mouse: (f32, f32), dt_ms: f32) {
        let under = self.window_under(mouse.0, mouse.1);
        // Окно с подсказкой спряталось (закрылась панель): подсказка уходит с ним.
        if self.tooltip.as_ref().is_some_and(|t| !self.on_screen(t.wnd)) {
            self.tooltip = None;
        }
        let area = under.and_then(|w| {
            let r = self.screen_rect(w);
            self.tip_areas.iter().position(|(o, a, t)| {
                *o == w && !t.is_empty() && mouse.0 >= r.x + a.x && mouse.1 >= r.y + a.y && mouse.0 < r.x + a.x + a.w && mouse.1 < r.y + a.y + a.h
            })
        });
        if self.tooltip.as_ref().map(|t| (t.wnd, t.area)) != under.map(|w| (w, area)) {
            self.tooltip = under
                .filter(|&w| area.is_some() || !self.wnds[w].tip.is_empty())
                .map(|wnd| Tooltip { wnd, area, timer: 500.0, shown: None });
        }
        let Some(t) = self.tooltip.as_mut() else { return };
        if t.timer < 0.0 {
            return;
        }
        t.timer = (t.timer - dt_ms).max(0.0);
        if t.timer > 0.0 {
            return;
        }
        if t.shown.is_some() {
            t.shown = None;
            t.timer = -1.0;
            return;
        }
        let tip = match t.area {
            Some(a) => self.tip_areas.get(a).map(|a| a.2.clone()).unwrap_or_default(),
            None => self.wnds[t.wnd].tip.clone(),
        };
        let text = self.init_string(&tip);
        let Some(f) = self.fonts.get(2).or(self.fonts.first()) else { return };
        let lines = text::wrap(f, &text, 0.0, 0.0, TIP_WRAP);
        let tw = lines.iter().map(|l| text::extent(f, &l.text).0).fold(0.0, f32::max);
        let th = lines.last().map_or(0.0, |l| l.y + text::extent(f, &l.text).1);
        let bar = self.panes.get("PaneTooltip").and_then(|p| p.frame[0]).and_then(|f| self.frames.get(f)).map_or(0.0, |f| f.bar_used);
        let (w, h) = ((bar + TIP_EDGE.0) * 2.0 + tw, (bar + TIP_EDGE.1) * 2.0 + th);
        let cur_h = self.cursor.as_ref().map_or(0.0, |c| c.1 .1);
        let mut r = Rect::new(mouse.0 - w * 0.5, mouse.1 + cur_h, w, h);
        // В пределах интерфейса (`GetUiWidth`/`GetUiHeight`).
        if r.x + r.w > self.width {
            r.x = self.width - r.w;
        }
        if r.y + r.h > self.height {
            r.y = self.height - r.h;
        }
        r.x = r.x.max(0.0);
        r.y = r.y.max(0.0);
        let t = self.tooltip.as_mut().unwrap();
        t.shown = Some((r, lines));
        t.timer = 3000.0;
    }

    /// Поверх всего: подсказка (рамка `PaneTooltip`, шрифт подсказок, по центру) и курсор интерфейса.
    /// `screen_w` — ширина окна в точках экрана.
    pub fn overlay(&self, mouse: Option<(f32, f32)>, screen_w: f32, out: &mut Vec<Sprite>) {
        let full = Rect::new(0.0, 0.0, self.width, self.height);
        // Подсказка — окна под курсором: без курсора (мышь у камеры) и у спрятанного окна её нет, даже если ход
        // подсказок стоял (`tick_tooltip` идёт, только пока курсор у интерфейса).
        let tip = self.tooltip.as_ref().filter(|t| mouse.is_some() && self.on_screen(t.wnd));
        if let Some((r, lines)) = tip.and_then(|t| t.shown.as_ref()) {
            self.paint_pane("PaneTooltip", 7, &Rect::new(0.0, 0.0, r.w, r.h), self.resolve(0), r, &full.intersect(r), out);
            if let Some(f) = self.fonts.get(2).or(self.fonts.first()) {
                let bar = self.panes.get("PaneTooltip").and_then(|p| p.frame[0]).and_then(|f| self.frames.get(f)).map_or(0.0, |f| f.bar_used);
                let inner_w = r.w - (bar + TIP_EDGE.0) * 2.0;
                for l in lines {
                    let line = text::Line { x: r.x + bar + TIP_EDGE.0 + inner_w * 0.5 + l.x, y: r.y + bar + TIP_EDGE.1 + l.y, text: format!("@{TIP_COLOR:08x}{}", l.text), color: 0xFFFF_FFFF };
                    text::draw_line(f, &line, text::TF_CENTER, &full, out);
                }
            }
        }
        // `WndStation::Paint`: аппаратный курсор (`SetupDXCursor`) — текстура в своих точках экрана, горячая точка — тоже в
        // точках; без него — спрайт `SIZE_X/Y` в координатах интерфейса.
        if let (Some(m), Some((tex, size, spot, dx))) = (mouse, self.cursor.as_ref()) {
            let px = self.width / screen_w.max(1.0);
            let (size, spot) = if *dx {
                let (tw, th) = self.texture_size(tex);
                ((tw * px, th * px), (spot.0.round() * px, spot.1.round() * px))
            } else {
                (*size, *spot)
            };
            out.push(Sprite { texture: Some(tex.clone()), rect: Rect::new(m.0 - spot.0, m.1 - spot.1, size.0, size.1), uv: [0.0, 0.0, 1.0, 1.0], color: 0xFFFF_FFFF, quad: None });
        }
    }

    /// Нарисовать всё (`DispatchPaint` от станции).
    /// Спрайты всех окон: `extra` дорисовывает окно своего класса поверх фона (`OnPaint`),
    /// `over` — поверх его детей (`OnPaintOverChildren`).
    pub fn paint(&self, extra: &dyn Fn(usize, &Rect, &Rect, &mut Vec<Sprite>), over: &dyn Fn(usize, &Rect, &Rect, &mut Vec<Sprite>)) -> Vec<Sprite> {
        self.paint_marked(extra, over, None).0
    }

    /// `paint` и место в списке, с которого начинается окно `mark` (если оно рисуется): туда встаёт то, что
    /// должно лечь под это окно и его детей.
    pub fn paint_marked(&self, extra: &dyn Fn(usize, &Rect, &Rect, &mut Vec<Sprite>), over: &dyn Fn(usize, &Rect, &Rect, &mut Vec<Sprite>), mark: Option<usize>) -> (Vec<Sprite>, Option<usize>) {
        let mut out = Vec::new();
        let full = Rect::new(0.0, 0.0, self.width, self.height);
        let mut at = mark.map(|m| (m, None));
        self.dispatch(self.root, &full, extra, over, &mut out, &mut at);
        (out, at.and_then(|(_, i)| i))
    }

    fn dispatch(&self, id: usize, clip: &Rect, extra: &dyn Fn(usize, &Rect, &Rect, &mut Vec<Sprite>), over: &dyn Fn(usize, &Rect, &Rect, &mut Vec<Sprite>), out: &mut Vec<Sprite>, mark: &mut Option<(usize, Option<usize>)>) {
        if let Some((m, at @ None)) = mark.as_mut() {
            if *m == id {
                *at = Some(out.len());
            }
        }
        let w = &self.wnds[id];
        let drawable = !w.bounds.is_empty() && w.style & WS_NODRAW == 0 && w.visible();
        let mut child_clip = *clip;
        let mut painted = None;
        if drawable {
            let original = self.screen_rect(id);
            let clipped = clip.intersect(&original);
            if !clipped.is_empty() {
                self.on_paint(id, &original, &clipped, out);
                extra(id, &original, &clipped, out);
                painted = Some((original, clipped));
            }
            child_clip = clipped;
        }
        for &c in w.children.iter().rev() {
            self.dispatch(c, &child_clip, extra, over, out, mark);
        }
        if let Some((original, clipped)) = painted {
            over(id, &original, &clipped, out);
        }
    }

    /// `Wnd::OnPaint` и `ImageWnd::OnPaint`, полоса `ProgressBarWnd`. Текст окон — забота классов
    /// (`ui::hud`).
    fn on_paint(&self, id: usize, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        let w = &self.wnds[id];
        if let Some(p) = &w.progress {
            self.paint_frame(w, original, clipped, out);
            let tex_len = p.texture.as_ref().map_or(1.0, |t| {
                let size = self.texture_size(t);
                if p.horizontal() { size.0 } else { size.1 }
            });
            let (bar, uv) = p.bar(w.client(), tex_len);
            match &p.texture {
                Some(t) => self.imaged(original, clipped, &bar, self.resolve(w.color), Some(t.clone()), uv, out),
                None => self.imaged(original, clipped, &bar, self.resolve(p.color), None, [0.0, 0.0, 1.0, 1.0], out),
            }
            return;
        }
        // `ModelWnd::OnPaint`: рамка, поверх — текстура с моделью в клиент окна (у `ContextModelWnd` — во всё окно).
        if let Some(m) = w.model.as_ref().filter(|m| !m.items.is_empty()) {
            // Картинка окна в клиенте (`m_texture`), рамка, поверх — модель.
            if !m.full {
                if let Some(img) = w.image.clone() {
                    let color = crate::render::preview_light::current().backdrop(m.color);
                    self.imaged(original, clipped, &w.client(), color, Some(img), [0.0, 0.0, 1.0, 1.0], out);
                }
                self.paint_frame(w, original, clipped, out);
            }
            let c = if m.full { Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h) } else { w.client() };
            self.imaged(original, clipped, &c, m.color, Some(m.key.clone()), [0.0, 0.0, 1.0, 1.0], out);
            return;
        }
        // `RepositoryWnd::OnPaint` (склад: кузов, «земля», прилавок) базовый `Wnd::OnPaint` не зовёт — ни подложки, ни рамки
        // панели: клетки, подсветку и контур по клеткам (`IzvratRepositoryWnd::DrawFrame`) рисует сама панель снаряжения.
        // Раньше прямоугольник панели оставался вокруг кузова с вырезанным под орудие углом.
        // `BuyServiceSlider::OnPaint` тоже рисует себя целиком, без базовой панели окна.
        if w.class == "RepositoryWnd" || w.class == "BuyServiceSlider" {
            return;
        }
        // `TwinklingLampWnd` (лампы топлива и здоровья) — наследник `ImageWnd` со своим `OnTick`, рисуется так же.
        if w.class == "ImageWnd" || w.class == "TwinklingLampWnd" {
            let c = w.client();
            self.imaged(original, clipped, &c, self.resolve(w.color), w.image.clone(), [0.0, 0.0, 1.0, 1.0], out);
            return;
        }
        self.paint_frame(w, original, clipped, out);
        self.draw_wnd_text(w, original, clipped, out);
    }

    /// Окна с моделями, чьи текстуры есть среди спрайтов кадра: что рисовать рендеру (`render::ModelView`).
    pub fn model_views(&self, sprites: &[Sprite]) -> Vec<crate::render::ModelView> {
        let used: std::collections::HashSet<&PathBuf> = sprites.iter().filter_map(|s| s.texture.as_ref()).collect();
        self.wnds
            .iter()
            .filter_map(|w| {
                let m = w.model.as_ref().filter(|m| used.contains(&m.key))?;
                let size = if m.full { (w.bounds.w, w.bounds.h) } else { let c = w.client(); (c.w, c.h) };
                Some(crate::render::ModelView { environment: m.environment.clone(), key: m.key.clone(), size, items: m.items.clone() })
            })
            .collect()
    }

    /// `Wnd::DrawWndText`: подпись цветом текста окна по его выравниванию и переносу.
    pub fn draw_wnd_text(&self, w: &Wnd, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        if w.caption.is_empty() {
            return;
        }
        let Some(font) = self.fonts.get(w.font.max(0) as usize).or(self.fonts.first()) else { return };
        let mut color = self.resolve(w.text_color);
        // У всплывающих сообщений альфа окна действует на весь текст, включая цветовые теги.
        let opacity = if w.class == "FadingMsgItem" { color >> 24 } else { 255 };
        if opacity < 255 {
            color |= 0xFF00_0000;
        }
        let c = w.client();
        let client = Rect::new(original.x + c.x, original.y + c.y, c.w, c.h);
        let wrap = w.attr("wrap").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0);
        // `MeasureText`: без переноса — одна строка, с переносом — строки по ширине клиента.
        let lines = if wrap != 0 { text::wrap(font, &w.caption, 0.0, 0.0, c.w) } else { Vec::new() };
        let measure = if wrap != 0 {
            let width = lines.iter().map(|l| text::extent(font, &l.text).0).fold(0.0, f32::max);
            let height = lines.last().map_or(0.0, |l| l.y + text::extent(font, &l.text).1);
            (width, height)
        } else {
            text::extent(font, &w.caption)
        };
        let centered_x = w.style & 0x400 != 0;
        let ox = match w.format {
            text::TF_CENTER => crate::cpp::clamp(c.w * 0.5, 0.0, c.w),
            text::TF_RIGHT if centered_x => crate::cpp::clamp((c.w + measure.0) * 0.5, 0.0, c.w),
            text::TF_RIGHT => c.w,
            _ if centered_x => crate::cpp::clamp((c.w - measure.0) * 0.5, 0.0, c.w),
            _ => 0.0,
        };
        let oy = if w.style & 0x800 != 0 { (c.h - measure.1) * 0.5 } else { 0.0 };
        let clip = clipped.intersect(&client);
        // Цвет окна идёт разметкой перед текстом (`m_strTextColor` = «@aarrggbb»).
        let caption = format!("@{color:08x}{}", w.caption);
        let first_glyph = out.len();
        if wrap != 0 {
            for l in text::wrap(font, &caption, client.x + ox, client.y + oy, c.w) {
                text::draw_line(font, &l, w.format, &clip, out);
            }
        } else {
            let line = text::Line { x: client.x + ox, y: client.y + oy, text: caption, color: 0xFFFF_FFFF };
            text::draw_line(font, &line, w.format, &clip, out);
        }
        if opacity < 255 {
            for glyph in &mut out[first_glyph..] {
                let alpha = (glyph.color >> 24) * opacity / 255;
                glyph.color = (alpha << 24) | (glyph.color & 0xFF_FFFF);
            }
        }
    }

    /// `Wnd::OnNcPaint`: фон окна.
    fn paint_frame(&self, w: &Wnd, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        if w.style & WS_NOFRAME == 0 {
            // Выключенное окно — цвет схемы 3.
            let clr = if w.style & WS_DISABLE != 0 || w.style & WS_GRAYED != 0 { 3 } else { w.color };
            let size = Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h);
            match &w.back {
                Some(back) => self.imaged(original, clipped, &size, self.resolve(clr), Some(back.clone()), [0.0, 0.0, 1.0, 1.0], out),
                // Окно без фона рисует рамку-панель (`AddFlatAxialPane0`); кнопка — по состоянию (`ButtonWnd::OnNcPaint`:
                // обычная, нажата под курсором, под курсором), как кнопки режима карты.
                None => {
                    let id = self.wnds.iter().position(|o| std::ptr::eq(o, w));
                    let reachable = self.modal.is_none_or(|m| id.is_some_and(|i| self.is_under(i, m)));
                    let over = reachable && self.pointer.is_some_and(|(x, y)| x >= original.x && y >= original.y && x < original.x + original.w && y < original.y + original.h);
                    let state = if w.class != "ButtonWnd" || w.style & WS_DISABLE != 0 || !over {
                        0
                    } else if id.is_some() && self.pressed_button == id {
                        1
                    } else {
                        2
                    };
                    self.paint_pane_state(&w.pane, w.pane_flags, state, &size, self.resolve(clr), original, clipped, out)
                }
            }
        }
    }

    /// `GfxServer::AddFlatAxialPane0` (состояние «обычное»): фон, полосы краёв и углы. У скина
    /// достаточно левой и верхней полосы и левого верхнего угла — остальные рисуются ими же
    /// зеркально. Углы — только у панели больше угла; без углов полосы идут во всю длину.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_pane(&self, name: &str, flags: i32, rect: &Rect, clr: u32, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        self.paint_pane_state(name, flags, 0, rect, clr, original, clipped, out);
    }

    /// Ширина полосы рамки панели, которая заходит на окно (`m_barUsedWidth`), в состоянии `state`.
    pub(super) fn pane_bar_used(&self, name: &str, state: usize) -> f32 {
        let Some(pane) = self.panes.get(name) else { return 0.0 };
        pane.frame[state].or(pane.frame[0]).and_then(|f| self.frames.get(f)).map_or(0.0, |f| f.bar_used)
    }

    /// То же в состоянии `state` (`PaneFlagBg`: 0 — обычное, 1 — нажатое, 2 — под мышью, 3 —
    /// выключенное); чего у панели для состояния нет — берётся обычное.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_pane_state(&self, name: &str, flags: i32, state: usize, rect: &Rect, clr: u32, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        let Some(pane) = self.panes.get(name).or_else(|| self.panes.get("defaultWnd")) else { return };
        let frame = pane.frame[state].or(pane.frame[0]).and_then(|f| self.frames.get(f));
        let mut corner = frame.map_or(0.0, |f| f.corner);
        let corners = rect.w > corner && rect.h > corner && flags & 4 != 0;
        if !corners {
            corner = 0.0;
        }
        if flags & 1 != 0 {
            if let Some(bg) = pane.bg[state].or(pane.bg[0]).and_then(|b| self.backgrounds.get(b)) {
                if let Some(tex) = &bg.texture {
                    let size = self.texture_size(tex);
                    let tu = if bg.repeat.0 { rect.w / size.0 } else { 1.0 };
                    let tv = if bg.repeat.1 { rect.h / size.1 } else { 1.0 };
                    let mut r = *rect;
                    if pane.inner_bg && flags & 6 != 0 {
                        let inset = frame.map_or(0.0, |f| f.bar_width);
                        r = Rect::new(rect.x + inset, rect.y + inset, rect.w - inset * 2.0, rect.h - inset * 2.0);
                    }
                    self.imaged(original, clipped, &r, clr, Some(tex.clone()), [0.0, 0.0, tu, tv], out);
                }
            }
        }
        let Some(f) = frame else { return };
        let bar = f.bar_width;
        let along = |tex: &PathBuf, span: f32, vertical: bool| {
            if !f.bar_repeat {
                return 1.0;
            }
            let size = self.texture_size(tex);
            span / if vertical { size.1 } else { size.0 }
        };
        let t = &f.textures;
        if flags & 2 != 0 {
            if let Some(left) = &t[0] {
                let h = rect.h - corner * 2.0;
                let r = Rect::new(rect.x, rect.y + corner, bar, h);
                self.imaged(original, clipped, &r, clr, Some(left.clone()), [0.0, 0.0, 1.0, along(left, h, true)], out);
                let r = Rect::new(rect.x + rect.w - bar, rect.y + corner, bar, h);
                match &t[2] {
                    Some(right) => self.imaged(original, clipped, &r, clr, Some(right.clone()), [0.0, 0.0, 1.0, along(right, h, true)], out),
                    None => self.imaged(original, clipped, &r, clr, Some(left.clone()), [1.0, 0.0, 0.0, along(left, h, true)], out),
                }
            }
            if let Some(top) = &t[1] {
                let w = rect.w - corner * 2.0;
                let r = Rect::new(rect.x + corner, rect.y, w, bar);
                self.imaged(original, clipped, &r, clr, Some(top.clone()), [0.0, 0.0, along(top, w, false), 1.0], out);
                let r = Rect::new(rect.x + corner, rect.y + rect.h - bar, w, bar);
                match &t[3] {
                    Some(bottom) => self.imaged(original, clipped, &r, clr, Some(bottom.clone()), [0.0, 0.0, along(bottom, w, false), 1.0], out),
                    None => self.imaged(original, clipped, &r, clr, Some(top.clone()), [0.0, 1.0, along(top, w, false), 0.0], out),
                }
            }
        }
        if let (true, Some(tl)) = (corners, &t[4]) {
            let c = corner;
            let place = |x: f32, y: f32| Rect::new(x, y, c, c);
            self.imaged(original, clipped, &place(rect.x, rect.y), clr, Some(tl.clone()), [0.0, 0.0, 1.0, 1.0], out);
            let (br, uv) = match &t[7] {
                Some(br) => (br, [0.0, 0.0, 1.0, 1.0]),
                None => (tl, [1.0, 1.0, 0.0, 0.0]),
            };
            self.imaged(original, clipped, &place(rect.x + rect.w - c, rect.y + rect.h - c), clr, Some(br.clone()), uv, out);
            let (bl, uv) = match &t[6] {
                Some(bl) => (bl, [0.0, 0.0, 1.0, 1.0]),
                None => (tl, [0.0, 1.0, 1.0, 0.0]),
            };
            self.imaged(original, clipped, &place(rect.x, rect.y + rect.h - c), clr, Some(bl.clone()), uv, out);
            let (tr, uv) = match &t[5] {
                Some(tr) => (tr, [0.0, 0.0, 1.0, 1.0]),
                None => (tl, [1.0, 0.0, 0.0, 1.0]),
            };
            self.imaged(original, clipped, &place(rect.x + rect.w - c, rect.y), clr, Some(tr.clone()), uv, out);
        }
    }

    /// Рамки-панели (`GfxServer`: `Themes` → `Frames`, `Backgrounds`, `Panes`). Панель ссылается
    /// на фон и рамку по имени; при повторе имени берётся последнее.
    pub fn load_frames(&mut self, game: &Game) {
        let path = game.config_str("ui_pathToFrames").unwrap_or("data\\if\\frames\\frames.xml").to_string();
        let Some(doc) = game_path(game, &path).and_then(|p| xml::load(&p).ok()) else {
            println!("интерфейс: не прочитан {path}");
            return;
        };
        fn section<'a>(doc: &'a xml::Element, name: &'a str) -> Vec<&'a xml::Element> {
            doc.children_named(name).flat_map(|s| s.children_named("Item")).collect()
        }
        let file = |e: &xml::Element, a: &str| e.attr(a).filter(|v| !v.trim().is_empty()).and_then(|v| game_path(game, v));
        let num = |e: &xml::Element, a: &str| e.attr(a).and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(0.0);
        for e in section(&doc, "Frames") {
            let Some(name) = e.attr("name").filter(|n| !n.is_empty()) else { continue };
            let keys = ["bar_l", "bar_t", "bar_r", "bar_b", "corner_tl", "corner_tr", "corner_bl", "corner_br"];
            self.frames.push(Frame {
                name: name.to_string(),
                textures: keys.map(|k| file(e, k)),
                bar_width: num(e, "barTexWidth").trunc(),
                bar_used: (num(e, "barTexWidth") * e.attr("barUsedWidthRatio").and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(1.0)).trunc(),
                corner: num(e, "cornerSize").trunc(),
                bar_repeat: num(e, "barRepeat") != 0.0,
            });
        }
        for e in section(&doc, "Backgrounds") {
            let Some(name) = e.attr("name").filter(|n| !n.is_empty()) else { continue };
            self.backgrounds.push(Background { name: name.to_string(), texture: file(e, "file"), repeat: (num(e, "bgRepeatU") != 0.0, num(e, "bgRepeatV") != 0.0) });
        }
        for e in section(&doc, "Panes") {
            let Some(name) = e.attr("name").filter(|n| !n.is_empty()) else { continue };
            let bg = ["bgOut", "bgDown", "bgOver", "bgDisable"].map(|k| e.attr(k).and_then(|n| self.backgrounds.iter().rposition(|b| b.name == n)));
            let frame = ["frameOut", "frameDown", "frameOver", "frameDisable"].map(|k| e.attr(k).and_then(|n| self.frames.iter().rposition(|f| f.name == n)));
            let inner_bg = e.attr("innerBg").is_some_and(|v| v.trim().eq_ignore_ascii_case("true") || v.trim() == "1");
            self.panes.insert(name.to_string(), Pane { bg, frame, inner_bg });
        }
        // Ширины рамок панелей — данные игры, одни на все интерфейсы: их берёт `Wnd::client` (`GetFrameWidth`).
        let bars: HashMap<String, f32> = self.panes.iter().map(|(n, p)| (n.clone(), p.frame[0].and_then(|f| self.frames.get(f)).map_or(0.0, |f| f.bar_used))).collect();
        let _ = PANE_BARS.set(bars);
    }

    /// Прямоугольник `rect` окна (в его координатах) с текстурой, обрезанный по `clipped`
    /// (`AddFlatAxialQuad`: обрезка сдвигает и координаты текстуры).
    #[allow(clippy::too_many_arguments)]
    pub fn imaged(&self, original: &Rect, clipped: &Rect, rect: &Rect, color: u32, texture: Option<PathBuf>, uv: [f32; 4], out: &mut Vec<Sprite>) {
        if rect.w == 0.0 && rect.h == 0.0 {
            return;
        }
        let r = Rect::new(original.x + rect.x, original.y + rect.y, rect.w, rect.h);
        let v = clipped.intersect(&r);
        if v.is_empty() {
            return;
        }
        let (mut u0, mut v0, mut u1, mut v1) = (uv[0], uv[1], uv[2], uv[3]);
        let du = (uv[2] - uv[0]) / r.w;
        let dv = (uv[3] - uv[1]) / r.h;
        if v.x > r.x {
            u0 = uv[0] + du * (v.x - r.x);
        }
        if v.y > r.y {
            v0 = uv[1] + dv * (v.y - r.y);
        }
        if v.x + v.w < r.x + r.w {
            u1 = uv[2] - du * (r.x + r.w - v.x - v.w);
        }
        if v.y + v.h < r.y + r.h {
            v1 = uv[3] - dv * (r.y + r.h - v.y - v.h);
        }
        out.push(Sprite { texture, rect: v, uv: [u0, v0, u1, v1], color, quad: None });
    }

    /// Картинки уже созданных окон, включая скрытые, и все состояния элементов темы.
    pub fn texture_paths<'a>(&'a self, game: &'a Game) -> impl Iterator<Item = PathBuf> + 'a {
        self.wnds.iter().flat_map(|w| {
            w.back.iter().chain(&w.image).chain(w.progress.iter().filter_map(|p| p.texture.as_ref())).cloned()
                .chain(["btnImage", "btnImageDown", "btnImageIn", "btnImageDisabled"].into_iter()
                    .filter_map(|key| w.attr(key).and_then(|path| game_path(game, path))))
        })
            .chain(self.backgrounds.iter().filter_map(|b| b.texture.clone()))
            .chain(self.frames.iter().flat_map(|f| f.textures.iter().flatten().cloned()))
            .chain(self.fonts.iter().flat_map(|font| font.pages.iter().cloned()))
            .chain(self.cursor.iter().map(|(path, ..)| path.clone()))
    }

    /// Размер текстуры, точек (`GetDims`).
    pub fn texture_size(&self, path: &PathBuf) -> (f32, f32) {
        if let Some(s) = self.texture_sizes.borrow().get(path) {
            return *s;
        }
        // Только заголовок файла: целиком текстуру читает (фоном) проход интерфейса.
        let size = crate::formats::dds::dims(path).map(|(w, h)| (w as f32, h as f32)).unwrap_or((1.0, 1.0));
        self.texture_sizes.borrow_mut().insert(path.clone(), size);
        size
    }
}

/// Имена из файла: `tag` с ключом `key` и значением `value` (ключ в нижнем регистре).
fn load_names(path: &std::path::Path, tag: &str, key: &str, value: &str) -> HashMap<String, String> {
    let Ok(doc) = xml::load(path) else { return HashMap::new() };
    doc.children_named(tag).filter_map(|e| Some((e.attr(key)?.to_ascii_lowercase(), e.attr(value)?.to_string()))).collect()
}

/// Формы имён прототипов (`CServer::LoadModelNamesFromXML`: `locForm`, отрицательная — 0).
fn load_forms(path: &std::path::Path) -> HashMap<String, u32> {
    let Ok(doc) = xml::load(path) else { return HashMap::new() };
    doc.children_named("Item").filter_map(|e| Some((e.attr("id")?.to_ascii_lowercase(), e.attr("locForm").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0).max(0) as u32))).collect()
}

/// Строки интерфейса: файлы из `UiStrings.xml` (`pathToUiStrings`) и `strings.xml` карты.
fn load_strings(game: &Game, level: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    // Строки самой станции окон (`ui_pathToResource`: «OK», «Да», «Нет» у кнопок), потом игры.
    let mut files: Vec<PathBuf> = game_path(game, game.config_str("ui_pathToResource").unwrap_or("data\\if\\strings\\uiEditStrings.xml")).into_iter().collect();
    let list = game.config_str("pathToUiStrings").unwrap_or("data\\if\\strings\\UiStrings.xml").to_string();
    if let Some(doc) = game_path(game, &list).and_then(|p| xml::load(&p).ok()) {
        files.extend(doc.children_named("Item").filter_map(|i| i.attr("file")).filter_map(|f| game_path(game, f)));
    }
    files.push(crate::level::map_file(&game.root.join("data/maps").join(level), "strings.xml"));
    for f in files {
        let Ok(doc) = xml::load(&f) else { continue };
        for s in doc.children_named("string") {
            if let (Some(id), Some(v)) = (s.attr("id"), s.attr("value")) {
                out.insert(id.to_string(), v.to_string());
            }
        }
    }
    out
}

/// Иконки интерфейса: `uiicons.xml` (`pathToUiIcons`) перечисляет файлы иконок; у файла карты
/// (`loadType` `AT_LEVEL_START`) — только иконки текущей карты.
fn load_icons(game: &Game, level: &str) -> HashMap<String, [Option<PathBuf>; 2]> {
    let mut out = HashMap::new();
    let list = game.config_str("pathToUiIcons").unwrap_or("data\\if\\ico_hd\\uiicons.xml").to_string();
    let Some(doc) = game_path(game, &list).and_then(|p| xml::load(&p).ok()) else { return out };
    // `ObjectsIcons`: имена с учётом регистра (`Oil` значка орудия и `oil` товара — разные), повтор заменяет прежнюю
    // (`AddIcon`), иконки карты (`AT_LEVEL_START`) ищутся раньше общих.
    for level_pass in [false, true] {
        for item in doc.children_named("Item") {
            let level_item = item.attr("loadType") == Some("AT_LEVEL_START");
            if level_item != level_pass || (level_item && !item.attr("level").is_some_and(|l| l.eq_ignore_ascii_case(level))) {
                continue;
            }
            let Some(file) = item.attr("file").and_then(|f| game_path(game, f)) else { continue };
            let Ok(icons) = xml::load(&file) else { continue };
            for i in icons.children_named("Item") {
                if let Some(id) = i.attr("id").filter(|id| !id.is_empty()) {
                    let file = |a: &str| i.attr(a).filter(|f| !f.trim().is_empty()).and_then(|f| game_path(game, f));
                    out.insert(id.to_string(), [file("file"), file("file1")]);
                }
            }
        }
    }
    out
}

/// Клавиши всех импульсов режима игры из раскладки профиля.
fn impulse_keys(game: &Game) -> HashMap<String, Vec<Vec<String>>> {
    let b = crate::input::Bindings::load(game);
    let mut out: HashMap<String, Vec<Vec<String>>> = HashMap::new();
    for x in b.list.iter().filter(|x| x.mode == "GS_GAME") {
        out.entry(x.impulse.clone()).or_default().push(x.keys.clone());
    }
    out
}

#[cfg(test)]
mod animation_tests {
    use super::*;

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn reopening_restores_nested_child_that_already_finished_hiding() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let mut ui = Ui::new(&game, "r1m1", 1024.0, 768.0);
        let root = ui.root;
        let panel = ui.clone_under(root, "Wnd", root);
        let frame = ui.clone_under(root, "Wnd", panel);
        let money = ui.clone_under(root, "Wnd", frame);
        let other = ui.clone_under(root, "Wnd", panel);
        let animation = |kind, delay| Anim {
            enabled: true, kind, start: (0.0, 0.0), end: (0.0, 0.0), speed: 3000.0,
            accel: 0.0, delay, sound_move: None, sound_stop: None,
        };
        ui.wnds[money].show_anim = Some(animation(7, 0.0));
        ui.wnds[money].hide_anim = Some(animation(6, 0.0));
        ui.wnds[other].hide_anim = Some(animation(6, 1500.0));
        let y = ui.wnds[money].bounds.y;
        assert!(!ui.hide_animated(panel));
        assert!(ui.animate(400.0).is_empty());
        assert_ne!(ui.wnds[money].bounds.y, y);
        assert!(!ui.is_animating(money));
        assert!(ui.is_animating(other));

        ui.show_animated(root, panel, true);
        assert!(ui.animate(400.0).is_empty());
        assert_eq!(ui.wnds[money].bounds.y, y);
        assert!(ui.in_tree(money));
    }
}
