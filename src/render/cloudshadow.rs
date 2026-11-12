//! Тени от облаков (опция «Графики», №170, просьба пользователя 05.11.2026; у оригинала нет). Небо погоды — одна
//! текстура на куполе (`sky.wgsl`), облака на ней — места светлее и белее голубого фона. Из неё один раз при смене
//! облаков строится карта плотности: уменьшенная, размытая, с повтором по краям; шейдеры кладут её слоем над землёй и
//! берут вдоль солнца (`cloud_light` в `globals.wgsl`). Затемнение снимает часть прямого солнца — как тень объекта, —
//! поэтому в тени объектов (карта теней) облако ничего не добавляет, а на земле его гасит и запечённая тень лайтмапа.

use crate::formats::dds;

/// Сторона карты плотности, точек: у текстур неба 512, облака на куполе — сотни метров, мельче не нужно.
pub const SIDE: u32 = 128;
/// Облако — на сколько «белизна» (наименьший канал) точки выше средней по текстуре, в долях её разброса по текстуре:
/// от `LOW` до `HIGH` — от ясного до полной тени. Абсолютные пороги не годятся: облака бледного `SkyClear1` — всего
/// +0,05…0,1 над средней, у `SkyCloudy` — до +0,25. В долях разброса у текстур `data/weathertexs` тень ложится на
/// 15–25% земли пятнами; у почти чистого `SkyClear3` разброс мал, и его ограничивает `MIN_SPREAD` — тени почти нет.
const LOW: f32 = 0.25;
const HIGH: f32 = 1.5;
const MIN_SPREAD: f32 = 0.035;
/// Радиус размытия, точек карты: край тени облака мягкий (у текстуры неба 512 это 12 её точек).
const BLUR: i32 = 3;

/// Карта плотности облаков текстуры неба: 0 — ясно, 255 — облако; в RGBA с цепочкой мипов, все каналы одинаковы.
pub fn density(sky: &dds::Texture) -> dds::Texture {
    let (w, h) = (sky.width.max(1) as usize, sky.height.max(1) as usize);
    let rgba = sky.decode_rgba();
    let n = SIDE as usize;
    // Белизна — наименьший канал, усреднённый по клеткам карты.
    let mut white = vec![0.0f32; n * n];
    for (i, cell) in white.iter_mut().enumerate() {
        let (cx, cy) = (i % n, i / n);
        let (x0, x1) = (cx * w / n, ((cx + 1) * w / n).max(cx * w / n + 1).min(w));
        let (y0, y1) = (cy * h / n, ((cy + 1) * h / n).max(cy * h / n + 1).min(h));
        let mut sum = 0.0;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = &rgba[(y * w + x) * 4..][..3];
                sum += p[0].min(p[1]).min(p[2]) as f32 / 255.0;
            }
        }
        *cell = sum / ((x1 - x0) * (y1 - y0)) as f32;
    }
    let mean = white.iter().sum::<f32>() / white.len() as f32;
    let spread = (white.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / white.len() as f32).sqrt().max(MIN_SPREAD);
    // Порог от средней находит облака на синем небе, а сплошной слой туч (дождь, гроза) — «средний» везде, и тени не
    // выходило вовсе (№254). Где чистого неба в текстуре нет, плотность — покрытие разбора объёмных облаков
    // (`vclouds::analyze`: у сплошного слоя 0,7…1), с той же долей «небо видно», что и у них.
    // Карта разбора — той же стороны.
    const _: () = assert!(super::vclouds::MAP_SIDE == SIDE);
    let (cover, parsed) = super::vclouds::analyze(sky);
    let cover = &cover.mips[0];
    let raw: Vec<f32> = white
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let spots = smoothstep(LOW, HIGH, (v - mean) / spread);
            let solid = cover[i * 4 + 3] as f32 / 255.0;
            solid + (spots - solid) * parsed.seen
        })
        .collect();
    // Размытие коробкой с повтором по краям — небо повторяется, тень тоже.
    let blurred = blur(&raw, n, BLUR);
    let mut out = Vec::with_capacity(n * n * 4);
    for d in blurred {
        let b = (d.clamp(0.0, 1.0) * 255.0).round() as u8;
        out.extend_from_slice(&[b, b, b, 255]);
    }
    dds::Texture::from_rgba(SIDE, SIDE, out)
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Размытие коробкой `2r+1` по строкам и столбцам с повтором по краям.
fn blur(src: &[f32], n: usize, r: i32) -> Vec<f32> {
    let k = (2 * r + 1) as f32;
    let wrap = |i: i32| i.rem_euclid(n as i32) as usize;
    let mut rows = vec![0.0; n * n];
    for y in 0..n {
        for x in 0..n {
            rows[y * n + x] = (-r..=r).map(|d| src[y * n + wrap(x as i32 + d)]).sum::<f32>() / k;
        }
    }
    let mut out = vec![0.0; n * n];
    for y in 0..n {
        for x in 0..n {
            out[y * n + x] = (-r..=r).map(|d| rows[wrap(y as i32 + d) * n + x]).sum::<f32>() / k;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Голубое небо с белым пятном: под пятном — облако, на голубом — ясно; карта повторяется по краям.
    #[test]
    fn white_patch_is_cloud() {
        let side = 256u32;
        let mut rgba = Vec::new();
        for y in 0..side {
            for x in 0..side {
                let patch = (100..140).contains(&x) && (60..100).contains(&y);
                // Пятно у правого края заходит за него — после размытия оно видно и у левого.
                let edge = x >= 250 && (180..220).contains(&y);
                rgba.extend_from_slice(if patch || edge { &[235, 240, 250, 255] } else { &[80, 130, 200, 255] });
            }
        }
        let d = density(&dds::Texture::from_rgba(side, side, rgba));
        let px = |x: u32, y: u32| d.mips[0][((y * SIDE + x) * 4) as usize];
        // Пятно 100..140, 60..100 исходной — 50..70, 30..50 карты.
        assert!(px(60, 40) > 240, "середина облака: {}", px(60, 40));
        assert!(px(10, 10) < 5, "ясное небо: {}", px(10, 10));
        assert!(px(0, 100) > 20, "облако за правым краем видно слева: {}", px(0, 100));
        // Ровное небо без облаков — ясно везде.
        let flat = density(&dds::Texture::from_rgba(16, 16, [90u8, 140, 210, 255].repeat(256)));
        assert!(flat.mips[0].chunks_exact(4).all(|p| p[0] == 0));
    }
}
