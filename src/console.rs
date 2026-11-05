//! Консоль оригинала (`ConsoleImp`, `lib/engine/console/console.cpp`): открывается клавишей `~`, если игра запущена с
//! `-console` (`m_isConsoleAllowed`), и забирает клавиатуру. Строка с `/` или `\` в начале — команда или переменная
//! (`executeCommand`), иначе — строка Lua (`executeScriptCommand`). Вывод — кольцо строк с переносом по словам
//! (`Print`), прокрутка `PgUp`/`PgDn` и колесом, история из 32 строк (стрелки), дополнение имени команды (`Tab`) и имени
//! Lua (`Ctrl+Tab`, `_GET_MOST_APPROPRIATE_GLOBAL_NAME`). Закрытая консоль с `/conDebug on` показывает последние строки
//! поверх игры (`RenderNotify`).
//!
//! Здесь — сама консоль: текст, строка ввода, рисование. Что делать с введённой строкой, решает игра
//! (`Console::take_lines`): у неё карта, сейвы, скрипты и `config.cfg`.

use crate::ui::text::{self, Font};
use crate::ui::{Rect, Sprite};

/// Ячеек в кольце текста (`auxConsole::text`).
const TEXT_CELLS: usize = 65536;
/// Строк истории ввода (`m_key_lines`) и длина строки ввода в байтах с завершающим нулём.
const HISTORY: usize = 32;
const LINE_BYTES: usize = 256;
/// Разделители слов для `Ctrl+стрелок` и дополнения имени Lua.
const DELIMITERS: &[char] = &[' ', ',', '.', '(', ')', '\t', '|', '+', '-', '=', '/', '*'];
/// Цвета: подложка, черта под ней, строка сборки, текст, строка ввода.
const PANEL: u32 = 0xA000_0000;
const EDGE: u32 = 0x70FF_FFFF;
const VERSION: u32 = 0xFFA8_D6FD;
const TEXT: u32 = 0xFFA0_A0A0;
const INPUT: u32 = 0xFFE0_E0E0;

/// Клавиша строки ввода (`ProcessInputChar`: коды клавиш движка).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    /// Знак, который набрала клавиша.
    Char(char),
    Enter,
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    /// `Ctrl+стрелка`: на слово.
    WordLeft,
    WordRight,
    /// История: прежняя и следующая строки.
    Up,
    Down,
    /// `Esc`: строка ввода пуста.
    Clear,
    Tab,
    /// `Ctrl+Tab`: имя Lua (или команды, если строка начата с `/`).
    CtrlTab,
    PageUp,
    PageDown,
    Copy,
    Paste,
}

pub struct Console {
    /// Открывать ли консоль клавишей (`-console`).
    pub allowed: bool,
    open: bool,
    /// Строки поверх игры при закрытой консоли (`/conDebug on`) и сколько их.
    pub notify: bool,
    notify_lines: usize,
    /// Доля экрана под консолью (`consoleScreenSize`, 0,2…1).
    screen: f32,
    /// Кольцо строк вывода: ширина строки в ячейках, всего строк, номер текущей и показанной снизу, столбец, возврат
    /// каретки на прошлом знаке (`m_con`, `cr`).
    linewidth: usize,
    totallines: usize,
    text: Vec<char>,
    current: i64,
    display: i64,
    x: usize,
    cr: bool,
    /// Строки ввода (кольцо истории), правимая, листаемая, курсор в байтах.
    lines: Vec<String>,
    edit: usize,
    history: usize,
    cursor: usize,
    /// Имена команд и переменных для дополнения (`m_lCmds`, `m_lCVars`).
    pub commands: Vec<String>,
    pub cvars: Vec<String>,
    /// Значения переменных при запуске — `default:` в ответе на `/имя`.
    pub defaults: std::collections::HashMap<String, String>,
    /// Введённые строки, ждущие игры.
    entered: Vec<String>,
    font: Option<Font>,
    notify_font: Option<Font>,
    /// Ширина и высота пространства интерфейса.
    width: f32,
    height: f32,
}

impl Console {
    /// `ConsoleImp::Init`: закрыта, пустая, половина экрана.
    pub fn new(allowed: bool, screen: f32) -> Console {
        let mut c = Console {
            allowed,
            open: false,
            notify: false,
            notify_lines: 5,
            screen: screen.clamp(0.2, 1.0),
            linewidth: 0,
            totallines: 0,
            text: vec![' '; TEXT_CELLS],
            current: 0,
            display: 0,
            x: 0,
            cr: false,
            lines: vec![String::new(); HISTORY],
            edit: 0,
            history: 0,
            cursor: 0,
            commands: Vec::new(),
            cvars: Vec::new(),
            defaults: std::collections::HashMap::new(),
            entered: Vec::new(),
            font: text::system_font("Lucida Console", crate::ui::layout::get().console_font_size, 1),
            notify_font: text::system_font("Impact", 9.0, 0),
            width: crate::ui::layout::space().0,
            height: crate::ui::layout::space().1,
        };
        c.resize(c.width, c.height);
        c
    }

    /// `CheckResize`: ширина строки — по ячейкам; новая ширина переливает последние строки кольца.
    fn resize(&mut self, width: f32, height: f32) {
        self.width = width;
        self.height = height;
        let linewidth = ((width / crate::ui::layout::get().console_char.0) as usize).saturating_sub(2).max(1);
        if linewidth == self.linewidth {
            return;
        }
        let (old_w, old_total) = (self.linewidth, self.totallines);
        let old = std::mem::replace(&mut self.text, vec![' '; TEXT_CELLS]);
        self.linewidth = linewidth;
        self.totallines = TEXT_CELLS / linewidth;
        if old_w > 0 {
            let lines = self.totallines.min(old_total);
            let chars = linewidth.min(old_w);
            for i in 0..lines {
                let from = ((self.current + old_total as i64 - i as i64).rem_euclid(old_total as i64)) as usize;
                for j in 0..chars {
                    self.text[j + linewidth * (self.totallines - i - 1)] = old[j + old_w * from];
                }
            }
        }
        self.current = self.totallines as i64 - 1;
        self.display = self.current;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// `Toggle(bool)`.
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    /// `SetScreenSize`: от пятой части экрана до всего.
    pub fn set_screen(&mut self, size: f32) {
        self.screen = size.clamp(0.2, 1.0);
    }

    /// `Clear`: текст пуст, места строк те же.
    pub fn clear(&mut self) {
        self.text.fill(' ');
    }

    fn row(&self, line: i64) -> usize {
        self.linewidth * (line.rem_euclid(self.totallines as i64) as usize)
    }

    /// `Print`: текст в кольцо строк, табуляция — четыре пробела; слово, не влезающее в остаток строки, начинает
    /// новую; `\r` — следующая строка пишется поверх этой.
    pub fn print(&mut self, s: &str) {
        let s = s.replace('\t', "    ");
        let chars: Vec<char> = s.chars().collect();
        let width = self.linewidth;
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            let word = chars[i..].iter().take(width).take_while(|&&c| c > ' ').count();
            if word != width && word + self.x > width {
                self.x = 0;
            }
            if self.cr {
                self.current -= 1;
                self.cr = false;
            }
            if self.x == 0 {
                if self.display == self.current {
                    self.display += 1;
                }
                self.current += 1;
                let r = self.row(self.current);
                self.text[r..r + width].fill(' ');
            }
            i += 1;
            if c == '\n' || c == '\r' {
                self.cr |= c == '\r';
                self.x = 0;
                continue;
            }
            let r = self.row(self.current);
            self.text[r + self.x] = c;
            self.x += 1;
            if self.x >= width {
                self.x = 0;
            }
        }
    }

    /// `ScrollUp`/`ScrollDown`: показанная снизу строка.
    pub fn scroll(&mut self, lines: i64) {
        self.display = (self.display + lines).min(self.current);
    }

    /// Введённые строки (как набраны: с `/` у команд) — игре.
    pub fn take_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.entered)
    }

    /// `InputLine`: строка, как набранная с клавиатуры: ввод, знаки, ввод.
    pub fn input_line(&mut self, line: &str) {
        self.key(Key::Enter, &mut |_| None);
        for c in line.chars() {
            self.key(Key::Char(c), &mut |_| None);
        }
        self.key(Key::Enter, &mut |_| None);
    }

    /// Текст консоли целиком, строка за строкой (`DumpToFile`: от самой давней непустой).
    pub fn dump(&self) -> String {
        let mut out = String::new();
        let first = (self.current - self.totallines as i64 + 1).max(0);
        let mut started = false;
        for l in first..=self.current {
            let r = self.row(l);
            let line: String = self.text[r..r + self.linewidth].iter().collect::<String>().trim_end().to_string();
            started |= !line.is_empty();
            if started {
                out.push_str(&line);
                out.push_str("\r\n");
            }
        }
        out
    }

    fn line(&self) -> &str {
        &self.lines[self.edit]
    }

    fn set_line(&mut self, s: String, cursor: usize) {
        self.lines[self.edit] = s;
        self.cursor = cursor;
    }

    /// `ProcessInputChar`. `complete_global` — дополнение имени Lua (`_GET_MOST_APPROPRIATE_GLOBAL_NAME`).
    pub fn key(&mut self, key: Key, complete_global: &mut dyn FnMut(&str) -> Option<String>) {
        match key {
            Key::Up => {
                // Прежняя непустая строка истории.
                loop {
                    self.history = (self.history + HISTORY - 1) % HISTORY;
                    if self.history == self.edit {
                        self.history = (self.edit + 1) % HISTORY;
                        break;
                    }
                    if !self.lines[self.history].is_empty() {
                        break;
                    }
                }
                let s = self.lines[self.history].clone();
                let n = s.len();
                self.set_line(s, n);
            }
            Key::Down => {
                if self.history == self.edit {
                    return;
                }
                loop {
                    self.history = (self.history + 1) % HISTORY;
                    if self.history == self.edit {
                        // Строка остаётся, как была.
                        self.cursor = 0;
                        return;
                    }
                    if !self.lines[self.history].is_empty() {
                        break;
                    }
                }
                let s = self.lines[self.history].clone();
                let n = s.len();
                self.set_line(s, n);
            }
            Key::Copy => set_clipboard(self.line()),
            Key::Paste => {
                // Буфер обмена до первого перевода строки (с ним), сколько влезет целыми знаками.
                let Some(mut cbd) = get_clipboard().filter(|c| !c.is_empty()) else { return };
                if let Some(end) = cbd.find(['\n', '\r', '\u{8}']) {
                    cbd.truncate(end + 1);
                }
                let room = (LINE_BYTES - 1).saturating_sub(self.line().len());
                while cbd.len() > room {
                    cbd.pop();
                }
                let mut s = self.line().to_string();
                s.insert_str(self.cursor, &cbd);
                let at = self.cursor + cbd.len();
                self.set_line(s, at);
            }
            Key::Tab => self.complete_input(),
            Key::CtrlTab => {
                if self.line().is_empty() {
                    return;
                }
                if self.line().starts_with(['\\', '/']) {
                    self.complete_input();
                } else {
                    self.complete_script(complete_global);
                }
            }
            Key::Clear => self.set_line(String::new(), 0),
            Key::Enter => {
                // Строка — в вывод, ввод — с новой строки истории, строка — игре.
                let cmd = self.line().to_string();
                self.print(&format!("{cmd}\n"));
                self.edit = (self.edit + 1) % HISTORY;
                self.lines[self.edit].clear();
                self.history = self.edit;
                self.cursor = 0;
                if !cmd.is_empty() {
                    self.entered.push(cmd);
                }
            }
            Key::Backspace => {
                if self.cursor > 0 {
                    let mut s = self.line().to_string();
                    let prev = s[..self.cursor].char_indices().last().map_or(0, |(i, _)| i);
                    s.replace_range(prev..self.cursor, "");
                    self.set_line(s, prev);
                }
            }
            Key::Delete => {
                if self.cursor < self.line().len() {
                    let mut s = self.line().to_string();
                    let len = s[self.cursor..].chars().next().map_or(0, char::len_utf8);
                    s.replace_range(self.cursor..self.cursor + len, "");
                    let at = self.cursor;
                    self.set_line(s, at);
                }
            }
            Key::Left => {
                self.cursor = self.line()[..self.cursor].char_indices().last().map_or(0, |(i, _)| i);
            }
            Key::Right => {
                if let Some(c) = self.line()[self.cursor..].chars().next() {
                    self.cursor += c.len_utf8();
                }
            }
            Key::Home => self.cursor = 0,
            Key::End => self.cursor = self.line().len(),
            Key::WordLeft => {
                // К началу слова: после последнего разделителя до знака перед курсором.
                if self.cursor == 0 {
                    return;
                }
                let before = &self.line()[..self.cursor - 1];
                self.cursor = before.rfind(DELIMITERS).map_or(0, |p| p + 1);
            }
            Key::WordRight => {
                if self.cursor == self.line().len() {
                    return;
                }
                let after = &self.line()[self.cursor..];
                self.cursor = after.find(DELIMITERS).map_or(self.line().len(), |p| self.cursor + p + 1);
            }
            Key::PageUp => self.scroll(-2),
            Key::PageDown => self.scroll(2),
            Key::Char(c) => {
                if (c as u32) < 0x20 || self.line().len() + c.len_utf8() > LINE_BYTES - 1 {
                    return;
                }
                let mut s = self.line().to_string();
                s.insert(self.cursor, c);
                let at = self.cursor + c.len_utf8();
                self.set_line(s, at);
            }
        }
    }

    /// `CompleteInput`: имя команды или переменной в начале строки — насколько сходятся все подходящие; их несколько —
    /// список в вывод. Строка становится `/имя` и остатком набранного.
    fn complete_input(&mut self) {
        let typed = self.line().trim_start_matches(['\\', '/']).to_string();
        let tokens: Vec<&str> = typed.split(' ').filter(|t| !t.is_empty()).collect();
        let partial = tokens.first().copied().unwrap_or("").to_string();
        let mut matches: Vec<String> = self.commands.iter().chain(self.cvars.iter()).filter(|n| n.starts_with(&partial)).cloned().collect();
        matches.sort();
        let mut best = partial.clone();
        if let Some(first) = matches.first() {
            let first: Vec<char> = first.chars().collect();
            for len in partial.chars().count() + 1..=first.len() {
                let prefix: String = first[..len].iter().collect();
                if matches.iter().all(|m| m.starts_with(&prefix)) {
                    best = prefix;
                } else {
                    break;
                }
            }
            if matches.len() > 1 {
                self.print(&format!("{best}\n"));
                for m in &matches {
                    self.print(&format!("    {m}\n"));
                }
            }
        }
        let mut line = format!("/{best}");
        if !best.is_empty() {
            for t in tokens.iter().skip(1) {
                line.push(' ');
                line.push_str(t);
            }
            if matches.len() == 1 {
                line.push(' ');
            }
        }
        // Курсор — к концу имени, даже после пробела единственного совпадения (как у оригинала).
        let at = best.len() + 1;
        self.set_line(line, at);
    }

    /// `CompleteScriptCommand`: имя Lua вокруг курсора — какое подскажут скрипты.
    fn complete_script(&mut self, complete_global: &mut dyn FnMut(&str) -> Option<String>) {
        let text = self.line().to_string();
        let len = text.len();
        let mut pos = self.cursor;
        if pos == len {
            pos = pos.saturating_sub(1);
        } else if pos == 0 {
            pos = 1;
        }
        let split = (pos + 1).min(len);
        let split = (0..=split).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0);
        let (part1, part2) = text.split_at(split);
        let (mut token, begin) = match part1.rfind(DELIMITERS) {
            // Разделитель в самом начале остаётся в имени.
            Some(0) => (part1.to_string(), String::new()),
            Some(p) => (part1[p + 1..].to_string(), part1[..p + 1].to_string()),
            None => (part1.to_string(), String::new()),
        };
        let end = match part2.find(DELIMITERS) {
            Some(p) => {
                token.push_str(&part2[..p]);
                part2[p..].to_string()
            }
            None => {
                token.push_str(part2);
                String::new()
            }
        };
        let Some(name) = complete_global(&token) else { return };
        if name != token {
            let full = format!("{begin}{name}{end}");
            let at = begin.len() + name.len();
            self.set_line(full, at);
        }
    }

    /// Спрайты консоли поверх интерфейса (`Render`; закрытая с `/conDebug on` — `RenderNotify`). `ms` — часы для
    /// мигания курсора.
    pub fn sprites(&mut self, width: f32, height: f32, ms: u64, out: &mut Vec<Sprite>) {
        self.resize(width, height);
        if !self.open {
            if self.notify {
                self.render_notify(out);
            }
            return;
        }
        let lines = (self.height * self.screen).min(self.height);
        if lines <= 0.0 {
            return;
        }
        out.push(Sprite { texture: None, rect: Rect::new(0.0, 0.0, self.width, lines), uv: [0.0, 0.0, 1.0, 1.0], color: PANEL, quad: None });
        out.push(Sprite { texture: None, rect: Rect::new(0.0, lines - 2.0, self.width, 2.0), uv: [0.0, 0.0, 1.0, 1.0], color: EDGE, quad: None });
        let Some(font) = self.font.as_ref() else { return };
        let version = crate::RELEASE;
        let vh = text::line_height(font);
        print_fixed(font, self.width - version.chars().count() as f32 * crate::ui::layout::get().console_char.0, lines - vh - 3.0, version.chars(), VERSION, out);
        let mut y = lines - 3.0 * crate::ui::layout::get().console_char.1;
        let mut rows = (lines / crate::ui::layout::get().console_char.1) as i64 - 2;
        if self.display != self.current {
            // Прокручено назад: ряд `^` под текстом.
            for i in (0..self.linewidth).step_by(4) {
                print_cell(font, (i + 1) as f32 * crate::ui::layout::get().console_char.0, y + 4.0, '^', 0xFFFF_FFFF, out);
            }
            y -= crate::ui::layout::get().console_char.1;
            rows -= 1;
        }
        let mut row = self.display;
        for _ in 0..rows.max(0) {
            if row < 0 || self.current - row >= self.totallines as i64 {
                break;
            }
            let r = self.row(row);
            print_fixed(font, crate::ui::layout::get().console_char.0, y, self.text[r..r + self.linewidth].iter().copied(), TEXT, out);
            y -= crate::ui::layout::get().console_char.1;
            row -= 1;
        }
        // Строка ввода: прокручена так, чтобы курсор был виден; курсор `_` мигает.
        let line = self.line();
        let mut cell = line[..self.cursor].chars().count();
        let mut chars: Vec<char> = line.chars().collect();
        if cell >= self.linewidth {
            let skip = cell - self.linewidth + 1;
            chars.drain(..skip.min(chars.len()));
            cell = self.linewidth - 1;
        }
        chars.truncate(self.linewidth);
        let y = lines - 2.0 * crate::ui::layout::get().console_char.1;
        print_fixed(font, crate::ui::layout::get().console_char.0, y, chars.into_iter(), INPUT, out);
        if ms & 0x100 != 0 {
            print_cell(font, (cell + 1) as f32 * crate::ui::layout::get().console_char.0, y, '_', INPUT, out);
        }
    }

    /// `RenderNotify`: последние строки поверх игры шрифтом Impact.
    fn render_notify(&self, out: &mut Vec<Sprite>) {
        let Some(font) = self.notify_font.as_ref() else { return };
        let mut lines = (self.height * self.screen).min(crate::ui::layout::get().console_char.1 * self.notify_lines as f32).min(self.height);
        let rows = (lines / crate::ui::layout::get().console_char.1) as usize;
        let mut display = self.display;
        for _ in 0..rows {
            if display < 0 || self.current - display >= self.totallines as i64 {
                break;
            }
            let r = self.row(display);
            print_fixed(font, 3.0, lines, self.text[r..r + self.linewidth].iter().copied(), TEXT, out);
            lines -= crate::ui::layout::get().console_char.1;
            display -= 1;
        }
    }
}

/// `Gfx_PrintCharFixed`: знак посередине ячейки.
fn print_cell(font: &Font, x: f32, y: f32, c: char, color: u32, out: &mut Vec<Sprite>) {
    let w = text::char_width(font, c);
    text::draw_char(font, c, x + crate::ui::layout::get().console_char.0 * 0.5 - w * 0.5, y, color, out);
}

/// `Gfx_PrintFixed`: знаки по ячейкам; пробелы и управляющие только сдвигают.
fn print_fixed(font: &Font, x: f32, y: f32, chars: impl Iterator<Item = char>, color: u32, out: &mut Vec<Sprite>) {
    for (i, c) in chars.enumerate() {
        if c > ' ' {
            print_cell(font, x + crate::ui::layout::get().console_char.0 * i as f32, y, c, color, out);
        }
    }
}

#[cfg(windows)]
fn set_clipboard(s: &str) {
    use windows_sys::Win32::System::DataExchange::*;
    use windows_sys::Win32::System::Memory::*;
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return;
        }
        EmptyClipboard();
        let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
        if !mem.is_null() {
            let p = GlobalLock(mem) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                GlobalUnlock(mem);
                SetClipboardData(CF_UNICODETEXT, mem);
            }
        }
        CloseClipboard();
    }
}

#[cfg(windows)]
pub(crate) fn get_clipboard() -> Option<String> {
    use windows_sys::Win32::System::DataExchange::*;
    use windows_sys::Win32::System::Memory::*;
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let h = GetClipboardData(CF_UNICODETEXT);
        let mut out = None;
        if !h.is_null() {
            let p = GlobalLock(h) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 {
                    n += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        out
    }
}

#[cfg(not(windows))]
fn set_clipboard(_s: &str) {}

#[cfg(not(windows))]
pub(crate) fn get_clipboard() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn console() -> Console {
        let mut c = Console { font: None, notify_font: None, ..Console::new(true, 0.5) };
        c.resize(1920.0, 1080.0);
        c
    }

    fn last_line(c: &Console) -> String {
        let r = c.row(c.current);
        c.text[r..r + c.linewidth].iter().collect::<String>().trim_end().to_string()
    }

    #[test]
    fn typing_history_and_completion() {
        let mut c = console();
        for ch in "println(1)".chars() {
            c.key(Key::Char(ch), &mut |_| None);
        }
        c.key(Key::Enter, &mut |_| None);
        assert_eq!(c.take_lines(), ["println(1)"]);
        c.key(Key::Up, &mut |_| None);
        assert_eq!(c.line(), "println(1)");
        c.key(Key::Clear, &mut |_| None);
        c.commands = vec!["conClear".into(), "conDump".into(), "map".into()];
        for ch in "/conC".chars() {
            c.key(Key::Char(ch), &mut |_| None);
        }
        c.key(Key::Tab, &mut |_| None);
        assert_eq!(c.line(), "/conClear ");
        c.key(Key::Clear, &mut |_| None);
        for ch in "con".chars() {
            c.key(Key::Char(ch), &mut |_| None);
        }
        c.key(Key::Tab, &mut |_| None);
        assert_eq!(c.line(), "/con");
        assert_eq!(last_line(&c), "    conDump");
    }

    #[test]
    fn wrap_by_words() {
        let mut c = console();
        let word = "x".repeat(c.linewidth - 3);
        c.print(&format!("{word} abcdef\n"));
        assert_eq!(last_line(&c), "abcdef");
    }
}
