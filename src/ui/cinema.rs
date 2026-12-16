//! Окна катсцены: панель (`CinemaPanel`, `cinemapanel.xml`, окно `IW_WND_CINEMA_PANEL`) и
//! затемнение (`CinemaFadePanel`). Ход и сообщения панели считает катсцена (`cinematic.rs`), здесь —
//! только её вид.
//!
//! Обычная панель — полосы кадра сверху и снизу (`UpPanel`, `DownPanel`), тень под текстом
//! (`wndPortraitOverlay`), текст сообщения (`wndText`) и портреты говорящих (`wndPortrait_0/1` — `ItemModelWnd`
//! с моделью сообщения и «жестами»; событий кадра им не дают — сами не вращаются). Панель прокрутки (`msgType="SCROLL"`, вступление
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
    /// Портреты (`m_wndsPortraits`), показанное сообщение, случайности анимации.
    portraits: [Option<super::model::ModelWnd>; 2],
    shown_msg: Option<i32>,
    rand: crate::combat::Rand,
}

impl Cinema {
    /// `CinemaPanel::GameDataSetup`: окна по именам; панель — вне экрана, пока её не покажут.
    pub fn new(ui: &mut Ui, wnd: usize) -> Cinema {
        let find = |ui: &Ui, n: &str| ui.find(wnd, n);
        let text = find(ui, "wndText");
        let portraits = [find(ui, "wndPortrait_0"), find(ui, "wndPortrait_1")];
        // Портреты — `ItemModelWnd` из образцов; окна стоят в панели, пустой портрет не рисуется.
        let portraits = portraits.map(|p| {
            p.map(|p| {
                let m = ui.from_pattern(p, "ItemModelWnd");
                ui.detach(m);
                let mut v = super::model::ModelWnd::item(ui, m);
                v.rotate = false;
                v
            })
        });
        let pw = portraits.each_ref().map(|p| p.as_ref().map(|p| p.wnd));
        let normal: Vec<usize> = [text, find(ui, "wndPortraitOverlay"), pw[0], pw[1], find(ui, "UpPanel"), find(ui, "DownPanel")].into_iter().flatten().collect();
        let scroll_image = [find(ui, "wndScrollImage"), find(ui, "wndScrollImageUpOverlay"), find(ui, "wndScrollImageDownOverlay")];
        let scroll_text = find(ui, "wndScrollText");
        let scroll: Vec<usize> = [scroll_image[1], scroll_image[2], scroll_text, scroll_image[0]].into_iter().flatten().collect();
        ui.detach(wnd);
        let mut c = Cinema { wnd, text, normal, scroll, scroll_image, scroll_text, showing_scroll: None, scroll_msg: None, fade: None, portraits, shown_msg: None, rand: crate::combat::Rand::new(1) };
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
        // Портреты: новое сообщение — `SetupPortrait`, конец сообщения — `ClearNormal` (оба пусты).
        let id = v.message.as_ref().map(|m| m.0);
        if id != self.shown_msg {
            self.shown_msg = id;
            for p in self.portraits.iter_mut().flatten() {
                p.clear(ui);
            }
            if let Some((_, m)) = v.message.as_ref().filter(|(_, m)| !m.model.is_empty()) {
                if let Some(p) = self.portraits[m.slot.clamp(0, 1) as usize].as_mut() {
                    if p.set_model_look(&m.model, m.skin, m.cfg) {
                        let mv = [10, 11, crate::anim::DEATH1, crate::anim::DEATH2][self.rand.next() as usize % 4];
                        if !p.set_action(mv) {
                            p.set_action(crate::anim::MOVE1);
                        }
                    }
                    p.set_autosized(m.autosized);
                    let pitch = if m.autosized { p.default_pitch() } else { 0.0 };
                    p.set_pitch(pitch);
                }
            }
        }
        for p in self.portraits.iter_mut().flatten() {
            p.talk_update(&mut self.rand);
            p.tick(ui);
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
        // `Wnd::DrawWndText`: формат задаёт опорную точку строки внутри области текста.
        let x = client.x + match wnd.format {
            text::TF_CENTER => client.w * 0.5,
            text::TF_RIGHT => client.w,
            _ => 0.0,
        };
        let y = client.y + client.h - speed * time;
        let clip = clipped.intersect(&client);
        let caption = format!("@{:08x}{caption}", ui.resolve(wnd.text_color));
        for l in text::wrap(font, &caption, x, y, client.w) {
            text::draw_line(font, &l, wnd.format, &clip, out);
        }
    }

    /// Затемнение поверх всего (`CinemaFadePanel::OnPaint`): чёрный с прозрачностью хода.
    pub fn fade_sprite(&self, ui: &Ui) -> Option<Sprite> {
        let a = self.fade?;
        Some(Sprite { texture: None, rect: Rect::new(0.0, 0.0, ui.width, ui.height), uv: [0.0, 0.0, 1.0, 1.0], color: (a as u32) << 24, quad: None })
    }
}
