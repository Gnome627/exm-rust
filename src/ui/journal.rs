//! Журнал заданий и журнал игрока по `palmwindows/`: вкладка «Задания» (`TakSebeQuestLogWnd`,
//! `TakSebeQuestLog.xml`) — выбор карты (`MapComboBox`), кнопка фильтра «все/невыполненные», список
//! взятых квестов (`QuestItemList` из строк `QuestItem`: значок итога, текст, кнопка метки),
//! описание выбранного (`QuestDizWnd`: полный текст, наниматель, подквесты), квестовые предметы
//! (`QuestItemsWnd`); вкладка «Журнал» (`JournalWnd`) — история (`HistoryWnd`) и книги (`BooksWnd`
//! со списком `CheckList`).
//!
//! Строки списков — не окна, а записи, которые окно рисует само (`Ui::paint` → `paint`): так же
//! их раскладывает `ListBoxWnd` оригинала. Данные — журнал скриптов (`crate::journal`) и квесты.

use super::{text, Rect, Sprite, Ui, Wnd, WS_DISABLE, WS_NOFRAME};
use crate::drive::Drive;
use crate::game::Game;
use crate::journal::{NavKind, Unify};

/// Строка квеста (`QuestItem::AuxInfo`): отступ текста от значка, поля сверху, размер кнопки метки.
const ITEM_X_SPACE: f32 = 8.0;
const ITEM_Y_SPACE0: f32 = 5.0;
const ITEM_Y_SPACE1: f32 = 0.0;
const NAV_BTN: f32 = 32.0;
/// Значок итога (`QuestStatusBtn::AuxInfo`): размер, метка поверх (16×16, полупрозрачная).
const STATUS_SZ: f32 = 32.0;
const NP_TEX: f32 = 16.0;
const NP_TEX_COLOR: u32 = 0x80FF_FFFF;
/// Цвета текста (`QuestLabel::AuxInfo`) и толщина черты решённого квеста.
const LABEL_SEL: u32 = 0xFF40_4040;
const LABEL_UNSEL: u32 = 0xFF7F_7F7F;
const LABEL_SEL_FAIL: u32 = 0xFFD3_4931;
const LABEL_UNSEL_FAIL: u32 = 0xFF75_3423;
const CROSS_LINE_H: f32 = 2.0;
/// Описание квеста (`QuestDizWnd::AuxInfo`).
const DIZ_SPACE_X: f32 = 8.0;
const DIZ_SPACE_Y: f32 = 10.0;
/// Фильтр итогов (`TakSebeQuestLogWnd`: младшее слово `m_filter`).
const FILTER_ACTIVE: u16 = 1;
const FILTER_ALL: u16 = 7;
/// Строка списка с флажком (`CheckButton::AuxInfo`): поля, цвета; значок — `checkButtonIcoSz` раскладки.
const CHECK_SPACE_X: f32 = 5.0;
const CHECK_SPACE_Y: f32 = 3.0;
const CHECK_SEL: u32 = 0xFF40_4040;
const CHECK_UNSEL: u32 = 0xFF7F_7F7F;
/// Цвет времени в истории (`HistoryWnd::AuxInfo::m_timeColor`).
const HISTORY_TIME_COLOR: u32 = 0x88FF_0000;

fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}

/// Текст по ширине (`MeasureText(…, TW_WORD_WRAP, width)`): строки от (0, 0) и высота.
fn measure(ui: &Ui, font: usize, s: &str, width: f32) -> (Vec<text::Line>, f32) {
    let Some(f) = ui.fonts.get(font).or(ui.fonts.first()) else { return (Vec::new(), 0.0) };
    if s.is_empty() {
        return (Vec::new(), 0.0);
    }
    let lines = text::wrap(f, s, 0.0, 0.0, width);
    let h = lines.last().map_or(0.0, |l| l.y + text::extent(f, &l.text).1);
    (lines, h)
}

/// Нарисовать разложенный текст от точки экрана `at` цветом `color`, обрезав по `clip`.
fn draw_lines(ui: &Ui, font: usize, lines: &[text::Line], at: (f32, f32), color: u32, format: i32, width: f32, clip: &Rect, out: &mut Vec<Sprite>) {
    let Some(f) = ui.fonts.get(font).or(ui.fonts.first()) else { return };
    for (i, l) in lines.iter().enumerate() {
        // Цвет — разметкой перед текстом первой строки; дальше строка несёт цвет, с которого начата.
        let c = if i == 0 { color } else if l.color == 0xFFFF_FFFF { color } else { l.color };
        let x = match format {
            text::TF_RIGHT => at.0 + width,
            text::TF_CENTER => at.0 + width * 0.5,
            _ => at.0,
        };
        let line = text::Line { x: x + l.x, y: at.1 + l.y, text: format!("@{c:08x}{}", l.text), color: 0xFFFF_FFFF };
        text::draw_line(f, &line, format, clip, out);
    }
}

/// Строка квеста (`QuestItem`).
#[derive(Clone, Debug)]
struct Row {
    quest: i32,
    status: Unify,
    /// Текст (`QuestLabel`): строки от начала текста и высота строки.
    lines: Vec<text::Line>,
    h: f32,
    /// Метка на значке итога (`QuestStatusBtn::m_npType`): у квеста или его подквеста на этой карте.
    marker: Option<NavKind>,
    /// Своя кнопка метки (`NavPointButton`, только у подквестов): вид метки и стоит ли она.
    nav_btn: Option<(NavKind, Option<i32>)>,
}

/// Что окно знает о квесте.
#[derive(Clone, Debug, Default)]
struct QuestData {
    id: i32,
    parent: i32,
    subs: Vec<i32>,
    status: Option<Unify>,
    brief: String,
    full: String,
    hirer: String,
    main: bool,
    levels: Vec<String>,
    has_info: bool,
    /// Метка квеста на карте игрока; можно ли поставить метку (`CanNavPointBeAddedOnQuest`).
    point: Option<(i32, NavKind)>,
    can_mark: bool,
}

/// Снимок журнала для окон.
#[derive(Default)]
struct Snapshot {
    taken: Vec<i32>,
    /// Идущие динамические квесты (номера `DYNAMIC + объект`) по времени взятия
    /// (`DynamicQuestLessByTakeGameTime`).
    dynamic: Vec<i32>,
    quests: std::collections::HashMap<i32, QuestData>,
    level: String,
}

impl Snapshot {
    fn take(drive: &Drive, ui: &Ui) -> Snapshot {
        let Some(script) = drive.script.as_ref() else { return Snapshot::default() };
        script.with_journal(|j, ctx| {
            let mut quests = std::collections::HashMap::new();
            let mut want: Vec<i32> = j.taken.clone();
            for &q in &j.taken {
                if let Some(qq) = ctx.quests.quests.list.get(q as usize) {
                    want.extend(qq.sub.iter().copied());
                }
            }
            for id in want {
                let Some(q) = ctx.quests.quests.list.get(id as usize) else { continue };
                let info = j.infos.get(&q.name);
                let point = j.quest_point(ctx.level, id).map(|p| (p.id, p.kind));
                quests.insert(
                    id,
                    QuestData {
                        id,
                        parent: q.parent,
                        subs: q.sub.clone(),
                        status: crate::journal::unify(ctx.quests, id),
                        brief: info.map(|i| i.brief.clone()).unwrap_or_default(),
                        full: info.map(|i| i.full.clone()).unwrap_or_default(),
                        hirer: info.map(|i| i.hirer.clone()).unwrap_or_default(),
                        main: info.is_some_and(|i| i.main),
                        levels: info.map(|i| i.levels.iter().map(|l| l.level.clone()).collect()).unwrap_or_default(),
                        has_info: info.is_some(),
                        point,
                        can_mark: j.can_mark_quest(ctx, id),
                    },
                );
            }
            // Динамические: в журнале только идущие (решённые `CanQuestBeShown` не показывает),
            // тексты — с подстановкой данных квеста.
            let mut dynamic: Vec<(i64, i32)> = Vec::new();
            for q in ctx.world.dynamic.quests.values().filter(|q| q.status == crate::dynquests::Status::Processing) {
                let Some(d) = j.dynamic.get(&q.id) else { continue };
                let key = crate::journal::DYNAMIC + q.id;
                let point = j.quest_point(ctx.level, key).map(|p| (p.id, p.kind));
                quests.insert(
                    key,
                    QuestData {
                        id: key,
                        parent: -1,
                        subs: Vec::new(),
                        status: Some(Unify::NonComplete),
                        brief: ui.format(&d.info.brief, &d.params),
                        full: ui.format(&d.info.full, &d.params),
                        hirer: d.info.hirer.clone(),
                        main: d.info.main,
                        levels: d.info.levels.iter().map(|l| l.level.clone()).collect(),
                        has_info: true,
                        point,
                        can_mark: j.can_mark_quest(ctx, key),
                    },
                );
                dynamic.push((q.take_time, key));
            }
            dynamic.sort();
            Snapshot { taken: j.taken.clone(), dynamic: dynamic.into_iter().map(|d| d.1).collect(), quests, level: ctx.level.to_string() }
        })
    }
}

/// Список квестов: родительский (`LISTTYPE_PARENT_QUESTS`) или подквесты одного квеста.
#[derive(Default)]
struct QuestList {
    rows: Vec<Row>,
    sel: Option<usize>,
}

/// Описание выбранного квеста (`QuestDizWnd`).
#[derive(Default)]
struct Diz {
    quest: Option<i32>,
    /// Кнопка метки квеста верхнего уровня (у клиента окна).
    nav_btn: Option<(NavKind, Option<i32>)>,
    lines: Vec<text::Line>,
    diz_h: f32,
    hirer: String,
    hirer_w: f32,
    hirer_h: f32,
    children: QuestList,
    /// Где начинается список подквестов (от клиента окна).
    children_y: f32,
}

/// Строка списка с флажком (`CheckButton`): имя записи и что показать.
#[derive(Clone, Debug)]
struct CheckItem {
    name: String,
    full: String,
    lines: Vec<text::Line>,
    h: f32,
}

/// Список с флажками (`CheckList`): книги, квестовые предметы.
struct CheckList {
    wnd: usize,
    items: Vec<CheckItem>,
    sel: Option<usize>,
    scroll: f32,
    ico: [Option<std::path::PathBuf>; 2],
}

impl CheckList {
    fn new(ui: &mut Ui, pattern: usize) -> CheckList {
        let wnd = ui.from_pattern(pattern, "CheckList");
        ui.wnds[wnd].caption.clear();
        CheckList { wnd, items: Vec::new(), sel: None, scroll: 0.0, ico: [ui.icon_at("RecordIco", 0), ui.icon_at("RecordIco", 1)] }
    }

    /// `AddButtonByName` (`CheckButton::SetUp`): значок, справа текст по ширине.
    fn add(&mut self, ui: &Ui, name: &str, full: &str) -> usize {
        let w = ui.wnds[self.wnd].client().w;
        let ico_h = CHECK_SPACE_Y + crate::ui::layout::get().check_ico;
        let (lines, th) = measure(ui, 0, full, w - CHECK_SPACE_X - crate::ui::layout::get().check_ico);
        let h = CHECK_SPACE_Y * 2.0 + th.max(ico_h);
        self.items.push(CheckItem { name: name.to_string(), full: full.to_string(), lines, h });
        self.items.len() - 1
    }

    fn clear(&mut self) {
        self.items.clear();
        self.sel = None;
        self.scroll = 0.0;
    }

    fn item_at(&self, ui: &Ui, x: f32, y: f32) -> Option<usize> {
        let r = ui.screen_rect(self.wnd);
        let c = ui.wnds[self.wnd].client();
        let client = Rect::new(r.x + c.x, r.y + c.y, c.w, c.h);
        if !inside(&client, x, y) {
            return None;
        }
        let mut top = client.y - self.scroll;
        for (i, it) in self.items.iter().enumerate() {
            if y >= top && y < top + it.h {
                return Some(i);
            }
            top += it.h;
        }
        None
    }

    fn wheel(&mut self, ui: &Ui, steps: f32) {
        let c = ui.wnds[self.wnd].client();
        let total: f32 = self.items.iter().map(|i| i.h).sum();
        self.scroll = (self.scroll - steps * 30.0).clamp(0.0, (total - c.h).max(0.0));
    }

    fn paint(&self, ui: &Ui, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        let c = ui.wnds[self.wnd].client();
        let client = Rect::new(original.x + c.x, original.y + c.y, c.w, c.h);
        let clip = clipped.intersect(&client);
        let mut top = client.y - self.scroll;
        for (i, it) in self.items.iter().enumerate() {
            let sel = self.sel == Some(i);
            let ico = Rect::new(client.x - original.x, top - original.y + CHECK_SPACE_Y, crate::ui::layout::get().check_ico, CHECK_SPACE_Y + crate::ui::layout::get().check_ico);
            ui.imaged(original, &clip, &ico, 0xFFFF_FFFF, self.ico[if sel { 0 } else { 1 }].clone(), [0.0, 0.0, 1.0, 1.0], out);
            let x = client.x + crate::ui::layout::get().check_ico + CHECK_SPACE_X;
            draw_lines(ui, 0, &it.lines, (x, top + CHECK_SPACE_Y), if sel { CHECK_SEL } else { CHECK_UNSEL }, text::TF_LEFT, 0.0, &clip, out);
            top += it.h;
        }
    }
}

/// Текст с прокруткой (`TextBoxWnd`): история, текст книги, описание предмета.
pub(super) struct TextBox {
    pub wnd: usize,
    pub text: String,
    lines: Vec<text::Line>,
    h: f32,
    scroll: f32,
}

impl TextBox {
    pub(super) fn new(ui: &mut Ui, wnd: usize) -> TextBox {
        ui.wnds[wnd].caption.clear();
        TextBox { wnd, text: String::new(), lines: Vec::new(), h: 0.0, scroll: 0.0 }
    }

    /// `SetText`: текст по ширине клиента; `to_end` — прокрутить вниз (`SetVScrollToPos(100)`).
    pub(super) fn set(&mut self, ui: &Ui, s: &str, to_end: bool) {
        self.text = s.to_string();
        let c = ui.wnds[self.wnd].client();
        (self.lines, self.h) = measure(ui, ui.wnds[self.wnd].font.max(0) as usize, s, c.w);
        self.scroll = if to_end { (self.h - c.h).max(0.0) } else { 0.0 };
    }

    pub(super) fn wheel(&mut self, ui: &Ui, steps: f32) {
        let c = ui.wnds[self.wnd].client();
        self.scroll = (self.scroll - steps * 30.0).clamp(0.0, (self.h - c.h).max(0.0));
    }

    pub(super) fn paint(&self, ui: &Ui, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        let w = &ui.wnds[self.wnd];
        let c = w.client();
        let client = Rect::new(original.x + c.x, original.y + c.y, c.w, c.h);
        let clip = clipped.intersect(&client);
        // По ширине (`TF_FULL`) растяжки пробелов нет — по левому краю.
        let format = if w.format == text::TF_FULL { text::TF_LEFT } else { w.format };
        draw_lines(ui, w.font.max(0) as usize, &self.lines, (client.x, client.y - self.scroll), ui.resolve(w.text_color), format, c.w, &clip, out);
    }
}

/// Что окно журнала заданий просит у панели после щелчка.
pub enum Click {
    None,
    /// Поставить метку квеста (вид) или снять метку с этим номером.
    AddPoint(i32, NavKind),
    RemovePoint(i32),
}

/// Журнал заданий (`TakSebeQuestLogWnd`).
pub struct QuestLogView {
    pub wnd: usize,
    /// Выбор карты (`MapComboBox`): посещённые карты и «Все» (−2).
    combo: super::combo::Combo,
    list_wnd: usize,
    diz_wnd: usize,
    filter_btn: Option<usize>,
    items_btn: Option<usize>,
    /// Окна обычного вида — на время квестовых предметов вынимаются (кроме выбора карты).
    normal: Vec<usize>,
    items_wnd: Option<usize>,
    items_list: Option<CheckList>,
    items_diz: Option<TextBox>,
    /// Модель выбранного предмета (`wndPicture` → `ContextModelWnd`) и надо ли её поставить заново.
    items_view: Option<super::model::ModelWnd>,
    items_want: bool,
    item_mode: bool,
    complete_filter: u16,
    list: QuestList,
    /// Полоса списка (`ListBoxWnd::m_scrollVWnd`, панель `scrollPaneName`); `drawFlags & 2` — видна, только когда
    /// список не влезает (у `lstQuests` так), иначе всегда, выключенная.
    scroll: super::scroll::ScrollBar,
    scroll_pane: Option<super::menu::ScrollPane>,
    scroll_hide: bool,
    diz: Diz,
    snap: Snapshot,
    seen: Option<u64>,
    pressed: Option<Hit>,
    status_ico: [Option<std::path::PathBuf>; 3],
    cross: [Option<std::path::PathBuf>; 2],
    np_ico: [Option<std::path::PathBuf>; 3],
    np_bg: [Option<std::path::PathBuf>; 3],
    filter_ico: [[Option<std::path::PathBuf>; 3]; 2],
}

/// Где щёлкнули в журнале заданий.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Row(usize),
    RowNav(usize),
    Child(usize),
    ChildNav(usize),
    DizNav,
    Filter,
    Items,
    Combo,
    ComboItem(usize),
    Item(usize),
}

impl QuestLogView {
    /// Окно квестовых предметов (`IW_WND_QUEST_ITEMS`) — для справки экрана.
    pub fn items_window(&self) -> Option<usize> {
        self.items_wnd
    }

    /// `TakSebeQuestLogWnd::GameDataSetup`.
    pub fn new(game: &Game, ui: &mut Ui, panel: usize) -> Option<QuestLogView> {
        let wnd = ui.load(game, &crate::ui::layout::dialog(game, "taksebequestlog.xml"), panel)?;
        let list_pat = ui.find(wnd, "lstQuests")?;
        let list_wnd = ui.from_pattern(list_pat, "QuestItemList");
        let diz_pat = ui.find(wnd, "wndQuestDiz")?;
        let diz_wnd = ui.from_pattern(diz_pat, "QuestDizWnd");
        let pattern = ui.find(wnd, "cbMaps");
        let combo = super::combo::Combo::from_pattern(ui, pattern);
        let filter_btn = ui.find(wnd, "btnFilter");
        if let Some(b) = filter_btn {
            ui.wnds[b].style |= WS_NOFRAME;
        }
        let items_btn = ui.find(wnd, "btnShowQuestItemsList");
        // Поверх: выбор карты, под ним список (`MoveChildToFirstPosition`).
        ui.move_first(wnd, list_wnd);
        if let Some(c) = combo.wnd {
            ui.move_first(wnd, c);
        }
        let mut normal = vec![list_wnd, diz_wnd];
        for name in ["btnFilter", "lstQuestsFrame", "emboss_cbMaps", "emboss_btnFilter"] {
            if let Some(w) = ui.find(wnd, name) {
                normal.push(w);
            }
        }
        // Квестовые предметы (`QuestItemsWnd`, отдельное окно `IW_WND_QUEST_ITEMS`).
        let items_wnd = ui.load(game, &crate::ui::layout::dialog(game, "questitemswnd.xml"), wnd);
        let items_list = items_wnd.and_then(|w| ui.find(w, "wndItemsList")).map(|p| CheckList::new(ui, p));
        let items_diz = items_wnd.and_then(|w| ui.find(w, "wndDiz")).map(|d| TextBox::new(ui, d));
        // Картинка предмета — `ContextModelWnd` из образца (`QuestItemsWnd::GameDataSetup`): первым ребёнком окна.
        let items_view = items_wnd.zip(items_wnd.and_then(|w| ui.find(w, "wndPicture"))).map(|(w, p)| {
            let m = ui.from_pattern(p, "ContextModelWnd");
            ui.wnds[m].caption.clear();
            ui.move_first(w, m);
            super::model::ModelWnd::context(m)
        });
        if let (Some(w), Some(l)) = (items_wnd, items_list.as_ref()) {
            ui.move_first(w, l.wnd);
        }
        if let Some(w) = items_wnd {
            ui.detach(w);
        }
        let icon3 = |ui: &Ui, base: &str| [ui.icon(&format!("{base}_out")), ui.icon(&format!("{base}_in")), ui.icon(&format!("{base}_down"))];
        let view = QuestLogView {
            wnd,
            combo,
            list_wnd,
            diz_wnd,
            filter_btn,
            items_btn,
            normal,
            items_wnd,
            items_list,
            items_diz,
            items_view,
            items_want: false,
            item_mode: false,
            complete_filter: FILTER_ALL,
            list: QuestList::default(),
            scroll: Default::default(),
            scroll_pane: ui.wnds[list_pat].attr("scrollPaneName").and_then(|n| super::menu::ScrollPane::load(game, n.trim())),
            scroll_hide: ui.wnds[list_pat].attr("drawFlags").and_then(|f| f.trim().parse::<u32>().ok()).is_some_and(|f| f & 2 != 0),
            diz: Diz::default(),
            snap: Snapshot::default(),
            seen: None,
            pressed: None,
            status_ico: [ui.icon("QuestNoncomplete"), ui.icon("QuestComplete"), ui.icon("QuestFail")],
            cross: [ui.icon_at("QuestCrossLine", 0), ui.icon_at("QuestCrossLine", 1)],
            np_ico: [ui.icon("QuestLogNavPointBtn_mainQuest"), ui.icon("QuestLogNavPointBtn_userQuest"), ui.icon("QuestLogNavPointBtn_userLocation")],
            np_bg: [ui.icon("NavPointBtnBg_out"), ui.icon("NavPointBtnBg_in"), ui.icon("NavPointBtnBg_down")],
            filter_ico: [icon3(ui, "QuestFilterShowAll"), icon3(ui, "QuestFilterShowNoncompleted")],
        };
        ui.detach(wnd);
        Some(view)
    }

    /// Перед показом (`OnBeforeAddToWndStation`): кнопки и список заново.
    pub fn shown(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        self.combo.set_open(ui, false);
        self.seen = None;
        self.refresh(ui, drive, game);
    }

    /// Журнал изменился (события квестов, метки) — список заново (`CreateItems`).
    pub fn refresh(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        // `OnItemsListSelChanged`: модель выбранного предмета (`ShowImageByPrototypeId0`); вращается каждый кадр.
        if let Some(v) = self.items_view.as_mut() {
            if std::mem::take(&mut self.items_want) {
                let name = self.items_list.as_ref().and_then(|l| l.sel.and_then(|i| l.items.get(i))).map(|i| i.name.clone());
                if !name.is_some_and(|n| v.show_prototype(game, &n)) {
                    v.clear(ui);
                }
            }
            v.tick(ui);
        }
        let version = drive.script.as_ref().map(|s| s.shared.borrow().journal.version);
        if self.seen.is_some() && self.seen == version {
            return;
        }
        self.seen = version;
        self.snap = Snapshot::take(drive, ui);
        // `MapComboBox::OnStartLevel` (при каждой загрузке карты): посещённые карты и «Все»,
        // выбрано «Все».
        if let Some(script) = drive.script.as_ref() {
            let sh = script.shared.borrow();
            let have: Vec<&String> = self.combo.items.iter().filter(|i| i.0 != -2).map(|i| &i.1).collect();
            if self.combo.items.is_empty() || have != sh.levels.visited.iter().collect::<Vec<_>>() {
                self.combo.set_levels(&sh.levels, Some(ui.string("All")), &self.snap.level);
            }
        }
        self.create_items(ui);
        self.update_buttons(ui);
        if self.item_mode {
            self.update_items(ui, drive, game);
        }
    }

    /// `UpdateFilterButtonState`, `UpdateQuestItemsButtonState`: картинки фильтра, подсказки, подпись.
    fn update_buttons(&mut self, ui: &mut Ui) {
        if let Some(b) = self.items_btn {
            ui.wnds[b].caption = ui.string(if self.item_mode { "Quests" } else { "QuestItems" });
        }
        if let Some(b) = self.filter_btn {
            let tip = if self.complete_filter == FILTER_ACTIVE { "ShowAllQuests" } else { "ShowNoncompletedQuests" };
            let tip = ui.string(tip);
            ui.wnds[b].tip = tip;
        }
    }

    /// `TakSebeQuestLogWnd::CanQuestBeShown` + `QuestItemList::CanQuestBeShown`: карта подходит,
    /// итог подходит фильтру, у квеста есть описание; в списке верхнего уровня — без родителя, в
    /// списке подквестов — подквест этого родителя.
    fn can_show(&self, q: &QuestData, parent: i32) -> bool {
        let map = self.combo.selected().map_or(-2, |m| m.0);
        if map != -2 && !self.combo.selected().is_some_and(|m| q.levels.iter().any(|l| l == &m.1)) {
            return false;
        }
        let bit = match q.status {
            Some(Unify::NonComplete) => 1,
            Some(Unify::Complete) => 2,
            Some(Unify::Failed) => 4,
            None => return false,
        };
        q.has_info && self.complete_filter & bit != 0 && q.parent == parent
    }

    /// Строки списка (`CreateStaticQuestItems`): взятые в порядке взятия, невыполненные — вперёд
    /// (`stable_partition`); выбор — прежний квест, иначе последняя строка.
    fn build_rows(&self, ui: &Ui, parent: i32, width: f32) -> Vec<Row> {
        let mut ids: Vec<i32> = self.snap.taken.iter().copied().filter(|id| self.snap.quests.get(id).is_some_and(|q| self.can_show(q, parent))).collect();
        ids.sort_by_key(|id| self.snap.quests.get(id).map_or(true, |q| q.status != Some(Unify::NonComplete)));
        // За статическими — динамические (`CreateDynamicQuestItems`), только в списке верхнего уровня.
        ids.extend(self.snap.dynamic.iter().copied().filter(|id| self.snap.quests.get(id).is_some_and(|q| self.can_show(q, parent))));
        ids.iter().filter_map(|id| self.snap.quests.get(id)).map(|q| self.row(ui, q, width)).collect()
    }

    /// `QuestItem::CreateQuestItem`: кнопка метки (у подквеста), значок итога, текст справа от
    /// значка; высота — по самому низкому ребёнку плюс поле.
    fn row(&self, ui: &Ui, q: &QuestData, width: f32) -> Row {
        let nav_btn = (q.can_mark && q.parent != -1).then(|| (if q.main { NavKind::MainQuest } else { NavKind::UserQuest }, q.point.map(|p| p.0)));
        let label_x = STATUS_SZ + ITEM_X_SPACE;
        let (lines, th) = measure(ui, 0, &q.brief, width - label_x);
        let mut bottom = (ITEM_Y_SPACE1 + STATUS_SZ).max(ITEM_Y_SPACE0 + th);
        if nav_btn.is_some() {
            bottom = bottom.max(ITEM_Y_SPACE0 + NAV_BTN);
        }
        // `UpdateOnQuestNavPointChangedChildIncluded`: метка квеста или первого подквеста с меткой;
        // у решённого квеста метки нет.
        let marker = q.point.map(|p| p.1).or_else(|| q.subs.iter().find_map(|s| self.snap.quests.get(s).and_then(|s| s.point.map(|p| p.1)))).filter(|_| q.status == Some(Unify::NonComplete));
        Row { quest: q.id, status: q.status.unwrap_or(Unify::NonComplete), lines, h: bottom + ITEM_Y_SPACE0, marker, nav_btn }
    }

    /// `QuestItemList::CreateItems` и описание выбранного.
    fn create_items(&mut self, ui: &Ui) {
        let prev = self.list.sel.and_then(|i| self.list.rows.get(i)).map(|r| r.quest);
        let w = self.list_client(ui).w;
        let rows = self.build_rows(ui, -1, w);
        let sel = prev.and_then(|q| rows.iter().position(|r| r.quest == q)).or(rows.len().checked_sub(1));
        self.list = QuestList { rows, sel };
        // `RecalcLayout` → `SetScrollRect`: прежний сдвиг держится, пока содержимое не влезет.
        let total: f32 = self.list.rows.iter().map(|r| r.h).sum();
        let pos = self.scroll.pos();
        self.scroll.set_content(self.list_client(ui).h, total);
        self.scroll.set_pos(pos);
        self.show_sel(ui);
        self.setup_diz(ui);
    }

    /// `QuestDizWnd::SetupForQuest`: кнопка метки (у квеста верхнего уровня), полный текст справа от
    /// неё, наниматель справа под текстом, подквесты под всем.
    fn setup_diz(&mut self, ui: &Ui) {
        let quest = self.list.sel.and_then(|i| self.list.rows.get(i)).map(|r| r.quest);
        let prev_child = self.diz.children.sel.and_then(|i| self.diz.children.rows.get(i)).map(|r| r.quest).filter(|_| self.diz.quest == quest);
        self.diz = Diz { quest, ..Default::default() };
        let Some(q) = quest.and_then(|q| self.snap.quests.get(&q)).cloned() else { return };
        let c = ui.wnds[self.diz_wnd].client();
        if q.can_mark && q.parent == -1 {
            self.diz.nav_btn = Some((if q.main { NavKind::MainQuest } else { NavKind::UserQuest }, q.point.map(|p| p.0)));
        }
        let mut y = 0.0;
        if q.has_info {
            let w = c.w - (NAV_BTN + DIZ_SPACE_X);
            (self.diz.lines, self.diz.diz_h) = measure(ui, 0, &q.full, w);
            y = self.diz.diz_h + DIZ_SPACE_Y;
            // `GetObjectFullName(hirerName)`.
            self.diz.hirer = ui.object_names.get(&q.hirer.to_ascii_lowercase()).cloned().unwrap_or_default();
            let (lines, h) = measure(ui, 1, &self.diz.hirer, c.w - NAV_BTN - DIZ_SPACE_X);
            self.diz.hirer_w = ui.fonts.get(1).map_or(0.0, |f| lines.iter().map(|l| text::extent(f, &l.text).0).fold(0.0, f32::max));
            self.diz.hirer_h = h;
            y += h + DIZ_SPACE_Y;
        }
        self.diz.children_y = y;
        let rows = self.build_rows(ui, q.id, c.w);
        let sel = prev_child.and_then(|p| rows.iter().position(|r| r.quest == p)).or(rows.len().checked_sub(1));
        self.diz.children = QuestList { rows, sel };
    }

    /// Квестовые предметы (`QuestItemsWnd::FullUpdate`): прежний выбор, иначе первый.
    fn update_items(&mut self, ui: &mut Ui, drive: &Drive, _game: &Game) {
        let Some(l) = self.items_list.as_mut() else { return };
        let prev = l.sel;
        l.clear();
        let names: Vec<String> = drive.script.as_ref().map(|s| s.shared.borrow().world.quest_items.clone()).unwrap_or_default();
        for n in &names {
            let full = ui.model_names.get(&n.to_ascii_lowercase()).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| n.clone());
            l.add(ui, n, &full);
        }
        l.sel = prev.filter(|&p| p < l.items.len()).or(if l.items.is_empty() { None } else { Some(0) });
        self.show_item_diz(ui);
    }

    /// `OnItemsListSelChanged`: описание предмета — строка `<прототип>_diz`.
    fn show_item_diz(&mut self, ui: &Ui) {
        let name = self.items_list.as_ref().and_then(|l| l.sel.and_then(|i| l.items.get(i))).map(|i| i.name.clone());
        self.items_want = true;
        if let Some(d) = self.items_diz.as_mut() {
            let s = name.map(|n| ui.string(&format!("{n}_diz"))).unwrap_or_default();
            d.set(ui, &s, false);
        }
    }

    /// Вращение модели предмета мышью (`ItemModelWnd::OnMouseButton0`, `OnMouseMove`).
    pub fn model_press(&mut self, ui: &Ui, x: f32, y: f32) -> bool {
        self.item_mode && self.items_view.as_mut().is_some_and(|v| v.press(ui, x, y))
    }

    pub fn model_motion(&mut self, x: f32, y: f32) {
        if let Some(v) = self.items_view.as_mut() {
            v.motion(x, y);
        }
    }

    pub fn model_release(&mut self) {
        if let Some(v) = self.items_view.as_mut() {
            v.release();
        }
    }

    /// `ShowQuestItemsWnd`: в режиме предметов окна списка квестов вынимаются, остаётся выбор карты.
    fn set_item_mode(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, on: bool) {
        self.item_mode = on;
        for &w in &self.normal {
            let here = ui.wnds[w].parent == Some(self.wnd);
            if on && here {
                ui.detach(w);
            } else if !on && !here {
                ui.wnds[w].parent = Some(self.wnd);
                ui.wnds[self.wnd].children.push(w);
            }
        }
        if let Some(w) = self.items_wnd {
            let here = ui.wnds[w].parent == Some(self.wnd);
            if on && !here {
                ui.wnds[w].parent = Some(self.wnd);
                ui.wnds[self.wnd].children.push(w);
            } else if !on && here {
                ui.detach(w);
            }
        }
        if on {
            self.update_items(ui, drive, game);
        }
        self.update_buttons(ui);
    }

    fn client(ui: &Ui, wnd: usize) -> Rect {
        let r = ui.screen_rect(wnd);
        let c = ui.wnds[wnd].client();
        Rect::new(r.x + c.x, r.y + c.y, c.w, c.h)
    }

    /// Клиент списка квестов на экране без полосы справа (`ListBoxWnd::GetClientBounds`: ширина полосы вычтена всегда,
    /// видна она или нет).
    fn list_client(&self, ui: &Ui) -> Rect {
        let mut c = Self::client(ui, self.list_wnd);
        c.w = (c.w - self.scroll_pane.as_ref().map_or(0.0, |p| p.width())).max(0.0);
        c
    }

    /// Полоса списка на экране (`RecalcNcLayout`: справа от клиента, его высотой), если она есть и видна.
    fn scroll_bar(&self, ui: &Ui) -> Option<(&super::menu::ScrollPane, Rect)> {
        let p = self.scroll_pane.as_ref()?;
        if self.item_mode || (self.scroll_hide && !self.scroll.enabled()) {
            return None;
        }
        let c = self.list_client(ui);
        Some((p, Rect::new(c.x + c.w, c.y, p.width(), c.h)))
    }

    /// `ListBoxWnd::SetCurSel`: выбранная строка вне средней половины клиента — сдвиг на её верх минус половину
    /// высоты (нет выбора — к началу).
    fn show_sel(&mut self, ui: &Ui) {
        let Some(i) = self.list.sel.filter(|&i| i < self.list.rows.len()) else {
            self.scroll.set_pos(0.0);
            return;
        };
        let origin: f32 = self.list.rows[..i].iter().map(|r| r.h).sum();
        let (top, h) = (origin - self.scroll.pos(), self.list.rows[i].h);
        let band_h = self.list_client(ui).h * 0.5;
        let band_top = (self.list_client(ui).h - band_h) * 0.5;
        if band_top > h + top || top > band_top + band_h {
            self.scroll.set_pos(origin - band_h);
        }
    }

    /// Мышь двигается: тянущийся бегунок полосы списка — за ней.
    pub fn scroll_motion(&mut self, ui: &Ui, y: f32) {
        if let (Some((_, bar)), Some(p)) = (self.scroll_bar(ui), self.scroll_pane.as_ref()) {
            self.scroll.motion(p, &bar, y);
        }
    }

    pub fn scroll_release(&mut self) {
        self.scroll.release();
    }

    fn hit(&self, ui: &Ui, x: f32, y: f32) -> Option<Hit> {
        match self.combo.hit(ui, x, y) {
            Some(super::combo::ComboHit::Item(i)) => return Some(Hit::ComboItem(i)),
            Some(super::combo::ComboHit::Text) => return Some(Hit::Combo),
            None => {}
        }
        for (b, h) in [(self.items_btn, Hit::Items), (self.filter_btn.filter(|_| !self.item_mode), Hit::Filter)] {
            if let Some(b) = b.filter(|&b| ui.wnds[b].parent.is_some()) {
                if inside(&ui.screen_rect(b), x, y) {
                    return Some(h);
                }
            }
        }
        if self.item_mode {
            return self.items_list.as_ref().and_then(|l| l.item_at(ui, x, y)).map(Hit::Item);
        }
        let lc = self.list_client(ui);
        if inside(&lc, x, y) {
            let mut top = lc.y - self.scroll.pos();
            for (i, r) in self.list.rows.iter().enumerate() {
                if y >= top && y < top + r.h {
                    let nav = Rect::new(lc.x, top + ITEM_Y_SPACE0, NAV_BTN, NAV_BTN);
                    return Some(if r.nav_btn.is_some() && inside(&nav, x, y) { Hit::RowNav(i) } else { Hit::Row(i) });
                }
                top += r.h;
            }
            return None;
        }
        let dc = Self::client(ui, self.diz_wnd);
        if inside(&dc, x, y) {
            if self.diz.nav_btn.is_some() && inside(&Rect::new(dc.x, dc.y, NAV_BTN, NAV_BTN), x, y) {
                return Some(Hit::DizNav);
            }
            let mut top = dc.y + self.diz.children_y;
            for (i, r) in self.diz.children.rows.iter().enumerate() {
                if y >= top && y < top + r.h {
                    let nav = Rect::new(dc.x, top + ITEM_Y_SPACE0, NAV_BTN, NAV_BTN);
                    return Some(if r.nav_btn.is_some() && inside(&nav, x, y) { Hit::ChildNav(i) } else { Hit::Child(i) });
                }
                top += r.h;
            }
        }
        None
    }

    /// Нажатие: строки списков выбираются сразу (`ListBoxWnd`), кнопки срабатывают по отпусканию.
    /// `true` — нажатие пришлось на окно журнала.
    pub fn press(&mut self, ui: &mut Ui, x: f32, y: f32) -> bool {
        if let (Some((_, bar)), Some(p)) = (self.scroll_bar(ui), self.scroll_pane.as_ref()) {
            if self.scroll.press(p, &bar, x, y) {
                self.pressed = None;
                self.combo.set_open(ui, false);
                return true;
            }
        }
        let h = self.hit(ui, x, y);
        self.pressed = h;
        let Some(h) = h else {
            self.combo.set_open(ui, false);
            return false;
        };
        match h {
            Hit::Row(i) => {
                if self.list.sel != Some(i) {
                    self.list.sel = Some(i);
                    self.show_sel(ui);
                    self.setup_diz(ui);
                }
            }
            Hit::Child(i) => self.diz.children.sel = Some(i),
            Hit::Item(i) => {
                if let Some(l) = self.items_list.as_mut() {
                    l.sel = Some(i);
                }
                self.show_item_diz(ui);
            }
            Hit::ComboItem(i) => {
                // `SelectItem` → `ChangeMap`: фильтр карты, список заново.
                self.combo.press(ui, Some(super::combo::ComboHit::Item(i)));
                self.create_items(ui);
            }
            Hit::Combo => {
                self.combo.press(ui, Some(super::combo::ComboHit::Text));
            }
            // Кнопки меток (`NavPointButton` — `ButtonWnd`) нарисованы строками списка, а не окнами, и общий щелчок
            // `Ui::click_at` их не видит: щёлкают сами (`ButtonWnd::OnMouseButton0`).
            Hit::RowNav(_) | Hit::ChildNav(_) | Hit::DizNav => {
                ui.play_control("CONTROL_SOUND_BUTTON_CLICK_DEFAULT", None);
            }
            _ => {}
        }
        if !matches!(h, Hit::Combo | Hit::ComboItem(_)) {
            self.combo.set_open(ui, false);
        }
        true
    }

    /// Отпускание: кнопки (`OnWndNotify` с `message` 1).
    pub fn release(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, x: f32, y: f32) -> Click {
        let pressed = self.pressed.take();
        let h = self.hit(ui, x, y);
        if pressed.is_none() || pressed != h {
            return Click::None;
        }
        let nav = |b: Option<(NavKind, Option<i32>)>, quest: i32| match b {
            Some((_, Some(np))) => Click::RemovePoint(np),
            Some((kind, None)) => Click::AddPoint(quest, kind),
            None => Click::None,
        };
        match h.unwrap() {
            Hit::RowNav(i) => self.list.rows.get(i).map_or(Click::None, |r| nav(r.nav_btn, r.quest)),
            Hit::ChildNav(i) => self.diz.children.rows.get(i).map_or(Click::None, |r| nav(r.nav_btn, r.quest)),
            Hit::DizNav => self.diz.quest.map_or(Click::None, |q| nav(self.diz.nav_btn, q)),
            Hit::Filter => {
                // `ToggleFilter`: невыполненные ↔ все.
                self.complete_filter = if self.complete_filter == FILTER_ACTIVE { FILTER_ALL } else { FILTER_ACTIVE };
                self.create_items(ui);
                self.update_buttons(ui);
                Click::None
            }
            Hit::Items => {
                let on = !self.item_mode;
                self.set_item_mode(ui, drive, game, on);
                Click::None
            }
            _ => Click::None,
        }
    }

    /// Колесо над списком квестов, предметов или описанием предмета.
    pub fn wheel(&mut self, ui: &Ui, x: f32, y: f32, steps: f32) {
        if self.item_mode {
            if let Some(l) = self.items_list.as_mut().filter(|l| inside(&ui.screen_rect(l.wnd), x, y)) {
                l.wheel(ui, steps);
            }
            if let Some(d) = self.items_diz.as_mut().filter(|d| inside(&ui.screen_rect(d.wnd), x, y)) {
                d.wheel(ui, steps);
            }
            return;
        }
        if inside(&Self::client(ui, self.list_wnd), x, y) {
            let pos = self.scroll.pos() - steps * 30.0;
            self.scroll.set_pos(pos);
        }
    }

    /// Строки списка от точки `top` экрана (`QuestItem` с детьми: кнопка метки или значок итога с
    /// меткой, текст, черта у решённого). `pressed` — на кнопке метки какой строки нажата мышь.
    #[allow(clippy::too_many_arguments)]
    fn paint_rows(&self, ui: &Ui, rows: &QuestList, x: f32, mut top: f32, original: &Rect, clip: &Rect, mouse: (f32, f32), pressed: Option<usize>, out: &mut Vec<Sprite>) {
        let rel = |r: Rect| Rect::new(r.x - original.x, r.y - original.y, r.w, r.h);
        for (i, r) in rows.rows.iter().enumerate() {
            if top > clip.y + clip.h {
                break;
            }
            let bottom = top + r.h;
            if bottom >= clip.y {
                let sel = rows.sel == Some(i);
                if let Some((kind, point)) = r.nav_btn {
                    // `NavPointButton`: фон по состоянию, поверх — значок вида, если метка стоит.
                    let b = Rect::new(x, top + ITEM_Y_SPACE0, NAV_BTN, NAV_BTN);
                    let over = inside(&b, mouse.0, mouse.1) && inside(clip, mouse.0, mouse.1);
                    let state = if over && pressed == Some(i) { 2 } else if over { 1 } else { 0 };
                    ui.imaged(original, clip, &rel(b), 0xFFFF_FFFF, self.np_bg[state].clone(), [0.0, 0.0, 1.0, 1.0], out);
                    if point.is_some() {
                        let o = Rect::new(b.x + (NAV_BTN - NP_TEX) * 0.5, b.y + (NAV_BTN - NP_TEX) * 0.5, NP_TEX, NP_TEX);
                        ui.imaged(original, clip, &rel(o), 0xFFFF_FFFF, self.np_ico[kind as usize].clone(), [0.0, 0.0, 1.0, 1.0], out);
                    }
                } else {
                    let s = Rect::new(x, top + ITEM_Y_SPACE1, STATUS_SZ, STATUS_SZ);
                    let ico = match r.status {
                        Unify::NonComplete => 0,
                        Unify::Complete => 1,
                        Unify::Failed => 2,
                    };
                    ui.imaged(original, clip, &rel(s), 0xFFFF_FFFF, self.status_ico[ico].clone(), [0.0, 0.0, 1.0, 1.0], out);
                    if let Some(kind) = r.marker {
                        let o = Rect::new(s.x + (STATUS_SZ - NP_TEX) * 0.5, s.y + (STATUS_SZ - NP_TEX) * 0.5, NP_TEX, NP_TEX);
                        ui.imaged(original, clip, &rel(o), NP_TEX_COLOR, self.np_ico[kind as usize].clone(), [0.0, 0.0, 1.0, 1.0], out);
                    }
                }
                // `QuestLabel::UpdateTextColor`, `OnPaint`: у решённого — черта по каждой строке.
                let color = match (r.status, sel) {
                    (Unify::Failed, true) => LABEL_SEL_FAIL,
                    (Unify::Failed, false) => LABEL_UNSEL_FAIL,
                    (_, true) => LABEL_SEL,
                    (_, false) => LABEL_UNSEL,
                };
                let lx = x + STATUS_SZ + ITEM_X_SPACE;
                let ly = top + ITEM_Y_SPACE0;
                draw_lines(ui, 0, &r.lines, (lx, ly), color, text::TF_LEFT, 0.0, clip, out);
                if r.status != Unify::NonComplete {
                    if let Some(f) = ui.fonts.first() {
                        let tex = self.cross[(r.status == Unify::Complete) as usize].clone();
                        for l in &r.lines {
                            let (w, h) = text::extent(f, &l.text);
                            let line = Rect::new(lx + l.x, ly + l.y + (h - CROSS_LINE_H) * 0.5, w, CROSS_LINE_H);
                            ui.imaged(original, clip, &rel(line), ui.resolve(0), tex.clone(), [0.0, 0.0, 1.0, 1.0], out);
                        }
                    }
                }
            }
            top = bottom;
        }
    }

    /// Свои рисунки окон журнала заданий.
    pub fn paint(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, mouse: (f32, f32), out: &mut Vec<Sprite>) {
        if id == self.list_wnd {
            let c = self.list_client(ui);
            let clip = clipped.intersect(&c);
            let p = match self.pressed {
                Some(Hit::RowNav(i)) => Some(i),
                _ => None,
            };
            self.paint_rows(ui, &self.list, c.x, c.y - self.scroll.pos(), original, &clip, mouse, p, out);
            if let Some((pane, bar)) = self.scroll_bar(ui) {
                self.scroll.paint(ui, pane, &bar, clipped, mouse, out);
            }
        } else if id == self.diz_wnd && self.diz.quest.is_some() {
            let c = Self::client(ui, id);
            let clip = clipped.intersect(&c);
            let rel = |r: Rect| Rect::new(r.x - original.x, r.y - original.y, r.w, r.h);
            if let Some((kind, point)) = self.diz.nav_btn {
                let b = Rect::new(c.x, c.y, NAV_BTN, NAV_BTN);
                let over = inside(&b, mouse.0, mouse.1);
                let state = if over && self.pressed == Some(Hit::DizNav) { 2 } else if over { 1 } else { 0 };
                ui.imaged(original, &clip, &rel(b), 0xFFFF_FFFF, self.np_bg[state].clone(), [0.0, 0.0, 1.0, 1.0], out);
                if point.is_some() {
                    let o = Rect::new(b.x + (NAV_BTN - NP_TEX) * 0.5, b.y + (NAV_BTN - NP_TEX) * 0.5, NP_TEX, NP_TEX);
                    ui.imaged(original, &clip, &rel(o), 0xFFFF_FFFF, self.np_ico[kind as usize].clone(), [0.0, 0.0, 1.0, 1.0], out);
                }
            }
            let color = ui.resolve(ui.wnds[id].text_color);
            draw_lines(ui, 0, &self.diz.lines, (c.x + NAV_BTN + DIZ_SPACE_X, c.y), color, text::TF_LEFT, 0.0, &clip, out);
            if !self.diz.hirer.is_empty() {
                let (lines, _) = measure(ui, 1, &self.diz.hirer, c.w - NAV_BTN - DIZ_SPACE_X);
                draw_lines(ui, 1, &lines, (c.x + c.w - self.diz.hirer_w, c.y + self.diz.diz_h + DIZ_SPACE_Y), color, text::TF_LEFT, 0.0, &clip, out);
            }
            let p = match self.pressed {
                Some(Hit::ChildNav(i)) => Some(i),
                _ => None,
            };
            self.paint_rows(ui, &self.diz.children, c.x, c.y + self.diz.children_y, original, &clip, mouse, p, out);
        } else if Some(id) == self.filter_btn {
            // Картинки фильтра (`UpdateFilterButtonState`): «все» или «невыполненные», по состоянию.
            let set = &self.filter_ico[(self.complete_filter != FILTER_ALL) as usize];
            let over = inside(original, mouse.0, mouse.1);
            let state = if over && self.pressed == Some(Hit::Filter) { 2 } else if over { 1 } else { 0 };
            let w = &ui.wnds[id];
            ui.imaged(original, clipped, &Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h), 0xFFFF_FFFF, set[state].clone().or_else(|| set[0].clone()), [0.0, 0.0, 1.0, 1.0], out);
        } else if Some(id) == self.combo.wnd {
            self.combo.paint(ui, original, clipped, mouse, self.pressed == Some(Hit::Combo), out);
        } else if let Some(l) = self.items_list.as_ref().filter(|l| l.wnd == id) {
            l.paint(ui, original, clipped, out);
        } else if let Some(d) = self.items_diz.as_ref().filter(|d| d.wnd == id) {
            d.paint(ui, original, clipped, out);
        }
    }

    /// Строки журнала для проверки без окна: список и описание выбранного.
    pub fn dump(&self) -> String {
        let row = |r: &Row| {
            let text: Vec<&str> = r.lines.iter().map(|l| l.text.as_str()).collect();
            let marker = r.marker.map_or(String::new(), |m| format!(" метка {m:?}"));
            let btn = r.nav_btn.map_or(String::new(), |b| format!(" кнопка {:?}{}", b.0, if b.1.is_some() { " (стоит)" } else { "" }));
            format!("{:?}{marker}{btn} «{}»", r.status, text.join(" "))
        };
        let mut s = String::new();
        for (i, r) in self.list.rows.iter().enumerate() {
            s += &format!("{} {}\n", if self.list.sel == Some(i) { ">" } else { " " }, row(r));
        }
        if self.diz.quest.is_some() {
            let text: Vec<&str> = self.diz.lines.iter().map(|l| l.text.as_str()).collect();
            s += &format!("  описание: {}{}\n", text.join(" "), if self.diz.nav_btn.is_some() { " [кнопка метки]" } else { "" });
            if !self.diz.hirer.is_empty() {
                s += &format!("  наниматель: {}\n", self.diz.hirer);
            }
            for r in &self.diz.children.rows {
                s += &format!("    {}\n", row(r));
            }
        }
        s
    }
}

/// Строка статистики (`StatsButton`): имя статистики, разложенное имя `stat_<имя>` (75% ширины) и значение.
struct StatsRow {
    stat: String,
    name: Vec<text::Line>,
    value: String,
    h: f32,
}

/// Отступы строки статистики (`StatsButton::AuxInfo`): от имени до значения и сверху/снизу; цвет.
const STATS_SPACE_X: f32 = 10.0;
const STATS_SPACE_Y: f32 = 5.0;
const STATS_NAME_W: f32 = 0.75;
const STATS_COLOR: u32 = 0xFF40_4040;
/// Строки в начале списка (`StatsList::InitStats`; CR убрала счётчик гибелей — после загрузки он врёт).
const STATS_INIT: [&str; 10] = [
    crate::stats::REAL_TIME,
    crate::stats::GAME_TIME,
    crate::stats::VEHICLE_KILLED,
    crate::stats::PEOPLES_KILLED,
    crate::stats::FAVORITE_GUN,
    crate::stats::SHELLS_EMITTED,
    crate::stats::HIT_RATIO,
    crate::stats::PATH_ELAPSED,
    crate::stats::GDP,
    crate::stats::WARES,
];

/// Вкладка статистики (`StatsWnd`): список `statsList` и описание игрока `wndPlayerDiz`.
struct StatsView {
    wnd: usize,
    list: usize,
    rows: Vec<StatsRow>,
    scroll: f32,
    diz: TextBox,
    precision: usize,
    /// Портрет игрока (`m_wndPlayerPortrait`: `ItemModelWnd` без вращения и подгонки), чей он и случайности.
    portrait: Option<super::model::ModelWnd>,
    portrait_of: Option<String>,
    rand: crate::combat::Rand,
}

impl StatsView {
    fn new(game: &Game, ui: &mut Ui, journal: usize) -> Option<StatsView> {
        let wnd = ui.load(game, &crate::ui::layout::dialog(game, "statswnd.xml"), journal)?;
        let pattern = ui.find(wnd, "statsList")?;
        let list = ui.from_pattern(pattern, "StatsList");
        ui.wnds[list].caption.clear();
        let diz = TextBox::new(ui, ui.find(wnd, "wndPlayerDiz")?);
        let portrait = ui.find(wnd, "wndPlayerPortrait").map(|p| {
            // `ItemModelWnd::CreateFromPattern`: первым ребёнком (`MoveChildToFirstPosition`).
            let m = ui.from_pattern(p, "ItemModelWnd");
            ui.move_first(wnd, m);
            let mut v = super::model::ModelWnd::item(ui, m);
            v.rotate = false;
            v.hand_x = false;
            v.hand_y = false;
            v.autosized = false;
            v
        });
        ui.detach(wnd);
        let precision = game.config_str("guiFloatPrecision").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(2).clamp(0, 10) as usize;
        let mut v = StatsView { wnd, list, rows: Vec::new(), scroll: 0.0, diz, precision, portrait, portrait_of: None, rand: crate::combat::Rand::new(1) };
        for s in STATS_INIT {
            v.add(ui, s);
        }
        Some(v)
    }

    /// `UpdatePlayerPortrait` (при смене игрока и начале карты): модель прототипа игрока (`ModelFile`, `SkinNum`,
    /// `CfgNum`) со случайной стоячей анимацией; каждый кадр — `RandomizeCurAnimationOnFinish`.
    fn update_portrait(&mut self, ui: &mut Ui, game: &Game, player_proto: &str) {
        let Some(p) = self.portrait.as_mut() else { return };
        if self.portrait_of.as_deref() != Some(player_proto) {
            self.portrait_of = Some(player_proto.to_string());
            let model = game.prototype_attr(player_proto, "ModelFile").unwrap_or("");
            let num = |k: &str| game.prototype_attr(player_proto, k).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
            if model.is_empty() || !p.set_model_look(model, num("SkinNum"), num("CfgNum")) {
                p.clear(ui);
            } else {
                let stand = [crate::anim::STAND1, crate::anim::STAND2, crate::anim::MOVE1][self.rand.next() as usize % 3];
                if !p.set_action(stand) {
                    p.set_action(crate::anim::STAND1);
                }
            }
        }
        p.npc_update(&mut self.rand);
        p.tick(ui);
    }

    /// `StatsList::AddButtonByStatsName` (`StatsButton::SetUpForStats`): имя — строкой `stat_<имя>`, значение — заглушкой.
    fn add(&mut self, ui: &Ui, stat: &str) {
        let w = ui.wnds[self.list].client().w;
        let (name, th) = measure(ui, 0, &ui.string(&format!("stat_{stat}")), STATS_NAME_W * w);
        self.rows.push(StatsRow { stat: stat.to_string(), name, value: default_value(stat), h: STATS_SPACE_Y * 2.0 + th });
    }

    /// `StatsList::UpdateStats` (каждый кадр, `OnNewFrame`): строки общих статистик, которых ещё нет, —
    /// в конец; значения — `StatsButton::UpdateValue`.
    fn update(&mut self, ui: &Ui, stats: &crate::stats::Statistics, model_names: &std::collections::HashMap<String, String>) {
        use crate::stats::Value;
        for (name, s) in &stats.map {
            if s.global && !self.rows.iter().any(|r| &r.stat == name) {
                self.add(ui, name);
            }
        }
        for r in &mut self.rows {
            let Some(s) = stats.map.get(&r.stat) else { continue };
            r.value = match &s.value {
                Value::Int(i) => i.to_string(),
                Value::Float(f) => {
                    let f = if r.stat == crate::stats::PATH_ELAPSED { f * 0.001 } else { *f };
                    format!("{f:.*}", self.precision)
                }
                Value::Time(ms) => {
                    let total = ms / 1000;
                    let (minutes, hours, days) = ((total / 60) % 60, (total / 3600) % 24, total / 86400);
                    if r.stat == crate::stats::REAL_TIME {
                        format!("{hours} : {minutes}")
                    } else if r.stat == crate::stats::GAME_TIME {
                        days.to_string()
                    } else {
                        continue;
                    }
                }
                Value::Favorite(_) => match s.value.favorite() {
                    Some(p) => model_names.get(&p.to_ascii_lowercase()).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| p.to_string()),
                    None => "-".into(),
                },
                Value::Ratio(..) => (s.value.ratio_percent() as i32).clamp(0, 100).to_string(),
            };
        }
    }

    fn wheel(&mut self, ui: &Ui, steps: f32) {
        let c = ui.wnds[self.list].client();
        let total: f32 = self.rows.iter().map(|r| r.h).sum();
        self.scroll = (self.scroll - steps * 30.0).clamp(0.0, (total - c.h).max(0.0));
    }

    fn paint(&self, ui: &Ui, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        let c = ui.wnds[self.list].client();
        let client = Rect::new(original.x + c.x, original.y + c.y, c.w, c.h);
        let clip = clipped.intersect(&client);
        let mut top = client.y - self.scroll;
        let name_w = STATS_NAME_W * c.w;
        for r in &self.rows {
            draw_lines(ui, 0, &r.name, (client.x, top + STATS_SPACE_Y), STATS_COLOR, text::TF_LEFT, 0.0, &clip, out);
            let (value, _) = measure(ui, 0, &r.value, c.w - name_w - STATS_SPACE_X);
            draw_lines(ui, 0, &value, (client.x + name_w + STATS_SPACE_X, top + STATS_SPACE_Y), STATS_COLOR, text::TF_LEFT, 0.0, &clip, out);
            top += r.h;
        }
    }
}

/// Цвета и строки кнопки отношений (`ReputationButton::AuxInfo`).
const REP_FRIEND: u32 = 0xFF23_781B;
const REP_ENEMY: u32 = 0xFF9C_2621;
const REP_PEACE_AVAILABLE: u32 = 0xFF00_FF00;
/// Кнопок в ряду (`AuxRPanel::NUM_SLOTS`).
const REP_SLOTS: usize = 2;

/// Кнопка группировки (`ReputationButton`): окно-строка и его дети — значок, имя, отношение.
struct RepButton {
    belong: i32,
    wnd: usize,
    ico: usize,
    name: usize,
    tolerance: usize,
}

/// Вкладка отношений (`ReputationWnd`): список `reputationList`, кнопки по образцу `wndReputationButton`.
struct ReputationView {
    wnd: usize,
    list: usize,
    /// Образец строки и его дети (`ReputationButton::LoadPattern`: места детей — от строки).
    pattern: Option<(Wnd, Wnd, Wnd, Wnd)>,
    buttons: Vec<RepButton>,
    seen: Vec<i32>,
}

impl ReputationView {
    fn new(game: &Game, ui: &mut Ui, journal: usize) -> Option<ReputationView> {
        let wnd = ui.load(game, &crate::ui::layout::dialog(game, "reputationwnd.xml"), journal)?;
        let pattern_list = ui.find(wnd, "reputationList")?;
        let list = ui.from_pattern(pattern_list, "ReputationList");
        ui.move_first(wnd, list);
        let take = |ui: &mut Ui, name: &str| -> Option<Wnd> {
            let id = ui.find(wnd, name)?;
            ui.detach(id);
            Some(ui.wnds[id].clone())
        };
        let pattern = (|| {
            let mut row = take(ui, "wndReputationButton")?;
            let mut ico = take(ui, "wndClanIco")?;
            let mut name = take(ui, "lblClanName")?;
            let mut tol = take(ui, "wndToleranceName")?;
            for c in [&mut ico, &mut name, &mut tol] {
                c.bounds.x -= row.bounds.x;
                c.bounds.y -= row.bounds.y;
                c.children.clear();
            }
            row.bounds.x = 0.0;
            row.bounds.y = 0.0;
            row.children.clear();
            Some((row, ico, name, tol))
        })();
        ui.detach(pattern_list);
        ui.detach(wnd);
        Some(ReputationView { wnd, list, pattern, buttons: Vec::new(), seen: Vec::new() })
    }

    /// `ReputationList::UpdateClans` (перед показом и при смене известных группировок): кнопки известных
    /// группировок по порядку, по две в ряд; у каждой — отношение к игроку и подсказка.
    fn update(&mut self, ui: &mut Ui, sh: &crate::script::Shared) {
        let Some((row, ico, name, tol)) = self.pattern.clone() else { return };
        let clans = sh.journal.clans.clone();
        if clans != self.seen {
            for b in self.buttons.drain(..) {
                ui.detach(b.wnd);
            }
            for (i, &belong) in clans.iter().enumerate() {
                let mut w = row.clone();
                w.bounds.x = (crate::ui::layout::get().reputation_list_space + w.bounds.w) * (i % REP_SLOTS) as f32;
                w.bounds.y = (crate::ui::layout::get().reputation_list_space + w.bounds.h) * (i / REP_SLOTS) as f32;
                let wnd = ui.add(w, self.list);
                let clan = format!("Belong_{belong}");
                let mut iw = ico.clone();
                iw.image = ui.icon_at(&clan, 0);
                let ico = ui.add(iw, wnd);
                let mut nw = name.clone();
                nw.caption = ui.string(&clan);
                let name = ui.add(nw, wnd);
                let tolerance = ui.add(tol.clone(), wnd);
                self.buttons.push(RepButton { belong, wnd, ico, name, tolerance });
            }
            self.seen = clans;
        }
        // `UpdateTolerance`: враг — «Война» красным, свой, союзник, нейтрал — «Мир» зелёным; подсказка — длинное
        // название отношения, у врага — пометка, если мир можно купить (`IsPeaceWithEnemyAvailable`).
        let player = sh.world.player.and_then(|p| sh.world.get(p)).map_or(-1, |e| e.belong);
        for b in &self.buttons {
            let t = sh.world.relations.borrow().tolerance(player, b.belong);
            let enemy = t == crate::game::ENEMY;
            let known = (crate::game::ENEMY..=crate::game::OWN).contains(&t);
            let color = if enemy { REP_ENEMY } else { REP_FRIEND };
            ui.wnds[b.tolerance].caption = if known { ui.string(if enemy { "War" } else { "Peace" }) } else { String::new() };
            ui.wnds[b.tolerance].text_color = color;
            ui.wnds[b.name].text_color = color;
            let mut tip = if known { ui.string(if enemy { "EnemyRelation" } else { "FriendlyRelation" }) } else { String::new() };
            let peace = enemy
                && sh.world.dynamic.quests.values().any(|q| q.kind == crate::dynquests::Type::Peace && q.status <= crate::dynquests::Status::Processing && q.target == b.belong);
            if peace {
                tip += &format!("|@{REP_PEACE_AVAILABLE:08x}{}", ui.string("PeaceAvailable"));
            }
            ui.wnds[b.wnd].tip = tip;
            let _ = b.ico;
        }
    }
}

/// Вкладка энциклопедии (`EncyclopaediaWnd`): выбор темы `comboThemes`, список `subjectList`
/// (`SubjectList` из `SubjectButton`), описание `wndDiz`, картинка или модель `wndModel` (`ContextModelWnd`).
struct EncView {
    wnd: usize,
    combo: super::combo::Combo,
    list: CheckList,
    diz: TextBox,
    model: usize,
    /// Модель выбранного (`ContextModelWnd`) и надо ли её поставить заново (`OnSubjectChanged`).
    view: super::model::ModelWnd,
    want_model: bool,
    /// Что показано: тема и счётчик журнала (`SubjectList::Update` при смене).
    shown: Option<(usize, u64)>,
    combo_pressed: bool,
}

impl EncView {
    fn new(game: &Game, ui: &mut Ui, journal: usize) -> Option<EncView> {
        let wnd = ui.load(game, &crate::ui::layout::dialog(game, "encyclopaediawnd.xml"), journal)?;
        let mut combo = super::combo::Combo::from_pattern(ui, ui.find(wnd, "comboThemes"));
        // `InitThemes`: темы по порядку, выбрана первая.
        combo.items = crate::journal::THEMES.iter().enumerate().map(|(i, t)| (i as i32, t.to_string(), ui.string(t))).collect();
        combo.sel = 0;
        let list = CheckList::new(ui, ui.find(wnd, "subjectList")?);
        let diz = TextBox::new(ui, ui.find(wnd, "wndDiz")?);
        let model = ui.from_pattern(ui.find(wnd, "wndModel")?, "ContextModelWnd");
        ui.wnds[model].caption.clear();
        // `ContextModelWnd::CreateFromPattern` ставит себя первым ребёнком (`MoveChildToFirstPosition`), потом
        // `EncyclopaediaWnd` — список, над ним выбор темы.
        ui.move_first(wnd, model);
        ui.move_first(wnd, list.wnd);
        if let Some(c) = combo.wnd {
            ui.move_first(wnd, c);
        }
        ui.detach(wnd);
        let view = super::model::ModelWnd::context(model);
        Some(EncView { wnd, combo, list, diz, model, view, want_model: false, shown: None, combo_pressed: false })
    }

    fn theme(&self) -> usize {
        self.combo.selected().map_or(0, |t| t.0 as usize)
    }

    /// `SubjectList::Update`: строки темы, выбрана первая; описание и картинка выбранного. Модель — каждый кадр
    /// (`ItemModelWnd::OnNewFrame`).
    fn update(&mut self, ui: &mut Ui, sh: &crate::script::Shared, game: &Game) {
        self.update_list(ui, sh);
        if std::mem::take(&mut self.want_model) {
            let subject = self.list.sel.and_then(|i| self.list.items.get(i)).map(|i| i.name.clone()).unwrap_or_default();
            use crate::journal::*;
            let model = !subject.is_empty() && !matches!(self.theme(), THEME_AFFIXES | THEME_CLANS);
            // `ShowImageByPrototypeId`: по классу прототипа; что не показывается — пусто.
            let ok = model && self.view.show_prototype(game, &subject);
            if !ok {
                self.view.clear(ui);
            }
        }
        self.view.tick(ui);
    }

    fn update_list(&mut self, ui: &mut Ui, sh: &crate::script::Shared) {
        let theme = self.theme();
        let key = (theme, sh.journal.version);
        if self.shown == Some(key) {
            return;
        }
        self.shown = Some(key);
        use crate::journal::*;
        self.list.clear();
        // `SubjectButton::CalcFullName`: полное имя с заглавной.
        let upper = |s: String| -> String {
            let mut c = s.chars();
            c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
        };
        match theme {
            THEME_AFFIXES => {
                let mut names: Vec<&str> = Vec::new();
                for a in &sh.world.affixes.affixes {
                    if !names.contains(&a.name.as_str()) {
                        names.push(&a.name);
                    }
                }
                for (i, n) in names.iter().enumerate() {
                    // У оригинала подпись — аффикс с номером `i` (номер в списке имён как номер аффикса).
                    let full = sh.world.affixes.affixes.get(i).map_or(String::new(), |a| ui.string(&format!("{}_localizedform_0", a.name)));
                    self.list.add(ui, n, &upper(full));
                }
            }
            THEME_CLANS => {
                for b in &sh.journal.clans {
                    let name = format!("Belong_{b}");
                    let full = ui.string(&name);
                    self.list.add(ui, &name, &upper(full));
                }
            }
            t => {
                for p in sh.journal.enc.themes.get(&t).into_iter().flatten() {
                    let full = ui.model_names.get(&p.to_ascii_lowercase()).filter(|n| !n.is_empty()).cloned().unwrap_or_default();
                    self.list.add(ui, p, &upper(full));
                }
            }
        }
        self.list.sel = (!self.list.items.is_empty()).then_some(0);
        self.subject_changed(ui);
    }

    /// `OnSubjectChanged`: картинка (`UpdateModel`) и описание `<имя>_diz` (`UpdateDiz`).
    fn subject_changed(&mut self, ui: &mut Ui) {
        let subject = self.list.sel.and_then(|i| self.list.items.get(i)).map(|i| i.name.clone()).unwrap_or_default();
        let diz = if subject.is_empty() { String::new() } else { ui.string(&format!("{subject}_diz")) };
        self.diz.set(ui, &diz, false);
        // Аффикс — его значок (`GetIcoByName(имя, 0)`), группировка — `GetIcoByName(имя, 1)`; модели прототипов —
        // `ShowImageByPrototypeId` (модели в окнах — отдельно).
        use crate::journal::*;
        ui.wnds[self.model].image = match self.theme() {
            _ if subject.is_empty() => None,
            THEME_AFFIXES => ui.icon_at(&subject, 0),
            THEME_CLANS => ui.icon_at(&subject, 1),
            _ => None,
        };
        ui.wnds[self.model].class = if ui.wnds[self.model].image.is_some() { "ImageWnd".into() } else { "ContextModelWnd".into() };
        self.want_model = true;
    }

    fn press(&mut self, ui: &mut Ui, x: f32, y: f32) -> bool {
        let hit = self.combo.hit(ui, x, y);
        if let Some(h) = hit {
            self.combo_pressed = h == super::combo::ComboHit::Text;
            if self.combo.press(ui, Some(h)).is_some() {
                // `OnThemeChanged` → `SubjectList::SetUpForTheme`.
                self.shown = None;
            }
            return true;
        }
        self.combo_pressed = false;
        self.combo.set_open(ui, false);
        if let Some(i) = self.list.item_at(ui, x, y) {
            self.list.sel = Some(i);
            self.subject_changed(ui);
            return true;
        }
        self.view.press(ui, x, y)
    }
}

/// `StatsButton::GetHackedDefaultValueForStats`: что показать, пока статистики нет.
fn default_value(stat: &str) -> String {
    use crate::stats::*;
    match stat {
        REAL_TIME => "00 : 00".into(),
        PATH_ELAPSED => "0.00".into(),
        FAVORITE_GUN => "-".into(),
        WARES | GAME_TIME | PEOPLES_KILLED | GDP | DEATH_COUNTER | VEHICLE_KILLED | SHELLS_EMITTED | HIT_RATIO => "0".into(),
        _ => String::new(),
    }
}

/// Вкладки журнала (`JournalWnd::Tab`): кнопки `btn<имя>`.
const JOURNAL_TABS: [&str; 5] = ["History", "Books", "Relations", "Stats", "Encyclopaedia"];

/// Журнал игрока (`JournalWnd`): вкладки истории, книг, отношений, статистики и энциклопедии.
pub struct JournalView {
    pub wnd: usize,
    buttons: Vec<Option<usize>>,
    /// История (`HistoryWnd`: окно и текст `txt`).
    history: Option<(usize, TextBox)>,
    /// Книги (`BooksWnd`: окно, список `bookList`, текст `wndBookText`).
    books: Option<(usize, CheckList, TextBox)>,
    /// Отношения (`ReputationWnd`) и статистика (`StatsWnd`).
    reputation: Option<ReputationView>,
    stats: Option<StatsView>,
    enc: Option<EncView>,
    cur: usize,
    seen: Option<u64>,
    books_seen: usize,
    pressed: Option<usize>,
}

impl JournalView {
    /// `JournalWnd::GameDataSetup`: кнопки вкладок, окна вкладок (`IW_WND_HISTORY`, `IW_WND_BOOKS`).
    pub fn new(game: &Game, ui: &mut Ui, panel: usize) -> Option<JournalView> {
        let wnd = ui.load(game, &crate::ui::layout::dialog(game, "journalwnd.xml"), panel)?;
        let buttons = JOURNAL_TABS.iter().map(|t| ui.find(wnd, &format!("btn{t}"))).collect();
        let history = ui.load(game, &crate::ui::layout::dialog(game, "historywnd.xml"), wnd).and_then(|h| {
            let txt = ui.find(h, "txt")?;
            ui.detach(h);
            Some((h, TextBox::new(ui, txt)))
        });
        let books = ui.load(game, &crate::ui::layout::dialog(game, "bookswnd.xml"), wnd).and_then(|b| {
            let text = ui.find(b, "wndBookText")?;
            let list = CheckList::new(ui, ui.find(b, "bookList")?);
            ui.move_first(b, list.wnd);
            ui.detach(b);
            Some((b, list, TextBox::new(ui, text)))
        });
        let reputation = ReputationView::new(game, ui, wnd);
        let stats = StatsView::new(game, ui, wnd);
        let enc = EncView::new(game, ui, wnd);
        ui.detach(wnd);
        Some(JournalView { wnd, buttons, history, books, reputation, stats, enc, cur: 0, seen: None, books_seen: 0, pressed: None })
    }

    /// `SetCurTab`: окно вкладки — первым ребёнком журнала, кнопка — выбранной панелью.
    fn set_tab(&mut self, ui: &mut Ui, tab: usize) {
        self.cur = tab;
        let tabs = [self.history.as_ref().map(|h| h.0), self.books.as_ref().map(|b| b.0), self.reputation.as_ref().map(|r| r.wnd), self.stats.as_ref().map(|s| s.wnd), self.enc.as_ref().map(|e| e.wnd)];
        for (i, w) in tabs.into_iter().enumerate() {
            let Some(w) = w else { continue };
            let here = ui.wnds[w].parent == Some(self.wnd);
            if i == tab && !here {
                ui.wnds[w].parent = Some(self.wnd);
                ui.wnds[self.wnd].children.insert(0, w);
            } else if i != tab && here {
                ui.detach(w);
            }
        }
        for (i, b) in self.buttons.iter().enumerate() {
            if let Some(b) = *b {
                ui.wnds[b].pane = if i == tab { "PaneBtnGray1Selected" } else { "PaneBtnGray1" }.into();
            }
        }
    }

    /// Окна вкладок по порядку (история, книги, отношения, статистика, энциклопедия) — для справки экрана.
    pub fn tab_windows(&self) -> [Option<usize>; 5] {
        [self.history.as_ref().map(|h| h.0), self.books.as_ref().map(|b| b.0), self.reputation.as_ref().map(|r| r.wnd), self.stats.as_ref().map(|s| s.wnd), self.enc.as_ref().map(|e| e.wnd)]
    }

    /// Перед показом (`OnBeforeAddToWndStation` → `SetCurTab`).
    pub fn shown(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        let tab = self.cur;
        self.set_tab(ui, tab);
        self.seen = None;
        self.refresh(ui, drive, game);
    }

    /// История и книги по журналу скриптов.
    pub fn refresh(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        let Some(script) = drive.script.as_ref() else { return };
        let sh = script.shared.borrow();
        if let (Some(rep), 2) = (self.reputation.as_mut(), self.cur) {
            rep.update(ui, &sh);
        }
        if let (Some(e), 4) = (self.enc.as_mut(), self.cur) {
            e.update(ui, &sh, game);
        }
        // Статистика — каждый кадр (`StatsWnd::OnNewFrame`); описание игрока — `<прототип>_diz`.
        if let (Some(st), 3) = (self.stats.as_mut(), self.cur) {
            let model_names = ui.model_names.clone();
            st.update(ui, &sh.world.stats, &model_names);
            let proto = sh.world.player.and_then(|p| sh.world.get(p)).map(|e| e.prototype.clone()).unwrap_or_default();
            st.update_portrait(ui, game, &proto);
            let diz = if proto.is_empty() { String::new() } else { ui.string(&format!("{proto}_diz")) };
            if diz != st.diz.text {
                st.diz.set(ui, &diz, false);
            }
        }
        let j = &sh.journal;
        if self.seen == Some(j.version) {
            return;
        }
        self.seen = Some(j.version);
        // `HistoryWnd::AddRecord`: записи через пустую строку, у каждой — дата «день.месяц.год».
        if let Some((_, txt)) = self.history.as_mut() {
            let color = ui.resolve(ui.wnds[txt.wnd].text_color);
            let mut all = String::new();
            for (id, time) in &j.history {
                if !all.is_empty() {
                    all += "|@ffffffff|@ffffffff";
                }
                if time.len() == 5 {
                    all += &format!("@{HISTORY_TIME_COLOR:08x}{}.{}.{}|", time[2], time[3], time[4]);
                }
                all += &format!("@{color:08x}{}", ui.string(id));
            }
            if all != txt.text {
                txt.set(ui, &all, true);
            }
        }
        // `BooksWnd::AddBook`: новая книга выделяется и открывается.
        if let Some((_, list, text)) = self.books.as_mut() {
            let prev = list.sel.and_then(|i| list.items.get(i)).map(|i| i.name.clone());
            list.clear();
            for (name, _) in &j.books {
                let full = ui.string(name);
                list.add(ui, name, &full);
            }
            list.sel = if j.books.len() > self.books_seen && !j.books.is_empty() {
                Some(j.books.len() - 1)
            } else {
                prev.and_then(|p| list.items.iter().position(|i| i.name == p))
            };
            self.books_seen = j.books.len();
            let book = list.sel.and_then(|i| j.books.get(i));
            text.set(ui, &book.map(|(_, t)| ui.string(t)).unwrap_or_default(), false);
        }
    }

    fn button_at(&self, ui: &Ui, x: f32, y: f32) -> Option<usize> {
        self.buttons.iter().position(|b| b.is_some_and(|b| ui.wnds[b].style & WS_DISABLE == 0 && inside(&ui.screen_rect(b), x, y)))
    }

    pub fn press(&mut self, ui: &mut Ui, drive: &Drive, x: f32, y: f32) -> bool {
        self.pressed = self.button_at(ui, x, y);
        if self.pressed.is_some() {
            return true;
        }
        if let Some(e) = self.enc.as_mut().filter(|_| self.cur == 4) {
            if e.press(ui, x, y) {
                return true;
            }
        }
        // Щелчок по книге (`OnWndNotify` 300000/5 → `ShowBook`).
        let Some((bw, list, text)) = self.books.as_mut() else { return false };
        if ui.wnds[*bw].parent.is_none() {
            return false;
        }
        let Some(i) = list.item_at(ui, x, y) else { return false };
        list.sel = Some(i);
        let t = drive.script.as_ref().and_then(|s| s.shared.borrow().journal.books.get(i).map(|b| b.1.clone()));
        text.set(ui, &t.map(|t| ui.string(&t)).unwrap_or_default(), false);
        true
    }

    /// Кнопка вкладки (`OnWndNotify`): отношения, статистика и энциклопедия пока не сделаны.
    /// Мышь двигается (`ItemModelWnd::OnMouseMove`: вращение модели мышью).
    pub fn motion(&mut self, x: f32, y: f32) {
        if let Some(e) = self.enc.as_mut() {
            e.view.motion(x, y);
        }
    }

    pub fn release(&mut self, ui: &mut Ui, x: f32, y: f32) {
        if let Some(e) = self.enc.as_mut() {
            e.view.release();
        }
        let hit = self.button_at(ui, x, y);
        if let (Some(i), true) = (hit, hit == self.pressed.take()) {
            if i < 5 {
                self.set_tab(ui, i);
            }
        }
    }

    pub fn wheel(&mut self, ui: &Ui, x: f32, y: f32, steps: f32) {
        if let Some((_, t)) = self.history.as_mut().filter(|h| self.cur == 0 && inside(&ui.screen_rect(h.1.wnd), x, y)) {
            t.wheel(ui, steps);
        }
        if let Some(e) = self.enc.as_mut().filter(|_| self.cur == 4) {
            if inside(&ui.screen_rect(e.list.wnd), x, y) {
                e.list.wheel(ui, steps);
            }
            if inside(&ui.screen_rect(e.diz.wnd), x, y) {
                e.diz.wheel(ui, steps);
            }
        }
        if let Some(st) = self.stats.as_mut().filter(|_| self.cur == 3) {
            if inside(&ui.screen_rect(st.list), x, y) {
                st.wheel(ui, steps);
            }
            if inside(&ui.screen_rect(st.diz.wnd), x, y) {
                st.diz.wheel(ui, steps);
            }
        }
        if let Some((_, l, t)) = self.books.as_mut().filter(|_| self.cur == 1) {
            if inside(&ui.screen_rect(l.wnd), x, y) {
                l.wheel(ui, steps);
            }
            if inside(&ui.screen_rect(t.wnd), x, y) {
                t.wheel(ui, steps);
            }
        }
    }

    pub fn paint(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, mouse: (f32, f32), out: &mut Vec<Sprite>) {
        if let Some(e) = self.enc.as_ref() {
            if e.list.wnd == id {
                e.list.paint(ui, original, clipped, out);
            } else if e.diz.wnd == id {
                e.diz.paint(ui, original, clipped, out);
            } else if e.combo.wnd == Some(id) {
                e.combo.paint(ui, original, clipped, mouse, e.combo_pressed, out);
            }
        }
        if let Some(st) = self.stats.as_ref() {
            if st.list == id {
                st.paint(ui, original, clipped, out);
            } else if st.diz.wnd == id {
                st.diz.paint(ui, original, clipped, out);
            }
        }
        if let Some((_, t)) = self.history.as_ref().filter(|h| h.1.wnd == id) {
            t.paint(ui, original, clipped, out);
        }
        if let Some((_, l, t)) = self.books.as_ref() {
            if l.wnd == id {
                l.paint(ui, original, clipped, out);
            } else if t.wnd == id {
                t.paint(ui, original, clipped, out);
            }
        }
    }

    /// Записи для проверки без окна.
    pub fn dump(&self) -> String {
        let mut s = String::new();
        if let Some((_, t)) = self.history.as_ref() {
            s += &format!("история: {} строк\n", t.lines.len());
        }
        if let Some((_, l, _)) = self.books.as_ref() {
            let names: Vec<&str> = l.items.iter().map(|i| i.full.as_str()).collect();
            s += &format!("книги: {names:?}\n");
        }
        s
    }
}
