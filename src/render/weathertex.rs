//! Текстуры погод карты заранее (№330, пользователь 21.11.2026: «смена погоды с просадкой кадров»). Смена погоды и
//! времени суток читала лайтмап, небо и звёзды с диска прямо в кадре, а новое небо ещё и разбиралось на карты облаков
//! (`vclouds::analyze`, ~8 мс) — дважды за смену погоды (в начале и в конце перехода). Теперь при первой погоде карты
//! все её лайтмапы и небеса читаются и разбираются в потоке чтения (`loader::spawn`), а смена берёт готовое. Не готово
//! (снимок сразу после загрузки) — как раньше, в кадре: картинка от этого не зависит.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::{cloudshadow, loader, vclouds};
use crate::formats::dds;
use crate::meridian::lightmap;

/// Прочитанная текстура погоды; у неба — и обе карты облаков (`cloud_map`: объёмные и плотность теней).
pub struct Prepared {
    pub tex: Arc<dds::Texture>,
    pub clouds: Option<(dds::Texture, vclouds::Sky)>,
    pub density: Option<dds::Texture>,
}

#[derive(Default)]
pub struct WeatherTextures {
    pub(super) maps: Option<lightmap::Maps>,
    ready: Arc<Mutex<HashMap<PathBuf, Arc<Prepared>>>>,
    asked: bool,
}

impl WeatherTextures {
    pub fn new(level: &crate::level::Level) -> anyhow::Result<Self> {
        Ok(Self { maps: lightmap::Maps::new(level)?, ..Self::default() })
    }

    pub fn load(&self, path: &Path) -> anyhow::Result<dds::Texture> {
        lightmap::load(self.maps.as_ref(), path)
    }

    /// Прочитать заранее (раз на карту): `(путь, небо ли)`.
    pub fn prepare(&mut self, mut files: Vec<(PathBuf, bool)>, weather: &crate::weather::Weather) {
        if std::mem::replace(&mut self.asked, true) {
            return;
        }
        let ready = self.ready.clone();
        if let Some(maps) = &mut self.maps {
            maps.add_weather(weather, &mut files);
        }
        let maps = self.maps.clone();
        loader::spawn(move || {
            let mut seen = std::collections::HashSet::new();
            for (path, sky) in files {
                if !seen.insert(path.clone()) {
                    continue;
                }
                let Ok(tex) = lightmap::load(maps.as_ref(), &path) else { continue };
                let (clouds, density) = if sky { (Some(vclouds::analyze(&tex)), Some(cloudshadow::density(&tex))) } else { (None, None) };
                ready.lock().unwrap().insert(path, Arc::new(Prepared { tex: Arc::new(tex), clouds, density }));
            }
        });
    }

    /// Готовое, если уже прочитано.
    pub fn get(&self, path: &Path) -> Option<Arc<Prepared>> {
        if let Some(tex) = self.maps.as_ref().and_then(|maps| maps.ready(path)) {
            return Some(Arc::new(Prepared { tex, clouds: None, density: None }));
        }
        self.ready.lock().unwrap().get(path).cloned()
    }
}
