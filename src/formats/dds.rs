//! Текстуры игры: DDS (DXT1/3/5 и несжатые) и TGA.
//!
//! Сжатые блоки отдаются видеокарте как есть, вместе с мипами из файла. Распаковка в RGBA
//! нужна только там, где текстуры разного формата надо свести в один массив (тайлы).

use anyhow::{bail, ensure, Context, Result};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Bc1,
    Bc2,
    Bc3,
    Rgba8,
}

pub struct Texture {
    pub width: u32,
    pub height: u32,
    pub format: Format,
    /// Граней: 1, у кубической карты (`DDSCAPS2_CUBEMAP`) — 6.
    pub faces: u32,
    /// Уровни от крупного к мелкому; у кубической карты — грань за гранью (+X, −X, +Y, −Y, +Z, −Z), в каждой все уровни.
    pub mips: Vec<Vec<u8>>,
}

pub fn load(path: &Path) -> Result<Texture> {
    crate::perf::file(crate::perf::Disk::Texture, path, || load_now(path))
}

fn load_now(path: &Path) -> Result<Texture> {
    let bytes = std::fs::read(path).with_context(|| format!("не открыть {}", path.display()))?;
    if bytes.starts_with(b"DDS ") {
        parse_dds(&bytes).with_context(|| format!("DDS {}", path.display()))
    } else if bytes.starts_with(b"BM") {
        parse_bmp(&bytes).with_context(|| format!("BMP {}", path.display()))
    } else {
        // У TGA нет сигнатуры: формат по расширению, а файл без узнаваемой сигнатуры — тоже TGA. D3DX оригинала
        // (`D3DXCreateTextureFromFile`) смотрит на содержимое, не на расширение: карты нормалей r2_man
        // (`maska01b.dds`, `maska03b.dds`, `respirator01b.dds`) — TGA под именем .dds. Без них блик и отражение
        // брались из белой заглушки в полную силу — противогазы блестели целиком.
        let tga = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tga"));
        let img = if tga { image::load_from_memory_with_format(&bytes, image::ImageFormat::Tga) } else { image::load_from_memory(&bytes) }
            .or_else(|e| image::load_from_memory_with_format(&bytes, image::ImageFormat::Tga).map_err(|_| e))
            .with_context(|| format!("текстура {}", path.display()))?
            .into_rgba8();
        Ok(Texture::from_rgba(img.width(), img.height(), img.into_raw()))
    }
}

/// Размеры текстуры по заголовку файла (DDS, TGA, BMP), без чтения картинки; иной формат — чтением целиком.
pub fn dims(path: &Path) -> Option<(u32, u32)> {
    crate::perf::file(crate::perf::Disk::Texture, path, || {
        use std::io::Read;
        let mut head = [0u8; 32];
        let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
        let head = &head[..n];
        let u16_at = |o: usize| head.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32);
        if head.starts_with(b"DDS ") && n >= 20 {
            return Some((u32_at(head, 16), u32_at(head, 12)));
        }
        if head.starts_with(b"BM") && n >= 26 {
            return Some((u32_at(head, 18), (u32_at(head, 22) as i32).unsigned_abs()));
        }
        let tga = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tga"));
        if tga && n >= 16 {
            return Some((u16_at(12)?, u16_at(14)?));
        }
        load_now(path).ok().map(|t| (t.width, t.height))
    })
}

/// D3DX оригинала сохраняет четвёртый байт 32-битных BI_RGB как альфу (`rock2.bmp`, #46).
/// Обычный BMP-декодер `image` считает его заполнением и заменяет на 255. Цвет, размеры и
/// остальные виды BMP читает библиотека; здесь возвращаем только потерянную альфу BI_RGB32.
fn parse_bmp(bytes: &[u8]) -> Result<Texture> {
    let mut img = image::load_from_memory_with_format(bytes, image::ImageFormat::Bmp)?.into_rgba8();
    if bytes.len() >= 54 && u32_at(bytes, 14) >= 40
        && u16::from_le_bytes([bytes[28], bytes[29]]) == 32 && u32_at(bytes, 30) == 0 {
        let offset = u32_at(bytes, 10) as usize;
        let stride = img.width() as usize * 4;
        let size = stride.checked_mul(img.height() as usize).context("размер BMP")?;
        let end = offset.checked_add(size).context("смещение BMP")?;
        ensure!(end <= bytes.len(), "BMP обрезан");
        let top_down = (u32_at(bytes, 22) as i32) < 0;
        let height = img.height() as usize;
        let pixels: &mut [u8] = img.as_mut();
        for (y, row) in pixels.chunks_exact_mut(stride).enumerate() {
            let src_y = if top_down { y } else { height - 1 - y };
            let src = &bytes[offset + src_y * stride..][..stride];
            for (pixel, bgra) in row.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                pixel[3] = bgra[3];
            }
        }
    }
    Ok(Texture::from_rgba(img.width(), img.height(), img.into_raw()))
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

pub fn parse_dds(b: &[u8]) -> Result<Texture> {
    ensure!(b.len() >= 128 && &b[..4] == b"DDS ", "не DDS");
    let height = u32_at(b, 12);
    let width = u32_at(b, 16);
    let mip_count = u32_at(b, 28).max(1);
    let pf_flags = u32_at(b, 80);
    let fourcc = &b[84..88];
    let faces = if u32_at(b, 112) & 0x200 != 0 { 6 } else { 1 };
    ensure!(width > 0 && height > 0 && width <= 8192 && height <= 8192, "размер {width}x{height}");
    let body = &b[128..];

    if pf_flags & 0x4 != 0 {
        let (format, block) = match fourcc {
            b"DXT1" => (Format::Bc1, 8),
            b"DXT2" | b"DXT3" => (Format::Bc2, 16),
            b"DXT4" | b"DXT5" => (Format::Bc3, 16),
            _ => bail!("неизвестный fourCC {:?}", String::from_utf8_lossy(fourcc)),
        };
        let mut mips = Vec::new();
        let mut pos = 0usize;
        let mut levels = 0;
        for face in 0..faces {
            let (mut w, mut h) = (width, height);
            let mut n = 0;
            for _ in 0..mip_count {
                let size = (w.div_ceil(4) * h.div_ceil(4)) as usize * block;
                if pos + size > body.len() {
                    break;
                }
                mips.push(body[pos..pos + size].to_vec());
                pos += size;
                n += 1;
                if w == 1 && h == 1 {
                    break;
                }
                w = (w / 2).max(1);
                h = (h / 2).max(1);
            }
            ensure!(face == 0 || n == levels, "грань {face} обрезана");
            levels = n;
        }
        ensure!(!mips.is_empty(), "файл обрезан");
        let tex = Texture { width, height, format, faces, mips };
        ensure!(faces == 1 || (width % 4 == 0 && height % 4 == 0), "кубическая карта {width}x{height}");
        // Видеокарта принимает сжатую текстуру только с размерами, кратными четырём.
        if width % 4 != 0 || height % 4 != 0 {
            return Ok(Texture::from_rgba(width, height, tex.decode_rgba()));
        }
        return Ok(tex);
    }

    // Несжатый: раскладка каналов задана масками.
    let bits = u32_at(b, 88);
    let masks = [u32_at(b, 92), u32_at(b, 96), u32_at(b, 100), u32_at(b, 104)];
    ensure!(matches!(bits, 8 | 16 | 24 | 32), "несжатый DDS с {bits} бит на пиксель");
    let bpp = (bits / 8) as usize;
    let count = (width * height) as usize;
    ensure!(body.len() >= count * bpp, "файл обрезан");
    let has_alpha = pf_flags & 0x1 != 0 && masks[3] != 0;
    let luminance = pf_flags & 0x20000 != 0 || (masks[1] == 0 && masks[2] == 0);
    let mut rgba = Vec::with_capacity(count * 4);
    for px in body[..count * bpp].chunks_exact(bpp) {
        let mut v = 0u32;
        for (i, &byte) in px.iter().enumerate() {
            v |= (byte as u32) << (8 * i);
        }
        let r = channel(v, masks[0]);
        let (g, bl) = if luminance { (r, r) } else { (channel(v, masks[1]), channel(v, masks[2])) };
        let a = if has_alpha { channel(v, masks[3]) } else { 255 };
        rgba.extend_from_slice(&[r, g, bl, a]);
    }
    Ok(Texture::from_rgba(width, height, rgba))
}

/// Достать канал по маске и растянуть до 8 бит.
fn channel(v: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max = mask >> shift;
    (((v & mask) >> shift) * 255 / max) as u8
}

impl Texture {
    /// Есть ли прозрачность в текстуре. DXT1 хранит её индексом 3 в трёхцветном блоке;
    /// сам формат BC1 не означает ни непрозрачность, ни наличие прозрачных пикселей (#46).
    pub fn has_alpha(&self) -> bool {
        match self.format {
            Format::Bc1 => self.mips[0].chunks_exact(8).enumerate().any(|(i, block)| {
                let c0 = u16::from_le_bytes([block[0], block[1]]);
                let c1 = u16::from_le_bytes([block[2], block[3]]);
                if c0 > c1 { return false; }
                let indices = u32::from_le_bytes(block[4..8].try_into().unwrap());
                let columns = self.width.div_ceil(4) as usize;
                (0..16).any(|k| {
                    i % columns * 4 + k % 4 < self.width as usize
                        && i / columns * 4 + k / 4 < self.height as usize
                        && (indices >> (2 * k)) & 3 == 3
                })
            }),
            Format::Bc2 | Format::Bc3 => true,
            Format::Rgba8 => self.mips[0].chunks_exact(4).any(|p| p[3] < 250),
        }
    }

    /// Несжатая текстура с полной цепочкой мипов.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Self {
        Self { width, height, format: Format::Rgba8, faces: 1, mips: build_mips(width, height, rgba) }
    }

    /// Верхний уровень в RGBA8.
    pub fn decode_rgba(&self) -> Vec<u8> {
        let (w, h) = (self.width as usize, self.height as usize);
        let src = &self.mips[0];
        if self.format == Format::Rgba8 {
            return src.clone();
        }
        let block = if self.format == Format::Bc1 { 8 } else { 16 };
        let mut out = vec![0u8; w * h * 4];
        let mut px = [[0u8; 4]; 16];
        for (i, data) in src.chunks_exact(block).enumerate() {
            let (bx, by) = (i % w.div_ceil(4), i / w.div_ceil(4));
            match self.format {
                Format::Bc1 => decode_color(data, true, &mut px),
                Format::Bc2 => {
                    decode_color(&data[8..], false, &mut px);
                    for (k, p) in px.iter_mut().enumerate() {
                        p[3] = ((data[k / 2] >> (4 * (k % 2))) & 0xF) * 17;
                    }
                }
                _ => {
                    decode_color(&data[8..], false, &mut px);
                    decode_alpha(data, &mut px);
                }
            }
            for (k, p) in px.iter().enumerate() {
                let (x, y) = (bx * 4 + k % 4, by * 4 + k / 4);
                if x < w && y < h {
                    out[(y * w + x) * 4..][..4].copy_from_slice(p);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bc1_alpha_depends_on_palette_and_used_indices() {
        let texture = |c0: u16, c1: u16, indices: u32| {
            let mut block = Vec::new();
            block.extend_from_slice(&c0.to_le_bytes());
            block.extend_from_slice(&c1.to_le_bytes());
            block.extend_from_slice(&indices.to_le_bytes());
            Texture { width: 4, height: 4, format: Format::Bc1, faces: 1, mips: vec![block] }
        };
        // Индекс 3 — цвет в четырёхцветном блоке, прозрачность в трёхцветном.
        for (c0, c1, indices, alpha) in [(1, 0, u32::MAX, false), (0, 1, 0, false),
            (0, 1, 3, true), (0, 0, 3 << 30, true)] {
            let tex = texture(c0, c1, indices);
            assert_eq!(tex.has_alpha(), alpha);
            assert_eq!(tex.decode_rgba().chunks_exact(4).any(|p| p[3] == 0), alpha);
        }
        // Заполнение блока за границей маленького мипа не относится к изображению.
        let mut tex = texture(0, 1, 3 << 30);
        tex.width = 1;
        tex.height = 1;
        assert!(!tex.has_alpha());
        tex.mips[0][4] = 3;
        assert!(tex.has_alpha());
        // Прозрачность может находиться не в первом блоке.
        let mut tex = texture(0, 1, 0);
        tex.width = 8;
        tex.mips[0].extend(texture(0, 1, 3).mips.remove(0));
        assert!(tex.has_alpha());
    }

    #[test]
    fn bmp_rgb32_keeps_alpha_and_row_order() {
        for height in [2i32, -2] {
            // Отступ перед пикселями и оба порядка строк; альфа 0, полупрозрачная и 255.
            let mut bytes = vec![0u8; 70];
            bytes[..2].copy_from_slice(b"BM");
            bytes[2..6].copy_from_slice(&86u32.to_le_bytes());
            bytes[10..14].copy_from_slice(&70u32.to_le_bytes());
            bytes[14..18].copy_from_slice(&40u32.to_le_bytes());
            bytes[18..22].copy_from_slice(&2i32.to_le_bytes());
            bytes[22..26].copy_from_slice(&height.to_le_bytes());
            bytes[26..28].copy_from_slice(&1u16.to_le_bytes());
            bytes[28..30].copy_from_slice(&32u16.to_le_bytes());
            let top = [3, 2, 1, 0, 6, 5, 4, 64];
            let bottom = [9, 8, 7, 128, 12, 11, 10, 255];
            if height < 0 { bytes.extend(top); bytes.extend(bottom); }
            else { bytes.extend(bottom); bytes.extend(top); }
            let tex = parse_bmp(&bytes).expect("BI_RGB32");
            assert_eq!(tex.decode_rgba(), [1, 2, 3, 0, 4, 5, 6, 64, 7, 8, 9, 128, 10, 11, 12, 255]);
            assert!(tex.has_alpha());
            bytes.truncate(85);
            assert!(parse_bmp(&bytes).is_err(), "обрезанный BMP не принимается");
        }
    }

    /// Размеры по заголовку (`dims`, `Ui::texture_size`) — те же, что у прочитанной текстуры, у всех картинок интерфейса.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn header_dims_match_loaded() {
        let root = crate::test_snapshot();
        let mut stack = vec![root.join("data/if"), root.join("data/cursors")];
        let mut checked = 0;
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                if !matches!(ext.as_str(), "dds" | "tga" | "bmp") {
                    continue;
                }
                if let Ok(t) = load(&p) {
                    assert_eq!(dims(&p), Some((t.width, t.height)), "{}", p.display());
                    checked += 1;
                }
            }
        }
        assert!(checked > 500, "проверено {checked}");
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn game_textures_keep_alpha() {
        let game = crate::game::Game::open(crate::test_snapshot()).expect("игра");
        let tex = load(&game.resolve("data/models/textures/nature/region1/seedbed.dds")).expect("текстура грядок");
        assert_eq!(tex.format, Format::Bc1);
        assert!(tex.has_alpha(), "#46: грядки требуют альфа-теста");
        // Альфа TGA частиц уже читается, даже при нуле бит атрибутов в заголовке.
        // Исправление DXT1 не должно менять этот путь.
        for name in ["exp10", "exp11"] {
            let tex = load(&game.resolve(&format!("data/fx/exp/{name}.tga"))).unwrap();
            assert!(tex.has_alpha(), "#46: альфа частиц {name}");
        }
        let rock = load(&game.resolve("data/fx/rock/rock2.bmp")).expect("камешки просёлка");
        assert!(rock.has_alpha(), "#46: BMP дорожных частиц теряет альфу");
    }
}

fn rgb565(c: u16) -> [u8; 4] {
    let (r, g, b) = ((c >> 11) & 31, (c >> 5) & 63, c & 31);
    [((r * 527 + 23) >> 6) as u8, ((g * 259 + 33) >> 6) as u8, ((b * 527 + 23) >> 6) as u8, 255]
}

fn decode_color(d: &[u8], allow_punch: bool, out: &mut [[u8; 4]; 16]) {
    let c0 = u16::from_le_bytes([d[0], d[1]]);
    let c1 = u16::from_le_bytes([d[2], d[3]]);
    let (a, b) = (rgb565(c0), rgb565(c1));
    let mix = |wa: u16, wb: u16, div: u16| {
        let mut c = [0u8; 4];
        for i in 0..3 {
            c[i] = ((a[i] as u16 * wa + b[i] as u16 * wb) / div) as u8;
        }
        c[3] = 255;
        c
    };
    let palette = if c0 > c1 || !allow_punch {
        [a, b, mix(2, 1, 3), mix(1, 2, 3)]
    } else {
        [a, b, mix(1, 1, 2), [0, 0, 0, 0]]
    };
    let bits = u32::from_le_bytes([d[4], d[5], d[6], d[7]]);
    for (k, p) in out.iter_mut().enumerate() {
        *p = palette[((bits >> (2 * k)) & 3) as usize];
    }
}

fn decode_alpha(d: &[u8], out: &mut [[u8; 4]; 16]) {
    let (a0, a1) = (d[0] as u32, d[1] as u32);
    let mut table = [a0, a1, 0, 0, 0, 0, 0, 0];
    if a0 > a1 {
        for i in 1..7 {
            table[i + 1] = ((7 - i as u32) * a0 + i as u32 * a1) / 7;
        }
    } else {
        for i in 1..5 {
            table[i + 1] = ((5 - i as u32) * a0 + i as u32 * a1) / 5;
        }
        table[7] = 255;
    }
    let mut bits = 0u64;
    for i in 0..6 {
        bits |= (d[2 + i] as u64) << (8 * i);
    }
    for (k, p) in out.iter_mut().enumerate() {
        p[3] = table[((bits >> (3 * k)) & 7) as usize] as u8;
    }
}

/// Цепочка мипов усреднением 2x2.
pub fn build_mips(width: u32, height: u32, rgba: Vec<u8>) -> Vec<Vec<u8>> {
    let mut mips = vec![rgba];
    let (mut w, mut h) = (width as usize, height as usize);
    while w > 1 || h > 1 {
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let src = mips.last().unwrap();
        let mut dst = vec![0u8; nw * nh * 4];
        for y in 0..nh {
            for x in 0..nw {
                let (x0, y0) = ((x * 2).min(w - 1), (y * 2).min(h - 1));
                let (x1, y1) = ((x * 2 + 1).min(w - 1), (y * 2 + 1).min(h - 1));
                for c in 0..4 {
                    let s = src[(y0 * w + x0) * 4 + c] as u32
                        + src[(y0 * w + x1) * 4 + c] as u32
                        + src[(y1 * w + x0) * 4 + c] as u32
                        + src[(y1 * w + x1) * 4 + c] as u32;
                    dst[(y * nw + x) * 4 + c] = ((s + 2) / 4) as u8;
                }
            }
        }
        mips.push(dst);
        w = nw;
        h = nh;
    }
    mips
}

/// Привести RGBA к квадрату `size` ближайшим соседом — тайлы бывают 256 и 512.
pub fn resize_rgba(src: &[u8], w: u32, h: u32, size: u32) -> Vec<u8> {
    if w == size && h == size {
        return src.to_vec();
    }
    let mut out = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let (sx, sy) = ((x * w / size) as usize, (y * h / size) as usize);
            let s = (sy * w as usize + sx) * 4;
            let d = ((y * size + x) * 4) as usize;
            out[d..d + 4].copy_from_slice(&src[s..s + 4]);
        }
    }
    out
}
