//! Трава: `grass.xml` — вопреки расширению двоичный контейнер `ecbnt` (тип `Grass`) со всеми
//! кустиками карты поимённо. Формат снят в vibemapper и сходится на всех картах байт в байт.

use crate::formats::tagged::Tagged;
use crate::game::Game;
use crate::level::Terrain;
use anyhow::{Context, Result};
use glam::{Mat4, Quat, Vec3};
use std::path::{Path, PathBuf};

pub struct GrassKind {
    /// Файл модели кустика.
    pub model: PathBuf,
    /// Матрицы кустиков: поворот вокруг Y, равномерный масштаб, позиция.
    pub instances: Vec<[f32; 16]>,
}

/// Высота кустика в файле местами не та (ошибка карт оригинала: на r1m1 776 кустиков висят выше полуметра, до 4 м,
/// тысячи утоплены) — низ ставится на нарисованную поверхность рельефа под ним.
pub fn load(game: &Game, path: &Path, terrain: &Terrain) -> Result<Vec<GrassKind>> {
    let bytes = std::fs::read(path).with_context(|| format!("не открыть {}", path.display()))?;
    let file = Tagged::parse(&bytes).with_context(|| format!("{}", path.display()))?;
    // В версии 1 (отладочные карты) у кустика нет размера.
    let has_size = file.version() >= 2;

    let mut header = file.require(1)?;
    let model_count = header.u32()? as usize;
    let cell_count = header.u32()? as usize;

    let names = file.require(2)?;
    let mut kinds: Vec<GrassKind> = names
        .rest()
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .take(model_count)
        .map(|s| {
            // В путях записано `.sam`, на диске лежат скомпилированные `.gam`.
            let name = String::from_utf8_lossy(s).replace('\\', "/");
            let mut model = game.root.join(name);
            if model.extension().is_some_and(|e| e.eq_ignore_ascii_case("sam")) {
                model.set_extension("gam");
            }
            GrassKind { model, instances: Vec::new() }
        })
        .collect();

    let mut r = file.require(3)?;
    for _ in 0..cell_count {
        let _cell = r.u32()?;
        let groups = r.u32()?;
        r.u32()?;
        for _ in 0..groups {
            let kind = r.u32()? as usize;
            let count = r.u32()? as usize;
            for _ in 0..count {
                let mut pos = Vec3::from(r.vec3()?);
                pos.y = terrain.surface(pos.x, pos.z);
                let size = if has_size { r.f32()? } else { 1.0 };
                let (dx, dz) = (r.f32()?, r.f32()?);
                if let Some(k) = kinds.get_mut(kind) {
                    let m = Mat4::from_scale_rotation_translation(Vec3::splat(size), Quat::from_rotation_y(dx.atan2(dz)), pos);
                    k.instances.push(m.to_cols_array());
                }
            }
        }
    }
    kinds.retain(|k| !k.instances.is_empty());
    Ok(kinds)
}
