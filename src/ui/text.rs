//! Текст интерфейса: растровые шрифты `fonts.xml` и разметка строк оригинала
//! (`Application::GetTextExtent`, `FormatText`, `DrawStringRelClip`). В строке `@aarrggbb` задаёт
//! цвет, `#` экранирует следующий знак, `$` и `&` не рисуются, `|` вне пары `&…|` — разрыв строки.
//! Ширина знака — A+B+C из `fonts.xml`, рисуется он с отступом A своим прямоугольником текстуры.
//!
//! Шрифт окна — номер в `fonts.xml`. Оригинал подбирает растр под масштаб экрана; здесь знаки
//! рисуются растром для масштаба 1 (пространство 1920×1080) и растягиваются вместе с интерфейсом.

use super::{Rect, Sprite};
use crate::formats::xml;
use crate::game::Game;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Copy, Default)]
struct Glyph {
    a: f32,
    b: f32,
    c: f32,
    page: usize,
    uv: [f32; 4],
}

pub struct Font {
    /// Страницы текстуры (`_00.dds`, `_01.dds`…) и их размер.
    pages: Vec<PathBuf>,
    size: (f32, f32),
    glyphs: HashMap<char, Glyph>,
}

impl Font {
    fn glyph(&self, c: char) -> Option<&Glyph> {
        self.glyphs.get(&c)
    }

    /// Размер знака на экране (`CalcGlyphSz`): его прямоугольник в текстуре.
    fn glyph_size(&self, g: &Glyph) -> (f32, f32) {
        ((g.uv[2] - g.uv[0]) * self.size.0, (g.uv[3] - g.uv[1]) * self.size.1)
    }

    fn advance(&self, c: char) -> f32 {
        self.glyph(c).map_or(0.0, |g| g.b + g.c + g.a)
    }
}

/// Шрифты по номерам `fonts.xml`.
pub fn load_fonts(game: &Game) -> Vec<Font> {
    let path = game.config_str("ui_pathToFonts").map(str::to_string).unwrap_or_else(|| "data\\if\\fonts\\fonts.xml".into());
    let Some(doc) = super::game_path(game, &path).and_then(|p| xml::load(&p).ok()) else {
        println!("интерфейс: не прочитан {path}");
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in doc.children_named("Item") {
        let Some(file) = item.attr("file").and_then(|f| super::game_path(game, f)) else { continue };
        let size = crate::formats::dds::load(&file).map(|t| (t.width as f32, t.height as f32)).unwrap_or((256.0, 256.0));
        let mut glyphs = HashMap::new();
        let mut pages = 1;
        for s in item.children_named("Symbol") {
            let Some(c) = s.attr("value").and_then(|v| v.chars().next()) else { continue };
            let abc: Vec<f32> = s.attr("abc").unwrap_or("").split_whitespace().filter_map(|t| t.parse().ok()).collect();
            let tcs: Vec<f32> = s.attr("tcs").unwrap_or("").split_whitespace().filter_map(|t| t.parse().ok()).collect();
            if abc.len() < 3 || tcs.len() < 5 {
                continue;
            }
            let page = tcs[0] as usize;
            pages = pages.max(page + 1);
            glyphs.insert(c, Glyph { a: abc[0], b: abc[1], c: abc[2], page, uv: [tcs[1], tcs[2], tcs[3], tcs[4]] });
        }
        // Страницы — тот же файл с номером `_NN` в конце имени.
        let name = file.to_string_lossy().to_string();
        let pages = (0..pages).map(|p| PathBuf::from(name.replace("_00.", &format!("_{p:02}.")))).collect();
        out.push(Font { pages, size, glyphs });
    }
    out
}

/// Знаки строки, которые рисуются, с цветом каждого (разметка `GetTextExtent`/`DrawStringRelClip`).
fn visible(text: &str, mut color: u32) -> Vec<(char, u32)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let (mut escaped, mut span) = (false, false);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if (c as u32) < 0x20 {
            escaped = false;
            continue;
        }
        if !escaped {
            match c {
                '#' => {
                    escaped = true;
                    continue;
                }
                '&' => {
                    span = true;
                    continue;
                }
                '|' if !span => continue,
                '|' => span = false,
                '@' => {
                    let hex: String = chars[i..(i + 8).min(chars.len())].iter().collect();
                    if let Ok(v) = u32::from_str_radix(&hex, 16) {
                        color = v;
                    }
                    i += 8;
                    continue;
                }
                '$' => continue,
                _ => {}
            }
        }
        escaped = false;
        out.push((c, color));
    }
    out
}

/// Размер строки (`GetTextExtent`): ширина — сумма продвижений, высота — самый высокий знак (у
/// строки без знаков — высота «A»).
pub fn extent(font: &Font, text: &str) -> (f32, f32) {
    let vis = visible(text, 0);
    let mut w = 0.0;
    let mut h: f32 = 0.0;
    for (c, _) in &vis {
        w += font.advance(*c);
        if let Some(g) = font.glyph(*c) {
            h = h.max(font.glyph_size(g).1);
        }
    }
    if vis.is_empty() {
        h = font.glyph('A').map_or(0.0, |g| font.glyph_size(g).1);
    }
    (w, h)
}

/// Перед знаком `pos` стоит экранирующий `#` (`IsEscSymbolBeforeSymbol`).
fn escaped_before(chars: &[char], pos: usize) -> bool {
    if pos == 0 || pos >= chars.len() {
        return false;
    }
    let mut r = false;
    for &c in &chars[..pos] {
        r = c == '#' && !r;
    }
    r
}

/// Последний цвет `@…` в строке (`FindLastColorInStr`), 0 — нет.
fn last_color(line: &str) -> u32 {
    let chars: Vec<char> = line.chars().collect();
    let (mut color, mut escaped, mut pos) = (0, false, 0);
    while pos < chars.len() {
        let ch = chars[pos];
        if ch == '#' && !escaped {
            escaped = true;
            pos += 1;
        } else if ch == '@' && !escaped && pos + 8 < chars.len() {
            let hex: String = chars[pos + 1..pos + 9].iter().collect();
            color = u32::from_str_radix(&hex, 16).unwrap_or(color);
            pos += 9;
        } else {
            escaped = false;
            pos += 1;
        }
    }
    color
}

/// Строка текста, разложенная по ширине: начало, текст, цвет, с которого она начинается.
pub struct Line {
    pub x: f32,
    pub y: f32,
    pub text: String,
    pub color: u32,
}

/// Разложить текст по строкам шириной `width` (`FormatText` с переносом по словам): слова до
/// пробела или неэкранированного `|`, `|` ломает строку.
pub fn wrap(font: &Font, text: &str, x: f32, y: f32, width: f32) -> Vec<Line> {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut lines = Vec::new();
    let (mut line, mut prev_word) = (String::new(), String::new());
    let (mut words, mut w, mut h) = (0, 0.0f32, 0.0f32);
    let mut org_y = y;
    let mut color: u32 = 0xFFFF_FFFF;
    let mut prev_pos: Option<usize> = None;
    let max = width + 0.01;
    let mut i = 0;
    let sep = |line: &str, prev: &str, word: &str| if line.is_empty() || prev == " " || word == " " { "" } else { " " };
    while i < len {
        let start = i;
        // `GetWord`: до пробела или неэкранированного `|`; пробел в начале — слово сам по себе.
        let mut end = None;
        let mut j = i;
        while j < len {
            if chars[j] == ' ' {
                end = Some(if j == i { i + 1 } else { j });
                break;
            }
            if chars[j] == '|' && !escaped_before(&chars, j) {
                end = Some(j);
                break;
            }
            j += 1;
        }
        let word: String = chars[i..end.unwrap_or(len)].iter().collect();
        let force = prev_pos.is_some() && start > 0 && start - 1 < len && chars[start - 1] == '|' && start - 1 > 0 && !escaped_before(&chars, start - 1);
        prev_pos = end;
        i = match end {
            None => len,
            Some(e) if e < len && chars[e] == '|' && !escaped_before(&chars, e) => e + 1,
            Some(e) if e == start => start + 1,
            Some(e) => e,
        };
        let joined = format!("{word}{}", sep(&line, &prev_word, &word));
        let (sw, sh) = extent(font, &joined);
        if sw + w > max || force {
            lines.push(Line { x, y: org_y, text: if words > 0 { line.clone() } else { word.clone() }, color });
            let lc = last_color(&line);
            if lc != 0 {
                color = lc;
            }
            if h == 0.0 {
                h = sh;
            }
            org_y += h;
            if words > 0 {
                line = word.clone();
                words = 1;
            } else {
                line.clear();
            }
            (w, h) = extent(font, &line);
        } else {
            let s = sep(&line, &prev_word, &word);
            line = format!("{line}{s}{word}");
            words += 1;
            let (lw, lh) = extent(font, &line);
            w = lw;
            h = h.max(lh);
        }
        prev_word = word;
    }
    if !line.is_empty() {
        lines.push(Line { x, y: org_y, text: line, color });
    }
    lines
}

/// Выравнивание (`TextFormatFlags`): 0 — по центру, 1 — по левому краю, 2 — по правому, 3 — по
/// ширине (растяжка пробелов пока не сделана — как по левому).
pub const TF_CENTER: i32 = 0;
pub const TF_LEFT: i32 = 1;
pub const TF_RIGHT: i32 = 2;
pub const TF_FULL: i32 = 3;

/// Спрайты строки (`DrawStringRelClip`): `x` — левый край, середина или правый край по `format`,
/// обрезка по `clip`.
pub fn draw_line(font: &Font, line: &Line, format: i32, clip: &Rect, out: &mut Vec<Sprite>) {
    let (w, _) = extent(font, &line.text);
    let mut x = match format {
        TF_CENTER => line.x - w * 0.5,
        TF_RIGHT => line.x - w,
        _ => line.x,
    };
    for (c, color) in visible(&line.text, line.color) {
        let Some(g) = font.glyph(c) else { continue };
        let (gw, gh) = font.glyph_size(g);
        let r = Rect::new(x + g.a, line.y, gw, gh);
        let v = clip.intersect(&r);
        if !v.is_empty() && gw > 0.0 {
            let du = (g.uv[2] - g.uv[0]) / gw;
            let dv = (g.uv[3] - g.uv[1]) / gh;
            let uv = [g.uv[0] + du * (v.x - r.x), g.uv[1] + dv * (v.y - r.y), g.uv[2] - du * (r.x + r.w - v.x - v.w), g.uv[3] - dv * (r.y + r.h - v.y - v.h)];
            out.push(Sprite { texture: font.pages.get(g.page).cloned(), rect: v, uv, color, quad: None });
        }
        x += g.a + g.b + g.c;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_and_wrap() {
        let vis = visible("@ff00ff00аб#@в|$&|", 0xFFFFFFFF);
        let s: String = vis.iter().map(|v| v.0).collect();
        assert_eq!(s, "аб@в|");
        assert_eq!(vis[0].1, 0xFF00FF00);
        let mut glyphs = HashMap::new();
        for c in "abcd ".chars() {
            glyphs.insert(c, Glyph { a: 0.0, b: 10.0, c: 0.0, page: 0, uv: [0.0, 0.0, 0.1, 0.1] });
        }
        let font = Font { pages: vec![PathBuf::new()], size: (100.0, 100.0), glyphs };
        let lines = wrap(&font, "ab cd|ab", 0.0, 0.0, 45.0);
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["ab ", "cd", "ab"]);
    }
}
