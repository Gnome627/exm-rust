//! Заставка загрузки карты (`SplashWnd`, окно `IW_WND_SPLASH`): картинка карты из `splashes` её
//! `LevelInfo`, панели сверху и снизу, полоса хода загрузки и надпись стадии. Показывается, пока карта
//! грузится (переезд, новая игра, сейв, запуск): ход приходит от `crate::loading::put` (`ShowSplash`).

use super::{Sprite, Ui};
use crate::game::Game;

/// Картинка заставки карты (`SplashWnd::GetLevelSplashes` → `LevelInfo::GetSplashes`): первая из
/// списка `splashes`. `GetRandomImage` выбирает другую, чем на экране, — у карт игры она одна.
pub fn image(game: &Game, map: &str) -> Option<String> {
    let path = game.config_str("pathToLevelInfo").unwrap_or("data\\if\\diz\\levelinfo.xml").to_string();
    let doc = crate::formats::xml::load(&super::game_path(game, &path)?).ok()?;
    let info = doc.children_named("LevelInfo").find(|i| i.attr("name").is_some_and(|n| n.eq_ignore_ascii_case(map)))?;
    info.attr("splashes")?.split_whitespace().next().map(str::to_string)
}

pub struct Splash {
    ui: Ui,
    bar: Option<usize>,
    label: Option<usize>,
    /// `m_numSplashes`: сколько стадий (смен надписи) займёт вся полоса.
    num: i32,
    /// `m_curSplash`: номер текущей стадии, до первой — −1.
    cur: i32,
    /// `m_text`: стадия, с которой пришёл последний ход (а не показанная надпись).
    text: String,
    /// Грузится главное меню: надпись всегда «Загрузка» (`MainMenuLoading`).
    main_menu: bool,
}

impl Splash {
    /// Окно заставки карты `map` (`StartSplashing(num)`: картинка, полоса на нуле, надпись пуста).
    /// У оригинала `num` подобран под его серверы (11 стадий, сейв с другой карты — 12); здесь — под число
    /// стадий своей загрузки, чтобы полоса доходила до конца с её концом.
    pub fn new(game: &Game, map: &str, num: i32, main_menu: bool) -> Option<Splash> {
        let mut ui = { let (w, h) = crate::ui::layout::space(); Ui::new(game, map, w, h) };
        let root = ui.root;
        let wnd = ui.load(game, &crate::ui::layout::dialog(game, "splashwnd.xml"), root)?;
        if let Some(img) = ui.find(wnd, "wndImage") {
            ui.wnds[img].image = image(game, map).and_then(|s| super::game_path(game, &s));
        }
        let bar = ui.find(wnd, "progressBar").filter(|&b| ui.wnds[b].progress.is_some());
        if let Some(p) = bar.and_then(|b| ui.wnds[b].progress.as_mut()) {
            p.min = 0.0;
            p.set_max(100.0);
            p.cur = 0.0;
        }
        let label = ui.find(wnd, "lblText");
        if let Some(l) = label {
            ui.wnds[l].caption = String::new();
        }
        Some(Splash { ui, bar, label, num, cur: -1, text: String::new(), main_menu })
    }

    /// Ход загрузки (`ShowSplash`): новая стадия меняет надпись и номер стадии, полоса встаёт на
    /// `(стадия·100 + proc) / num`. Ответ — надо ли перерисовать (сменилась надпись или пиксель полосы).
    pub fn show(&mut self, proc: i32, stage: &str) -> bool {
        if self.num <= 0 {
            return false;
        }
        let changed = stage != self.text;
        if changed {
            let text = if self.main_menu { self.ui.string("MainMenuLoading") } else { stage.split('+').map(|id| self.ui.string(id)).collect::<Vec<_>>().join(" ") };
            self.text = stage.to_string();
            if let Some(l) = self.label {
                self.ui.wnds[l].caption = text;
            }
            self.cur = (self.cur + 1).min(self.num);
        }
        let Some(b) = self.bar else { return changed };
        let width = self.ui.wnds[b].bounds.w;
        let Some(p) = self.ui.wnds[b].progress.as_mut() else { return changed };
        // `GetValueInPixel`: заполнение полосы в точках.
        let pixel = |p: &super::Progress| ((p.cur - p.min) / (p.max - p.min).max(f32::EPSILON) * width) as i32;
        let before = pixel(p);
        p.set_cur((self.cur as f32 * 100.0 + proc as f32) / self.num as f32);
        changed || pixel(p) != before
    }

    /// Заполнение полосы, 0–100.
    pub fn value(&self) -> f32 {
        self.bar.and_then(|b| self.ui.wnds[b].progress.as_ref()).map_or(0.0, |p| p.cur)
    }

    /// Надпись стадии на экране.
    pub fn caption(&self) -> &str {
        self.label.map_or("", |l| self.ui.wnds[l].caption.as_str())
    }

    /// Кадр заставки: чёрный экран (`ClearViewport`) и окно поверх.
    pub fn sprites(&self) -> Vec<Sprite> {
        let mut out = vec![Sprite { texture: None, rect: super::Rect::new(0.0, 0.0, self.ui.width, self.ui.height), uv: [0.0, 0.0, 1.0, 1.0], color: 0xFF00_0000, quad: None }];
        out.extend(self.ui.paint(&|_, _, _, _| {}, &|_, _, _, _| {}));
        out
    }
}

/// Заставка на экране окна: своё окно и свой проход интерфейса. Рендер карты во время загрузки
/// пересоздаётся (`Renderer::for_level`), поэтому заставка рисуется мимо него — как `ShowSplash` оригинала,
/// который сам начинает и показывает кадр посреди загрузки.
pub struct Screen {
    pub splash: Splash,
    pass: crate::render::ui::UiPass,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl Screen {
    pub fn new(splash: Splash, device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Screen {
        let pass = crate::render::ui::UiPass::new(device, queue, format);
        Screen { splash, pass, device: device.clone(), queue: queue.clone() }
    }

    /// Ход загрузки: перерисовать заставку, если что-то на ней сменилось.
    pub fn put(&mut self, surface: &wgpu::Surface, proc: i32, stage: &str) {
        if self.splash.show(proc, stage) {
            self.present(surface);
        }
    }

    /// Нарисовать заставку и показать кадр.
    pub fn present(&mut self, surface: &wgpu::Surface) {
        let Ok(frame) = surface.get_current_texture() else { return };
        let view = frame.texture.create_view(&Default::default());
        self.pass.sprites = self.splash.sprites();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.pass.draw(&self.device, &self.queue, &mut encoder, &view);
        self.queue.submit([encoder.finish()]);
        frame.present();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn stages_fill_the_bar() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut s = Splash::new(&game, "r1m3", 4, false).expect("заставка");
        assert!(s.show(0, "LoadingDots"));
        assert_eq!(s.caption(), "ЗАГРУЗКА ...");
        assert_eq!(s.value(), 0.0);
        // Тот же текст, процент сменился — только полоса.
        assert!(s.show(100, "LoadingDots"));
        assert_eq!(s.value(), 25.0);
        assert!(!s.show(100, "LoadingDots"));
        s.show(50, "Loading+StaticModelsServer");
        assert_eq!(s.caption(), "Загрузка статических объектов");
        assert_eq!(s.value(), 37.5);
        s.show(0, "LoadWorld");
        s.show(100, "InitWorld");
        assert_eq!(s.value(), 100.0);
        // Главное меню всегда пишет «Загрузка».
        let mut m = Splash::new(&game, "mainmenu", 4, true).expect("заставка");
        m.show(0, "LoadWorld");
        assert_eq!(m.caption(), "Загрузка");
    }
}
