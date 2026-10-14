//! Интерфейс езды (окна `TruxxUIManager` на карте): главная панель, радар, спидометр, здоровье и
//! топливо, оружие, прицел, сведения о цели, сообщения, таймер. Окна и их файлы — из
//! `uiwindows.xml` (путь `pathToUiWindows` в `config.cfg`), по `id`. Окна своих классов собираются
//! из заготовок, как `GameDataSetup` и `CreateFromPattern` оригинала: заготовка заменяется окном
//! класса, нужные дети переезжают под него.

use super::{Rect, Sprite, Ui, WS_IS_VISIBLE};
use crate::drive::{Drive, PlayerStatus};
use crate::formats::xml;
use crate::game::Game;
use std::collections::HashMap;
use std::time::Instant;

/// Окна экрана езды: `id` из `uiwindows.xml` и видно ли окно сразу.
const WINDOWS: [(&str, bool); 10] = [
    ("IW_WND_MAIN_GAME_INTERFACE", true),
    ("IW_WND_RADAR", true),
    ("IW_WND_SPEEDOMETER", true),
    ("IW_WND_DAMAGEINFO", true),
    ("IW_WND_WEAPON_INFO_LIST", true),
    ("IW_WND_CURSOR_MAIN", true),
    ("IW_WND_TARGET_INFO_IN_MAIN_INTERFACE", false),
    ("IW_WND_FADING_MSG_LIST", true),
    ("IW_WND_IMPORTANT_FADING_MSG_LIST", true),
    ("IW_WND_COUNTER", false),
];

/// Символ табло (`ElectronicDigitalWnd::Symbol`): цифры 0…9, двоеточие, «м», «км».
const SYMBOL_COLON: u8 = 10;
const SYMBOL_METER: u8 = 11;
const SYMBOL_KILOMETER: u8 = 12;

/// Электронное табло (`ElectronicDigitalWnd`): окна-цифры, слева направо.
struct Digital {
    wnd: usize,
    slots: Vec<usize>,
    reserved: Vec<bool>,
    symbols: Vec<Option<u8>>,
    /// Крупные цифры (`DIGITAL_SIZE_LARGE`).
    large: bool,
}

impl Digital {
    /// `CreateFromPattern`: окна-цифры — дети родителя образца с именем, содержащим «имя_», по
    /// порядку имён; встают под табло, табло — в конец детей родителя.
    fn from_pattern(ui: &mut Ui, pattern: usize, large: bool) -> Digital {
        let parent = ui.wnds[pattern].parent.unwrap_or(ui.root);
        let base = format!("{}_", ui.wnds[pattern].name);
        let mut digits: Vec<(String, usize)> = ui.wnds[parent].children.iter().filter(|&&c| ui.wnds[c].class == "ImageWnd" && ui.wnds[c].name.contains(&base)).map(|&c| (ui.wnds[c].name.clone(), c)).collect();
        digits.sort();
        let wnd = ui.from_pattern(pattern, "ElectronicDigitalWnd");
        let color = ui.wnds[wnd].text_color;
        let mut slots = Vec::new();
        for (_, d) in digits {
            ui.reparent(d, wnd);
            ui.wnds[d].color = color;
            ui.show(d, false);
            ui.wnds[d].image = None;
            slots.push(d);
        }
        let n = slots.len();
        Digital { wnd, slots, reserved: vec![false; n], symbols: vec![None; n], large }
    }

    fn texture(ui: &Ui, symbol: u8, large: bool) -> Option<std::path::PathBuf> {
        let s = match symbol {
            0..=9 => symbol.to_string(),
            SYMBOL_COLON => "Colon".into(),
            SYMBOL_METER => "Meter".into(),
            SYMBOL_KILOMETER => "Kilometer".into(),
            _ => return None,
        };
        ui.icon(&format!("Symbol_{s}_{}", if large { "Large" } else { "Small" }))
    }

    fn set(&mut self, ui: &mut Ui, slot: usize, symbol: Option<u8>) {
        self.reserved[slot] = true;
        self.symbols[slot] = symbol;
        let w = self.slots[slot];
        ui.show(w, symbol.is_some());
        ui.wnds[w].image = symbol.and_then(|s| Self::texture(ui, s, self.large));
    }

    /// `Clear`: все цифры погашены.
    fn clear(&mut self, ui: &mut Ui) {
        for i in 0..self.slots.len() {
            self.reserved[i] = false;
            self.symbols[i] = None;
            let w = self.slots[i];
            ui.show(w, false);
            ui.wnds[w].image = None;
        }
    }

    /// `ShowNumber`: число вправо в `reserved` мест (`%*d`), лишнее обрезается; пустые места —
    /// погашены или нули (`pad`).
    fn show_number(&mut self, ui: &mut Ui, number: i32, reserved: usize, pad: bool) {
        self.clear(ui);
        let mut text = format!("{:>width$}", number.max(0), width = reserved);
        text.truncate(reserved);
        for ch in text.chars() {
            let symbol = match ch {
                ' ' => pad.then_some(0),
                c => c.to_digit(10).map(|d| d as u8),
            };
            if let Some(slot) = self.reserved.iter().position(|r| !r) {
                self.set(ui, slot, symbol);
            }
        }
    }

    fn set_color(&self, ui: &mut Ui, color: u32) {
        for &w in &self.slots {
            ui.wnds[w].color = color;
        }
    }
}

/// Мигающая лампа (`TwinklingLampWnd`): горит, когда доля ≤ 0,25, мигает раз в 300 мс, пока доля
/// больше нуля.
struct Lamp {
    wnd: usize,
    value: f32,
    max: f32,
}

impl Lamp {
    fn from_pattern(ui: &mut Ui, pattern: usize) -> Lamp {
        Lamp { wnd: ui.from_pattern(pattern, "TwinklingLampWnd"), value: 0.0, max: 0.0 }
    }

    /// `UpdateLamp` (из `OnTick`).
    fn tick(&self, ui: &mut Ui, now_ms: u64) {
        let share = if self.max == 0.0 { 0.0 } else { self.value / self.max };
        let show = if share <= 0.25 {
            if share > 0.0 { (now_ms / 300) & 1 == 1 } else { true }
        } else {
            false
        };
        ui.show(self.wnd, show);
    }
}

/// Индикатор здоровья или топлива на главной панели (`HealthIndicatorInMainInterfaceWnd`,
/// `FuelIndicatorInMainInterfaceWnd`): полоса, лампа, число.
struct Gauge {
    bar: usize,
    lamp: Option<Lamp>,
    value: Option<Digital>,
    prev: (f32, f32),
}

impl Gauge {
    /// `CreateFromPattern`: из образца `pattern` (`wndHealth`, `wndFuel`) и окон накладки, лампы,
    /// полосы и числа его родителя — в этом порядке они встают под индикатор.
    fn from_pattern(ui: &mut Ui, pattern: usize, lamp: &str, bar: &str, value: &str, overlay: &str) -> Option<(usize, Gauge)> {
        let parent = ui.wnds[pattern].parent?;
        let me = {
            let mut w = ui.wnds[pattern].clone();
            w.class = "Indicator".into();
            w.children.clear();
            w.parent = None;
            ui.wnds.push(w);
            ui.wnds.len() - 1
        };
        let adopt = |ui: &mut Ui, child: usize| {
            ui.detach(child);
            let (px, py) = (ui.wnds[me].bounds.x, ui.wnds[me].bounds.y);
            ui.wnds[child].bounds.x -= px;
            ui.wnds[child].bounds.y -= py;
            ui.wnds[child].parent = Some(me);
            ui.wnds[me].children.push(child);
        };
        if let Some(o) = ui.find(parent, overlay) {
            adopt(ui, o);
        }
        let lamp = ui.find(parent, lamp).filter(|&l| ui.wnds[l].class == "ImageWnd").map(|l| Lamp::from_pattern(ui, l));
        if let Some(l) = &lamp {
            adopt(ui, l.wnd);
        }
        let bar = ui.find(parent, bar).filter(|&b| ui.wnds[b].progress.is_some())?;
        adopt(ui, bar);
        let value = ui.find(parent, value).map(|v| Digital::from_pattern(ui, v, true));
        if let Some(v) = &value {
            adopt(ui, v.wnd);
        }
        ui.detach(pattern);
        ui.wnds[me].parent = Some(parent);
        ui.wnds[parent].children.push(me);
        Some((me, Gauge { bar, lamp, value, prev: (f32::NAN, f32::NAN) }))
    }

    /// `FullUpdate`: полоса, число (округлённое к ближайшему), лампа — когда значение сменилось.
    fn update(&mut self, ui: &mut Ui, cur: f32, max: f32) {
        if (cur, max) != self.prev {
            if let Some(p) = ui.wnds[self.bar].progress.as_mut() {
                p.set_max(max);
                p.set_cur(cur);
            }
            if let Some(v) = self.value.as_mut() {
                v.show_number(ui, cur.round_ties_even() as i32, 4, false);
            }
            if let Some(l) = self.lamp.as_mut() {
                (l.value, l.max) = (cur, max);
            }
        }
        self.prev = (cur, max);
    }
}

/// Цвет прочности части (`DurabilityIndicatorInMainInterfaceWnd::GetColorByValue`).
fn durability_color(cur: f32, max: f32) -> u32 {
    if max == 0.0 {
        return 0xFF66_6666;
    }
    match cur / max {
        v if v < 0.001 => 0xFF66_6666,
        v if v <= 0.1 => 0xFFFF_3800,
        v if v <= 0.2 => 0xFFFF_5200,
        v if v <= 0.300_000_01 => 0xFFFF_6E00,
        v if v <= 0.400_000_01 => 0xFFFF_8F00,
        v if v <= 0.5 => 0xFFFF_A100,
        v if v <= 0.600_000_02 => 0xFFF2_B200,
        v if v <= 0.699_999_99 => 0xFFDD_C000,
        v if v <= 0.800_000_01 => 0xFFC3_CC00,
        v if v <= 0.899_999_98 => 0xFFA9_D700,
        v if v > 1.0 => 0xFFFF_FFFF,
        _ => 0xFF87_E400,
    }
}

/// Состояние сообщения (`FadingMsgItem`): показ, угасание, скрыто.
#[derive(Clone, Copy, PartialEq)]
enum MsgState {
    Show,
    Fade,
    Hide,
}

struct MsgItem {
    wnd: usize,
    state: MsgState,
    /// Мс в нынешнем состоянии.
    time: f32,
    /// Цвета фона и текста без угасания.
    color: u32,
    text_color: u32,
}

/// Список всплывающих сообщений (`FadingMsgList`): обычные — снизу вверх у левого края, до трёх;
/// важные — сверху вниз по центру, по одному.
struct FadingList {
    wnd: usize,
    important: bool,
    items: std::collections::VecDeque<MsgItem>,
    max_h: f32,
    extra_h: f32,
}

/// Числа сообщений (`AuxInfo`): промежуток, показ и угасание (мс), поля.
const MSG_SPACE: f32 = 8.0;
const MSG_SHOW_MS: f32 = 5000.0;
const MSG_FADE_MS: f32 = 1500.0;
const MSG_EDGE: (f32, f32) = (10.0, 5.0);

impl FadingList {
    /// `GameDataSetup`: обычные — `IW_WND_FADING_MSG_LIST`, важные — `IW_WND_IMPORTANT_FADING_MSG_LIST`.
    fn new(ui: &Ui, wnd: usize, important: bool) -> FadingList {
        let extra_h = if important { 46.0 } else { 40.0 };
        FadingList { wnd, important, items: Default::default(), max_h: ui.wnds[wnd].bounds.h - extra_h, extra_h }
    }

    fn summary_h(&self, ui: &Ui) -> f32 {
        if self.items.is_empty() {
            return 0.0;
        }
        self.items.iter().map(|i| ui.wnds[i.wnd].bounds.h).sum::<f32>() + (self.items.len() - 1) as f32 * MSG_SPACE
    }

    /// `AddMsgT`: `SetupForMsg` и `InsertMsg`.
    fn add(&mut self, ui: &mut Ui, text: String) {
        let important = self.important;
        let w = ui.wnds[self.wnd].bounds.w;
        // Шрифт: обычные — 1, важные — подобранный под 16 (здесь — 0).
        let font = if important { 0 } else { 1 };
        let text_h = ui.fonts.get(font).map_or(0.0, |f| {
            let lines = super::text::wrap(f, &text, 0.0, 0.0, w - MSG_EDGE.0 * 2.0);
            lines.last().map_or(0.0, |l| l.y + super::text::extent(f, &l.text).1)
        });
        let h = (MSG_EDGE.1 * 2.0 + text_h).max(if important { 38.0 } else { 32.0 });
        let mut attrs = HashMap::new();
        attrs.insert("wrap".to_string(), "2".to_string());
        let item = super::Wnd {
            name: "FadingMsgItem".into(),
            class: "FadingMsgItem".into(),
            bounds: Rect::new(0.0, if important { 0.0 } else { ui.wnds[self.wnd].bounds.h - h }, w, h),
            style: if important { 3840 } else { 2816 },
            color: 0,
            text_color: 0xFFFF_FFFF,
            caption: text,
            font: font as i32,
            format: if important { super::text::TF_CENTER } else { super::text::TF_LEFT },
            pane_flags: 0,
            client_edges: [MSG_EDGE.0, MSG_EDGE.1, MSG_EDGE.0, MSG_EDGE.1],
            back: ui.icon("FadingMsgBg"),
            image: None,
            attrs,
            parent: None,
            children: Vec::new(),
            offset: (0.0, 0.0),
            progress: None,
        };
        let id = ui.add(item, self.wnd);
        let color = ui.resolve(0);
        let new = MsgItem { wnd: id, state: MsgState::Show, time: 0.0, color, text_color: 0xFFFF_FFFF };
        // `InsertMsg`: место есть — в конец; список полон, но влезает с запасом — старейшее гаснет;
        // иначе старые выбрасываются.
        let max = if important { 1 } else { 3 };
        while !self.items.is_empty() {
            let needed = MSG_SPACE + self.summary_h(ui) + h;
            if self.max_h >= needed && self.items.len() < max {
                break;
            }
            if self.extra_h + self.max_h >= needed && self.items.len() == max {
                if let Some(old) = self.items.front_mut() {
                    if old.state != MsgState::Fade {
                        (old.state, old.time) = (MsgState::Fade, 0.0);
                    }
                }
                self.items.push_back(new);
                self.layout(ui);
                return;
            }
            self.pop_front(ui);
        }
        self.items.push_back(new);
        self.layout(ui);
    }

    fn pop_front(&mut self, ui: &mut Ui) {
        if let Some(i) = self.items.pop_front() {
            ui.detach(i.wnd);
        }
        self.layout(ui);
    }

    /// `RecalcLayot`: новейшее — у края (обычные — снизу, важные — сверху), старые дальше.
    fn layout(&self, ui: &mut Ui) {
        let down = self.important;
        let mut anchor = if down { 0.0 } else { ui.wnds[self.wnd].bounds.h };
        for i in self.items.iter().rev() {
            let b = &mut ui.wnds[i.wnd].bounds;
            if down {
                b.y = anchor;
                anchor += b.h + MSG_SPACE;
            } else {
                anchor -= b.h;
                b.y = anchor;
                anchor -= MSG_SPACE;
            }
        }
    }

    /// `OnNewFrame`: показ, угасание (альфа фона и текста), скрытые — прочь.
    fn tick(&mut self, ui: &mut Ui, dt_ms: f32) {
        for i in self.items.iter_mut() {
            i.time += dt_ms;
            match i.state {
                MsgState::Show if i.time >= MSG_SHOW_MS => (i.state, i.time) = (MsgState::Fade, 0.0),
                MsgState::Fade if i.time < MSG_FADE_MS => {
                    let alpha = ((1.0 - i.time / MSG_FADE_MS) * 255.0) as i32;
                    let a = alpha.clamp(1, 255) as u32;
                    ui.wnds[i.wnd].color = (a << 24) | (i.color & 0xFF_FFFF);
                    ui.wnds[i.wnd].text_color = (a << 24) | (i.text_color & 0xFF_FFFF);
                }
                MsgState::Fade => i.state = MsgState::Hide,
                _ => {}
            }
        }
        while self.items.front().is_some_and(|i| i.state == MsgState::Hide) {
            self.pop_front(ui);
        }
    }
}

/// Спидометр (`SpeedometerWnd`): стрелка и число км/ч, вперёд зелёное, назад красное.
struct Speedometer {
    wnd: usize,
    number: Digital,
    pointer: Option<std::path::PathBuf>,
    /// Где стрелка (от левого верха окна) и угол.
    at: (f32, f32),
    angle: f32,
}

/// Числа стрелки для интерфейса CR (`s_uiLayoutWide`): размер, центр, радиус.
const SPEED_POINTER_SIZE: (f32, f32) = (10.0, 103.0);
const SPEED_POINTER_CENTER: (f32, f32) = (100.0, 104.0);
const SPEED_POINTER_RADIUS: f32 = 44.0;

pub struct Hud {
    pub ui: Ui,
    /// Окна по `id` из `uiwindows.xml`.
    pub windows: HashMap<String, usize>,
    health: Option<Gauge>,
    fuel: Option<Gauge>,
    cabin: Option<usize>,
    basket: Option<usize>,
    speedometer: Option<Speedometer>,
    messages: Option<FadingList>,
    important: Option<FadingList>,
    started: Instant,
    last_ms: u64,
}

impl Hud {
    pub fn new(game: &Game, level: &str) -> Self {
        let mut ui = Ui::new(game, level, 1920.0, 1080.0);
        let list = game.config_str("pathToUiWindows").map(str::to_string).unwrap_or_else(|| "data\\if\\dialogs_16_9\\uiwindows.xml".into());
        let mut files: HashMap<String, String> = HashMap::new();
        match super::game_path(game, &list).map(|p| xml::load(&p)) {
            Some(Ok(doc)) => {
                for item in doc.children_named("Item") {
                    if let (Some(id), Some(file)) = (item.attr("id"), item.attr("file")) {
                        files.insert(id.to_string(), file.to_string());
                    }
                }
            }
            _ => println!("интерфейс: не прочитан {list}"),
        }
        let mut windows = HashMap::new();
        for (id, visible) in WINDOWS {
            let Some(file) = files.get(id) else {
                println!("интерфейс: в {list} нет {id}");
                continue;
            };
            if let Some(w) = ui.load(game, file, ui.root) {
                ui.show(w, visible);
                windows.insert(id.to_string(), w);
            }
        }
        let messages = windows.get("IW_WND_FADING_MSG_LIST").map(|&w| FadingList::new(&ui, w, false));
        let important = windows.get("IW_WND_IMPORTANT_FADING_MSG_LIST").map(|&w| FadingList::new(&ui, w, true));
        let mut hud = Hud { ui, windows, health: None, fuel: None, cabin: None, basket: None, speedometer: None, messages, important, started: Instant::now(), last_ms: 0 };
        hud.setup_damage_info();
        hud.setup_speedometer();
        hud
    }

    /// `DamageInfoWnd::GameDataSetup`: здоровье, прочность кабины и кузова, топливо; потом они
    /// подняты наверх в порядке здоровье, топливо, кабина, кузов.
    fn setup_damage_info(&mut self) {
        let Some(&root) = self.windows.get("IW_WND_DAMAGEINFO") else { return };
        let ui = &mut self.ui;
        let health = ui.find(root, "wndHealth").and_then(|p| Gauge::from_pattern(ui, p, "wndLowHpLamp", "wndHpProgressBar", "wndHpValue", "wndHpProgressBarOverlay"));
        let cabin = ui.find(root, "wndCabinDurability").filter(|&c| ui.wnds[c].class == "ImageWnd").map(|c| ui.from_pattern(c, "ImageWnd"));
        let basket = ui.find(root, "wndBasketDurability").filter(|&c| ui.wnds[c].class == "ImageWnd").map(|c| ui.from_pattern(c, "ImageWnd"));
        let fuel = ui.find(root, "wndFuel").and_then(|p| Gauge::from_pattern(ui, p, "wndLowFuelLamp", "wndFuelProgressBar", "wndFuelValue", "wndFuelProgressBarOverlay"));
        for w in [health.as_ref().map(|h| h.0), fuel.as_ref().map(|f| f.0), cabin, basket].into_iter().flatten() {
            let parent = ui.wnds[w].parent.unwrap_or(root);
            ui.move_first(parent, w);
        }
        (self.health, self.fuel, self.cabin, self.basket) = (health.map(|h| h.1), fuel.map(|f| f.1), cabin, basket);
    }

    /// `SpeedometerWnd::GameDataSetup`: табло скорости из `wndSpeedNumber`, стрелка — иконка
    /// `SpeedPointer`.
    fn setup_speedometer(&mut self) {
        let Some(&wnd) = self.windows.get("IW_WND_SPEEDOMETER") else { return };
        let Some(pattern) = self.ui.find(wnd, "wndSpeedNumber") else { return };
        let number = Digital::from_pattern(&mut self.ui, pattern, false);
        let pointer = self.ui.icon("SpeedPointer");
        self.speedometer = Some(Speedometer { wnd, number, pointer, at: (0.0, 0.0), angle: 0.0 });
    }

    /// Обновить окна по состоянию игры (кадр интерфейса, `GameDataUpdate` 89).
    pub fn update(&mut self, drive: &Drive, _game: &Game) {
        let st = drive.player_status();
        let now = self.started.elapsed().as_millis() as u64;
        let dt = (now - self.last_ms) as f32;
        self.last_ms = now;
        // Сообщения скриптов: текст по `id` строки и параметры (`AddMsgByStrId`, `FormatString`).
        let incoming = drive.script.as_ref().map(|s| std::mem::take(&mut s.shared.borrow_mut().messages)).unwrap_or_default();
        for m in incoming {
            let text = if m.by_id { self.ui.string(&m.text) } else { m.text.clone() };
            let text = self.ui.format(&text, &m.params);
            let list = if m.important { self.important.as_mut() } else { self.messages.as_mut() };
            if let Some(list) = list {
                list.add(&mut self.ui, text);
            }
        }
        for list in [self.messages.as_mut(), self.important.as_mut()].into_iter().flatten() {
            list.tick(&mut self.ui, dt);
        }
        let ui = &mut self.ui;
        if let Some(g) = self.health.as_mut() {
            g.update(ui, st.health.0, st.health.1);
        }
        if let Some(g) = self.fuel.as_mut() {
            g.update(ui, st.fuel.0, st.fuel.1);
        }
        for g in [self.health.as_ref(), self.fuel.as_ref()].into_iter().flatten() {
            if let Some(l) = &g.lamp {
                l.tick(ui, now);
            }
        }
        for (w, part) in [(self.cabin, st.cabin), (self.basket, st.basket)] {
            if let Some(w) = w {
                let (cur, max) = part.unwrap_or((0.0, 0.0));
                ui.wnds[w].color = durability_color(cur, max);
            }
        }
        if let Some(s) = self.speedometer.as_mut() {
            Self::update_speedometer(ui, s, &st);
        }
    }

    /// `SpeedometerWnd::OnNewFrame`.
    fn update_speedometer(ui: &mut Ui, s: &mut Speedometer, st: &PlayerStatus) {
        // `GetVelocity`: скорость — длина вектора (кроме падения строго по вертикали), назад —
        // когда против хода и хотя бы 1 км/ч.
        let v = st.velocity;
        let speed = if v.y.abs() < 0.001 || v.x.abs() >= 0.001 || v.z.abs() >= 0.001 { v.length() } else { 0.0 };
        let backward = st.forward.dot(v) < 0.0 && (speed * 3.599_999_9) as i32 > 0;
        // Стрелка: от -π/4 до π/2 (назад — до -π/2) по доле предела скорости.
        let mut angle = 0.0f32;
        if st.max_speed != 0.0 {
            let share = speed.clamp(0.0, st.max_speed) / st.max_speed;
            let end = if backward { -std::f32::consts::FRAC_PI_2 } else { std::f32::consts::FRAC_PI_2 };
            angle = (end + std::f32::consts::FRAC_PI_4) * share - std::f32::consts::FRAC_PI_4;
        }
        let (sn, cs) = angle.sin_cos();
        s.angle = angle;
        s.at = (SPEED_POINTER_CENTER.0 + SPEED_POINTER_RADIUS * sn, SPEED_POINTER_CENTER.1 - SPEED_POINTER_RADIUS * cs);
        if !st.alive {
            s.number.clear(ui);
        } else {
            s.number.show_number(ui, (speed * 3.599_999_9) as i32, 3, false);
            s.number.set_color(ui, if backward { 0xFFFF_0000 } else { 0xFF8C_D618 });
        }
    }

    /// Спрайты кадра.
    pub fn sprites(&self) -> Vec<Sprite> {
        let speed = self.speedometer.as_ref().map(|s| (s.wnd, s.pointer.clone(), s.at, s.angle));
        self.ui.paint(&|id: usize, original: &Rect, _: &Rect, out: &mut Vec<Sprite>| {
            // Стрелка спидометра (`ArrowPointer::Draw` из `SpeedometerWnd::OnPaint`): поверх фона,
            // под детьми, повёрнута вокруг своей середины.
            if let Some((wnd, tex, at, angle)) = &speed {
                if *wnd == id && self.ui.wnds[id].style & WS_IS_VISIBLE != 0 {
                    let (cx, cy) = (at.0 + original.x, at.1 + original.y);
                    let (hw, hh) = (SPEED_POINTER_SIZE.0 * 0.5, SPEED_POINTER_SIZE.1 * 0.5);
                    let (sn, cs) = angle.sin_cos();
                    let corner = |x: f32, y: f32| [x * cs - y * sn + cx, y * cs + x * sn + cy];
                    out.push(Sprite {
                        texture: tex.clone(),
                        rect: Rect::new(cx - hw, cy - hh, hw * 2.0, hh * 2.0),
                        uv: [0.0, 0.0, 1.0, 1.0],
                        color: 0xFFFF_FFFF,
                        quad: Some([corner(-hw, -hh), corner(hw, -hh), corner(hw, hh), corner(-hw, hh)]),
                    });
                }
            }
        })
    }
}
