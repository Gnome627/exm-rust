//! Справка (`HelpManager`, `HelpWnd`, `HelpSimpleMsgWnd`, `HelpInMainGameInterfaceWnd`): `F1` (`IM_UI_HELP`) открывает
//! справку того экрана, что сейчас на виду (`CalcHelpIdForCurrentInterfaceState`: первый подходящий по порядку
//! `HelpId`), открытая — закрывается. Справка интерфейса езды — своё окно со схемой (`IW_WND_HELP_MAIN_GAME_INTERFACE`):
//! наведённая мышью часть схемы показывает свою справку. Остальные — окно с заголовком и текстом
//! (`IW_WND_HELP_SIMPLE_MSG`): текст — строка с именем справки, заголовок — та же строка с `_title`.
//!
//! Автосправка (`UM_HELP` → `OnHelpEvent`): когда открывается экран, справка которого ещё не показывалась, она
//! показывается сама, с флажком «больше не показывать» (`checkDisableAutoHelp`); снятое окно с видимым флажком
//! включает или выключает автосправку профиля (`HelpWnd::OnAfterRemoveFromWndStation`).

use super::journal::TextBox;
use super::{Rect, Sprite, Ui};
use crate::game::Game;
use crate::script::HelpState;
use std::collections::HashMap;

/// Справки по порядку `HelpId` (`l_str2EnumeredHelpId`). У первых 28 есть флаг профиля «уже показана».
pub const HELP_IDS: [&str; 41] = [
    "HELP_ID_MAIN_GAME_INTERFACE",
    "HELP_ID_INVENTORY",
    "HELP_ID_VEHICLE_CHARACTERISTICS",
    "HELP_ID_QUESTLOG_QUESTS",
    "HELP_ID_QUESTLOG_QUEST_ITEMS",
    "HELP_ID_LOCAL_MAP",
    "HELP_ID_GLOBAL_MAP",
    "HELP_ID_HISTORY",
    "HELP_ID_BOOKS",
    "HELP_ID_RELATIONS",
    "HELP_ID_STATS",
    "HELP_ID_ENCYCLOPAEDIA",
    "HELP_ID_SHOP_GUNS",
    "HELP_ID_SHOP_GOODS",
    "HELP_ID_WORKSHOP",
    "HELP_ID_WORKSHOP_CABINS",
    "HELP_ID_WORKSHOP_BASKETS",
    "HELP_ID_WORKSHOP_VEHICLE",
    "HELP_ID_WORKSHOP_SKIN",
    "HELP_ID_WORKSHOP_REFUEL",
    "HELP_ID_WORKSHOP_REPAIR",
    "HELP_ID_WORKSHOP_RECHARGE",
    "HELP_ID_BUY_CABIN",
    "HELP_ID_BUY_BASKET",
    "HELP_ID_BUY_VEHICLE",
    "HELP_ID_TOWN",
    "HELP_ID_BAR",
    "HELP_ID_TALK_WITH_NPC",
    "HELP_ID_RADAR",
    "HELP_ID_SPEEDOMETER",
    "HELP_ID_HP",
    "HELP_ID_FUEL",
    "HELP_ID_DURABILITY",
    "HELP_ID_TIMER",
    "HELP_ID_WEAPON",
    "HELP_ID_FADING_MESSAGES",
    "HELP_ID_IMPORTANT_FADING_MESSAGES",
    "HELP_ID_TARGET_INFO",
    "HELP_ID_TARGET_CAPTURE",
    "HELP_ID_ACTION_ICONS",
    "HELP_ID_HOW_TO_USE_MAIN_GAME_INTERFACE_HELP",
];

/// Справки с флагом профиля (`l_helpId2ProfileParamId`): экраны до разговора включительно.
fn has_profile_flag(id: &str) -> bool {
    HELP_IDS[..28].contains(&id)
}

/// Части схемы интерфейса езды (`GetHelpIdByCtrlId`: окна с `id` 70000…70011) — по порядку.
const CTRL_HELP: [&str; 12] = [
    "HELP_ID_RADAR",
    "HELP_ID_SPEEDOMETER",
    "HELP_ID_HP",
    "HELP_ID_FUEL",
    "HELP_ID_DURABILITY",
    "HELP_ID_TIMER",
    "HELP_ID_WEAPON",
    "HELP_ID_FADING_MESSAGES",
    "HELP_ID_IMPORTANT_FADING_MESSAGES",
    "HELP_ID_TARGET_INFO",
    "HELP_ID_TARGET_CAPTURE",
    "HELP_ID_ACTION_ICONS",
];

/// Окно справки (`HelpWnd`): текст, заголовок, флажок «больше не показывать» с подложкой и подписью, «Закрыть».
struct HelpWnd {
    wnd: usize,
    text: Option<TextBox>,
    title: Option<usize>,
    check: Option<usize>,
    emboss: Option<usize>,
    label: Option<usize>,
    exit: Option<usize>,
    /// Флажок поставлен; можно ли этому показу отключить автосправку (`m_bAllowDisableAutoHelp`).
    checked: bool,
    allow: bool,
}

impl HelpWnd {
    fn load(ui: &mut Ui, game: &Game, file: &str) -> Option<HelpWnd> {
        let root = ui.root;
        let wnd = ui.load(game, file, root)?;
        let text = ui.find(wnd, "wndHelpText").map(|t| TextBox::new(ui, t));
        let w = HelpWnd {
            wnd,
            text,
            title: ui.find(wnd, "wndTitle"),
            check: ui.find(wnd, "checkDisableAutoHelp"),
            emboss: ui.find(wnd, "checkDisableAutoHelp_emboss"),
            label: ui.find(wnd, "lblDisableAutoHelp"),
            exit: ui.find(wnd, "btnExit"),
            checked: false,
            allow: false,
        };
        ui.detach(wnd);
        Some(w)
    }

    /// `SetupForHelp`, `ShowHelp`: текст и заголовок справки (`GetHelpMsgByHelpId`, `GetHelpTitleByHelpId`), пустая
    /// строка — пусто (`HideHelp`).
    fn set(&mut self, ui: &mut Ui, id: &str) {
        let (msg, title) = if id.is_empty() { (String::new(), String::new()) } else { (super::iteminfo::loc(ui, id), super::iteminfo::loc(ui, &format!("{id}_title"))) };
        if let Some(t) = self.text.as_mut() {
            t.set(ui, &msg, false);
        }
        if let Some(t) = self.title {
            ui.wnds[t].caption = title;
        }
    }

    /// `CheckAndShowAutoHelpControls`: флажок с подложкой и подписью — только пока автосправка включена и этот показ
    /// разрешает её отключить; показанный флажок снят.
    fn controls(&mut self, ui: &mut Ui, autohelp: bool) {
        let on = autohelp && self.allow;
        for c in [self.check, self.emboss, self.label].into_iter().flatten() {
            let here = ui.wnds[c].parent == Some(self.wnd);
            if on && !here {
                ui.wnds[c].parent = Some(self.wnd);
                ui.wnds[self.wnd].children.push(c);
            } else if !on && here {
                ui.detach(c);
            }
        }
        if on {
            self.set_checked(ui, false);
        }
    }

    fn set_checked(&mut self, ui: &mut Ui, on: bool) {
        self.checked = on;
        if let Some(c) = self.check {
            let key = if on { "checkedPaneName" } else { "uncheckedPaneName" };
            if let Some(p) = ui.wnds[c].attr(key).map(str::to_string) {
                ui.wnds[c].pane = p;
            }
        }
    }

    fn check_shown(&self, ui: &Ui) -> bool {
        self.check.is_some_and(|c| ui.wnds[c].parent == Some(self.wnd))
    }
}

/// Справка интерфейса: два окна и что сейчас открыто.
pub struct Help {
    simple: Option<HelpWnd>,
    main: Option<HelpWnd>,
    /// Открыто окно схемы интерфейса (`true`) или простое (`false`).
    cur: Option<bool>,
    pressed: Option<usize>,
    /// Наведённая часть схемы (`OnWndNotify` 7 и 8).
    hover: Option<usize>,
}

impl Help {
    /// Окна справки из `uiwindows.xml` (`IW_WND_HELP_SIMPLE_MSG`, `IW_WND_HELP_MAIN_GAME_INTERFACE`) — отцеплены.
    pub fn new(ui: &mut Ui, game: &Game, files: &HashMap<String, String>) -> Help {
        let load = |ui: &mut Ui, id: &str| files.get(id).and_then(|f| HelpWnd::load(ui, game, f));
        Help { simple: load(ui, "IW_WND_HELP_SIMPLE_MSG"), main: load(ui, "IW_WND_HELP_MAIN_GAME_INTERFACE"), cur: None, pressed: None, hover: None }
    }

    /// Окно справки на экране (`GetCurHelpWndGuiId != -1`).
    pub fn open(&self) -> bool {
        self.cur.is_some()
    }

    fn wnd(&mut self, main: bool) -> Option<&mut HelpWnd> {
        if main {
            self.main.as_mut()
        } else {
            self.simple.as_mut()
        }
    }

    /// `HelpManager::ShowHelp`: справка интерфейса езды — своё окно (открывается страницей «как пользоваться»),
    /// остальные — простое окно с текстом справки; окно встаёт модальным поверх всего (`ShowWindow(…, forceModal,
    /// pause)`), справка с флагом профиля отмечается показанной.
    pub fn show(&mut self, ui: &mut Ui, id: &str, allow_disable: bool, state: &mut HelpState) {
        let main = id == HELP_IDS[0];
        if self.cur != Some(main) {
            self.hide(ui, state);
        }
        let Some(w) = self.wnd(main) else { return };
        w.allow = allow_disable;
        w.set(ui, if main { "HELP_ID_HOW_TO_USE_MAIN_GAME_INTERFACE_HELP" } else { id });
        w.controls(ui, state.autohelp);
        let wnd = w.wnd;
        if self.cur != Some(main) {
            let root = ui.root;
            ui.show_animated(root, wnd, true);
            self.cur = Some(main);
            self.hover = None;
            if has_profile_flag(id) && state.shown.insert(id.to_string()) {
                state.dirty = true;
            }
        }
    }

    /// `HideCurrentHelpWindow`: окно уходит; флажок на экране — автосправка включается или выключается по нему.
    pub fn hide(&mut self, ui: &mut Ui, state: &mut HelpState) {
        let Some(main) = self.cur.take() else { return };
        let Some(w) = self.wnd(main) else { return };
        if w.check_shown(ui) {
            let on = !w.checked;
            state.dirty |= state.autohelp != on;
            state.autohelp = on;
        }
        let wnd = w.wnd;
        ui.hide_animated(wnd);
        self.pressed = None;
    }

    /// `OnHelpImpulse`: открытая справка закрывается, иначе — справка экрана (`id`), без флажка.
    pub fn toggle(&mut self, ui: &mut Ui, id: Option<&str>, state: &mut HelpState) {
        if self.open() {
            self.hide(ui, state);
        } else if let Some(id) = id {
            self.show(ui, id, false, state);
        }
    }

    /// `OnHelpEvent`: автосправка — справка экрана, если она ещё не показывалась, с флажком.
    pub fn auto(&mut self, ui: &mut Ui, id: Option<&str>, state: &mut HelpState) {
        let Some(id) = id else { return };
        if state.autohelp && !state.shown.contains(id) {
            self.show(ui, id, true, state);
        }
    }

    /// Мышь в окне справки (координаты интерфейса): флажок, «Закрыть», наведение на схему; `true` — справка её забрала.
    pub fn mouse(&mut self, ui: &mut Ui, x: f32, y: f32, action: &str, steps: f32, state: &mut HelpState) -> bool {
        let Some(main) = self.cur else { return false };
        let inside = |ui: &Ui, w: Option<usize>| {
            w.is_some_and(|w| {
                let r = ui.screen_rect(w);
                ui.in_tree(w) && x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
            })
        };
        let Some(w) = self.wnd(main) else { return false };
        let (check, exit, wnd) = (w.check, w.exit, w.wnd);
        match action {
            "down" => {
                self.pressed = [check, exit].into_iter().flatten().find(|&c| inside(ui, Some(c)));
                // `CheckWnd::OnMouseButton0`: флажок переключается сразу.
                if self.pressed.is_some() && self.pressed == check {
                    if let Some(w) = self.wnd(main) {
                        let on = !w.checked;
                        w.set_checked(ui, on);
                    }
                }
            }
            "up" => {
                let hit = self.pressed.take();
                if hit.is_some() && hit == exit && inside(ui, exit) {
                    self.hide(ui, state);
                }
            }
            "wheel" => {
                if let Some(t) = self.wnd(main).and_then(|w| w.text.as_mut()) {
                    t.wheel(ui, steps);
                }
            }
            "move" if main => {
                // Наведённая часть схемы — её справка; ушли с неё — пусто. Окно модальное: ищется только в нём, а
                // не среди окон езды под ним (радар, спидометр лежат там же и нашлись бы первыми).
                let part = ui.window_under_in(wnd, x, y).and_then(|u| {
                    let id: i32 = ui.wnds[u].attr("id")?.trim().parse().ok()?;
                    (70000..70012).contains(&id).then_some(id as usize - 70000)
                });
                if part != self.hover {
                    self.hover = part;
                    if let Some(w) = self.wnd(main) {
                        w.set(ui, part.map_or("", |p| CTRL_HELP[p]));
                    }
                }
            }
            _ => {}
        }
        true
    }

    /// `Esc` — закрыть (`ModalWnd::OnKey`).
    pub fn escape(&mut self, ui: &mut Ui, state: &mut HelpState) -> bool {
        if !self.open() {
            return false;
        }
        self.hide(ui, state);
        true
    }

    /// Текст справки с прокруткой — поверх фона своего окна.
    pub fn paint(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        for w in [self.simple.as_ref(), self.main.as_ref()].into_iter().flatten() {
            if let Some(t) = w.text.as_ref().filter(|t| t.wnd == id) {
                t.paint(ui, original, clipped, out);
            }
        }
    }
}
