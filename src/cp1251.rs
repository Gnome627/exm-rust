//! Кодировка windows-1251 (файлы игры, строки Lua) — как `encoding_rs::WINDOWS_1251` по WHATWG (0x98 — U+0098), без
//! самого крейта: он тащил в exe таблицы всех кодировок (~200 КБ). Тест сверяет с `encoding_rs` каждый байт и символ.

use std::borrow::Cow;

/// Байты 0x80…0xBF; 0xC0…0xFF — подряд `А`…`я` (U+0410…U+044F).
const HIGH: [u16; 64] = [
    0x0402, 0x0403, 0x201A, 0x0453, 0x201E, 0x2026, 0x2020, 0x2021,
    0x20AC, 0x2030, 0x0409, 0x2039, 0x040A, 0x040C, 0x040B, 0x040F,
    0x0452, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x0098, 0x2122, 0x0459, 0x203A, 0x045A, 0x045C, 0x045B, 0x045F,
    0x00A0, 0x040E, 0x045E, 0x0408, 0x00A4, 0x0490, 0x00A6, 0x00A7,
    0x0401, 0x00A9, 0x0404, 0x00AB, 0x00AC, 0x00AD, 0x00AE, 0x0407,
    0x00B0, 0x00B1, 0x0406, 0x0456, 0x0491, 0x00B5, 0x00B6, 0x00B7,
    0x0451, 0x2116, 0x0454, 0x00BB, 0x0458, 0x0405, 0x0455, 0x0457,
];

fn char_of(b: u8) -> char {
    match b {
        0..=0x7F => b as char,
        0x80..=0xBF => char::from_u32(HIGH[(b - 0x80) as usize] as u32).unwrap_or('\u{FFFD}'),
        _ => char::from_u32(0x410 + (b - 0xC0) as u32).unwrap_or('\u{FFFD}'),
    }
}

fn byte_of(c: char) -> Option<u8> {
    let u = c as u32;
    match u {
        0..=0x7F => Some(u as u8),
        0x410..=0x44F => Some((u - 0x410) as u8 + 0xC0),
        _ => HIGH.iter().position(|&h| h as u32 == u).map(|i| i as u8 + 0x80),
    }
}

/// Байты без поиска метки порядка (`decode_without_bom_handling`).
pub fn decode_without_bom(bytes: &[u8]) -> Cow<'_, str> {
    if bytes.is_ascii() {
        // Ascii — тот же UTF-8.
        return Cow::Borrowed(std::str::from_utf8(bytes).unwrap_or_default());
    }
    Cow::Owned(bytes.iter().map(|&b| char_of(b)).collect())
}

/// Байты в текст, как `Encoding::decode`: метка UTF-8 или UTF-16 в начале выбирает ту кодировку (и срезается).
pub fn decode(bytes: &[u8]) -> Cow<'_, str> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest);
    }
    let utf16 = |rest: &[u8], le: bool| {
        let units = rest.chunks(2).map(|c| match c {
            [a, b] => if le { u16::from_le_bytes([*a, *b]) } else { u16::from_be_bytes([*a, *b]) },
            _ => 0xFFFD,
        });
        Cow::Owned(char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')).collect())
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, false);
    }
    decode_without_bom(bytes)
}

/// Текст в байты; чего нет в кодировке — `&#N;`, как `Encoding::encode`.
pub fn encode(text: &str) -> Cow<'_, [u8]> {
    if text.is_ascii() {
        return Cow::Borrowed(text.as_bytes());
    }
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        match byte_of(c) {
            Some(b) => out.push(b),
            None => out.extend_from_slice(format!("&#{};", c as u32).as_bytes()),
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use encoding_rs::WINDOWS_1251 as W;

    #[test]
    fn every_byte_and_char_like_encoding_rs() {
        for b in 0..=255u8 {
            assert_eq!(super::decode_without_bom(&[b]), W.decode_without_bom_handling(&[b]).0, "байт {b:#x}");
        }
        for u in (0..0xD800u32).chain(0xE000..0x11000) {
            let s = char::from_u32(u).unwrap().to_string();
            assert_eq!(super::encode(&s), W.encode(&s).0, "знак {u:#x}");
        }
    }

    #[test]
    fn bom_like_encoding_rs() {
        let cases: &[&[u8]] = &[
            b"", b"abc", &[0xC0, 0xE1, 0x98], &[0xEF, 0xBB, 0xBF, 0xD0, 0x96, 0xFF], &[0xEF, 0xBB],
            &[0xFF, 0xFE, 0x16, 0x04, 0x41], &[0xFE, 0xFF, 0x04, 0x16, 0xD8, 0x00], &[0xFF, 0xFE], &[0xFE],
        ];
        for c in cases {
            assert_eq!(super::decode(c), W.decode(c).0, "{c:x?}");
        }
    }
}
