//! Сетевая игра: окно игроков слева от меню паузы (`MULTYPLAYER-TODO.md`, «Меню паузы»; пользователь 28.10.2026 —
//! отдельным окном из тех же рамок `PaneMenu`, что и меню). Сверху «Игроки», ниже список (портрет аватара, ник,
//! идентификатор, статус; отключённые — серым) с полосой прокрутки, когда не влезает, внизу — флажок сети (пожелания
//! #34: у гостя «Телепортироваться к хосту», у хоста «Активация триггеров гостями»). В оригинале такого окна нет.

use super::super::scroll::ScrollBar;
use super::*;

/// Портрет строки и шаг строк списка; окно своё (у оригинала нет) — числа в единицах HD CR, в интерфейсе оригинала
/// ужаты (#96).
fn face() -> f32 {
    56.0 * crate::ui::layout::own_scale()
}
fn row_step() -> f32 {
    face() + 6.0 * crate::ui::layout::own_scale()
}
/// Между окном игроков и меню; флажок.
fn gap() -> f32 {
    16.0 * crate::ui::layout::own_scale()
}
fn box_sz() -> f32 {
    32.0 * crate::ui::layout::own_scale()
}

/// Окно игроков: рамка, область строк (её края режут строки при рисовании), полоса и места строк без прокрутки.
pub(super) struct NetPlayersWnd {
    pub(super) wnd: usize,
    pub(super) list: Option<usize>,
    pub(super) bar: ScrollBar,
    rows: Vec<(usize, f32)>,
    pub(super) kick_buttons: HashMap<usize, crate::net::NetId>,
}

impl NetPlayersWnd {
    pub(super) fn new(ui: &mut Ui) -> NetPlayersWnd {
        let mut w = blank("Wnd", Rect::new(0.0, 0.0, game_menu_w(), crate::ui::layout::get().game_menu_sz.1), WS_IS_VISIBLE | 0x4E00, "PaneMenu");
        w.parent = None;
        let wnd = ui.wnds.len();
        ui.wnds.push(w);
        NetPlayersWnd { wnd, list: None, bar: ScrollBar::default(), rows: Vec::new(), kick_buttons: HashMap::new() }
    }
}

impl Menu {
    /// Видно ли окно игроков: сеть, корень меню паузы (не гибель).
    fn net_players_shown(&self) -> bool {
        !self.net_players.is_empty() && self.cur == self.min && self.tree.at(&self.cur).name != "DeathMenu"
    }

    /// Окно игроков заново — после раскладки меню (`gm` — её окно, уже на месте): той же высоты, слева через `gap()`.
    pub(super) fn layout_net_players(&mut self) {
        let nw = self.net.wnd;
        for (id, _) in self.net.kick_buttons.drain() {
            self.widgets.remove(&id);
        }
        for c in self.ui.wnds[nw].children.clone() {
            self.widgets.remove(&c);
            self.ui.detach(c);
        }
        self.ui.detach(nw);
        self.net.list = None;
        self.net.rows.clear();
        if !self.net_players_shown() {
            self.net.bar = ScrollBar::default();
            return;
        }
        let gm = self.game_wnd;
        let frame_w = self.ui.pane_bar_used("PaneMenu", 0);
        let base_x = frame_w + 18.0;
        // Ширина — как у меню, а подпись флажка шире — по ней.
        let (check, text, on) = if self.net_guest { ("checkCoopTeleport", tr("netplayers.teleport"), self.settings.coop_teleport) } else { ("checkCoopTriggers", tr("netplayers.triggers"), self.settings.coop_triggers) };
        let width = game_menu_w().max(base_x * 2.0 + box_sz() + 10.0 + self.ui.measure(text, 0, 0, 0.0).0 + 8.0);
        self.ui.wnds[nw].bounds.w = width;
        let base_w = width - base_x * 2.0;
        let line_h = self.ui.panes.get("PaneLineMenu").and_then(|p| p.frame[0]).map_or(3.0, |f| self.ui.frames[f].bar_width);
        let label = |m: &mut Menu, text: String, x: f32, y: f32, parent: usize| {
            let (tw, th) = m.ui.measure(&text, 0, 0, 0.0);
            let mut l = blank("Wnd", Rect::new(x, y, tw + 2.0, th), WS_NOFRAME | 0x100 | WS_IS_VISIBLE | 0xC00, "defaultWnd");
            l.caption = text;
            let id = m.ui.add(l, parent);
            m.ui.move_first(parent, id);
            (id, th)
        };
        let line = |m: &mut Menu, y: f32| {
            let id = m.ui.add(blank("LineWnd", Rect::new(frame_w, y, width - frame_w * 2.0, line_h), WS_IS_VISIBLE, "PaneLineMenu"), nw);
            m.ui.move_first(nw, id);
        };
        // Заголовок и черта.
        let title = tr("netplayers.title").to_string();
        let (tw, th) = self.ui.measure(&title, 0, 0, 0.0);
        let mut y = frame_w + 24.0;
        label(self, title, (width - tw) * 0.5, y, nw);
        y += th + 12.0;
        line(self, y);
        let list_top = y + line_h + 12.0;
        // Высота — как у меню, но не меньше двух строк списка; снизу — черта, флажок и поля меню.
        let footer = 12.0 + line_h + 12.0 + box_sz() + frame_w + 30.0;
        let g = self.ui.wnds[gm].bounds;
        let height = g.h.max(list_top + row_step() * 2.0 + footer);
        let list_h = height - list_top - footer;
        let list = self.ui.add(blank("Wnd", Rect::new(base_x, list_top, base_w, list_h), WS_NOFRAME | WS_IS_VISIBLE, "defaultWnd"), nw);
        self.ui.move_first(nw, list);
        self.net.list = Some(list);
        // Полоса — только когда строки не влезают; тогда строки уже на её ширину.
        let n = self.net_players.len() as f32;
        let pos = self.net.bar.pos();
        self.net.bar.set_content(list_h, n * row_step() - 6.0);
        self.net.bar.set_pos(pos);
        let row_w = if self.net.bar.enabled() { base_w - self.scroll_pane.as_ref().map_or(0.0, |p| p.width()) - 6.0 } else { base_w };
        let kick = tr("netplayers.kick");
        let (kick_w, kick_h) = self.ui.measure(kick, 0, 0, 0.0);
        let (kick_w, kick_h) = (kick_w + gap(), kick_h + gap() * 0.5);
        // Строка: портрет слева, справа ник и под ним идентификатор со статусом.
        for (i, (nick, pid, on, avatar)) in self.net_players.clone().into_iter().enumerate() {
            let top = i as f32 * row_step();
            self.avatar_portrait(&avatar, Rect::new(0.0, top, face(), face()), list);
            let gray = if on { "" } else { "@ff8f8f8f" };
            let status = tr(if on { "netplayers.in_game" } else { "netplayers.off" });
            let (_, th) = self.ui.measure(&nick, 0, 0, 0.0);
            let text_y = top + (face() - th * 2.0 - 4.0) * 0.5;
            let (a, _) = label(self, format!("{gray}{nick}"), face() + 10.0, text_y, list);
            let (b, _) = label(self, format!("{gray}({pid}) — {status}"), face() + 10.0, text_y + th + 4.0, list);
            let mut text_right = row_w;
            // Список сессии начинает хост, остальные строки могут быть отключены.
            if let Some(guest) = crate::net::NetId::parse(&pid).filter(|_| self.net_host && i != 0 && on) {
                let x = row_w - kick_w;
                let mut button = blank("ButtonWnd", Rect::new(x, top + (face() - kick_h) * 0.5, kick_w, kick_h), 0x43E00 | WS_NOFRAME, "PaneBtnGray1");
                button.format = text::TF_CENTER;
                let id = self.ui.add(button, list);
                self.ui.move_first(list, id);
                self.widgets.insert(id, Widget { kind: Kind::Button, caption: kick.into(), images: None, id: 0 });
                self.net.kick_buttons.insert(id, guest);
                text_right = x - 6.0;
            }
            for id in [a, b] {
                let r = &mut self.ui.wnds[id].bounds;
                r.w = r.w.min((text_right - r.x).max(0.0));
            }
        }
        // Все дети области — окна строк (с портретами); места без прокрутки — для `net_scroll_apply`.
        self.net.rows = self.ui.wnds[list].children.iter().map(|&c| (c, self.ui.wnds[c].bounds.y)).collect();
        self.net.rows.sort_by(|a, b| a.1.total_cmp(&b.1));
        // Флажок сети под чертой.
        let mut y = list_top + list_h + 12.0;
        line(self, y);
        y += line_h + 12.0;
        let mut c = blank("CheckWnd", Rect::new(base_x, y, box_sz(), box_sz()), WS_IS_VISIBLE | WS_NOFRAME, "defaultCheckUnchecked");
        c.name = check.into();
        c.pane_flags = 1;
        let cid = self.ui.add(c, nw);
        self.widgets.insert(cid, Widget { kind: Kind::Check(on), caption: String::new(), images: None, id: 0 });
        let (_, th) = self.ui.measure(text, 0, 0, 0.0);
        label(self, text.into(), base_x + box_sz() + 10.0, y + (box_sz() - th) * 0.5, nw);
        // На экране: слева от меню, верх вровень с ним; рядом с меню в корне.
        let b = &mut self.ui.wnds[nw].bounds;
        (b.x, b.y, b.h) = (g.x - gap() - width, g.y, height);
        let root = self.ui.root;
        let at = self.ui.wnds[root].children.iter().position(|&c| c == gm).map_or(0, |i| i + 1);
        self.ui.wnds[nw].parent = Some(root);
        self.ui.wnds[root].children.insert(at, nw);
        self.net_scroll_apply();
    }

    /// Строки — на места со сдвигом прокрутки.
    fn net_scroll_apply(&mut self) {
        let pos = self.net.bar.pos();
        for &(w, y) in &self.net.rows {
            self.ui.wnds[w].bounds.y = y - pos;
        }
    }

    /// Полоса списка на экране: у правого края области строк, во всю её высоту; `None` — окна нет или всё влезает.
    pub(super) fn net_bar_rect(&self) -> Option<Rect> {
        let list = self.net.list.filter(|_| self.net.bar.enabled() && self.ui.wnds[self.net.wnd].parent.is_some())?;
        let w = self.scroll_pane.as_ref()?.width();
        let r = self.ui.screen_rect(list);
        Some(Rect::new(r.x + r.w - w, r.y, w, r.h))
    }

    /// Мышь у списка игроков: полоса (нажатие, протяжка) и колесо над списком — на строку. `true` — забрала.
    pub(super) fn net_mouse(&mut self, x: f32, y: f32, action: &str, steps: f32) -> bool {
        if self.top() != Some(Top::Game) {
            return false;
        }
        let Some(bar) = self.net_bar_rect() else { return false };
        let list = self.net.list.map(|l| self.ui.screen_rect(l));
        let Some(p) = self.scroll_pane.as_ref() else { return false };
        let b = &mut self.net.bar;
        let took = match action {
            "down" => b.press(p, &bar, x, y),
            "move" => b.motion(p, &bar, y),
            "up" => {
                let was = b.dragging();
                b.release();
                was
            }
            "wheel" if list.is_some_and(|r| inside(&r, x, y)) => {
                b.set_pos(b.pos() - steps.signum() * row_step());
                true
            }
            _ => false,
        };
        self.net_scroll_apply();
        took
    }

    /// Окно игроков — второе окно меню паузы: мышь ищет и в нём.
    pub(super) fn net_hit(&self, x: f32, y: f32) -> Option<usize> {
        let nw = self.net.wnd;
        (self.top() == Some(Top::Game) && self.ui.wnds[nw].parent.is_some()).then(|| self.hit_in(nw, x, y)).flatten()
    }

    /// Строки окна, уехавшие за края области, мышь не ловят.
    pub(super) fn net_clips(&self, id: usize) -> bool {
        self.net.list == Some(id)
    }

    pub(super) fn paint_net_bar(&self, id: usize, out: &mut Vec<Sprite>) {
        if id != self.net.wnd {
            return;
        }
        if let (Some(bar), Some(p)) = (self.net_bar_rect(), self.scroll_pane.as_ref()) {
            let screen = Rect::new(0.0, 0.0, self.ui.width, self.ui.height);
            self.net.bar.paint(&self.ui, p, &bar, &screen, self.mouse, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{click, menu};
    use super::*;

    fn players(n: usize) -> Vec<(String, String, bool, String)> {
        (0..n).map(|i| (format!("Игрок {i}"), format!("ID{i:02}"), i % 3 != 2, String::new())).collect()
    }

    /// Окно игроков стоит слева от меню, той же высоты, флажок в нём щёлкается; меню гибели и подменю его прячут.
    #[test]
    fn net_players_window_left_of_menu() {
        let (game, mut m) = menu();
        m.start_game();
        m.set_net_players(&game, players(2));
        m.open_game_menu(&game, "main");
        let (g, n) = (m.ui.screen_rect(m.game_wnd), m.ui.screen_rect(m.net.wnd));
        assert!(m.ui.wnds[m.net.wnd].parent.is_some(), "окно игроков показано");
        assert!((n.x + n.w + gap() - g.x).abs() < 0.5 && (n.y - g.y).abs() < 0.5 && n.h >= g.h - 0.5, "{n:?} {g:?}");
        assert!(m.net_bar_rect().is_none(), "двое влезают — полосы нет");
        let id = m.widgets.keys().copied().find(|&i| m.ui.wnds[i].name == "checkCoopTriggers").expect("флажок");
        assert!(m.ui.is_under(id, m.net.wnd) && !m.ui.is_under(id, m.game_wnd));
        click(&mut m, &game, id);
        assert!(!m.settings.coop_triggers);
        m.key(&game, KeyCode::Escape, true);
        assert!(m.ui.wnds[m.net.wnd].parent.is_none(), "меню закрыто — окна игроков нет");
        m.open_game_menu(&game, "DeathMenu");
        assert!(m.ui.wnds[m.net.wnd].parent.is_none(), "в меню гибели окна игроков нет");
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }

    /// Длинный список — полоса: колесо и кнопка вниз сдвигают строки, сдвиг держится при обновлении списка.
    #[test]
    fn only_host_can_click_kick_for_connected_guest() {
        let (game, mut m) = menu();
        m.start_game();
        m.net_host = true;
        m.set_net_players(&game, players(3));
        m.open_game_menu(&game, "main");
        let guest = crate::net::NetId::parse("ID01").unwrap();
        assert_eq!(m.net.kick_buttons.len(), 1);
        let (&button, &target) = m.net.kick_buttons.iter().next().unwrap();
        assert_eq!(target, guest);
        click(&mut m, &game, button);
        assert_eq!(m.take_acts(), vec![Act::KickGuest(guest)]);
        m.net_guest = true;
        m.net_host = false;
        m.layout_net_players();
        assert!(m.net.kick_buttons.is_empty());
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }

    #[test]
    fn net_players_list_scrolls() {
        let (game, mut m) = menu();
        m.start_game();
        m.set_net_players(&game, players(20));
        m.open_game_menu(&game, "main");
        let bar = m.net_bar_rect().expect("двадцать не влезают — полоса есть");
        let list = m.ui.screen_rect(m.net.list.unwrap());
        let first = m.net.rows[0].0;
        let y0 = m.ui.screen_rect(first).y;
        m.mouse(&game, list.x + 10.0, list.y + 10.0, "wheel", -1.0);
        assert!((y0 - m.ui.screen_rect(first).y - row_step()).abs() < 0.5, "колесо — на строку");
        let pos = m.net.bar.pos();
        m.mouse(&game, bar.x + bar.w * 0.5, bar.y + bar.h - 2.0, "down", 0.0);
        m.mouse(&game, bar.x + bar.w * 0.5, bar.y + bar.h - 2.0, "up", 0.0);
        assert!(m.net.bar.pos() > pos, "кнопка вниз");
        let pos = m.net.bar.pos();
        let mut more = players(21);
        more[0].2 = false;
        m.set_net_players(&game, more);
        assert!((m.net.bar.pos() - pos).abs() < 0.5, "после обновления списка сдвиг тот же");
        // Строка, уехавшая за верх области, мышь не ловит; флажок под списком — ловит.
        assert!(m.ui.screen_rect(m.net.rows[0].0).y < list.y);
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }
}
