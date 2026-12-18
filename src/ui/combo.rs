//! Выпадающий список выбора карты (`ComboBoxWnd` + `MapComboBox`): подпись выбранного пункта в
//! панели, справа квадратная кнопка, открытый список — под подписью. Пункты — посещённые карты
//! (`MapComboBox::OnStartLevel`): в журнале заданий ещё «Все» (−2) и выбрано оно, на карте — та,
//! где игрок.

use super::{text, Rect, Sprite, Ui};

/// Поле подписи (`ComboBoxWnd::AuxInfo::m_space`).
const COMBO_SPACE: f32 = 2.0;

fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}

/// Куда пришлось нажатие.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ComboHit {
    Text,
    Item(usize),
}

pub struct Combo {
    pub wnd: Option<usize>,
    /// Пункты: данные (номер описания карты, −2 — «Все»), имя карты, подпись.
    pub items: Vec<(i32, String, String)>,
    pub sel: usize,
    pub open: bool,
    /// Первый видимый пункт открытого списка: пунктов больше, чем влезает в `maxListHeight`, — список листается
    /// колесом мыши.
    pub top: usize,
}

impl Combo {
    /// `MapComboBox::CreateFromPattern`: окно на месте образца, подпись пустая.
    pub fn from_pattern(ui: &mut Ui, pattern: Option<usize>) -> Combo {
        let wnd = pattern.map(|c| ui.from_pattern(c, "MapComboBox"));
        if let Some(c) = wnd {
            ui.wnds[c].caption.clear();
        }
        Combo { wnd, items: Vec::new(), sel: 0, open: false, top: 0 }
    }

    /// Выбранный пункт.
    pub fn selected(&self) -> Option<&(i32, String, String)> {
        self.items.get(self.sel)
    }

    /// Пункты посещённых карт по имени (`GetVisitedLevelNames` — по возрастанию), подписи — полные
    /// имена карт; `all` — в конце «Все», и выбрано оно, иначе выбрана карта `current`.
    pub fn set_levels(&mut self, levels: &crate::levelinfo::LevelInfos, all: Option<String>, current: &str) {
        self.items.clear();
        for v in &levels.visited {
            if let Some(i) = levels.levels.iter().position(|l| &l.name == v) {
                self.items.push((i as i32 + 1, v.clone(), levels.levels[i].full_name.clone()));
            }
        }
        if let Some(all) = all {
            self.items.push((-2, String::new(), all));
            self.sel = self.items.len() - 1;
        } else {
            self.sel = self.items.iter().position(|i| i.1 == current).unwrap_or(0);
        }
    }

    /// Выпадающий список (`GetListBounds`): подпись, список под ней (пункты по высоте шрифта, не
    /// выше `maxListHeight`), высота пункта.
    pub fn geom(&self, ui: &Ui) -> Option<(Rect, Rect, f32)> {
        let c = self.wnd?;
        let r = ui.screen_rect(c);
        let sel_h = ui.wnds[c].attr("selTextFixedHeight").and_then(|v| v.trim().parse().ok()).unwrap_or(35.0);
        let text = Rect::new(r.x, r.y, r.w, sel_h);
        let item_h = ui.fonts.get(ui.wnds[c].font.max(0) as usize).map_or(20.0, |f| text::extent(f, "Ap").1);
        let bar = ui.pane_bar_used(&ui.wnds[c].pane, 0);
        let max_h = ui.wnds[c].attr("maxListHeight").and_then(|v| v.trim().parse().ok()).unwrap_or(100.0);
        let mut h = 0.0;
        for _ in &self.items {
            if h + item_h > max_h {
                break;
            }
            h += item_h;
        }
        Some((text, Rect::new(r.x, r.y + sel_h, r.w, h + bar * 2.0), item_h))
    }

    /// Пункт открытого списка или подпись под точкой.
    pub fn hit(&self, ui: &Ui, x: f32, y: f32) -> Option<ComboHit> {
        let (text, list, item_h) = self.geom(ui)?;
        if self.open && inside(&list, x, y) {
            let bar = ui.pane_bar_used(&ui.wnds[self.wnd?].pane, 0);
            let i = ((y - list.y - bar) / item_h).floor();
            let i = i as usize + self.top;
            return (i < self.items.len() && y >= list.y + bar).then_some(ComboHit::Item(i));
        }
        inside(&text, x, y).then_some(ComboHit::Text)
    }

    /// Сколько пунктов видно в открытом списке.
    fn visible(&self, ui: &Ui) -> usize {
        self.geom(ui).map_or(0, |(_, list, item_h)| {
            let bar = self.wnd.map_or(0.0, |c| ui.pane_bar_used(&ui.wnds[c].pane, 0));
            (((list.h - bar * 2.0) / item_h).round() as usize).max(1)
        })
    }

    /// Колесо мыши над открытым списком: на столько пунктов (вниз — положительное).
    pub fn scroll(&mut self, ui: &Ui, steps: i32) {
        let max = self.items.len().saturating_sub(self.visible(ui));
        self.top = (self.top as i64 + steps as i64).clamp(0, max as i64) as usize;
    }

    /// `ComboBoxWnd::SetState`: окно растёт на высоту открытого списка (`RecalcSelfBounds`).
    pub fn set_open(&mut self, ui: &mut Ui, open: bool) {
        self.open = open;
        // Открытый — с выбранным пунктом на виду.
        if open {
            let n = self.visible(ui);
            if self.sel < self.top || self.sel >= self.top + n {
                self.top = self.sel.saturating_sub(n / 2);
            }
            self.scroll(ui, 0);
        }
        if let (Some((text, list, _)), Some(c)) = (self.geom(ui), self.wnd) {
            ui.wnds[c].bounds.h = text.h + if open { list.h } else { 0.0 };
        }
    }

    /// Нажатие (`comboStyle & 1`: список открывается нажатием в любом месте подписи): `Some(i)` —
    /// выбран пункт `i` (`SelectItem`). Нажатие мимо закрывает список.
    pub fn press(&mut self, ui: &mut Ui, hit: Option<ComboHit>) -> Option<usize> {
        match hit {
            Some(ComboHit::Item(i)) => {
                self.sel = i;
                self.set_open(ui, false);
                Some(i)
            }
            Some(ComboHit::Text) => {
                let open = !self.open;
                self.set_open(ui, open);
                None
            }
            None => {
                self.set_open(ui, false);
                None
            }
        }
    }

    /// Подпись с выбранным пунктом в панели, кнопка по состоянию (`pressed` — нажата подпись),
    /// открытый — список пунктов (выбранный и под мышью — зелёным).
    pub fn paint(&self, ui: &Ui, original: &Rect, clipped: &Rect, mouse: (f32, f32), pressed: bool, out: &mut Vec<Sprite>) {
        let (Some((text_r, list_r, item_h)), Some(id)) = (self.geom(ui), self.wnd) else { return };
        let w = &ui.wnds[id];
        let rel = |r: &Rect| Rect::new(r.x - original.x, r.y - original.y, r.w, r.h);
        let color = ui.resolve(w.color);
        ui.paint_pane(&w.pane, w.pane_flags, &rel(&text_r), color, original, clipped, out);
        let btn = Rect::new(text_r.x + text_r.w - text_r.h, text_r.y, text_r.h, text_r.h);
        let over = inside(&btn, mouse.0, mouse.1);
        // Погашенный (`WS_DISABLE`: «Отражения» при трассировке, №209) — серым, как погашенные кнопки меню
        // (`textColorDisabled` по умолчанию), без подсветки кнопки.
        let disabled = w.style & super::WS_DISABLE != 0;
        let state = if disabled { 0 } else if over && pressed { 1 } else if over { 2 } else { 0 };
        let pane = if self.open { "PaneComboToggleBtnCloseDefault" } else { "PaneComboToggleBtnOpenDefault" };
        ui.paint_pane_state(pane, 7, state, &rel(&btn), if disabled { 0xFF8F_8F8F } else { 0xFFFF_FFFF }, original, clipped, out);
        let font = w.font.max(0) as usize;
        let text_color = if disabled { 0xFF8F_8F8F } else { ui.resolve(w.text_color) };
        let draw_caption = |f: &text::Font, line: &text::Line, clip: &Rect, out: &mut Vec<Sprite>| {
            // У сложности цвет из строки мода может совпасть с фоном поля.
            // Обводим глифы, оставляя авторскую разметку и цвет текста без изменений.
            let first = out.len();
            text::draw_line(f, line, text::TF_LEFT, clip, out);
            if matches!(w.name.as_str(), "cbDifficultyLevels" | "cbGameDifficulty") && line.text.starts_with('@') {
                let glyphs = out.split_off(first);
                for (dx, dy) in [(-1., 0.), (1., 0.), (0., -1.), (0., 1.)] {
                    for glyph in &glyphs {
                        let mut edge = glyph.clone();
                        edge.rect.x += dx;
                        edge.rect.y += dy;
                        edge.color &= 0xFF00_0000;
                        out.push(edge);
                    }
                }
                out.extend(glyphs);
            }
        };
        if let (Some((_, _, caption)), Some(f)) = (self.selected(), ui.fonts.get(font)) {
            // Окно выбранного текста (`m_wndSelText`): клиент — внутри рамки панели (`GetClientBounds`) и ещё на `m_space`.
            let left = ui.pane_bar_used(&w.pane, 0) + COMBO_SPACE;
            let clip = clipped.intersect(&Rect::new(text_r.x + left, text_r.y, btn.x - text_r.x - left, text_r.h));
            let th = text::extent(f, caption).1;
            let line = text::Line { x: text_r.x + left, y: text_r.y + (text_r.h - th) * 0.5, text: caption.clone(), color: text_color };
            draw_caption(f, &line, &clip, out);
        }
        if self.open {
            ui.paint_pane(&w.pane, w.pane_flags, &rel(&list_r), color, original, clipped, out);
            let bar = ui.pane_bar_used(&w.pane, 0);
            let clip = clipped.intersect(&list_r);
            if let Some(f) = ui.fonts.get(font) {
                for (i, (_, _, caption)) in self.items.iter().enumerate().skip(self.top).take(self.visible(ui)) {
                    let y = list_r.y + bar + (i - self.top) as f32 * item_h;
                    let row = Rect::new(list_r.x, y, list_r.w, item_h);
                    let c = if inside(&row, mouse.0, mouse.1) || i == self.sel { 0xFF23_781B } else { text_color };
                    let line = text::Line { x: list_r.x + bar + COMBO_SPACE, y, text: caption.clone(), color: c };
                    draw_caption(f, &line, &clip, out);
                }
            }
        }
    }
}
