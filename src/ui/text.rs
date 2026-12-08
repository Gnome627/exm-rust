//! Текст интерфейса: растровые шрифты `fonts.xml` и разметка строк оригинала
//! (`Application::GetTextExtent`, `FormatText`, `DrawStringRelClip`). В строке `@aarrggbb` задаёт
//! цвет, `#` экранирует следующий знак, `$` и `&` не рисуются, `|` вне пары `&…|` — разрыв строки.
//! Ширина знака — A+B+C из `fonts.xml`, рисуется он с отступом A своим прямоугольником текстуры.
//!
//! Шрифт окна — номер в списке шрифтов, как его раскладывает `GfxServer`: сперва растры
//! `fonts.xml`, потом четыре шрифта схемы (`uiSchema2.xml`: заголовок, окно, подсказка, прочее —
//! Arial 16 и 14) встают на места 0–3 (`RearrangeFonts`). Шрифты Windows рисует GDI:
//! метрики берутся в экранном кегле, контуры — в удвоенном разрешении.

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
    size: (f32, f32),
}

#[derive(Clone)]
pub struct Font {
    /// Шрифт Windows: имя, начертание, высота в единицах интерфейса (для `GetFontId`).
    ttf: Option<(String, u32, u32)>,
    /// Страницы текстуры (`_00.dds`, `_01.dds`…).
    pub(super) pages: Vec<PathBuf>,
    glyphs: HashMap<char, Glyph>,
    /// Точек растра на единицу интерфейса (`m_heightScaled / m_heightUnscaled`): у растров `fonts.xml` — 1, у шрифтов
    /// Windows — `raster_scale()` на миг создания.
    texels: f32,
    /// Растр `fonts.xml`: имя (`name`), высота растра (`height`, `m_heightScaled`) и логическая (`heightVirtual`).
    bitmap: Option<(String, f32, f32)>,
    /// Производный растр (`bitmap_font`, `m_root` оригинала) — сделан для нынешнего масштаба растра.
    derived: bool,
}

/// Масштаб растра шрифтов Windows (биты `f32`): во сколько раз экран выше пространства интерфейса, не меньше 1.
static RASTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3F80_0000);

/// Высота экрана, под которую растрируются шрифты Windows. Оригинал растрирует их в точках экрана
/// (`ScaleFontHeight` → `RelToAbsSize`); у нас — в единицах интерфейса, поэтому интерфейс оригинала (1024×768) на
/// большом экране выходил мыльным (#96). Ниже пространства интерфейса — не мельче, чем раньше (HD CR на экранах до
/// 1080 строк — байт в байт как было). Действует на шрифты, созданные после вызова: окно зовёт до сборки меню.
pub fn set_screen_height(height: u32) {
    let k = (height as f32 / super::layout::space().1).max(1.0);
    RASTER.store(k.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

fn raster_scale() -> f32 {
    f32::from_bits(RASTER.load(std::sync::atomic::Ordering::Relaxed))
}

impl Font {
    fn glyph(&self, c: char) -> Option<&Glyph> {
        self.glyphs.get(&c)
    }

    /// Размер знака в единицах интерфейса (`CalcGlyphSz`).
    fn glyph_size(&self, g: &Glyph) -> (f32, f32) {
        (g.size.0 / self.texels, g.size.1 / self.texels)
    }

    fn advance(&self, c: char) -> f32 {
        self.glyph(c).map_or(0.0, |g| g.b + g.c + g.a)
    }
}

/// Шрифт Windows по имени (`Application::SetFont`, `FONT_TYPE_WINDOWS`): высота — как у шрифтов схемы, начертание —
/// бит 1 жирный, бит 2 курсив.
pub fn system_font(face: &str, height: f32, style: u32) -> Option<Font> {
    ttf(face, height, style).map(|f| Font { ttf: Some((face.to_string(), style, height as u32)), ..f })
}

/// Ширина знака (`GetTextExtent` одного знака) без разметки строк.
pub fn char_width(font: &Font, c: char) -> f32 {
    font.advance(c)
}

/// Высота знака «A» — строки шрифта.
pub fn line_height(font: &Font) -> f32 {
    font.glyph('A').map_or(0.0, |g| font.glyph_size(g).1)
}

/// Один знак в точке (`DrawTextAbs` одного знака): без разметки, `@`, `#`, `|` — обычные знаки.
pub fn draw_char(font: &Font, c: char, x: f32, y: f32, color: u32, out: &mut Vec<Sprite>) {
    let Some(g) = font.glyph(c) else { return };
    let (gw, gh) = font.glyph_size(g);
    if gw > 0.0 {
        out.push(Sprite { texture: font.pages.get(g.page).cloned(), rect: Rect::new(x + g.a, y, gw, gh), uv: g.uv, color, quad: None });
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
        let num = |k: &str| item.attr(k).and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(0.0);
        let bitmap = Some((item.attr("name").unwrap_or("").to_string(), num("height"), num("heightVirtual")));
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
            let uv = [tcs[1], tcs[2], tcs[3], tcs[4]];
            let size = ((uv[2] - uv[0]) * size.0, (uv[3] - uv[1]) * size.1);
            glyphs.insert(c, Glyph { a: abc[0], b: abc[1], c: abc[2], page, uv, size });
        }
        // Страницы — тот же файл с номером `_NN` в конце имени.
        let name = file.to_string_lossy().to_string();
        let pages = (0..pages).map(|p| PathBuf::from(format!("font:{}", name.replace("_00.", &format!("_{p:02}."))))).collect();
        out.push(Font { ttf: None, pages, glyphs, texels: 1.0, bitmap, derived: false });
    }
    schema_fonts(game, &mut out);
    out
}

/// Шрифт того же начертания, что `pattern`, другого кегля (`help::GetScaledFontId`): найденный
/// среди созданных или новый. Шрифт без имени Windows (растровый) — сам образец.
pub fn scaled_font(fonts: &mut Vec<Font>, pattern: usize, size: f32) -> usize {
    // Растровый образец (`FONT_TYPE_SELFMAKING`): `GetScaledFontId` просит начертание 1, и `GetFontId` берёт производный
    // от лучшего растра того же имени (`FindMatchFont` без строгой высоты) — как `bitmap_font`.
    if let Some((name, _, _)) = fonts.get(pattern).and_then(|f| f.bitmap.clone()) {
        if let Some(i) = fonts.iter().position(|f| f.derived && f.bitmap.as_ref().is_some_and(|b| b.0.eq_ignore_ascii_case(&name) && (b.2 - size).abs() <= 0.001)) {
            return i;
        }
        return match bitmap_font(fonts, &name, size) {
            Some(f) => {
                fonts.push(f);
                fonts.len() - 1
            }
            None => pattern,
        };
    }
    let Some((face, style, _)) = fonts.get(pattern).and_then(|f| f.ttf.clone()) else { return pattern };
    let key = (face.clone(), style, size as u32);
    if let Some(i) = fonts.iter().position(|f| f.ttf.as_ref() == Some(&key)) {
        return i;
    }
    match ttf(&face, size, style) {
        Some(f) => {
            fonts.push(Font { ttf: Some(key), ..f });
            fonts.len() - 1
        }
        None => pattern,
    }
}

/// Шрифты схемы (`GfxServer::ReadSchema`): для заголовка, окна, подсказки и прочего — имя, размер
/// (целое: «16.9» читается как 16) и начертание; найденный или созданный шрифт переезжает на
/// место 0–3 (`RearrangeFonts`: если он стоит раньше места, на место встаёт его копия, а бывший там
/// шрифт уходит в конец).
fn schema_fonts(game: &Game, fonts: &mut Vec<Font>) {
    let path = game.config_str("ui_pathToSchema").unwrap_or("data\\if\\frames\\uiSchema2.xml").to_string();
    let Some(schema) = super::game_path(game, &path).and_then(|p| xml::load(&p).ok()).and_then(|r| r.child("schema").cloned()) else {
        println!("интерфейс: не прочитана схема {path}");
        return;
    };
    for (i, kind) in ["title", "wnd", "tooltip", "misc"].into_iter().enumerate() {
        let face = schema.attr(&format!("{kind}FontFace")).unwrap_or("Arial").to_string();
        let size: u32 = schema.attr(&format!("{kind}FontSize")).map(|v| v.trim().chars().take_while(char::is_ascii_digit).collect::<String>()).and_then(|v| v.parse().ok()).unwrap_or(12);
        let style = match schema.attr(&format!("{kind}FontFlag")).map(|f| f.trim().to_ascii_lowercase()) {
            None => 0,
            Some(f) if f == "normal" => 0,
            Some(f) if f == "bold" => 1,
            Some(f) if f == "italic" => 2,
            Some(_) => 3,
        };
        let key = (face.clone(), style, size);
        // `FontType` 1 (`FONT_TYPE_SELFMAKING`) — растр `fonts.xml` (у оригинала — `SM_Tahoma` для заголовка, окна и
        // подсказки; у CR все четыре — Arial, тип 0).
        let bitmap = schema.attr(&format!("{kind}FontType")).is_some_and(|t| t.trim() == "1");
        let derived = if bitmap { bitmap_font(fonts, &face, size as f32) } else { None };
        let id = match fonts.iter().position(|f| f.ttf.as_ref() == Some(&key)) {
            _ if derived.is_some() => {
                fonts.extend(derived);
                fonts.len() - 1
            }
            Some(id) => id,
            None => match ttf(&face, size as f32, style) {
                Some(f) => {
                    fonts.push(Font { ttf: Some(key), ..f });
                    fonts.len() - 1
                }
                None => {
                    println!("интерфейс: не создан шрифт {face} {size}");
                    continue;
                }
            },
        };
        if id < i {
            fonts.push(fonts[id].clone());
            let last = fonts.len() - 1;
            fonts.swap(last, i);
        } else if id > i {
            fonts.swap(id, i);
        }
    }
}

/// Растровый шрифт `fonts.xml` имени `name` логического кегля `size` для нынешнего экрана (`FindMatchFont`): растр,
/// сделанный ровно под эту высоту на экране (`size × raster_scale()`), иначе — производный (`CreateFromPrototype`) от
/// лучшего образца: того же логического кегля, не мельче нужного и ближайшего (`IsBetterPrototype`). Производный —
/// те же текстуры, метрики по отношению высот.
///
/// Отступление (#96, графика): оригинал без точного растра при начертании `normal` создаёт шрифт Windows с именем
/// `SM_Tahoma` (`GetFontId` → `CreateFromTtf`), и Windows подставляет чужой шрифт. Растры есть только под 600, 768, 864,
/// 960 и 1200 строк экрана — на 1080 и 1440 строках интерфейс оригинала выходил чужим шрифтом с разрядкой.
fn bitmap_font(fonts: &[Font], name: &str, size: f32) -> Option<Font> {
    bitmap_font_at(fonts, name, size, raster_scale())
}

/// `bitmap_font` при масштабе растра `k`.
fn bitmap_font_at(fonts: &[Font], name: &str, size: f32, k: f32) -> Option<Font> {
    let target = size * k;
    let better = |cand: f32, cur: f32| -> bool {
        // `IsBetterPrototype`: не мельче нужного, а среди равных по стороне — ближе.
        if cand > target {
            return target > cur || (cur > target && cur - target > cand - target);
        }
        target > cand && target > cur && target - cur > target - cand
    };
    let mut proto: Option<&Font> = None;
    let mut same_found = false;
    for f in fonts {
        // Образец — только растр из `fonts.xml`: у производного метрики уже пересчитаны (оригинал берёт `m_root`).
        let Some((n, h, hv)) = f.bitmap.as_ref().filter(|_| !f.derived) else { continue };
        if !n.eq_ignore_ascii_case(name) {
            continue;
        }
        let same = (hv - size).abs() <= 0.001;
        if (h - target).abs() <= 0.001 {
            proto = Some(f);
            break;
        }
        if !same_found {
            if same {
                (proto, same_found) = (Some(f), true);
                continue;
            }
        } else if !same {
            continue;
        }
        match proto.and_then(|p| p.bitmap.as_ref().map(|b| b.1)) {
            None => proto = Some(f),
            Some(cur) if better(*h, cur) => proto = Some(f),
            _ => {}
        }
    }
    let p = proto?;
    let ph = p.bitmap.as_ref()?.1;
    if ph <= 0.0 {
        return None;
    }
    // Точек растра образца на единицу интерфейса: знак в единицах интерфейса — его точки × size / ph.
    let ratio = size / ph;
    let glyphs = p.glyphs.iter().map(|(&c, g)| (c, Glyph { a: g.a * ratio, b: g.b * ratio, c: g.c * ratio, ..*g })).collect();
    Some(Font { ttf: None, pages: p.pages.clone(), glyphs, texels: ph / size, bitmap: Some((name.to_string(), ph, size)), derived: true })
}

/// Шрифт Windows (`Font::CreateFromTtf`): кегль — высота × 96/72 пикселей (высота знака, не
/// ячейки; оригинал не знает о масштабе Windows и видит 96 точек на дюйм), знаки — белым на чёрном
/// в 24-битную картинку слева направо рядами. Покрытие из GDI сохраняется в альфе.
/// Знаки — всё, что есть в кодировке 1251.
#[cfg(windows)]
fn ttf(face: &str, height: f32, style: u32) -> Option<Font> {
    use windows_sys::Win32::Foundation::SIZE;
    use windows_sys::Win32::Graphics::Gdi::*;
    const OVERSAMPLE: i32 = 2;
    // Прозрачный зазор отделяет знаки при линейной выборке с уменьшенных уровней атласа.
    const GUTTER: i32 = 4;
    // Растр — в точках экрана (`raster_scale`), метрики — обратно в единицы интерфейса.
    let k = raster_scale();
    let y = height * k;
    let tex = if y <= 19.0 {
        if y <= 13.0 {
            (256, if y <= 8.0 { 128 } else { 256 })
        } else {
            (512, 256)
        }
    } else {
        (512, 512)
    };
    let tex = (tex.0 * OVERSAMPLE, tex.1 * OVERSAMPLE);
    let pixel = ((96.0 * y * 0.013_888_889f32).round_ties_even() as i32).max(1);
    let name = std::ffi::CString::new(face).ok()?;
    let mut chars: Vec<char> = (0x20u8..=0xFF).filter_map(|b| encoding_rs::WINDOWS_1251.decode_without_bom_handling(&[b]).0.chars().next()).collect();
    chars.dedup();
    let key = format!("mem:font/{face}_{style}_{height}_x{k}");
    let mut font = Font { ttf: None, pages: Vec::new(), glyphs: HashMap::new(), texels: k, bitmap: None, derived: false };
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        SetMapMode(dc, MM_TEXT);
        let create_font = |px: i32, quality| {
            CreateFontA(-px, 0, 0, 0, if style & 1 != 0 { 700 } else { 400 }, (style >> 1) & 1, 0, 0,
                RUSSIAN_CHARSET as u32, 0, 0, quality, 2, name.as_ptr() as *const u8)
        };
        let metrics = create_font(pixel, DEFAULT_QUALITY as u32);
        let raster = create_font(pixel * OVERSAMPLE, ANTIALIASED_QUALITY as u32);
        if metrics.is_null() || raster.is_null() {
            DeleteObject(metrics);
            DeleteObject(raster);
            DeleteDC(dc);
            return None;
        }
        let old_font = SelectObject(dc, metrics);
        SetTextColor(dc, 0xFF_FFFF);
        SetBkColor(dc, 0);
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = tex.0;
        info.bmiHeader.biHeight = -tex.1;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 24;
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut page: HBITMAP = std::ptr::null_mut();
        let (mut pen_x, mut pen_y, mut row_h) = (GUTTER, GUTTER, 0i32);
        let old_bitmap = GetCurrentObject(dc, OBJ_BITMAP as u32);
        let flush = |page: HBITMAP, bits: *mut std::ffi::c_void, font: &mut Font| {
            if page.is_null() {
                return;
            }
            GdiFlush();
            let n = (tex.0 * tex.1) as usize;
            let src = std::slice::from_raw_parts(bits as *const u8, n * 3);
            let mut rgba = vec![255u8; n * 4];
            for i in 0..n {
                rgba[i * 4 + 3] = src[i * 3];
            }
            let path = PathBuf::from(format!("{key}_{:02}", font.pages.len()));
            crate::render::ui::register_memory_texture(path.clone(), crate::formats::dds::Texture::from_rgba(tex.0 as u32, tex.1 as u32, rgba));
            font.pages.push(path);
            SelectObject(dc, old_bitmap);
            DeleteObject(page);
        };
        let open = |page: &mut HBITMAP, bits: &mut *mut std::ffi::c_void| -> bool {
            *page = CreateDIBSection(dc, &info, DIB_RGB_COLORS, bits, std::ptr::null_mut(), 0);
            if page.is_null() {
                return false;
            }
            SelectObject(dc, *page);
            PatBlt(dc, 0, 0, tex.0, tex.1, BLACKNESS);
            true
        };
        if !open(&mut page, &mut bits) {
            SelectObject(dc, old_font);
            DeleteObject(metrics);
            DeleteObject(raster);
            DeleteDC(dc);
            return None;
        }
        for c in chars {
            let mut wide = [0u16; 2];
            let units = c.encode_utf16(&mut wide).len();
            let measure = |handle| {
                SelectObject(dc, handle);
                let mut size: SIZE = std::mem::zeroed();
                GetTextExtentPoint32W(dc, wide.as_ptr(), units as i32, &mut size);
                let mut abc: ABC = std::mem::zeroed();
                if GetCharABCWidthsW(dc, c as u32, c as u32, &mut abc) == 0 {
                    abc = ABC { abcA: 0, abcB: size.cx as u32, abcC: 0 };
                }
                (size, abc)
            };
            let (size, abc) = measure(metrics);
            let (raster_size, raster_abc) = measure(raster);
            let body = abc.abcA + abc.abcB as i32;
            let width = raster_abc.abcA + raster_abc.abcB as i32 + 2 * OVERSAMPLE;
            let height = raster_size.cy + OVERSAMPLE;
            if width <= 0 || height <= 0 || width + 2 * GUTTER > tex.0 || height + 2 * GUTTER > tex.1 {
                continue;
            }
            if width + pen_x + GUTTER > tex.0 {
                pen_y += row_h + GUTTER;
                pen_x = GUTTER;
                row_h = 0;
            }
            if pen_y + height + GUTTER > tex.1 {
                flush(page, bits, &mut font);
                if !open(&mut page, &mut bits) {
                    break;
                }
                (pen_x, pen_y, row_h) = (GUTTER, GUTTER, 0);
            }
            row_h = row_h.max(height);
            let xa = pen_x - raster_abc.abcA.min(0);
            let clip = windows_sys::Win32::Foundation::RECT { left: pen_x, top: pen_y, right: pen_x + width, bottom: pen_y + height };
            ExtTextOutW(dc, xa, pen_y, ETO_CLIPPED, &clip, wide.as_ptr(), units as u32, std::ptr::null());
            let (iw, ih) = (1.0 / tex.0 as f32, 1.0 / tex.1 as f32);
            let uv = [pen_x as f32 * iw, pen_y as f32 * ih, (pen_x + width) as f32 * iw, (pen_y + height) as f32 * ih];
            let size = ((body + 2) as f32, (size.cy + 1) as f32);
            font.glyphs.insert(c, Glyph { a: abc.abcA as f32 / k, b: body as f32 / k, c: abc.abcC as f32 / k, page: font.pages.len(), uv, size });
            pen_x += width + GUTTER;
        }
        flush(page, bits, &mut font);
        SelectObject(dc, old_font);
        DeleteObject(metrics);
        DeleteObject(raster);
        DeleteDC(dc);
    }
    Some(font)
}

#[cfg(not(windows))]
fn ttf(_face: &str, _height: f32, _style: u32) -> Option<Font> {
    None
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
#[derive(Clone, Debug)]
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
            glyphs.insert(c, Glyph { a: 0.0, b: 10.0, c: 0.0, page: 0, uv: [0.0, 0.0, 0.1, 0.1], size: (10.0, 10.0) });
        }
        let font = Font { ttf: None, pages: vec![PathBuf::new()], glyphs, texels: 1.0, bitmap: None, derived: false };
        let lines = wrap(&font, "ab cd|ab", 0.0, 0.0, 45.0);
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["ab ", "cd", "ab"]);
    }

    /// Растр схемы оригинала (#96): точный под высоту на экране, иначе производный от растра того же логического
    /// кегля не мельче нужного; размер знака в единицах интерфейса не зависит от выбранного растра.
    #[test]
    fn bitmap_schema_font_picks_raster_for_screen() {
        let item = |h: f32, hv: f32| {
            let mut glyphs = HashMap::new();
            // Знак «A» высотой в растр (h точек на текстуре 100×100), шириной 0,5·h, поля — h/12 (растут с кеглем).
            glyphs.insert('A', Glyph { a: h / 12.0, b: h * 0.5, c: h / 12.0, page: 0, uv: [0.0, 0.0, h * 0.005, h * 0.01], size: (h * 0.5, h) });
            Font { ttf: None, pages: vec![PathBuf::from(format!("t{h}"))], glyphs, texels: 1.0, bitmap: Some(("SM_Tahoma".into(), h, hv)), derived: false }
        };
        let fonts = vec![item(12.0, 12.0), item(10.0, 10.0), item(9.375, 12.0), item(15.0, 12.0), item(18.75, 12.0)];
        let pick = |k: f32| bitmap_font_at(&fonts, "sm_tahoma", 12.0, k).unwrap();
        // Экран 768 строк — растр 12, 960 — растр 15 (точные), 1080 — не мельче 16,875: 18,75.
        assert_eq!(pick(1.0).pages[0], PathBuf::from("t12"));
        assert_eq!(pick(1.25).pages[0], PathBuf::from("t15"));
        assert_eq!(pick(1080.0 / 768.0).pages[0], PathBuf::from("t18.75"));
        for k in [1.0, 1.25, 1080.0 / 768.0] {
            assert!((line_height(&pick(k)) - 12.0).abs() < 1e-3, "высота строки при {k}");
            assert!((char_width(&pick(k), 'A') - (2.0 + 6.0)).abs() < 1e-3, "ширина знака при {k}");
        }
        // Кегль 16 — производный от самого крупного растра (18,75 при масштабе 1 — ближайший не мельче 16).
        let big = bitmap_font_at(&fonts, "SM_Tahoma", 16.0, 1.0).unwrap();
        assert_eq!(big.pages[0], PathBuf::from("t18.75"));
        assert!((line_height(&big) - 16.0).abs() < 1e-3);
        // Производный (шрифт схемы на месте 0) образцом не служит: иначе метрики пересчитались бы дважды и знаки
        // налезали друг на друга (кадр 2560×1440).
        let mut with_derived = fonts.clone();
        with_derived.insert(0, pick(1080.0 / 768.0));
        let again = bitmap_font_at(&with_derived, "SM_Tahoma", 16.0, 1080.0 / 768.0).unwrap();
        assert!((char_width(&again, 'A') - 16.0 / 12.0 * 8.0).abs() < 1e-3);
    }
}
