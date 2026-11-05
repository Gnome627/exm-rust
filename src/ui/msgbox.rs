//! Окно сообщения (`MsgBox`, `RunMsgBoxDlg`): заголовок, текст и одна-три кнопки из заготовки
//! `msgbox.xml`. Раскладка — `MsgBox::RecalcLayot`: в окно попадает только нужное (заголовок, текст,
//! кнопки с подложками, линии между ними, рамка и затемнение экрана), ширина — по самому широкому из
//! них плюс рамка, всё по середине; места по вертикали — от соседа с отступом, как в заготовке;
//! высота — по нижнему ребёнку плюс поле под ним из заготовки; окно — по центру экрана, а потом
//! растягивается на весь экран (`HackedExpandToScreen`), чтобы затемнение легло на всё. Окно
//! модальное: пока оно открыто, остальной интерфейс мышь не получает.

use super::{text, Rect, Ui};
use crate::game::Game;
use std::collections::HashMap;

/// Кнопки по флагам (`m_msgBoxFlags & 3`): 1 — «ОК», 2 — «Да» и «Нет», 3 — «Да», «Нет», «Отмена».
pub const MB_OK: u32 = 1;

pub struct MsgBox {
    pub wnd: usize,
    buttons: [Option<usize>; 3],
    /// Нажатая кнопка (ждёт отпускания над собой).
    pressed: Option<usize>,
    flags: u32,
    /// Окно текста (`wndMsg`), если текст есть: `set_text` меняет его на месте.
    msg: Option<usize>,
}

impl MsgBox {
    /// Создать и показать поверх всего (`CreateMsgBox` + `ShowWindow`).
    pub fn show(ui: &mut Ui, game: &Game, title: &str, msg: &str, flags: u32) -> Option<MsgBox> {
        let root = ui.root;
        let wnd = ui.load(game, &crate::ui::layout::dialog(game, "msgbox.xml"), root)?;
        // Окно — первым ребёнком корня: рисуется поверх всех.
        ui.wnds[root].children.retain(|&c| c != wnd);
        ui.wnds[root].children.insert(0, wnd);
        // Заготовка: места детей до перестановки (`m_pattern`).
        let pattern_box = ui.wnds[wnd].bounds;
        let pattern: HashMap<String, Rect> = ui.wnds[wnd].children.iter().map(|&c| (ui.wnds[c].name.clone(), ui.wnds[c].bounds)).collect();
        let find = |ui: &Ui, n: &str| ui.find(wnd, n);
        let (w_title, w_msg, up, down, frame, bg) = (find(ui, "wndTitle"), find(ui, "wndMsg"), find(ui, "wndUpLine"), find(ui, "wndDownLine"), find(ui, "wndFrame"), find(ui, "wndBg"));
        let buttons = [0, 1, 2].map(|i| find(ui, &format!("button_{i}")));
        let embosses = [0, 1, 2].map(|i| find(ui, &format!("buttonEmboss_{i}")));
        // `RecalcLayot`: все дети вынимаются и добавляются нужные.
        for c in ui.wnds[wnd].children.clone() {
            ui.detach(c);
        }
        let add = |ui: &mut Ui, c: Option<usize>| {
            if let Some(c) = c {
                ui.wnds[c].parent = Some(wnd);
                ui.wnds[wnd].children.push(c);
            }
        };
        let attached = |ui: &Ui, c: Option<usize>| c.is_some_and(|c| ui.wnds[c].parent == Some(wnd));
        if !title.is_empty() {
            add(ui, w_title);
            if let Some(t) = w_title {
                ui.wnds[t].caption = title.to_string();
            }
        }
        if !msg.is_empty() {
            add(ui, w_msg);
            if let Some(m) = w_msg {
                ui.wnds[m].caption = msg.to_string();
            }
        }
        let n = (flags & 3) as usize;
        for i in 0..n {
            add(ui, buttons[i]);
            add(ui, embosses[i]);
        }
        let first = match n {
            1 => "^ok^",
            2 | 3 => "^yes^",
            _ => "",
        };
        if let Some(b) = buttons[0].filter(|_| n > 0) {
            ui.wnds[b].caption = ui.init_string(first);
        }
        if !title.is_empty() && !msg.is_empty() {
            add(ui, up);
        }
        if n > 0 && (!msg.is_empty() || !title.is_empty()) {
            add(ui, down);
        }
        add(ui, frame);
        add(ui, bg);

        let pat = |name: &str| pattern.get(name).copied().unwrap_or_default();
        let measure = |ui: &Ui, w: Option<usize>, s: &str| -> (f32, f32) {
            let Some(w) = w.filter(|_| !s.is_empty()) else { return (0.0, 0.0) };
            let wd = &ui.wnds[w];
            ui.measure(s, wd.font, wd.attr("wrap").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0), pat(&wd.name).w)
        };
        let title_sz = measure(ui, w_title, title);
        let msg_sz = measure(ui, w_msg, msg);
        // Кнопки и подложки в ряд с промежутком из заготовки.
        let row = |ui: &Ui, list: &[Option<usize>; 3], prefix: &str| -> (f32, f32) {
            let (mut w, mut h) = (0.0f32, 0.0f32);
            for c in list.iter().flatten().filter(|&&c| ui.wnds[c].parent == Some(wnd)) {
                w += ui.wnds[*c].bounds.w;
                h = h.max(ui.wnds[*c].bounds.h);
            }
            if n > 1 {
                let (b0, b1) = (pat(&format!("{prefix}0")), pat(&format!("{prefix}1")));
                w += (n as f32 - 1.0) * (b1.x - (b0.x + b0.w));
            }
            (w, h)
        };
        let buttons_sz = row(ui, &buttons, "button_");
        let embosses_sz = row(ui, &embosses, "buttonEmboss_");
        let max_child = msg_sz.0.max(title_sz.0).max(buttons_sz.0).max(embosses_sz.0);
        // `CalcSelfWidthByChildrensMaxWidth`: рамка с двух сторон и края клиента рамки.
        let frame_w = frame.and_then(|f| ui.panes.get(&ui.wnds[f].pane)).and_then(|p| p.frame[0]).map_or(0.0, |f| ui.frames[f].bar_width);
        let edges = frame.map_or([0.0; 4], |f| ui.wnds[f].client_edges);
        let width = frame_w * 2.0 + edges[2] + max_child + edges[0];
        ui.wnds[wnd].bounds.w = width;
        // `SetTitleBounds`.
        if attached(ui, w_title) {
            let t = w_title.unwrap();
            ui.wnds[t].bounds = Rect::new((width - title_sz.0) * 0.5, pat("wndTitle").y, title_sz.0, title_sz.1);
        }
        // `SetUpLineBounds`: высота — 0, как в оригинале.
        if attached(ui, up) {
            let (pu, pt, tb) = (pat("wndUpLine"), pat("wndTitle"), ui.wnds[w_title.unwrap()].bounds);
            ui.wnds[up.unwrap()].bounds = Rect::new(pu.x, (pu.y - (pt.h + pt.y)) + tb.h + tb.y, width - pu.x * 2.0, 0.0);
        }
        // `SetMsgBounds`.
        if attached(ui, w_msg) {
            let y = if attached(ui, w_title) {
                let (pm, pu, ub) = (pat("wndMsg"), pat("wndUpLine"), up.map_or(Rect::default(), |u| ui.wnds[u].bounds));
                (pm.y - (pu.h + pu.y)) + ub.h + ub.y
            } else {
                pat("wndTitle").y
            };
            ui.wnds[w_msg.unwrap()].bounds = Rect::new((width - msg_sz.0) * 0.5, y, msg_sz.0, msg_sz.1);
        }
        // `SetDownLineBounds`: от текста (или заголовка) с отступом заготовки.
        if attached(ui, down) {
            let pd = pat("wndDownLine");
            let y = if attached(ui, w_msg) {
                let (pm, mb) = (pat("wndMsg"), ui.wnds[w_msg.unwrap()].bounds);
                (pd.y - (pm.h + pm.y)) + mb.h + mb.y
            } else {
                let (pt, tb) = (pat("wndTitle"), ui.wnds[w_title.unwrap()].bounds);
                (pd.y - (pt.h + pt.y)) + tb.h + tb.y
            };
            let h = ui.wnds[down.unwrap()].bounds.h;
            ui.wnds[down.unwrap()].bounds = Rect::new(pd.x, y, width - pd.x * 2.0, h);
        }
        // `SetButtonsBounds`, `SetIdioticEmbossesBounds`: ряд по середине под нижней линией.
        if n > 0 {
            let db = down.map_or(Rect::default(), |d| ui.wnds[d].bounds);
            let pd = pat("wndDownLine");
            for (list, prefix, size) in [(&buttons, "button_", buttons_sz), (&embosses, "buttonEmboss_", embosses_sz)] {
                let (b0, b1) = (pat(&format!("{prefix}0")), pat(&format!("{prefix}1")));
                let gap = b1.x - (b0.x + b0.w);
                let mut x = (width - size.0) * 0.5;
                let shown: Vec<usize> = list.iter().flatten().copied().filter(|&c| ui.wnds[c].parent == Some(wnd)).collect();
                for c in shown {
                    let pb = pat(&ui.wnds[c].name);
                    let b = &mut ui.wnds[c].bounds;
                    b.x = x;
                    b.y = db.y + db.h + (pb.y - (pd.h + pd.y));
                    x += b.w + gap;
                }
            }
        }
        // `CalcSelfHeight`: нижний ребёнок (кроме рамки и затемнения) и поле под ним из заготовки.
        let mut bottom = 0.0f32;
        let mut lowest = String::new();
        for &c in &ui.wnds[wnd].children {
            if Some(c) == frame || Some(c) == bg {
                continue;
            }
            let b = ui.wnds[c].bounds;
            if b.y + b.h > bottom {
                bottom = b.y + b.h;
                lowest = ui.wnds[c].name.clone();
            }
        }
        let margin = if lowest.is_empty() { 0.0 } else { pattern_box.h - (pat(&lowest).y + pat(&lowest).h) };
        let height = margin + bottom;
        // `CenterOnScreen`, `HackedExpandToScreen`.
        let (x0, y0) = ((ui.width - width) * 0.5, (ui.height - height) * 0.5);
        if let Some(f) = frame {
            ui.wnds[f].bounds = Rect::new(0.0, 0.0, width, height);
        }
        for c in ui.wnds[wnd].children.clone() {
            if Some(c) != bg {
                ui.wnds[c].bounds.x += x0;
                ui.wnds[c].bounds.y += y0;
            }
        }
        ui.wnds[wnd].bounds = Rect::new(0.0, 0.0, ui.width, ui.height);
        let msg = w_msg.filter(|&m| attached(ui, Some(m)));
        Some(MsgBox { wnd, buttons, pressed: None, flags, msg })
    }

    /// Мышь (координаты интерфейса): нажатие и отпускание над кнопкой — ответ (`CloseModal` с номером
    /// кнопки: 1, 2, 3).
    pub fn mouse(&mut self, ui: &Ui, x: f32, y: f32, down: Option<bool>) -> Option<i32> {
        let over = self.buttons.iter().flatten().copied().find(|&b| {
            let r = ui.screen_rect(b);
            ui.wnds[b].parent == Some(self.wnd) && x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
        });
        match down {
            Some(true) => self.pressed = over,
            Some(false) => {
                let hit = over.filter(|&b| self.pressed == Some(b));
                self.pressed = None;
                if let Some(b) = hit {
                    return self.buttons.iter().position(|&x| x == Some(b)).map(|i| i as i32 + 1);
                }
            }
            None => {}
        }
        None
    }

    /// Клавиша: `Enter` — первая кнопка, `Esc` — «Отмена» (`CloseModal(3)`: у «ОК» это 1, у «Да/Нет» — 2).
    pub fn key(&self, enter: bool) -> i32 {
        if enter {
            return 1;
        }
        match self.flags & 3 {
            1 => 1,
            2 => 2,
            _ => 3,
        }
    }

    /// Сменить текст открытого окна (ход подключения к сетевой игре); раскладка остаётся от первого текста.
    pub fn set_text(&self, ui: &mut Ui, msg: &str) {
        if let Some(m) = self.msg {
            ui.wnds[m].caption = msg.to_string();
        }
    }

    /// Убрать окно.
    pub fn close(self, ui: &mut Ui) {
        ui.detach(self.wnd);
    }
}

impl Ui {
    /// Размер текста (`GfxServer::MeasureText`): без переноса — одна строка, с переносом — строки
    /// по ширине `width`.
    pub fn measure(&self, s: &str, font: i32, wrap: i32, width: f32) -> (f32, f32) {
        let Some(font) = self.fonts.get(font.max(0) as usize).or(self.fonts.first()) else { return (0.0, 0.0) };
        if wrap == 0 {
            return text::extent(font, s);
        }
        let lines = text::wrap(font, s, 0.0, 0.0, width);
        let w = lines.iter().map(|l| text::extent(font, &l.text).0).fold(0.0, f32::max);
        let h = lines.last().map_or(0.0, |l| l.y + text::extent(font, &l.text).1);
        (w, h)
    }
}
