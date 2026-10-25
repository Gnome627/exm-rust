//! Опции графики движка: то, что окно видео (`VideoOptionsWnd`) действительно меняет в картинке. Опций оригинала
//! (качество графики, воды, травы, теней, фильтрация, свечение, сглаживание, дальность) здесь нет: движок их не
//! делает, и окно их не показывает.
//!
//! Опция — строка таблицы [`CHOICES`]: подпись, имена значений, ключ записи в `exm_profile/config.xml`, чтение и
//! запись поля. Окно видео строит строки по таблице, настройки пишут и читают по ней же, рендер берёт готовую
//! [`Graphics`] целиком (`Renderer::graphics`) — новая опция добавляется строкой таблицы, полем здесь и местом в
//! рендере, которое её исполняет, без правок меню и настроек.

/// Освещение моделей мира.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lighting {
    /// Как у оригинала: солнце и общий свет погоды, земля под моделью не влияет.
    Original,
    /// «Ground Ambient» в окне. Модели подкрашены лайтмапом земли под собой: в тени деревьев и построек, запечённой в лайтмап, машина
    /// темнеет, на открытом месте берёт оттенок земли — отражённый от земли свет (по-английски «ground bounce»,
    /// в таком виде — «lightmap-based ambient»).
    Enhanced,
}

/// Отражения на блестящих моделях (машины, стёкла, металл) и на воде.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reflections {
    /// Как у оригинала: кубическая карта материала (`texCUBE` шаблона CR, `lerp(color, Cubemap, Reflection)`);
    /// вода — цвет неба погоды.
    Cubemap,
    /// Лёгкое: вместо неподвижной кубической карты — небо и земля погоды (цвет неба, туман у горизонта, лайтмап
    /// снизу). Меняется с временем суток — ночью машина не отражает дневное небо; выборок не больше, чем у кубической.
    Sky,
    /// Отражения в экранном пространстве (screen space reflections): луч отражения идёт по глубине прошлого кадра
    /// и берёт его цвет. Мимо экрана, в небо и за спину камеры — кубическая карта, как у оригинала.
    Ssr,
}

/// Источники света: фонари на столбах (`LightObj`, включаются, когда погода гасит тени) и фары машин (прожектор
/// `SgProjectorNode` на `LP_PROJECTOR`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lights {
    /// Как у оригинала (`LightsServer`, `ProjectorsServer`, шейдеры `lslight.fx`, `objectlight.fx`, `objectprojector.fx`):
    /// освещённое светлеет до двух раз (смешивание `DESTCOLOR, ONE`: кадр × (1 + свет)), сквозь препятствия, без теней.
    Original,
    /// Свет ложится на цвет поверхности (текстура × свет) с затуханием по расстоянию, а предметы на его пути отбрасывают
    /// тень: у фонаря — кубическая карта теней на шесть граней, у фары — карта по её конусу.
    Improved,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Graphics {
    pub lighting: Lighting,
    pub reflections: Reflections,
    pub lights: Lights,
    /// Солнце на небе: диск и ореол, за облаками тускнеет.
    pub sun: bool,
    /// Яркость 0…1, середина — без изменений (`gammaGamma` из `config.cfg`).
    pub brightness: f32,
}

impl Default for Graphics {
    fn default() -> Self {
        Graphics { lighting: Lighting::Original, reflections: Reflections::Cubemap, lights: Lights::Original, sun: true, brightness: 0.5 }
    }
}

/// Опция списком в окне видео.
pub struct Choice {
    /// Ключ в `exm_profile/config.xml`.
    pub key: &'static str,
    pub label: &'static str,
    pub values: &'static [&'static str],
    pub get: fn(&Graphics) -> usize,
    pub set: fn(&mut Graphics, usize),
}

pub const CHOICES: &[Choice] = &[
    Choice {
        key: "exm_lighting",
        label: "Освещение",
        values: &["Оригинальное", "Ground Ambient"],
        get: |g| (g.lighting == Lighting::Enhanced) as usize,
        set: |g, i| g.lighting = if i == 1 { Lighting::Enhanced } else { Lighting::Original },
    },
    Choice { key: "exm_sun", label: "Солнце", values: &["Выкл", "Вкл"], get: |g| g.sun as usize, set: |g, i| g.sun = i == 1 },
    Choice {
        key: "exm_reflections",
        label: "Отражения",
        values: &["Cubemap", "Небо", "SSR"],
        get: |g| g.reflections as usize,
        set: |g, i| {
            g.reflections = match i {
                1 => Reflections::Sky,
                2 => Reflections::Ssr,
                _ => Reflections::Cubemap,
            }
        },
    },
    Choice {
        key: "exm_lights",
        label: "Источники света",
        values: &["Оригинальные", "Улучшенные"],
        get: |g| (g.lights == Lights::Improved) as usize,
        set: |g, i| g.lights = if i == 1 { Lights::Improved } else { Lights::Original },
    },
];

impl Graphics {
    /// Показатель степени яркости: `цвет^(1/гамма)`; середина ползунка — 1, края — 0,6 и 1,6.
    pub fn gamma(&self) -> f32 {
        1.6f32.powf((self.brightness.clamp(0.0, 1.0) - 0.5) * 2.0)
    }

    /// Одна запись настроек; `false` — ключ не графики.
    pub fn apply_param(&mut self, key: &str, v: &str) -> bool {
        if key == "gammaGamma" {
            if let Ok(x) = v.trim_end_matches(['f', 'F']).parse::<f32>() {
                self.brightness = x.clamp(0.0, 1.0);
            }
            return true;
        }
        let Some(c) = CHOICES.iter().find(|c| c.key == key) else { return false };
        if let Ok(i) = v.parse::<usize>() {
            (c.set)(self, i.min(c.values.len() - 1));
        }
        true
    }

    /// Атрибуты записи: яркость и опции таблицы, по строке с табуляцией на атрибут.
    pub fn attrs(&self) -> String {
        let mut s = format!("\n\tgammaGamma=\"{:.2}\"", self.brightness);
        for c in CHOICES {
            s += &format!("\n\t{}=\"{}\"", c.key, (c.get)(self));
        }
        s
    }

    /// Опции строкой `ключ=значение,…` (`--gfx` прогона): ключи таблицы без `exm_` или `brightness`.
    pub fn apply_str(&mut self, s: &str) {
        for part in s.split(',') {
            let Some((k, v)) = part.split_once('=') else { continue };
            let k = k.trim();
            let key = if k == "brightness" { "gammaGamma".to_string() } else { format!("exm_{k}") };
            if !self.apply_param(&key, v.trim()) {
                eprintln!("--gfx: нет опции {k}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_str() {
        let mut g = Graphics::default();
        g.apply_str("lighting=1,sun=0,brightness=0.7,reflections=2,lights=1");
        assert_eq!((g.lighting, g.sun, g.reflections, g.lights), (Lighting::Enhanced, false, Reflections::Ssr, Lights::Improved));
        assert!((g.brightness - 0.7).abs() < 1e-6);
        let mut back = Graphics::default();
        for line in g.attrs().lines().filter(|l| !l.is_empty()) {
            let (k, v) = line.trim().split_once('=').unwrap();
            assert!(back.apply_param(k, v.trim_matches('"')));
        }
        assert_eq!(back, g);
        assert!((Graphics::default().gamma() - 1.0).abs() < 1e-6);
    }
}
