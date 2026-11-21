//! Вертикальная полоса прокрутки (`ScrollWnd`, `scroll.cpp` оригинала) для списков, которые рисуются сами, а не
//! окнами: место — доля `cur` (0…1) от наибольшего сдвига `max` (`SetScrollRect`), кнопки на концах двигают на высоту
//! полосы (`OnWndNotify`: шаг `высота / max` доли), нажатие на тело или бегунок переносит бегунок под мышь и тянет его
//! (`OnMouseButton0` → `OnMouseMove` с захватом мыши). Выключенная (`EnableWindow(false)`) полоса рисуется без
//! бегунка, кнопки — выключенными.

use super::menu::ScrollPane;
use super::{Rect, Sprite, Ui};

#[derive(Clone, Debug, Default)]
pub struct ScrollBar {
    cur: f32,
    max: f32,
    /// Включена ли (`ListBoxWnd::RecalcLayout`: содержимое не влезает).
    enabled: bool,
    /// Тянется бегунок: где его взяли (`m_hitPosInThumb`).
    track: Option<f32>,
}

fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}

impl ScrollBar {
    /// `SetScrollRect` по высоте видимой части и содержимого: влезает — сдвиг сброшен, полоса выключена.
    pub fn set_content(&mut self, view: f32, content: f32) {
        if view < content {
            self.max = content - view;
        } else {
            self.max = 0.0;
            self.cur = 0.0;
        }
        self.enabled = view + 0.001 < content;
        if !self.enabled {
            self.track = None;
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Сдвиг содержимого (`GetCurPos`).
    pub fn pos(&self) -> f32 {
        self.cur * self.max
    }

    /// `SetCurPos`: сдвиг в пределах полосы.
    pub fn set_pos(&mut self, p: f32) {
        self.cur = if self.max <= 0.001 { 0.0 } else { (p / self.max).clamp(0.0, 1.0) };
    }

    /// Части полосы на экране (`RecalcLayot`, `GetBodyRect`, `GetThumbRect`): кнопка вверх, тело, бегунок, кнопка вниз.
    pub fn rects(&self, pane: &ScrollPane, bar: &Rect) -> [Rect; 4] {
        let w = pane.width();
        let prev = Rect::new(bar.x + (w - pane.btn.0) * 0.5, bar.y, pane.btn.0, pane.btn.1);
        let next = Rect::new(prev.x, bar.y + bar.h - pane.btn.1, pane.btn.0, pane.btn.1);
        let body = Rect::new(bar.x + (w - pane.bar_width) * 0.5, bar.y + pane.btn.1, pane.bar_width, bar.h - pane.btn.1 * 2.0);
        let thumb = Rect::new(bar.x + (w - pane.thumb.0) * 0.5, body.y + (body.h - pane.thumb.1) * self.cur, pane.thumb.0, pane.thumb.1);
        [prev, body, thumb, next]
    }

    /// Нажатие в полосе `bar`. `true` — попало в полосу (у выключенной тоже: она забирает щелчок).
    pub fn press(&mut self, pane: &ScrollPane, bar: &Rect, x: f32, y: f32) -> bool {
        if !inside(bar, x, y) {
            return false;
        }
        if !self.enabled {
            return true;
        }
        let [prev, _, thumb, next] = self.rects(pane, bar);
        let step = if self.max > 0.0 { bar.h / self.max } else { 0.0 };
        if inside(&prev, x, y) {
            self.cur = (self.cur - step).clamp(0.0, 1.0);
        } else if inside(&next, x, y) {
            self.cur = (self.cur + step).clamp(0.0, 1.0);
        } else {
            self.track = Some(crate::cpp::clamp(y - thumb.y, 0.0, pane.thumb.1 - 1.0));
            self.motion(pane, bar, y);
        }
        true
    }

    /// Мышь двигается: тянущийся бегунок — под неё. `true` — тянется.
    pub fn motion(&mut self, pane: &ScrollPane, bar: &Rect, y: f32) -> bool {
        let Some(hit) = self.track else { return false };
        let [_, body, _, _] = self.rects(pane, bar);
        let span = body.h - pane.thumb.1;
        if span > 0.0 {
            self.cur = ((y - body.y - hit) / span).clamp(0.0, 1.0);
        }
        true
    }

    pub fn release(&mut self) {
        self.track = None;
    }

    pub fn dragging(&self) -> bool {
        self.track.is_some()
    }

    /// `ScrollWnd::OnPaint` и кнопки (`ButtonWnd::OnNcPaint`): тело панелью полосы (выступает на `scrollSpace`),
    /// бегунок картинкой, если влезает; кнопки — панелями по состоянию. `clip` — где можно рисовать (экран).
    pub fn paint(&self, ui: &Ui, pane: &ScrollPane, bar: &Rect, clip: &Rect, mouse: (f32, f32), out: &mut Vec<Sprite>) {
        let screen = Rect::new(0.0, 0.0, ui.width, ui.height);
        let [prev, body, thumb, next] = self.rects(pane, bar);
        let painted = Rect::new(body.x, body.y - pane.space, body.w, body.h + pane.space * 2.0);
        // Выключенная: своё состояние панели, если оно есть, иначе цвет схемы 3.
        let (clr, state) = match self.enabled {
            true => (0xFFFF_FFFF, 0),
            false if ui.panes.get(&pane.bar_pane).is_some_and(|p| p.frame[3].is_some() || p.bg[3].is_some()) => (0xFFFF_FFFF, 3),
            false => (ui.resolve(3), 0),
        };
        ui.paint_pane_state(&pane.bar_pane, 7, state, &painted, clr, &screen, clip, out);
        if self.enabled && thumb.h <= painted.h {
            ui.imaged(&screen, clip, &thumb, 0xFFFF_FFFF, pane.thumb_tex.clone(), [0.0, 0.0, 1.0, 1.0], out);
        }
        for (r, name) in [(prev, &pane.prev_pane), (next, &pane.next_pane)] {
            let (state, clr) = match self.enabled {
                false => (3, ui.resolve(3)),
                true if inside(&r, mouse.0, mouse.1) => (2, 0xFFFF_FFFF),
                true => (0, 0xFFFF_FFFF),
            };
            ui.paint_pane_state(name, 7, state, &r, clr, &screen, clip, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane() -> ScrollPane {
        ScrollPane {
            bar_width: 35.0,
            thumb: (40.0, 40.0),
            btn: (40.0, 40.0),
            space: -2.5,
            thumb_tex: None,
            bar_pane: String::new(),
            prev_pane: String::new(),
            next_pane: String::new(),
        }
    }

    /// Как `ScrollWnd`: влезающее содержимое выключает полосу и сбрасывает сдвиг; кнопка — на высоту полосы; нажатие
    /// на тело ставит бегунок под мышь и тянет его.
    #[test]
    fn scroll_bar_like_scroll_wnd() {
        let p = pane();
        let bar = Rect::new(100.0, 0.0, 40.0, 500.0);
        let mut s = ScrollBar::default();
        s.set_content(500.0, 400.0);
        assert!(!s.enabled());
        assert!(s.press(&p, &bar, 110.0, 480.0));
        assert_eq!(s.pos(), 0.0);
        s.set_content(500.0, 1500.0);
        assert!(s.enabled());
        s.press(&p, &bar, 110.0, 480.0);
        assert_eq!(s.pos(), 500.0);
        s.press(&p, &bar, 110.0, 10.0);
        assert_eq!(s.pos(), 0.0);
        // Тело: 40…460, бегунок 40, ход 380. Ниже бегунка место взятия — его низ (39): мышь на 40 + 39 + 190 — середина.
        s.press(&p, &bar, 110.0, 40.0 + 39.0 + 190.0);
        assert!(s.dragging());
        assert!((s.pos() - 500.0).abs() < 0.5, "{}", s.pos());
        s.motion(&p, &bar, 1000.0);
        assert_eq!(s.pos(), 1000.0);
        s.release();
        assert!(!s.motion(&p, &bar, 0.0));
        s.set_content(500.0, 450.0);
        assert_eq!(s.pos(), 0.0);
        assert!(!s.press(&p, &bar, 10.0, 10.0));
    }
}
