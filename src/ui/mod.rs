//! Интерфейс (`m3d::ui` оригинала: `Wnd`, `WndStation`, `GfxServer`). Окна — дерево из XML-заготовок
//! (`<Prefabs><Node name class org …>`), координаты ребёнка — от родителя, всё в пространстве
//! интерфейса 1920×1080 (интерфейс CR, `dialogs_16_9`), которое растягивается на экран. Рисуется
//! как `WndStation::DispatchPaint`: окно, потом его дети с последнего к первому (первый — сверху),
//! обрезанные по родителю. Фон окна — `backimage`, у `ImageWnd` — `image`; цвет окна, меньший
//! 0xFF при нулевой альфе, — номер цвета схемы (`uiSchema2.xml`).
//!
//! Здесь — окна и их рисование списком спрайтов; что показывать и как обновлять окна игры —
//! `ui::hud`.

pub mod hud;

use crate::formats::xml;
use crate::game::Game;
use std::collections::HashMap;
use std::path::PathBuf;

/// Стили окна (`ui.h`).
pub const WS_NODRAW: u32 = 1;
pub const WS_DISABLE: u32 = 2;
pub const WS_NOFRAME: u32 = 64;
pub const WS_IS_VISIBLE: u32 = 512;
pub const WS_GRAYED: u32 = 0x80000;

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
    pub font: i32,
    pub format: i32,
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
}

impl Wnd {
    pub fn visible(&self) -> bool {
        self.style & WS_IS_VISIBLE != 0
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(String::as_str)
    }

    /// Клиентская часть (`GetClientBounds`): окно без краёв (рамок у окон игры нет).
    pub fn client(&self) -> Rect {
        let e = self.client_edges;
        let (mut x, mut y, mut w, mut h) = (e[0], e[1], self.bounds.w - (e[0] + e[2]), self.bounds.h - (e[1] + e[3]));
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
    pub root: usize,
    pub width: f32,
    pub height: f32,
    /// Цвета схемы (`m_colors`): обычный, выбранный, под мышью, выключенное окно, выключенный и
    /// обычный текст.
    colors: [u32; 6],
}

impl Ui {
    /// Станция и схема (`GfxServer::SetSchema`).
    pub fn new(game: &Game, width: f32, height: f32) -> Self {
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
            font: 0,
            format: 0,
            pane_flags: 0,
            client_edges: [0.0; 4],
            back: None,
            image: None,
            attrs: HashMap::new(),
            parent: None,
            children: Vec::new(),
            offset: (0.0, 0.0),
        };
        Ui { wnds: vec![root], root: 0, width, height, colors }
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
        let doc = match xml::load(&path) {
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
        let known = ["name", "class", "org", "style", "id", "caption", "tip", "backimage", "image", "paneFlags", "format", "font", "clientEdges", "wndColor", "textColor"];
        let wnd = Wnd {
            name: a("name").to_string(),
            class: a("class").to_string(),
            bounds: bounds(a("org")),
            style: int("style").unwrap_or(0) as u32,
            color: node.attr("wndColor").and_then(color).unwrap_or(0),
            // Цвет текста по умолчанию — цвет схемы 0 (`GetColor(0)`).
            text_color: node.attr("textColor").and_then(color).unwrap_or(0),
            caption: a("caption").to_string(),
            font: int("font").unwrap_or(0) as i32,
            format: int("format").unwrap_or(0) as i32,
            pane_flags: int("paneFlags").unwrap_or(0) as i32,
            client_edges: if edges.len() == 4 { [edges[0], edges[1], edges[2], edges[3]] } else { [0.0; 4] },
            back: node.attr("backimage").and_then(|b| game_path(game, b)),
            image: node.attr("image").and_then(|b| game_path(game, b)),
            attrs: node.attrs.iter().filter(|(k, _)| !known.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect(),
            parent: Some(parent),
            children: Vec::new(),
            offset: (0.0, 0.0),
        };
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

    /// Нарисовать всё (`DispatchPaint` от станции).
    pub fn paint(&self, extra: &dyn Fn(usize, &Rect, &Rect, &mut Vec<Sprite>)) -> Vec<Sprite> {
        let mut out = Vec::new();
        let full = Rect::new(0.0, 0.0, self.width, self.height);
        self.dispatch(self.root, &full, extra, &mut out);
        out
    }

    fn dispatch(&self, id: usize, clip: &Rect, extra: &dyn Fn(usize, &Rect, &Rect, &mut Vec<Sprite>), out: &mut Vec<Sprite>) {
        let w = &self.wnds[id];
        let drawable = !w.bounds.is_empty() && w.style & WS_NODRAW == 0 && w.visible();
        let mut child_clip = *clip;
        if drawable {
            let original = self.screen_rect(id);
            let clipped = clip.intersect(&original);
            if !clipped.is_empty() {
                self.on_paint(id, &original, &clipped, out);
                extra(id, &original, &clipped, out);
            }
            child_clip = clipped;
        }
        for &c in w.children.iter().rev() {
            self.dispatch(c, &child_clip, extra, out);
        }
    }

    /// `Wnd::OnPaint` и `ImageWnd::OnPaint`. Текст окон — забота классов (`ui::hud`).
    fn on_paint(&self, id: usize, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        let w = &self.wnds[id];
        if w.class == "ImageWnd" {
            let c = w.client();
            self.imaged(original, clipped, &c, self.resolve(w.color), w.image.clone(), [0.0, 0.0, 1.0, 1.0], out);
            return;
        }
        if w.style & WS_NOFRAME == 0 {
            // Выключенное окно — цвет схемы 3.
            let clr = if w.style & WS_DISABLE != 0 || w.style & WS_GRAYED != 0 { 3 } else { w.color };
            if let Some(back) = &w.back {
                let size = Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h);
                self.imaged(original, clipped, &size, self.resolve(clr), Some(back.clone()), [0.0, 0.0, 1.0, 1.0], out);
            }
            // Окно без фона рисует рамку-панель (`AddFlatAxialPane0`); у окон игры её нет
            // (`paneFlags` 0 — ни фона, ни краёв).
        }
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
        out.push(Sprite { texture, rect: v, uv: [u0, v0, u1, v1], color });
    }
}
