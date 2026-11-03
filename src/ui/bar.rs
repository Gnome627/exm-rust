//! Бар и разговор с человеком, по `townwindows/`: `BarDlg` (панель бара справа, `bardlg.xml`) со
//! списком людей `NpcList` из кнопок `NpcButton` и окно разговора `TalkWithNpcDlg`
//! (`talkwithnpcdlg.xml`) с `ConversationWnd` — текстом человека и списком ответов игрока
//! (`PlayerRepliesListBoxWnd` из `PlayerReplyButton`). Ход разговора — `crate::dialogs`.
//!
//! Портрет человека — `NpcModelWnd` (`ui::model`): модель со скином и конфигурацией, стоячая анимация, на реплику —
//! «жест». Случайности портретов — свой `rand()`, не общий с игрой.

use super::{text, Rect, Sprite, Ui, WS_DISABLE, WS_NOFRAME};
use crate::dialogs::Conversation;
use crate::game::Game;
use crate::world::World;

/// Промежуток между кнопками людей (`UiLayout::npcListSpace` раскладки HD).
const NPC_LIST_SPACE: f32 = 8.0;
/// Промежуток между ответами игрока (`PlayerRepliesListBoxWnd::AuxInfo::m_space`).
const REPLY_SPACE: f32 = 7.0;
/// Цвет ответа под мышью (`PlayerReplyButton::AuxInfo::m_selectColor`).
const REPLY_SELECT_COLOR: u32 = 0xFF23_781B;

/// Окна одной кнопки человека (`NpcButton::CreateChildren`).
struct NpcButton {
    npc: i32,
    wnd: usize,
    name: usize,
    /// Портрет (`m_wndNpcIco`).
    portrait: super::model::ModelWnd,
    /// Подпись кнопки имени: рисует её сам бар поверх панели состояния.
    caption: String,
    /// Сеть, гость: говорить с ним может только хост (кнопка выключена, под ней — пометка).
    waits_hero: bool,
}

/// Пометка под именем человека, с которым гостю говорить нельзя (`MULTYPLAYER-TODO.md`, «NPC и квесты»).
pub const WAITS_HERO: &str = "bar.waits_hero";
/// Такой человек приглушён: портрет темнее, имя и пометка серые.
const MUTED_PORTRAIT: u32 = 0xFF60_6060;
const MUTED_TEXT: u32 = 0xFF80_8080;

/// Заготовки кнопки человека (`NpcButton::m_pattern`): места детей — от левого верха кнопки.
struct Pattern {
    button: usize,
    ico: usize,
    ico_bg: usize,
    name: usize,
    name_bg: usize,
}

pub struct BarView {
    /// `wndBar` и список людей (`NpcList` из заготовки `wndNpcList`).
    pub wnd: usize,
    list: usize,
    pattern: Option<Pattern>,
    buttons: Vec<NpcButton>,
    /// Бар, который показан (`m_barId`).
    pub bar: Option<i32>,
    /// Окно было на экране на прошлом ходе: список строится, когда оно встаёт на экран (`OnBeforeAddToWndStation`).
    pub on_screen: bool,
    pressed: Option<usize>,
    rand: crate::combat::Rand,
}

impl BarView {
    /// `BarDlg::GameDataSetup` → `NpcList::CreateFromPattern` → `NpcButton::LoadPattern`.
    pub fn new(game: &Game, ui: &mut Ui, panel: usize) -> Option<BarView> {
        let wnd = ui.load(game, "data\\if\\dialogs_16_9\\bardlg.xml", panel)?;
        let list = ui.find(wnd, "wndNpcList")?;
        ui.wnds[list].class = "NpcList".into();
        let grab = |ui: &mut Ui, name: &str, anchor: Option<(f32, f32)>| -> Option<usize> {
            let w = ui.find(wnd, name)?;
            ui.detach(w);
            if let Some((x, y)) = anchor {
                ui.wnds[w].bounds.x -= x;
                ui.wnds[w].bounds.y -= y;
            }
            Some(w)
        };
        let pattern = (|| {
            let button = grab(ui, "wndNpcButton", None)?;
            let anchor = (ui.wnds[button].bounds.x, ui.wnds[button].bounds.y);
            let ico = grab(ui, "wndNpcIco", Some(anchor))?;
            let ico_bg = grab(ui, "wndNpcIcoBg", Some(anchor))?;
            let name = grab(ui, "btnNpcName", Some(anchor))?;
            let name_bg = grab(ui, "wndNpcNameBg", Some(anchor))?;
            ui.wnds[button].bounds.x = 0.0;
            ui.wnds[button].bounds.y = 0.0;
            Some(Pattern { button, ico, ico_bg, name, name_bg })
        })();
        if pattern.is_none() {
            println!("бар: нет заготовки кнопки человека в bardlg.xml");
        }
        // Ширина списка — под кнопку: минус разница клиента списка и заготовки.
        if let Some(p) = &pattern {
            let client_w = ui.wnds[list].client().w;
            ui.wnds[list].bounds.w -= client_w - ui.wnds[p.button].bounds.w;
        }
        ui.detach(wnd);
        Some(BarView { wnd, list, pattern, buttons: Vec::new(), bar: None, on_screen: false, pressed: None, rand: crate::combat::Rand::new(1) })
    }

    /// `NpcList::CreateItems`: кнопка на каждого человека бара, у которого есть первая реплика
    /// (`GetFirstNpcReply` — у бармена с розыгрышем `rand()`, как в оригинале).
    /// Люди в списке бара.
    pub fn npcs(&self) -> Vec<i32> {
        self.buttons.iter().map(|b| b.npc).collect()
    }

    /// `host_only` — сеть, гость: с людьми, кроме бармена, говорит только хост — их кнопки выключены и подписаны.
    pub fn setup(&mut self, ui: &mut Ui, script: &crate::script::Script, replies: &crate::dialogs::Replies, bar: i32, host_only: bool) {
        self.bar = Some(bar);
        for b in self.buttons.drain(..) {
            ui.detach(b.wnd);
        }
        let Some(p) = &self.pattern else { return };
        let npcs = script.shared.borrow().world.bar_npcs(bar);
        let mut y = 0.0;
        for npc in npcs {
            if replies.first_npc_reply(npc, script).is_none() {
                continue;
            }
            let wnd = ui.clone_under(p.button, "NpcButton", self.list);
            // `AddItem` + `AddChild`: кнопки идут по порядку, первая — вверху списка.
            let c = &mut ui.wnds[self.list].children;
            c.retain(|&x| x != wnd);
            c.push(wnd);
            ui.wnds[wnd].bounds.y = y;
            y += ui.wnds[wnd].bounds.h + NPC_LIST_SPACE;
            // Дети в порядке `CreateChildren` (последний рисуется первым): портрет, подложка
            // портрета, кнопка имени, подложка имени.
            let mut kids = Vec::new();
            for (pat, class) in [(p.ico, "NpcModelWnd"), (p.ico_bg, "ImageWnd"), (p.name, "ButtonWnd"), (p.name_bg, "ImageWnd")] {
                let mut w = ui.wnds[pat].clone();
                w.class = class.into();
                w.children = Vec::new();
                kids.push(ui.add(w, wnd));
            }
            // Портрет: модель, скин и конфигурация человека (`NpcButton::SetUpForNpc`).
            let mut portrait = super::model::ModelWnd::npc(ui, kids[0]);
            if let Some(n) = script.shared.borrow().world.npcs.get(&npc) {
                portrait.npc_setup(&n.model, n.skin as usize, n.cfg as usize, &mut self.rand);
            }
            let name = kids[2];
            // Кнопка без картинок (`SetRegular`): панель по состоянию и подпись рисует сам бар.
            ui.wnds[name].style |= WS_NOFRAME;
            ui.wnds[name].caption.clear();
            let caption = full_name(ui, &script.shared.borrow().world, npc);
            let waits_hero = host_only && !script.shared.borrow().world.npcs.get(&npc).is_some_and(|n| n.barman);
            if waits_hero {
                ui.wnds[name].style |= WS_DISABLE;
                // Пометка — строкой под кнопкой имени, тем же шрифтом, по середине.
                let mut note = ui.wnds[name].clone();
                note.class = "Wnd".into();
                note.style = (note.style | WS_NOFRAME) & !WS_DISABLE;
                note.caption = crate::strings::tr(WAITS_HERO).into();
                note.format = text::TF_CENTER;
                note.bounds.y += note.bounds.h + 2.0;
                note.client_edges = [0.0; 4];
                note.text_color = MUTED_TEXT;
                ui.add(note, wnd);
                portrait.set_color(MUTED_PORTRAIT);
            }
            self.buttons.push(NpcButton { npc, wnd, name, portrait, caption, waits_hero });
        }
        let names: Vec<String> = self.buttons.iter().map(|b| if b.waits_hero { format!("{} ({})", b.caption, crate::strings::tr(WAITS_HERO)) } else { b.caption.clone() }).collect();
        println!("бар: люди {names:?}");
    }

    /// Кадр портретов (`NpcModelWnd::OnNewFrame`).
    pub fn tick(&mut self, ui: &mut Ui) {
        for b in &mut self.buttons {
            b.portrait.npc_update(&mut self.rand);
            b.portrait.tick(ui);
        }
    }

    fn name_at(&self, ui: &Ui, x: f32, y: f32) -> Option<usize> {
        let list = ui.screen_rect(self.list);
        if !inside(&list, x, y) {
            return None;
        }
        self.buttons.iter().position(|b| ui.wnds[b.name].style & WS_DISABLE == 0 && inside(&ui.screen_rect(b.name), x, y))
    }

    pub fn press(&mut self, ui: &Ui, x: f32, y: f32) -> bool {
        self.pressed = self.name_at(ui, x, y);
        self.pressed.is_some()
    }

    /// Отпускание: щелчок по имени (`NpcButton::OnWndNotify` → `BarDlg::OnBeginConversation`) —
    /// с кем говорить.
    pub fn release(&mut self, ui: &Ui, x: f32, y: f32) -> Option<i32> {
        let hit = self.name_at(ui, x, y).filter(|&i| self.pressed == Some(i));
        self.pressed = None;
        hit.map(|i| self.buttons[i].npc)
    }

    /// Кнопка имени (`ButtonWnd::OnNcPaint` без картинок): панель по состоянию, сверху текст.
    pub fn paint(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, mouse: (f32, f32), out: &mut Vec<Sprite>) {
        let Some(i) = self.buttons.iter().position(|b| b.name == id) else { return };
        let w = &ui.wnds[id];
        let over = inside(original, mouse.0, mouse.1);
        let state = if w.style & WS_DISABLE != 0 {
            3
        } else if over && self.pressed == Some(i) {
            1
        } else if over {
            2
        } else {
            0
        };
        ui.paint_pane_state(&w.pane, w.pane_flags, state, &Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h), ui.resolve(w.color), original, clipped, out);
        let mut with_text = w.clone();
        with_text.caption = self.buttons[i].caption.clone();
        if self.buttons[i].waits_hero {
            with_text.text_color = MUTED_TEXT;
        }
        ui.draw_wnd_text(&with_text, original, clipped, out);
    }
}

/// Окно разговора (`TalkWithNpcDlg` + `ConversationWnd`).
pub struct TalkView {
    pub dlg: usize,
    npc_image: Option<usize>,
    /// Портрет собеседника (`m_wndNpcImage` — `NpcModelWnd` из образца) и случайности его анимации.
    portrait: Option<super::model::ModelWnd>,
    rand: crate::combat::Rand,
    name: Option<usize>,
    npc_text: usize,
    list: usize,
    /// Ответы игрока на экране (`PlayerReplyButton`): окно на каждый.
    answers: Vec<usize>,
    hover: Option<usize>,
    pressed: Option<usize>,
    pub money: Option<usize>,
    /// Цвет ответа без мыши (`m_unselectColor` — цвет текста списка).
    color: u32,
    /// Подложка портрета по умолчанию (`image` заготовки).
    default_bg: Option<std::path::PathBuf>,
}

impl TalkView {
    /// `TalkWithNpcDlg::GameDataSetup`: окно разговора из заготовок (`ConversationWnd::CreateFromPattern`),
    /// деньги игрока (`PlayerMoneyWnd` окна разговора) и раскладка по панелям (`FillPanels`).
    pub fn new(game: &Game, ui: &mut Ui, panel: usize) -> Option<TalkView> {
        let dlg = ui.load(game, "data\\if\\dialogs_16_9\\talkwithnpcdlg.xml", panel)?;
        let top = ui.find(dlg, "wndTopPanel")?;
        let bottom = ui.find(dlg, "wndBottomPanel")?;
        let conv_pat = ui.find(dlg, "wndConversation")?;
        let npc_pat = ui.find(dlg, "wndNpcReplies")?;
        let list_pat = ui.find(dlg, "wndPlayerReplies")?;
        let conv = ui.from_pattern(conv_pat, "ConversationWnd");
        let origin = (ui.wnds[conv].bounds.x, ui.wnds[conv].bounds.y);
        let child = |ui: &mut Ui, pat: usize, class: &str| {
            let mut w = ui.wnds[pat].clone();
            w.class = class.into();
            w.children = Vec::new();
            w.bounds.x -= origin.0;
            w.bounds.y -= origin.1;
            ui.detach(pat);
            ui.add(w, conv)
        };
        let npc_text = child(ui, npc_pat, "TextBoxWnd");
        let list = child(ui, list_pat, "PlayerRepliesListBoxWnd");
        let color = ui.wnds[list].text_color;
        // Портрет (`NpcModelWnd` из `ModelWnd`): пока только подложка-картинка.
        let npc_image = ui.find(dlg, "wndNpcImage").map(|p| ui.from_pattern(p, "NpcModelWnd"));
        let portrait = npc_image.map(|w| super::model::ModelWnd::npc(ui, w));
        let default_bg = npc_image.and_then(|w| ui.wnds[w].image.clone());
        let name = ui.find(dlg, "lblNpcName");
        let money_wnd = ui.load(game, "data\\if\\dialogs_16_9\\playermoneywndinnpcdialog.xml", dlg);
        let money = money_wnd.and_then(|m| ui.find(m, "wndValue"));
        // `FillPanels`: портрет и имя — на верхнюю панель, прочее — на нижнюю, каждый первым.
        for c in ui.wnds[dlg].children.clone() {
            if c == top || c == bottom {
                continue;
            }
            let dst = if Some(c) == npc_image || Some(c) == name { top } else { bottom };
            ui.reparent(c, dst);
            ui.move_first(dst, c);
        }
        ui.detach(dlg);
        Some(TalkView { dlg, npc_image, portrait, rand: crate::combat::Rand::new(1), name, npc_text, list, answers: Vec::new(), hover: None, pressed: None, money, color, default_bg })
    }

    /// `UpdateOnStartConversation`: подложка портрета (`GetNpcBg`: иконка по имени человека, по
    /// имени его родителя, иначе `NpcBgBar` у бара и `NpcBgLocation` у локации) и имя.
    pub fn start(&mut self, ui: &mut Ui, world: &World, npc: i32) {
        // `m_wndNpcImage->SetUpForNpc`.
        if let Some(p) = self.portrait.as_mut() {
            match world.npcs.get(&npc) {
                Some(n) => {
                    if !p.npc_setup(&n.model, n.skin as usize, n.cfg as usize, &mut self.rand) {
                        p.clear(ui);
                    }
                }
                None => p.clear(ui),
            }
        }
        if let Some(w) = self.npc_image {
            let e = world.get(npc);
            let parent = e.and_then(|e| e.parent).and_then(|p| world.get(p));
            let bg = e.and_then(|e| ui.icon(&e.name)).or_else(|| {
                let p = parent?;
                ui.icon(&p.name).or_else(|| match p.class.as_str() {
                    "Bar" => ui.icon("NpcBgBar"),
                    c if c.contains("Location") => ui.icon("NpcBgLocation"),
                    _ => None,
                })
            });
            ui.wnds[w].image = bg.or_else(|| self.default_bg.clone());
        }
        if let Some(l) = self.name {
            ui.wnds[l].caption = full_name(ui, world, npc);
        }
    }

    /// Текст человека и ответы игрока (`m_txtNpcReply->SetText`, `SetUpForNpcReply`): кнопки
    /// ответов друг под другом, высота — по тексту (`RecalcHeight`), между ними `REPLY_SPACE`.
    pub fn show(&mut self, ui: &mut Ui, c: &Conversation) {
        // Реплика человека на экране (событие 23 → `OnNpcReplyShown`).
        if let Some(p) = self.portrait.as_mut() {
            p.npc_reply(&mut self.rand);
        }
        // С выбранной темой поручения — подстановка его данных (`FormatStringForDynamicQuest`).
        ui.wnds[self.npc_text].caption = ui.format(&c.npc_text, &c.npc_params);
        for w in self.answers.drain(..) {
            ui.detach(w);
        }
        self.hover = None;
        self.pressed = None;
        let client = ui.wnds[self.list].client();
        let (font, format) = (ui.wnds[self.list].font, ui.wnds[self.list].format);
        let wrap = ui.wnds[self.list].attr("wrap").is_some_and(|w| w.trim() != "0");
        let mut y = client.y;
        for a in &c.answers {
            let line = &ui.format(&a.text, &a.params);
            let h = measure(ui, font, wrap, line, client.w);
            let mut w = ui.wnds[self.list].clone();
            w.name = String::new();
            w.class = "ButtonWnd".into();
            w.children = Vec::new();
            // `ButtonWnd::Create({}, 0xA40, …)`: без рамки, видна, текст по вертикали посередине.
            w.style = 0xA40;
            w.client_edges = [0.0; 4];
            w.bounds = Rect::new(client.x, y, client.w, h);
            w.caption = line.clone();
            w.font = font;
            w.format = format;
            w.text_color = self.color;
            let id = ui.add(w, self.list);
            self.answers.push(id);
            y += h + REPLY_SPACE;
        }
    }

    /// Кадр портрета (`NpcModelWnd::OnNewFrame`).
    pub fn tick(&mut self, ui: &mut Ui) {
        if let Some(p) = self.portrait.as_mut() {
            p.npc_update(&mut self.rand);
            p.tick(ui);
        }
    }

    /// Убрать текст и ответы (`GameDataClear`).
    pub fn clear(&mut self, ui: &mut Ui) {
        ui.wnds[self.npc_text].caption.clear();
        for w in self.answers.drain(..) {
            ui.detach(w);
        }
    }

    fn answer_at(&self, ui: &Ui, x: f32, y: f32) -> Option<usize> {
        if !inside(&ui.screen_rect(self.list), x, y) {
            return None;
        }
        self.answers.iter().position(|&w| inside(&ui.screen_rect(w), x, y))
    }

    /// Мышь над ответом — он зелёный (`PlayerReplyButton::OnMouseIn`/`OnMouseOut`).
    pub fn mouse_move(&mut self, ui: &mut Ui, x: f32, y: f32) {
        let hover = self.answer_at(ui, x, y);
        if hover != self.hover {
            if let Some(w) = self.hover.and_then(|i| self.answers.get(i)) {
                ui.wnds[*w].text_color = self.color;
            }
            if let Some(w) = hover.and_then(|i| self.answers.get(i)) {
                ui.wnds[*w].text_color = REPLY_SELECT_COLOR;
            }
            self.hover = hover;
        }
    }

    pub fn press(&mut self, ui: &Ui, x: f32, y: f32) {
        self.pressed = self.answer_at(ui, x, y);
    }

    /// Щелчок по ответу (`PlayerRepliesListBoxWnd::OnWndNotify` → `CN_SELECT_PLAYER_REPLY`): его номер.
    pub fn release(&mut self, ui: &Ui, x: f32, y: f32) -> Option<usize> {
        let hit = self.answer_at(ui, x, y).filter(|&i| self.pressed == Some(i));
        self.pressed = None;
        hit
    }
}

/// Высота текста по ширине (`GfxServer::MeasureText(…).y`).
fn measure(ui: &Ui, font: i32, wrap: bool, s: &str, width: f32) -> f32 {
    let Some(f) = ui.fonts.get(font.max(0) as usize).or(ui.fonts.first()) else { return 0.0 };
    if !wrap {
        return text::extent(f, s).1;
    }
    let lines = text::wrap(f, s, 0.0, 0.0, width);
    lines.last().map_or(0.0, |l| l.y + text::extent(f, &l.text).1)
}

/// Полное имя человека (`Server::GetFullNameByObjID`): своё имя объекта или имя прототипа.
pub(super) fn full_name(ui: &Ui, world: &World, obj: i32) -> String {
    let Some(e) = world.get(obj) else { return "Model Unknown".into() };
    if let Some(n) = ui.object_names.get(&e.name.to_ascii_lowercase()).filter(|n| !n.is_empty()) {
        return n.clone();
    }
    ui.model_names.get(&e.prototype.to_ascii_lowercase()).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| e.prototype.clone())
}

fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}
