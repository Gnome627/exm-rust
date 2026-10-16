//! Окна катсцены: панель (`CinemaPanel`, `cinemapanel.xml`, окно `IW_WND_CINEMA_PANEL`) и
//! затемнение (`CinemaFadePanel`). Ход и сообщения панели считает катсцена (`cinematic.rs`), здесь —
//! только её вид.
//!
//! Обычная панель — полосы кадра сверху и снизу (`UpPanel`, `DownPanel`), тень под текстом
//! (`wndPortraitOverlay`), текст сообщения (`wndText`) и портреты говорящих (`wndPortrait_0/1` —
//! модели людей с анимацией, их пока нет). Панель прокрутки (`msgType="SCROLL"`, вступление
//! рассказчика) — картинка во весь кадр с тенями сверху и снизу и текст, который едет вверх
//! (`AutoScrollTextWnd`).

use super::{game_path, text, Rect, Sprite, Ui};
use crate::cinematic::View;
use crate::game::Game;

pub struct Cinema {
    pub wnd: usize,
    text: Option<usize>,
    /// Окна обычной панели и панели прокрутки в порядке `GetControlsByPanelType`.
    normal: Vec<usize>,
    scroll: Vec<usize>,
    scroll_image: [Option<usize>; 3],
    scroll_text: Option<usize>,
    /// Какие окна сейчас стоят в панели: прокрутка или обычные (`ShowControlsForPanelType`).
    showing_scroll: Option<bool>,
    /// Сообщение прокрутки, его шрифт (`fontSize`), скорость в точках в секунду, сколько оно едет.
    scroll_msg: Option<(String, usize, f32, f32)>,
    /// Прозрачность затемнения.
    pub fade: Option<u8>,
}

impl Cinema {
    /// `CinemaPanel::GameDataSetup`: окна по именам; панель — вне экрана, пока её не покажут.
    pub fn new(ui: &mut Ui, wnd: usize) -> Cinema {
        let find = |ui: &Ui, n: &str| ui.find(wnd, n);
        let text = find(ui, "wndText");
        let portraits = [find(ui, "wndPortrait_0"), find(ui, "wndPortrait_1")];
        let normal: Vec<usize> = [text, find(ui, "wndPortraitOverlay"), find(ui, "UpPanel"), find(ui, "DownPanel")].into_iter().flatten().collect();
        let scroll_image = [find(ui, "wndScrollImage"), find(ui, "wndScrollImageUpOverlay"), find(ui, "wndScrollImageDownOverlay")];
        let scroll_text = find(ui, "wndScrollText");
        let scroll: Vec<usize> = [scroll_image[1], scroll_image[2], scroll_text, scroll_image[0]].into_iter().flatten().collect();
        // Моделей людей в окнах пока нет — портреты не показываются.
        for p in portraits.into_iter().flatten() {
            ui.detach(p);
        }
        ui.detach(wnd);
        let mut c = Cinema { wnd, text, normal, scroll, scroll_image, scroll_text, showing_scroll: None, scroll_msg: None, fade: None };
        c.show_controls(ui, false);
        c
    }

    /// `ShowControlsForPanelType`: все окна панели вынимаются, окна нужного вида встают обратно.
    fn show_controls(&mut self, ui: &mut Ui, scroll: bool) {
        if self.showing_scroll == Some(scroll) {
            return;
        }
        for &c in self.normal.iter().chain(&self.scroll) {
            ui.detach(c);
        }
        for &c in if scroll { &self.scroll } else { &self.normal } {
            ui.wnds[c].parent = Some(self.wnd);
            ui.wnds[self.wnd].children.push(c);
        }
        self.showing_scroll = Some(scroll);
    }

    /// Кадр: панель на экране или нет (`ShowWindow(IW_WND_CINEMA_PANEL)`), её вид, текст
    /// сообщения, картинки прокрутки; затемнение.
    pub fn update(&mut self, ui: &mut Ui, game: &Game, v: &View) {
        let attached = ui.wnds[self.wnd].parent.is_some();
        if v.panel && !attached {
            let root = ui.root;
            ui.wnds[self.wnd].parent = Some(root);
            ui.wnds[root].children.push(self.wnd);
        } else if !v.panel && attached {
            ui.detach(self.wnd);
        }
        self.show_controls(ui, v.scroll);
        if let Some(t) = self.text {
            ui.wnds[t].caption = v.text.clone().unwrap_or_default();
        }
        self.scroll_msg = None;
        if let Some(m) = &v.scroll_msg {
            for (w, img) in self.scroll_image.iter().zip([&m.image, &m.up_overlay, &m.down_overlay]) {
                if let Some(w) = *w {
                    ui.wnds[w].image = game_path(game, img);
                }
            }
            // `SetupTextScroll`: шрифт — кегль сообщения от шрифта 0, скорость — строк в секунду
            // × высота строки «Ag» (`PrecalcScrollPixelSpeed`).
            let font = if m.font_size == -1.0 { 0 } else { text::scaled_font(&mut ui.fonts, 0, m.font_size) };
            let line = ui.fonts.get(font).map_or(16.0, |f| text::extent(f, "Ag").1);
            self.scroll_msg = Some((m.text.clone(), font, m.scroll_speed * line, v.scroll_time));
        }
        self.fade = v.fade;
    }

    /// Текст прокрутки (`AutoScrollTextWnd::DrawWndText`): начинается под нижним краем окна и едет
    /// вверх, обрезан окном.
    pub fn paint(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        let (Some(w), Some((caption, font, speed, time))) = (self.scroll_text.filter(|&w| w == id), &self.scroll_msg) else { return };
        let Some(font) = ui.fonts.get(*font) else { return };
        let wnd = &ui.wnds[w];
        let c = wnd.client();
        let client = Rect::new(original.x + c.x, original.y + c.y, c.w, c.h);
        let y = client.y + client.h - speed * time;
        let caption = format!("@{:08x}{caption}", ui.resolve(wnd.text_color));
        for l in text::wrap(font, &caption, client.x, y, c.w) {
            text::draw_line(font, &l, wnd.format, clipped, out);
        }
    }

    /// Затемнение поверх всего (`CinemaFadePanel::OnPaint`): чёрный с прозрачностью хода.
    pub fn fade_sprite(&self, ui: &Ui) -> Option<Sprite> {
        let a = self.fade?;
        Some(Sprite { texture: None, rect: Rect::new(0.0, 0.0, ui.width, ui.height), uv: [0.0, 0.0, 1.0, 1.0], color: (a as u32) << 24, quad: None })
    }
}
