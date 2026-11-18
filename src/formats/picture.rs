//! Картинки без крейта `image` (размер exe): чтение TGA, BMP и PNG в RGBA8 и запись TGA (сейвы) и PNG (`--shot`).
//!
//! Чтение повторяет `image` 0.25, которым движок пользовался раньше: TGA — типы 1/2/3/9/10/11, 8/15/16/24/32 бит,
//! палитра, ориентация по дескриптору; у 32-битного — альфа из четвёртого байта при любом числе бит атрибутов
//! (#46, `exp10.tga`). BMP — 1/4/8 бит с палитрой, RLE4/RLE8, 16/24/32 бит, BI_BITFIELDS; у 32-битного BI_RGB
//! четвёртый байт — альфа, как у D3DX оригинала (`rock2.bmp`, #46), а не заполнение. PNG — все виды, Adam7, tRNS.

use anyhow::{bail, ensure, Context, Result};
use std::path::Path;

/// Картинка: ширина, высота, RGBA8 построчно сверху вниз.
pub type Rgba = (u32, u32, Vec<u8>);

/// Наибольшая сторона: защита от огромного выделения по битому заголовку.
const MAX_SIDE: u32 = 16384;

fn u16le(b: &[u8], o: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(b.get(o..o + 2).context("файл обрезан")?.try_into().unwrap()))
}

fn u32le(b: &[u8], o: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(b.get(o..o + 4).context("файл обрезан")?.try_into().unwrap()))
}

fn u32be(b: &[u8], o: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(b.get(o..o + 4).context("файл обрезан")?.try_into().unwrap()))
}

pub fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

// ---------------------------------------------------------------- TGA

/// 5 бит в 8 — таблица `image` (`LOOKUP_TABLE_5_BIT_TO_8_BIT`).
const FIVE_TO_EIGHT: [u8; 32] = [
    0, 8, 16, 25, 33, 41, 49, 58, 66, 74, 82, 90, 99, 107, 115, 123, 132, 140, 148, 156, 165, 173, 181, 189, 197, 206,
    214, 222, 230, 239, 247, 255,
];

/// 15/16 бит TGA (`A1R5G5B5`, младшие биты — синий) в BGR, без альфы — как `image`.
fn bgr15(lo: u8, hi: u8) -> [u8; 3] {
    let v = u16::from_le_bytes([lo, hi]);
    [FIVE_TO_EIGHT[(v & 31) as usize], FIVE_TO_EIGHT[((v >> 5) & 31) as usize], FIVE_TO_EIGHT[((v >> 10) & 31) as usize]]
}

pub fn decode_tga(b: &[u8]) -> Result<Rgba> {
    ensure!(b.len() >= 18, "TGA обрезан");
    let (id_len, map_type, kind) = (b[0] as usize, b[1], b[2]);
    let (map_origin, map_len, map_bits) = (u16le(b, 3)? as usize, u16le(b, 5)? as usize, b[7]);
    let (w, h) = (u16le(b, 12)? as u32, u16le(b, 14)? as u32);
    let (depth, desc) = (b[16], b[17]);
    ensure!(w > 0 && h > 0, "пустая картинка");
    let mapped = matches!(kind, 1 | 9);
    let color = matches!(kind, 1 | 2 | 9 | 10);
    ensure!(matches!(kind, 1 | 2 | 3 | 9 | 10 | 11), "вид TGA {kind}");
    if mapped {
        ensure!(map_type == 1, "у картинки с палитрой нет палитры");
        ensure!(matches!(depth, 8 | 16), "индексы палитры по {depth} бит");
        ensure!(depth <= map_bits, "индексы шире цвета");
    }
    let attrib = desc & 0xF;
    let total = if mapped { map_bits } else { depth };
    let other = total.checked_sub(attrib).context("бит альфы больше, чем бит точки")?;
    // Вид точки после разбора: 3 — BGR, 4 — BGRA, 1 — яркость, 2 — яркость и альфа; 15 — 15/16 бит.
    let out_kind = match (attrib, other, color) {
        (0, 32, true) | (8, 24, true) => 4,
        (0, 24, true) => 3,
        (1, 15, true) | (0, 15, true) | (0, 16, true) => 15,
        (8, 8, false) => 2,
        (0, 8, false) | (8, 0, false) => 1,
        _ => bail!("цвет TGA: {depth} бит, альфы {attrib}"),
    };
    let raw = (depth as usize).div_ceil(8);
    let mut pos = 18 + id_len;
    // Палитра: записи BGR(A); 15/16 бит разворачиваются в BGR.
    let mut palette: Option<(usize, usize, Vec<u8>)> = None;
    if map_type == 1 {
        ensure!(matches!(map_bits, 15 | 16 | 24 | 32), "палитра по {map_bits} бит");
        let entry = (map_bits as usize).div_ceil(8);
        let bytes = b.get(pos..pos + entry * map_len).context("палитра обрезана")?;
        pos += entry * map_len;
        if mapped {
            palette = Some(if entry == 2 {
                (3, map_origin, bytes.chunks_exact(2).flat_map(|c| bgr15(c[0], c[1])).collect())
            } else {
                (entry, map_origin, bytes.to_vec())
            });
        }
    }
    let (wu, hu) = (w as usize, h as usize);
    let n = wu * hu * raw;
    let mut px = vec![0u8; n];
    if kind >= 9 {
        let mut i = 0;
        while i < n {
            let head = *b.get(pos).context("TGA обрезан")?;
            pos += 1;
            let count = (head & 0x7F) as usize + 1;
            if head & 0x80 != 0 {
                let v = b.get(pos..pos + raw).context("TGA обрезан")?;
                pos += raw;
                for c in px[i..].chunks_exact_mut(raw).take(count) {
                    c.copy_from_slice(v);
                }
                i += count * raw;
            } else {
                let len = (count * raw).min(n - i);
                px[i..i + len].copy_from_slice(b.get(pos..pos + len).context("TGA обрезан")?);
                pos += len;
                i += len;
            }
        }
    } else {
        px.copy_from_slice(b.get(pos..pos + n).context("TGA обрезан")?);
    }
    // Ориентация: бит 5 — сверху вниз, бит 4 — справа налево.
    let stride = wu * raw;
    if desc & 0x20 == 0 && hu > 1 {
        let (top, bottom) = px.split_at_mut(hu / 2 * stride);
        for (a, z) in top.chunks_exact_mut(stride).zip(bottom.chunks_exact_mut(stride).rev()) {
            a.swap_with_slice(z);
        }
    }
    if desc & 0x10 != 0 && wu > 1 {
        for row in px.chunks_exact_mut(stride) {
            let (l, r) = row.split_at_mut(wu / 2 * raw);
            for (a, z) in l.chunks_exact_mut(raw).zip(r.chunks_exact_mut(raw).rev()) {
                a.swap_with_slice(z);
            }
        }
    }
    let mut out = Vec::with_capacity(wu * hu * 4);
    if let Some((entry, origin, map)) = palette {
        let index = |i: usize| -> Result<&[u8]> {
            let at = entry * i.checked_sub(origin).context("индекс палитры")?;
            map.get(at..at + entry).context("индекс палитры")
        };
        for c in px.chunks_exact(raw) {
            let i = if raw == 1 { c[0] as usize } else { u16::from_le_bytes([c[0], c[1]]) as usize };
            let e = index(i)?;
            out.extend_from_slice(&[e[2], e[1], e[0], if entry == 4 { e[3] } else { 255 }]);
        }
        return Ok((w, h, out));
    }
    for c in px.chunks_exact(raw) {
        match out_kind {
            4 => out.extend_from_slice(&[c[2], c[1], c[0], c[3]]),
            3 => out.extend_from_slice(&[c[2], c[1], c[0], 255]),
            15 => {
                let [bl, g, r] = bgr15(c[0], c[1]);
                out.extend_from_slice(&[r, g, bl, 255]);
            }
            2 => out.extend_from_slice(&[c[0], c[0], c[0], c[1]]),
            _ => out.extend_from_slice(&[c[0], c[0], c[0], 255]),
        }
    }
    Ok((w, h, out))
}

/// TGA RGBA8 со сжатием RLE, начало сверху слева, 8 бит альфы — как писал `image` (снимок сейва).
pub fn encode_tga(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    ensure!(w <= 0xFFFF && h <= 0xFFFF && rgba.len() == (w * h * 4) as usize, "размер TGA {w}x{h}");
    let mut out = vec![0u8; 18];
    out[2] = 10;
    out[12..14].copy_from_slice(&(w as u16).to_le_bytes());
    out[14..16].copy_from_slice(&(h as u16).to_le_bytes());
    out[16] = 32;
    out[17] = 0x28;
    let bgra = |p: &[u8]| [p[2], p[1], p[0], p[3]];
    for row in rgba.chunks_exact(w as usize * 4) {
        let px: Vec<&[u8]> = row.chunks_exact(4).collect();
        let mut i = 0;
        while i < px.len() {
            let mut run = 1;
            while i + run < px.len() && run < 128 && px[i + run] == px[i] {
                run += 1;
            }
            if run > 1 {
                out.push(0x80 | (run - 1) as u8);
                out.extend_from_slice(&bgra(px[i]));
                i += run;
                continue;
            }
            // Сырой пакет — до следующего повтора.
            let start = i;
            while i < px.len() && i - start < 128 && !(i + 1 < px.len() && px[i + 1] == px[i]) {
                i += 1;
            }
            if i == start {
                i += 1;
            }
            out.push((i - start - 1) as u8);
            for p in &px[start..i] {
                out.extend_from_slice(&bgra(p));
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- BMP

/// Канал по маске с растяжением до 8 бит округлением — как таблицы `image` (`round(v / max · 255)`).
fn field(v: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max = (mask >> shift) as u64;
    ((((v & mask) >> shift) as u64 * 255 + max / 2) / max) as u8
}

pub fn decode_bmp(b: &[u8]) -> Result<Rgba> {
    ensure!(b.len() >= 26 && b.starts_with(b"BM"), "не BMP");
    let offset = u32le(b, 10)? as usize;
    let header = u32le(b, 14)? as usize;
    let core = header == 12;
    let (w, h, bpp, comp, used) = if core {
        (u16le(b, 18)? as i32, u16le(b, 20)? as i16 as i32, u16le(b, 24)?, 0, 0)
    } else {
        ensure!(header >= 40, "заголовок BMP {header} байт");
        (u32le(b, 18)? as i32, u32le(b, 22)? as i32, u16le(b, 28)?, u32le(b, 30)?, u32le(b, 46)? as usize)
    };
    ensure!(w > 0 && h != 0, "размер BMP {w}x{h}");
    let (wu, top_down) = (w as usize, h < 0);
    let hu = h.unsigned_abs() as usize;
    ensure!(wu as u32 <= MAX_SIDE && hu as u32 <= MAX_SIDE, "размер BMP {w}x{h}");
    let mut out = vec![0u8; wu * hu * 4];
    // Строка файла `y` (по порядку в файле) — строка картинки сверху.
    let dst_row = |y: usize| if top_down { y } else { hu - 1 - y };

    if bpp <= 8 {
        ensure!(matches!(bpp, 1 | 2 | 4 | 8), "BMP {bpp} бит");
        let entry = if core { 3 } else { 4 };
        let full = 1usize << bpp;
        let count = if used == 0 || used > full { full } else { used };
        let pal_at = 14 + header;
        let pal: Vec<[u8; 4]> = (0..count)
            .map(|i| b.get(pal_at + i * entry..pal_at + i * entry + 3).map(|e| [e[2], e[1], e[0], 255]))
            .collect::<Option<_>>()
            .context("палитра BMP обрезана")?;
        let color = |i: usize| pal.get(i).copied().unwrap_or([0, 0, 0, 255]);
        match comp {
            0 => {
                let stride = (wu * bpp as usize).div_ceil(32) * 4;
                ensure!(offset + stride * hu <= b.len(), "BMP обрезан");
                for y in 0..hu {
                    let src = &b[offset + y * stride..][..stride];
                    let row = &mut out[dst_row(y) * wu * 4..][..wu * 4];
                    for (x, p) in row.chunks_exact_mut(4).enumerate() {
                        let bit = x * bpp as usize;
                        let i = (src[bit / 8] >> (8 - bpp as usize - bit % 8)) as usize & (full - 1);
                        p.copy_from_slice(&color(i));
                    }
                }
            }
            1 | 2 => {
                // RLE8/RLE4: незаписанные точки — первый цвет палитры.
                for p in out.chunks_exact_mut(4) {
                    p.copy_from_slice(&color(0));
                }
                let four = comp == 2;
                let (mut x, mut y, mut pos) = (0usize, 0usize, offset);
                let put = |x: usize, y: usize, i: usize, out: &mut [u8]| {
                    if x < wu && y < hu {
                        out[(dst_row(y) * wu + x) * 4..][..4].copy_from_slice(&color(i));
                    }
                };
                while let (Some(&n), Some(&v)) = (b.get(pos), b.get(pos + 1)) {
                    pos += 2;
                    if n > 0 {
                        for k in 0..n as usize {
                            let i = if four { (if k % 2 == 0 { v >> 4 } else { v & 15 }) as usize } else { v as usize };
                            put(x + k, y, i, &mut out);
                        }
                        x += n as usize;
                        continue;
                    }
                    match v {
                        0 => (x, y) = (0, y + 1),
                        1 => break,
                        2 => {
                            let d = b.get(pos..pos + 2).context("BMP обрезан")?;
                            (x, y) = (x + d[0] as usize, y + d[1] as usize);
                            pos += 2;
                        }
                        len => {
                            let len = len as usize;
                            let bytes = if four { len.div_ceil(2) } else { len };
                            let data = b.get(pos..pos + bytes).context("BMP обрезан")?;
                            for k in 0..len {
                                let i = if four { (data[k / 2] >> if k % 2 == 0 { 4 } else { 0 }) as usize & 15 } else { data[k] as usize };
                                put(x + k, y, i, &mut out);
                            }
                            x += len;
                            pos += bytes.next_multiple_of(2);
                        }
                    }
                    if y >= hu {
                        break;
                    }
                }
            }
            _ => bail!("сжатие BMP {comp}"),
        }
        return Ok((w as u32, hu as u32, out));
    }

    let bytes = match bpp {
        16 => 2,
        24 => 3,
        32 => 4,
        _ => bail!("BMP {bpp} бит"),
    };
    // Маски: BI_BITFIELDS — сразу за заголовком в 40 байт (они же поля V2+), альфа — с V3 или у BI_ALPHABITFIELDS.
    let masks = match comp {
        0 => None,
        3 | 6 if bpp != 24 => {
            let a = if header >= 56 || comp == 6 { u32le(b, 66)? } else { 0 };
            Some([u32le(b, 54)?, u32le(b, 58)?, u32le(b, 62)?, a])
        }
        _ => bail!("сжатие BMP {comp} при {bpp} бит"),
    };
    let stride = (wu * bytes).div_ceil(4) * 4;
    let end = offset.checked_add(stride.checked_mul(hu).context("размер BMP")?).context("смещение BMP")?;
    ensure!(end <= b.len(), "BMP обрезан");
    for y in 0..hu {
        let src = &b[offset + y * stride..][..wu * bytes];
        let row = &mut out[dst_row(y) * wu * 4..][..wu * 4];
        for (p, s) in row.chunks_exact_mut(4).zip(src.chunks_exact(bytes)) {
            let rgba = match (masks, bytes) {
                (None, 3) => [s[2], s[1], s[0], 255],
                (None, 4) => [s[2], s[1], s[0], s[3]],
                (m, _) => {
                    let v = if bytes == 2 { u16::from_le_bytes([s[0], s[1]]) as u32 } else { u32::from_le_bytes(s.try_into().unwrap()) };
                    let m = m.unwrap_or([0x7C00, 0x03E0, 0x001F, 0]);
                    [field(v, m[0]), field(v, m[1]), field(v, m[2]), if m[3] == 0 { 255 } else { field(v, m[3]) }]
                }
            };
            p.copy_from_slice(&rgba);
        }
    }
    Ok((w as u32, hu as u32, out))
}

// ---------------------------------------------------------------- PNG

fn crc_table() -> &'static [u32; 256] {
    static T: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = [0u32; 256];
        for (n, e) in t.iter_mut().enumerate() {
            let mut c = n as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    })
}

fn crc32(parts: &[&[u8]]) -> u32 {
    let t = crc_table();
    let mut c = !0u32;
    for p in parts {
        for &b in *p {
            c = t[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
        }
    }
    !c
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let (pa, pb, pc) = ((p - a as i16).abs(), (p - b as i16).abs(), (p - c as i16).abs());
    if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { c }
}

/// Снять фильтры строк одного прохода; `data` — строки с байтом фильтра впереди.
fn unfilter(data: &[u8], rows: usize, row: usize, bpp: usize) -> Result<Vec<u8>> {
    ensure!(data.len() >= rows * (row + 1), "PNG: данных меньше, чем строк");
    let mut out = vec![0u8; rows * row];
    for y in 0..rows {
        let f = data[y * (row + 1)];
        let src = &data[y * (row + 1) + 1..][..row];
        let (prev, cur) = out.split_at_mut(y * row);
        let up = if y > 0 { &prev[(y - 1) * row..] } else { &[][..] };
        let cur = &mut cur[..row];
        for x in 0..row {
            let a = if x >= bpp { cur[x - bpp] } else { 0 };
            let b = up.get(x).copied().unwrap_or(0);
            let c = if x >= bpp { up.get(x - bpp).copied().unwrap_or(0) } else { 0 };
            cur[x] = src[x].wrapping_add(match f {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((a as u16 + b as u16) / 2) as u8,
                4 => paeth(a, b, c),
                _ => bail!("PNG: фильтр {f}"),
            });
        }
    }
    Ok(out)
}

pub fn decode_png(b: &[u8]) -> Result<Rgba> {
    ensure!(is_png(b), "не PNG");
    let (mut pos, mut ihdr, mut plte, mut trns, mut idat) = (8, None, Vec::new(), Vec::new(), Vec::new());
    while pos + 8 <= b.len() {
        let len = u32be(b, pos)? as usize;
        let kind = &b[pos + 4..pos + 8];
        let data = b.get(pos + 8..pos + 8 + len).context("PNG обрезан")?;
        match kind {
            b"IHDR" => ihdr = Some(data),
            b"PLTE" => plte = data.to_vec(),
            b"tRNS" => trns = data.to_vec(),
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        pos += 12 + len;
    }
    let ihdr = ihdr.filter(|h| h.len() >= 13).context("PNG без IHDR")?;
    let (w, h, depth, ct, interlace) = (u32be(ihdr, 0)?, u32be(ihdr, 4)?, ihdr[8] as usize, ihdr[9], ihdr[12]);
    ensure!(w > 0 && h > 0 && w <= MAX_SIDE && h <= MAX_SIDE, "размер PNG {w}x{h}");
    let channels = match ct {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => bail!("цвет PNG {ct}"),
    };
    ensure!(matches!(depth, 1 | 2 | 4 | 8 | 16) && (depth >= 8 || channels == 1) && !(ct == 3 && depth == 16), "PNG {depth} бит, цвет {ct}");
    let bits = channels * depth;
    let bpp = bits.div_ceil(8);
    let (wu, hu) = (w as usize, h as usize);
    let limit = (wu * bpp + 1) * hu + 64;
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&idat, limit).map_err(|e| anyhow::anyhow!("PNG не распаковался: {e:?}"))?;
    let passes: &[(usize, usize, usize, usize)] = if interlace == 1 {
        &[(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]
    } else {
        &[(0, 0, 1, 1)]
    };
    let max = (1u32 << depth) - 1;
    // Образец канала `k` точки `x` строки в 0..=max.
    let sample = |row: &[u8], x: usize, k: usize| -> u32 {
        let i = x * channels + k;
        match depth {
            16 => u16::from_be_bytes([row[i * 2], row[i * 2 + 1]]) as u32,
            8 => row[i] as u32,
            d => (row[i * d / 8] as u32 >> (8 - d - i * d % 8)) & max,
        }
    };
    let to8 = |v: u32| if depth == 16 { ((v * 255 + 32767) / 65535) as u8 } else if ct == 3 { v as u8 } else { (v * 255 / max) as u8 };
    let key = |k: usize| trns.get(k * 2..k * 2 + 2).map(|t| u16::from_be_bytes([t[0], t[1]]) as u32);
    let mut out = vec![0u8; wu * hu * 4];
    let mut at = 0;
    for &(x0, y0, dx, dy) in passes {
        let pw = if wu > x0 { (wu - x0).div_ceil(dx) } else { 0 };
        let ph = if hu > y0 { (hu - y0).div_ceil(dy) } else { 0 };
        if pw == 0 || ph == 0 {
            continue;
        }
        let row = (pw * bits).div_ceil(8);
        let px = unfilter(raw.get(at..).context("PNG обрезан")?, ph, row, bpp)?;
        at += ph * (row + 1);
        for py in 0..ph {
            let r = &px[py * row..][..row];
            for qx in 0..pw {
                let s = |k| sample(r, qx, k);
                let rgba = match ct {
                    0 => {
                        let v = s(0);
                        let g = to8(v);
                        [g, g, g, if key(0) == Some(v) { 0 } else { 255 }]
                    }
                    2 => {
                        let (r_, g_, b_) = (s(0), s(1), s(2));
                        let clear = key(0) == Some(r_) && key(1) == Some(g_) && key(2) == Some(b_);
                        [to8(r_), to8(g_), to8(b_), if clear { 0 } else { 255 }]
                    }
                    3 => {
                        let i = s(0) as usize;
                        let c = plte.get(i * 3..i * 3 + 3).context("индекс палитры PNG")?;
                        [c[0], c[1], c[2], trns.get(i).copied().unwrap_or(255)]
                    }
                    4 => {
                        let g = to8(s(0));
                        [g, g, g, to8(s(1))]
                    }
                    _ => [to8(s(0)), to8(s(1)), to8(s(2)), to8(s(3))],
                };
                let (x, y) = (x0 + qx * dx, y0 + py * dy);
                out[(y * wu + x) * 4..][..4].copy_from_slice(&rgba);
            }
        }
    }
    Ok((w, h, out))
}

/// PNG RGBA8 без фильтров строк (снимок `--shot`, кадр ролика в тесте).
pub fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    ensure!(rgba.len() == (w as usize) * (h as usize) * 4, "размер PNG {w}x{h}");
    let mut raw = Vec::with_capacity(rgba.len() + h as usize);
    for row in rgba.chunks_exact(w as usize * 4) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [(b"IHDR", ihdr), (b"IDAT", miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6)), (b"IEND", Vec::new())] {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(&data);
        out.extend_from_slice(&crc32(&[kind, &data]).to_be_bytes());
    }
    Ok(out)
}

/// Записать RGBA8: `.tga` — TGA, иначе PNG.
pub fn save(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<()> {
    let tga = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tga"));
    let bytes = if tga { encode_tga(w, h, rgba)? } else { encode_png(w, h, rgba)? };
    std::fs::write(path, bytes).with_context(|| format!("не записать {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32) -> Vec<u8> {
        (0..w * h * 4).map(|i| (i * 37 % 251) as u8).collect()
    }

    #[test]
    fn png_and_tga_roundtrip() {
        for (w, h) in [(1, 1), (3, 2), (17, 9)] {
            let p = picture(w, h);
            assert_eq!(decode_png(&encode_png(w, h, &p).unwrap()).unwrap(), (w, h, p.clone()));
            assert_eq!(decode_tga(&encode_tga(w, h, &p).unwrap()).unwrap(), (w, h, p.clone()));
        }
        // Повторы в RLE TGA.
        let flat = [[9u8, 8, 7, 6]; 300].concat();
        let t = encode_tga(150, 2, &flat).unwrap();
        assert!(t.len() < 100);
        assert_eq!(decode_tga(&t).unwrap().2, flat);
    }

    /// TGA снизу вверх, 24 бит и 16 бит, яркость с альфой — против прежнего `image` побайтно (числа сняты с него).
    #[test]
    fn tga_kinds() {
        let mut t = vec![0u8; 18];
        t[2] = 2;
        t[12] = 2;
        t[14] = 2;
        t[16] = 24;
        t.extend([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]); // нижняя строка, потом верхняя
        assert_eq!(decode_tga(&t).unwrap().2, [9, 8, 7, 255, 12, 11, 10, 255, 3, 2, 1, 255, 6, 5, 4, 255]);
        let mut t = vec![0u8; 18];
        t[2] = 3;
        t[12] = 1;
        t[14] = 1;
        t[16] = 16;
        t[17] = 0x28;
        t.extend([100, 50]);
        assert_eq!(decode_tga(&t).unwrap().2, [100, 100, 100, 50]);
        let mut t = vec![0u8; 18];
        t[2] = 2;
        t[12] = 1;
        t[14] = 1;
        t[16] = 16;
        t[17] = 0x21;
        t.extend(0b1_11111_00000_00001u16.to_le_bytes());
        assert_eq!(decode_tga(&t).unwrap().2, [255, 0, 8, 255]);
        // 32 бит при нуле бит атрибутов — альфа всё равно из четвёртого байта (#46).
        let mut t = vec![0u8; 18];
        t[2] = 2;
        t[12] = 1;
        t[14] = 1;
        t[16] = 32;
        t.extend([1, 2, 3, 77]);
        assert_eq!(decode_tga(&t).unwrap().2, [3, 2, 1, 77]);
    }

    #[test]
    fn bmp_palette_and_bitfields() {
        // 4 бит с палитрой из двух цветов, 3×1, снизу вверх.
        let mut b = vec![0u8; 54];
        b[..2].copy_from_slice(b"BM");
        b[10..14].copy_from_slice(&62u32.to_le_bytes());
        b[14..18].copy_from_slice(&40u32.to_le_bytes());
        b[18..22].copy_from_slice(&3i32.to_le_bytes());
        b[22..26].copy_from_slice(&1i32.to_le_bytes());
        b[28..30].copy_from_slice(&4u16.to_le_bytes());
        b[46..50].copy_from_slice(&2u32.to_le_bytes());
        b.extend([10, 20, 30, 0, 40, 50, 60, 0]);
        b.extend([0x10, 0x10, 0, 0]);
        assert_eq!(decode_bmp(&b).unwrap().2, [60, 50, 40, 255, 30, 20, 10, 255, 60, 50, 40, 255]);
        // 16 бит BI_BITFIELDS 565.
        let mut b = vec![0u8; 66];
        b[..2].copy_from_slice(b"BM");
        b[10..14].copy_from_slice(&66u32.to_le_bytes());
        b[14..18].copy_from_slice(&40u32.to_le_bytes());
        b[18..22].copy_from_slice(&1i32.to_le_bytes());
        b[22..26].copy_from_slice(&1i32.to_le_bytes());
        b[28..30].copy_from_slice(&16u16.to_le_bytes());
        b[30..34].copy_from_slice(&3u32.to_le_bytes());
        b[54..58].copy_from_slice(&0xF800u32.to_le_bytes());
        b[58..62].copy_from_slice(&0x07E0u32.to_le_bytes());
        b[62..66].copy_from_slice(&0x001Fu32.to_le_bytes());
        b.extend(0b10000_100000_00001u16.to_le_bytes());
        b.extend([0, 0]);
        assert_eq!(decode_bmp(&b).unwrap().2, [132, 130, 8, 255]);
    }
}
