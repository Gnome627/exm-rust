//! «Меридиан»: цвет земли общий, освещение — по времени суток и цветам погоды.
use crate::{formats::dds, level::Level, weather::{Weather, AMBIENT, DAY, DIFFUSE, TYPES}};
use anyhow::{ensure, Context, Result};
use glam::Vec3;
use image::{imageops, GrayAlphaImage, GenericImage, GenericImageView, RgbaImage};
use std::{collections::HashMap, path::{Path, PathBuf}, sync::{Arc, OnceLock}};

fn atten(dir: &Path, time: &str) -> PathBuf {
    dir.join(format!("textures/atten{time}00.dds"))
}

/// Только ключ кэша. Один и тот же atten даёт разный свет в ясную погоду и в дождь.
pub(crate) fn key(dir: &Path, weather: &str, time: &str) -> Option<PathBuf> {
    let mut path = atten(dir, time);
    if !path.is_file() {
        return None;
    }
    path.as_mut_os_string().push(format!("#{weather}"));
    Some(path)
}

#[derive(Clone)]
pub(crate) struct Maps {
    dir: PathBuf,
    color: Arc<RgbaImage>,
    // G и B из atten после фильтрации. Один раз на время суток для всех погод и обоих потоков.
    masks: Option<Arc<[OnceLock<GrayAlphaImage>; 4]>>,
    sources: HashMap<PathBuf, (usize, Vec3, Vec3)>,
}

impl Maps {
    pub(crate) fn new(level: &Level) -> Result<Option<Self>> {
        let dir = &level.dir;
        let Some(count) = level.keys.get("DIFF_TEXS_NUM") else { return Ok(None) };
        let Some(weather) = level.keys.get("WEATHERTYPE") else { return Ok(None) };
        let Some(day) = &level.lightmap else { return Ok(None) };
        if key(dir, weather, "day").as_ref() != Some(day) {
            return Ok(None);
        }
        let color = Arc::new(diffuse(dir, count.trim())?);
        let sources = HashMap::from([(day.clone(), (DAY, level.light.diffuse, level.light.ambient))]);
        Ok(Some(Self { dir: dir.clone(), color, sources, masks: Some(Arc::default()) }))
    }

    pub(crate) fn add_weather(&mut self, weather: &Weather, files: &mut Vec<(PathBuf, bool)>) {
        // Единственная погода и так целиком в кэше, промежуточные маски ей больше не нужны.
        if weather.kinds.len() == 1 {
            self.masks = None;
        }
        for (k, kind) in weather.kinds.iter().enumerate() {
            for (i, time) in TYPES.iter().enumerate() {
                if let Some(path) = key(&self.dir, &kind.name, time) {
                    // Заранее готовим все четыре времени стартовой погоды. Остальные используют те же маски.
                    if k != weather.current {
                        files.retain(|(file, _)| file != &path);
                    }
                    self.sources.insert(path, (i, kind.colors[DIFFUSE][i] / 255.0, kind.colors[AMBIENT][i] / 255.0));
                }
            }
        }
    }
}

fn read(path: &Path) -> Result<RgbaImage> {
    let tex = dds::load(path)?;
    ensure!(tex.width == tex.height && tex.faces == 1, "неверный размер {}", path.display());
    RgbaImage::from_raw(tex.width, tex.height, tex.decode_rgba()).context("неверный размер RGBA")
}

fn diffuse(dir: &Path, count: &str) -> Result<RgbaImage> {
    let tile = |x, z| read(&dir.join(format!("textures/diff{x}{z}.dds")));
    let first = tile(0, 0)?;
    if count == "1" {
        return Ok(first);
    }
    ensure!(count == "2", "неизвестный DIFF_TEXS_NUM={count}");
    // Первая цифра — X, вторая — Z. В DDS верхняя строка соответствует северу (+Z).
    join([tile(0, 1)?, tile(1, 1)?, first, tile(1, 0)?])
}

fn join(parts: [RgbaImage; 4]) -> Result<RgbaImage> {
    let size = parts[0].width();
    ensure!(size >= 4 && parts.iter().all(|p| p.dimensions() == (size, size)), "неверный размер частей diff");
    // В файлах есть общая полоса (37–134 пикселя из 1024). Находим её середину по совпадению столбцов.
    let overlap = (1..=size / 4).min_by_key(|&w| {
        let x = w / 2;
        (0..size).map(|y| {
            let a = parts[2][(size - w + x, y)];
            let b = parts[3][(x, y)];
            (0..3).map(|c| a[c].abs_diff(b[c]) as u32).sum::<u32>()
        }).sum::<u32>()
    }).unwrap();
    let side = size - overlap;
    let border = overlap / 2;
    let mut out = RgbaImage::new(2 * side, 2 * side);
    for (i, part) in parts.iter().enumerate() {
        out.copy_from(&*part.view(border, border, side, side), i as u32 % 2 * side, i as u32 / 2 * side)?;
    }
    Ok(out)
}

pub(crate) fn load(maps: Option<&Maps>, path: &Path) -> Result<dds::Texture> {
    let Some(maps) = maps else { return dds::load(path) };
    let Some(&(i, diffuse, ambient)) = maps.sources.get(path) else { return dds::load(path) };
    let temporary = OnceLock::new();
    let slot = maps.masks.as_ref().map_or(&temporary, |m| &m[i]);
    let mask = if let Some(mask) = slot.get() {
        mask
    } else {
        let src = read(&atten(&maps.dir, TYPES[i]))?;
        slot.get_or_init(|| prepare_mask(&src, maps.color.width()))
    };
    Ok(bake(&maps.color, mask, diffuse, ambient))
}

fn prepare_mask(src: &RgbaImage, size: u32) -> GrayAlphaImage {
    let gb = GrayAlphaImage::from_fn(src.width(), src.height(), |x, y| {
        let p = src[(x, y)];
        image::LumaA([p[1], p[2]])
    });
    imageops::resize(&gb, size, size, imageops::FilterType::Triangle)
}

fn bake(color: &RgbaImage, light: &GrayAlphaImage, diffuse: Vec3, ambient: Vec3) -> dds::Texture {
    let size = color.width();
    let mut rgba = color.as_raw().clone();
    // CALCULATE_ATTENUATION_LS из libGlobalLightmap.fx. Множитель 2 уже есть в ground_light.
    for (pixel, mask) in rgba.chunks_exact_mut(4).zip(light.pixels()) {
        let gain = (diffuse * mask[0] as f32 + ambient * mask[1] as f32) / 255.0;
        for c in 0..3 {
            pixel[c] = (pixel[c] as f32 * gain[c] + 0.5) as u8;
        }
    }
    dds::Texture::from_rgba(size, size, rgba)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn overlap_is_not_repeated() {
        let parts = std::array::from_fn(|i| RgbaImage::from_fn(8, 8, |x, y| {
            Rgba([x as u8 + 6 * (i as u8 % 2), y as u8 + 6 * (i as u8 / 2), 0, 255])
        }));
        let color = join(parts).unwrap();
        assert_eq!(color.dimensions(), (12, 12));
        for (x, y, p) in color.enumerate_pixels() {
            assert_eq!((p[0], p[1]), (x as u8 + 1, y as u8 + 1));
        }
    }

    #[test]
    fn ground_uses_green_for_sun_and_blue_for_ambient() {
        let color = RgbaImage::from_pixel(2, 2, Rgba([200, 100, 50, 255]));
        let mask = RgbaImage::from_pixel(1, 1, Rgba([255, 128, 51, 255]));
        let tex = bake(&color, &prepare_mask(&mask, 2), Vec3::X, Vec3::Y);
        assert_eq!(tex.mips[1], [100, 20, 0, 255]);
    }
}
