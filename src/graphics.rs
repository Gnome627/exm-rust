//! Опции графики движка: то, что окно видео (`VideoOptionsWnd`) действительно меняет в картинке. Опций оригинала
//! (качество графики, воды, травы, теней, фильтрация, свечение, дальность) здесь нет: движок их не делает, и окно их
//! не показывает. Сглаживание — своё: MSAA с выбором числа выборок.
//!
//! Опция — строка таблицы [`CHOICES`]: подпись, имена значений, ключ записи в `data/exm_config.xml`, чтение и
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
    /// «Динамические» (№208, решение пользователя 10.11.2026): SSR, а на его промахах — не неподвижная кубическая
    /// карта уровня, а живая — сцена вокруг машины игрока, перерисовываемая по граням каждый кадр (`render/envcube.rs`).
    Dynamic,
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
    /// Отдельный луч и карта теней для каждой фары модели.
    Ultra,
}

/// Туман (№124, решение пользователя 03.11.2026; у оригинала — только линейный).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fog {
    /// Как у оригинала: линейный по глубине вдоль взгляда от начала до конца тумана погоды (`VertexFog`).
    Original,
    /// «Высокое»: два высотных слоя, с плавным подъёмом и усилением рассеяния при низком солнце.
    Volumetric,
    /// «Ультра» (№210, решение пользователя 10.11.2026; до №211 — «Объёмный+»): тот же туман сеткой воздуха по пирамиде камеры
    /// (`render/froxel.rs`) — с клочьями дымки по ветру, тенями в сиянии солнца и светом фар и фонарей в
    /// воздухе.
    Froxel,
}

/// «Качество теней» (`exm_shadow_quality`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShadowQuality {
    Medium,
    High,
    #[default]
    Ultra,
}

/// «Качество травы» (`exm_grass_quality`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GrassQuality {
    Low,
    Medium,
    #[default]
    High,
    Ultra,
}

impl GrassQuality {
    pub fn distance(self) -> f32 {
        // №493: 150 м — стандартная дальность g_grassDrawDist в оригинале.
        if self == Self::Low { 150.0 } else { 260.0 }
    }
}

/// «Качество воды» (`exm_water`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Water {
    /// Как у оригинала: две карты нормалей, полупрозрачная поверхность (`waterTest_ps20`).
    Original,
    /// Улучшенная в стиле оригинала: прозрачность и преломление по глубине, волны сеткой, рябь от машин.
    Improved,
    /// «Ультра» (№263, решение пользователя 16.11.2026: «просто красивая вода», без оглядки на ванильный стиль): волны
    /// Герстнера по ветру погоды, блик GGX, просвет гребней, барашки (`render/water_ultra.wgsl`).
    Ultra,
}

/// Значения опции «Сглаживание» по порядку: выборок на точку (1 — выкл). У оригинала — `r_multiSamplesNum` до 8.
pub const SAMPLE_COUNTS: [u32; 4] = [1, 2, 4, 8];

/// [`Graphics::antialiasing`] для FXAA (№312): сцена без MSAA, сглаживает проход яркости (`render/grade.rs`).
pub const FXAA: u32 = 0;

/// [`Graphics::antialiasing`] для «MSAA 2x + FXAA» (№316, пользователь 19.11.2026: один FXAA рвёт провода и тонкое —
/// они уже точки, края у них FXAA не найдёт): сцена с 2 выборками, после неё — тот же FXAA прохода яркости.
pub const FXAA_MSAA2: u32 = 3;

/// Числа выборок, которые видеокарта умеет для всех целей сцены (цвет кадра и глубина). Пока устройства нет (тесты,
/// меню до окна) — гарантированные WebGPU 1 и 4.
static SUPPORTED_SAMPLES: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();

/// Записать умения видеокарты (`render::create_device`); повторная запись (второе устройство) не меняет первую.
pub fn set_supported_samples(counts: Vec<u32>) {
    let _ = SUPPORTED_SAMPLES.set(counts);
}

pub fn supported_samples() -> &'static [u32] {
    SUPPORTED_SAMPLES.get().map_or(&[1, 4], |v| v.as_slice())
}

/// Видеокарта умеет аппаратные лучи (ray query wgpu, `render/raytrace.rs`): опция «Трассировка отражений» доступна.
static RAY_TRACING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Записать умение лучей (`render::create_device`); повторная запись не меняет первую.
pub fn set_ray_tracing_supported(on: bool) {
    let _ = RAY_TRACING.set(on);
}

pub fn ray_tracing_supported() -> bool {
    RAY_TRACING.get().copied().unwrap_or(false)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Graphics {
    pub water: Water,
    /// Сумеречные лучи: объёмный свет солнца между предметами (`render/godrays.rs`) — флажок и сила в процентах
    /// ([`GOD_RAYS_MIN`]…[`GOD_RAYS_MAX`]; строка окна видео — как у ограничителя кадров, под «Солнцем»).
    pub god_rays: bool,
    pub god_rays_power: u32,
    pub lighting: Lighting,
    /// Сила Ground Ambient, % ([`AMBIENT_MIN`]…[`AMBIENT_MAX`]; по умолчанию — [`AMBIENT_DEFAULT`]): доля земли в общем свете моделей.
    pub lighting_power: u32,
    pub reflections: Reflections,
    /// Качество материалов: улучшенные блики и отражение на моделях с картами блеска.
    pub high_materials: bool,
    /// «Трассировка отражений» (№209, решение пользователя 10.11.2026): флажок под «Отражениями». Только на видеокарте
    /// с лучами ([`ray_tracing_supported`]); включённая заменяет «Отражения» целиком (окно гасит их список).
    /// По умолчанию флажок запрошен до определения возможностей устройства. Фактический режим даёт `ray_traced`.
    pub ray_tracing: bool,
    pub lights: Lights,
    /// Сглаживание: выборок на точку из [`SAMPLE_COUNTS`], как выбрал игрок, или [`FXAA`]; рисует рендер
    /// [`Graphics::samples`] и [`Graphics::fxaa`].
    pub antialiasing: u32,
    /// Солнце на небе: диск и ореол, за облаками тускнеет (флажок строки «Солнце»).
    pub sun: bool,
    /// Где солнце (№232, решение пользователя 11.11.2026; список справа от флажка «Солнце»): `false` — из погоды карты
    /// (ключи `SUN_*` её `.ssl`, как у оригинала), `true` — переопределённое, одно для всех карт и ниже оригинала
    /// (`weather::temperate_sun`). По умолчанию — переопределённое. От него — тени, сумеречные лучи, тени облаков.
    pub sun_override: bool,
    /// Блум постэффектов (`g_postEffectBloom` оригинала): 0 — нет, 1 — размытие в четверть экрана, 2 — в половину.
    pub bloom: u32,
    pub halo: bool,
    pub chromatic_aberration: bool,
    pub motion_blur: bool,
    pub motion_blur_power: u32,
    /// Яркость 0…1, середина — без изменений (`gammaGamma` из `config.cfg`).
    pub brightness: f32,
    /// Фильтрация текстур мира (issue #23): номер в [`FILTERING`] — билинейная, трилинейная, анизотропная 2×–16×.
    pub filtering: u32,
    /// Вертикальная синхронизация (№146): включена — кадр ждёт монитор (`AutoVsync`), выключена — без ожидания
    /// (`AutoNoVsync`), частоту держит только ограничитель кадров.
    pub vsync: bool,
    /// Ограничитель кадров окна (issue #26): включён ли и до скольких кадров в секунду; «В фоне» — свой предел, пока
    /// окно не в фокусе (№146: действует и без основного — в игре без предела, в фоне с ним). Шаг мира (физика) от
    /// него не зависит.
    pub fps_on: bool,
    pub fps: u32,
    pub bg_on: bool,
    pub bg_fps: u32,
    pub fog: Fog,
    /// Дальность детальных теней, м ([`SHADOW_DIST_MIN`]…[`SHADOW_DIST_MAX`]): до неё солнечные тени — каскадами не
    /// крупнее ближнего (`render::cascade_splits`); дальше — один каскад до конца теней. Меньшее — как до опции.
    pub shadow_distance: u32,
    pub shadow_quality: ShadowQuality,
    pub grass_quality: GrassQuality,
    /// Тени от облаков (№170, у оригинала нет): номер в [`CLOUD_SHADOWS`] — выкл, слабые, сильные.
    pub cloud_shadows: u32,
    /// Объёмные облака (№226, решение пользователя 10.11.2026; у оригинала — облака на куполе): флажок под «Тенями от
    /// облаков», по умолчанию включён (решение пользователя 10.11.2026; `render/vclouds.rs`).
    pub vol_clouds: bool,
    pub improved_wind: bool,
    pub cloud_placement: CloudPlacement,
    /// Затенение окружения моделей (№307, пользователь 18.11.2026, у оригинала нет; `render/ao.rs`): флажок и сила, %
    /// ([`AO_MIN`]…[`AO_MAX`]; 100 — видимость неба как есть, больше — её степень). Строка — под Ground Ambient.
    pub ao: bool,
    pub ao_power: u32,
}

/// Пределы силы затенения окружения, %; шаг ползунка — 5.
pub const AO_MIN: u32 = 25;
pub const AO_MAX: u32 = 200;
pub const AO_DEFAULT: u32 = 100;

/// Максимальная доля снятого прямого света и относительная сила на краю облака для каждого значения опции.
pub const CLOUD_SHADOWS: [(f32, f32); 3] = [(0.0, 0.0), (0.35, 1.0), (1.0, 0.6)];

/// Пределы силы Ground Ambient, %; строка окна — флажок и ползунок, как у лучей (пользователь 02.11.2026). До 200% —
/// №124 (пользователь 03.11.2026); 100 — общий свет моделей наполовину от земли, 200 — целиком (№126); по умолчанию — 125 (№132).
pub const AMBIENT_MIN: u32 = 10;
pub const AMBIENT_MAX: u32 = 200;
pub const AMBIENT_DEFAULT: u32 = 125;

/// Пределы дальности детальных теней, м (№124, пользователь 03.11.2026: «максимум — 100 м»); шаг ползунка — 10 м.
/// 40 — ближний каскад до опции, тени как раньше.
pub const SHADOW_DIST_MIN: u32 = 40;
pub const SHADOW_DIST_MAX: u32 = 100;
pub const SHADOW_DIST_STEP: u32 = 10;
/// По умолчанию (№132, настройки пользователя).
pub const SHADOW_DIST_DEFAULT: u32 = 80;

/// Пределы силы сумеречных лучей, %; 100 — сила 0.0.0.127. По умолчанию 25% (решение пользователя 12.11.2026, №252;
/// до того 50 — пользователь 02.11.2026, №132).
pub const GOD_RAYS_MIN: u32 = 10;
pub const GOD_RAYS_MAX: u32 = 100;
pub const GOD_RAYS_DEFAULT: u32 = 25;
pub const MOTION_BLUR_MIN: u32 = 10;
pub const MOTION_BLUR_MAX: u32 = 200;
pub const MOTION_BLUR_DEFAULT: u32 = 100;

/// Наименьший предел ограничителя кадров (issue #26); наибольший — частота монитора, а без вертикальной
/// синхронизации — [`FPS_MAX_FREE`] (№146: предел выше монитора имеет смысл, только когда кадр его не ждёт).
pub const FPS_MIN: u32 = 60;
pub const FPS_MAX_FREE: u32 = 500;

/// Значения опции «Фильтрация текстур»: размытие между мипами (трилинейная) и наибольшая анизотропия. У оригинала —
/// трилинейная без анизотропии; до опции движок рисовал анизотропной 8× — она и по умолчанию.
pub const FILTERING: [(bool, u16); 6] = [(false, 1), (true, 1), (true, 2), (true, 4), (true, 8), (true, 16)];

impl Default for Graphics {
    fn default() -> Self {
        // Настройки Steam-копии пользователя — по умолчанию для альфы 0.0.1.0 (решение пользователя 03.11.2026, №132);
        // Туман «Ультра» и объёмные облака — решение пользователя 10.11.2026 (№226, 0.0.6.2).
        // Вода «Ультра» — №265, источники света «Ультра» — №373 (решения пользователя).
        // Отражения Cubemap с трассировкой на поддерживаемой видеокарте — решение пользователя 02.12.2026 (№408).
        Graphics { water: Water::Ultra, god_rays: true, god_rays_power: GOD_RAYS_DEFAULT, lighting: Lighting::Enhanced, lighting_power: AMBIENT_DEFAULT, reflections: Reflections::Cubemap, high_materials: true, ray_tracing: true, lights: Lights::Ultra, antialiasing: 4, sun: true, sun_override: true, bloom: 2, halo: true, chromatic_aberration: true, motion_blur: true, motion_blur_power: MOTION_BLUR_DEFAULT, brightness: 0.5, filtering: 4, vsync: true, fps_on: false, fps: 144, bg_on: true, bg_fps: 60, fog: Fog::Froxel, shadow_distance: SHADOW_DIST_DEFAULT, shadow_quality: ShadowQuality::default(), grass_quality: GrassQuality::default(), cloud_shadows: 1, vol_clouds: true, improved_wind: true, cloud_placement: CloudPlacement::Weather, ao: true, ao_power: AO_DEFAULT }
    }
}

/// Опция списком в окне видео.
pub struct Choice {
    /// Ключ в `data/exm_config.xml`; он же — номер подписи в строках движка (`strings.rs`), а `ключ.номер` — значения.
    pub key: &'static str,
    /// Номер подписи в строках движка (`strings.rs`), `текст.номер` — значения. Обычно совпадает с ключом; свой — когда
    /// подпись сменилась (№211): выгруженный `exm-rust_strings.xml` держит прежний текст под прежним номером.
    pub text: &'static str,
    /// Значения по-русски (как в `strings::STRINGS`); окно показывает [`value_name`].
    pub values: &'static [&'static str],
    pub get: fn(&Graphics) -> usize,
    pub set: fn(&mut Graphics, usize),
    /// Значение доступно на этом компьютере (MSAA 8× умеет не всякая видеокарта); недоступные окно не показывает.
    pub allowed: fn(usize) -> bool,
}

/// Подпись значения опции в окне — из строк движка.
pub fn value_name(c: &Choice, i: usize) -> String {
    crate::strings::tr(&format!("{}.{i}", c.text)).to_string()
}

impl Choice {
    /// Номера значений, которые показывает окно, по порядку.
    pub fn shown(&self) -> Vec<usize> {
        (0..self.values.len()).filter(|&i| (self.allowed)(i)).collect()
    }
}

fn always(_: usize) -> bool {
    true
}

/// Порядок строк окна — как принято в играх (решение пользователя 10.11.2026, №211): сглаживание и фильтрация,
/// тени (детальные под фильтрацией, трассировка контактных теней, тени от облаков), освещение (Ground Ambient — под тенями от
/// облаков, источники света), материалы, отражения (трассировка — под ними), вода, туман, эффекты (солнце, сумеречные лучи под
/// ним, блум). Строка окна опции — её место в `ui::menu::GFX_SLOTS` (тот же номер).
pub const CHOICES: &[Choice] = &[
    Choice {
        key: "exm_antialiasing",
        text: "exm_antialiasing",
        // FXAA (№312) и «MSAA 2x + FXAA» (№316) — последними: номер значения пишется в настройки, прежние номера не
        // сдвигаются.
        values: &["Выкл", "MSAA 2x", "MSAA 4x", "MSAA 8x", "FXAA", "MSAA 2x + FXAA"],
        get: |g| match g.antialiasing {
            FXAA => SAMPLE_COUNTS.len(),
            FXAA_MSAA2 => SAMPLE_COUNTS.len() + 1,
            n => SAMPLE_COUNTS.iter().position(|&m| m == n).unwrap_or(2),
        },
        set: |g, i| {
            g.antialiasing = match i {
                i if i < SAMPLE_COUNTS.len() => SAMPLE_COUNTS[i],
                i if i == SAMPLE_COUNTS.len() => FXAA,
                _ => FXAA_MSAA2,
            }
        },
        // «MSAA 2x + FXAA» без 2 выборок у видеокарты — тот же FXAA: не показывать.
        allowed: |i| match i {
            i if i < SAMPLE_COUNTS.len() => supported_samples().contains(&SAMPLE_COUNTS[i]),
            i if i == SAMPLE_COUNTS.len() => true,
            _ => supported_samples().contains(&2),
        },
    },
    Choice {
        key: "exm_filtering",
        text: "exm_filtering",
        values: &["Билинейная", "Трилинейная", "Анизотропная 2x", "Анизотропная 4x", "Анизотропная 8x", "Анизотропная 16x"],
        get: |g| (g.filtering as usize).min(FILTERING.len() - 1),
        set: |g, i| g.filtering = i.min(FILTERING.len() - 1) as u32,
        allowed: always,
    },
    Choice {
        key: "exm_shadow_quality",
        text: "gfx.quality.shadows",
        values: &["Среднее", "Высокое", "Ультра"],
        get: |g| g.shadow_quality as usize,
        set: |g, i| g.shadow_quality = match i { 1 => ShadowQuality::High, 2 => ShadowQuality::Ultra, _ => ShadowQuality::Medium },
        allowed: always,
    },
    Choice {
        key: "exm_cloud_shadows",
        text: "exm_cloud_shadows",
        values: &["Выкл", "Слабые", "Сильные"],
        get: |g| (g.cloud_shadows as usize).min(CLOUD_SHADOWS.len() - 1),
        set: |g, i| g.cloud_shadows = i.min(CLOUD_SHADOWS.len() - 1) as u32,
        allowed: always,
    },
    Choice {
        key: "exm_cloud_placement",
        text: "gfx.vol_clouds",
        values: &["Из погоды", "Случайно"],
        get: |g| (g.cloud_placement == CloudPlacement::Random) as usize,
        set: |g, i| g.cloud_placement = if i == 1 { CloudPlacement::Random } else { CloudPlacement::Weather },
        allowed: always,
    },
    // «Качество …» (№211): «Низкое» — как у оригинала, «Высокое» — улучшенное, «Ультра» — у тумана сетка воздуха, у воды
    // — своя, без ванильного стиля (№263).
    // Подписи — свои номера строк (`text`), ключ настройки прежний: сохранённый выбор не сбивается.
    Choice {
        key: "exm_lights",
        text: "gfx.quality.lights",
        values: &["Низкое", "Высокое", "Ультра"],
        get: |g| g.lights as usize,
        set: |g, i| g.lights = [Lights::Original, Lights::Improved, Lights::Ultra][i],
        allowed: always,
    },
    Choice {
        key: "exm_materials",
        text: "exm_materials",
        values: &["Среднее", "Высокое"],
        get: |g| g.high_materials as usize,
        set: |g, i| g.high_materials = i == 1,
        allowed: always,
    },
    Choice {
        key: "exm_grass_quality",
        text: "gfx.quality.grass",
        values: &["Низкое", "Среднее", "Высокое", "Ультра"],
        get: |g| g.grass_quality as usize,
        set: |g, i| g.grass_quality = [GrassQuality::Low, GrassQuality::Medium, GrassQuality::High, GrassQuality::Ultra][i],
        allowed: always,
    },
    Choice {
        key: "exm_reflections",
        text: "exm_reflections",
        values: &["Cubemap", "Небо", "SSR", "Динамические"],
        get: |g| g.reflections as usize,
        set: |g, i| {
            g.reflections = match i {
                1 => Reflections::Sky,
                2 => Reflections::Ssr,
                3 => Reflections::Dynamic,
                _ => Reflections::Cubemap,
            }
        },
        allowed: always,
    },
    Choice {
        key: "exm_water",
        text: "gfx.quality.water",
        values: &["Низкое", "Высокое", "Ультра"],
        get: |g| g.water as usize,
        set: |g, i| g.water = match i { 1 => Water::Improved, 2 => Water::Ultra, _ => Water::Original },
        allowed: always,
    },
    Choice {
        key: "exm_fog",
        text: "gfx.quality.fog",
        values: &["Низкое", "Высокое", "Ультра"],
        get: |g| match g.fog { Fog::Original => 0, Fog::Volumetric => 1, Fog::Froxel => 2 },
        set: |g, i| g.fog = match i { 1 => Fog::Volumetric, 2 => Fog::Froxel, _ => Fog::Original },
        allowed: always,
    },
    // Строка «Солнце» (№232): флажок `exm_sun` (диск на небе) и справа — этот список, откуда солнце.
    Choice { key: "exm_sun_path", text: "gfx.sun", values: &["Из погоды", "Переопределить"], get: |g| g.sun_override as usize, set: |g, i| g.sun_override = i == 1, allowed: always },
    Choice { key: "exm_bloom", text: "exm_bloom", values: &["Выкл", "Низкий", "Высокий"], get: |g| g.bloom.min(2) as usize, set: |g, i| g.bloom = i.min(2) as u32, allowed: always },
];

/// Источник расположения объёмных облаков (№372).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CloudPlacement {
    Weather,
    Random,
}

impl Graphics {
    /// Показатель степени яркости: `цвет^(1/гамма)`; середина ползунка — 1, края — 0,6 и 1,6.
    pub fn gamma(&self) -> f32 {
        1.6f32.powf((self.brightness.clamp(0.0, 1.0) - 0.5) * 2.0)
    }

    /// Выборок на точку, которые рисует рендер: выбранное, а не умеет видеокарта (настройки с другого компьютера) —
    /// ближайшее меньшее из того, что умеет.
    /// Трассировка отражений идёт: выбрана и видеокарта умеет (настройки с другого компьютера её не включат).
    pub fn ray_traced(&self) -> bool {
        self.ray_tracing && ray_tracing_supported()
    }

    /// Вода не оригинальная: преломление, рябь от объектов, зеркальная сцена.
    pub fn water_improved(&self) -> bool {
        self.water != Water::Original
    }

    /// Сглаживание FXAA — одно или поверх MSAA 2x.
    pub fn fxaa(&self) -> bool {
        matches!(self.antialiasing, FXAA | FXAA_MSAA2)
    }

    pub fn samples(&self) -> u32 {
        let want = if self.antialiasing == FXAA_MSAA2 { 2 } else { self.antialiasing };
        supported_samples().iter().copied().filter(|&n| n <= want).max().unwrap_or(1)
    }

    /// Предел кадров в секунду для окна в фокусе или в фоне; `None` — без ограничения. «В фоне» действует сама по
    /// себе (№146), а выключенная — фон держит основной предел.
    pub fn frame_cap(&self, focused: bool) -> Option<u32> {
        if !focused && self.bg_on {
            return Some(self.bg_fps.max(FPS_MIN));
        }
        self.fps_on.then(|| self.fps.max(FPS_MIN))
    }

    /// Режим показа кадра поверхности по опции «Вертикальная синхронизация».
    pub fn present_mode(&self) -> wgpu::PresentMode {
        if self.vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync }
    }

    /// Одна запись настроек; `false` — ключ не графики.
    pub fn apply_param(&mut self, key: &str, v: &str) -> bool {
        if key == "gammaGamma" {
            if let Ok(x) = v.trim_end_matches(['f', 'F']).parse::<f32>() {
                self.brightness = x.clamp(0.0, 1.0);
            }
            return true;
        }
        let n = v.trim().parse::<u32>().ok();
        match key {
            "exm_vsync" => self.vsync = n.unwrap_or(1) != 0,
            "exm_fps_on" => self.fps_on = n.unwrap_or(0) != 0,
            "exm_fps" => self.fps = n.unwrap_or(self.fps).max(FPS_MIN),
            "exm_bg_on" => self.bg_on = n.unwrap_or(0) != 0,
            "exm_bg_fps" => self.bg_fps = n.unwrap_or(self.bg_fps).max(FPS_MIN),
            "exm_lighting" => self.lighting = if n.unwrap_or(0) != 0 { Lighting::Enhanced } else { Lighting::Original },
            "exm_lighting_power" => self.lighting_power = n.unwrap_or(self.lighting_power).clamp(AMBIENT_MIN, AMBIENT_MAX),
            "exm_god_rays" => self.god_rays = n.unwrap_or(0) != 0,
            "exm_god_rays_power" => self.god_rays_power = n.unwrap_or(self.god_rays_power).clamp(GOD_RAYS_MIN, GOD_RAYS_MAX),
            "exm_shadow_distance" => self.shadow_distance = shadow_distance(n.unwrap_or(self.shadow_distance)),
            "exm_ray_tracing" => self.ray_tracing = n.unwrap_or(0) != 0,
            // Старые конфиги и команды могут содержать снятые параметры трассировки.
            "exm_ray_reflection_quality" | "exm_ray_shadows" | "exm_ray_shadow_quality" => return true,
            "exm_vol_clouds" => self.vol_clouds = n.unwrap_or(0) != 0,
            "exm_sun" => self.sun = n.unwrap_or(1) != 0,
            "exm_improved_wind" => { self.improved_wind = n.unwrap_or(1) != 0; return true; }
            "exm_halo" => { self.halo = n.unwrap_or(0) != 0; return true; }
            "exm_chromatic_aberration" => { self.chromatic_aberration = n.unwrap_or(0) != 0; return true; }
            "exm_motion_blur" => { self.motion_blur = n.unwrap_or(0) != 0; return true; }
            "exm_motion_blur_power" => {
                self.motion_blur_power = n.unwrap_or(self.motion_blur_power).clamp(MOTION_BLUR_MIN, MOTION_BLUR_MAX);
                return true;
            }
            "exm_ao" => self.ao = n.unwrap_or(1) != 0,
            "exm_ao_power" => self.ao_power = n.unwrap_or(self.ao_power).clamp(AO_MIN, AO_MAX),
            _ => {}
        }
        if key.starts_with("exm_fps") || key == "exm_vsync" || key.starts_with("exm_bg_") || key.starts_with("exm_god_rays") || key.starts_with("exm_lighting") || key == "exm_shadow_distance" || key == "exm_ray_tracing" || key == "exm_vol_clouds" || key == "exm_sun" || key == "exm_ao" || key == "exm_ao_power" {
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
        s += &format!("\n\texm_vsync=\"{}\"", self.vsync as u8);
        s += &format!("\n\texm_fps_on=\"{}\"\n\texm_fps=\"{}\"\n\texm_bg_on=\"{}\"\n\texm_bg_fps=\"{}\"", self.fps_on as u8, self.fps, self.bg_on as u8, self.bg_fps);
        s += &format!("\n\texm_lighting=\"{}\"\n\texm_lighting_power=\"{}\"", (self.lighting == Lighting::Enhanced) as u8, self.lighting_power);
        s += &format!("\n\texm_god_rays=\"{}\"\n\texm_god_rays_power=\"{}\"", self.god_rays as u8, self.god_rays_power);
        s += &format!("\n\texm_shadow_distance=\"{}\"", self.shadow_distance);
        s += &format!("\n\texm_ray_tracing=\"{}\"", self.ray_tracing as u8);
        s += &format!("\n\texm_vol_clouds=\"{}\"", self.vol_clouds as u8);
        s += &format!("\n\texm_improved_wind=\"{}\"", self.improved_wind as u8);
        s += &format!("\n\texm_sun=\"{}\"", self.sun as u8);
        s += &format!("\n\texm_halo=\"{}\"\n\texm_chromatic_aberration=\"{}\"", self.halo as u8, self.chromatic_aberration as u8);
        s += &format!("\n\texm_motion_blur=\"{}\"\n\texm_motion_blur_power=\"{}\"", self.motion_blur as u8, self.motion_blur_power);
        s += &format!("\n\texm_ao=\"{}\"\n\texm_ao_power=\"{}\"", self.ao as u8, self.ao_power);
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

/// Дальность детальных теней в пределах опции, кратная шагу ползунка.
pub fn shadow_distance(m: u32) -> u32 {
    let step = SHADOW_DIST_STEP;
    ((m.clamp(SHADOW_DIST_MIN, SHADOW_DIST_MAX) + step / 2) / step * step).clamp(SHADOW_DIST_MIN, SHADOW_DIST_MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_str() {
        let mut g = Graphics::default();
        assert!(g.high_materials);
        assert_eq!(g.cloud_placement, CloudPlacement::Weather);
        assert_eq!(g.cloud_shadows, 1);
        assert!(g.improved_wind);
        assert_eq!(g.grass_quality, GrassQuality::High);
        g.apply_str("grass_quality=0");
        assert_eq!(g.grass_quality, GrassQuality::Low);
        assert_eq!(g.grass_quality.distance(), 150.0);
        g.apply_str("grass_quality=3");
        assert_eq!(g.grass_quality, GrassQuality::Ultra);
        assert_eq!(g.grass_quality.distance(), 260.0);
        g.apply_str("water=1,lighting=1,sun=0,brightness=0.7,reflections=2,lights=1,antialiasing=0,materials=0,cloud_placement=1,cloud_shadows=2,improved_wind=0");
        assert!(!g.improved_wind);
        assert_eq!(g.cloud_placement, CloudPlacement::Random);
        assert_eq!(g.cloud_shadows, 2);
        assert_eq!(g.water, Water::Improved);
        assert!(!g.high_materials);
        g.apply_str("water=2");
        assert_eq!(g.water, Water::Ultra);
        g.apply_str("water=1");
        assert_eq!((g.lighting, g.sun, g.reflections, g.lights, g.antialiasing), (Lighting::Enhanced, false, Reflections::Ssr, Lights::Improved, 1));
        assert!((g.brightness - 0.7).abs() < 1e-6);
        assert_eq!(Graphics::default().lights, Lights::Ultra);
        g.apply_str("lights=2");
        assert_eq!(g.lights, Lights::Ultra);
        let mut back = Graphics::default();
        back.apply_str("lights=0");
        for line in g.attrs().lines().filter(|l| !l.is_empty()) {
            let (k, v) = line.trim().split_once('=').unwrap();
            assert!(back.apply_param(k, v.trim_matches('"')));
        }
        assert_eq!(back, g);
        assert!((Graphics::default().gamma() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn legacy_ray_shadow_settings_are_ignored() {
        let mut g = Graphics::default();
        assert!(g.apply_param("exm_ray_shadows", "1"));
        assert!(g.apply_param("exm_ray_shadow_quality", "3"));
        assert_eq!(g, Graphics::default());
        let attrs = g.attrs();
        assert!(!attrs.contains("exm_ray_shadows"));
        assert!(!attrs.contains("exm_ray_shadow_quality"));
    }

    /// «Динамические» отражения и флажок трассировки пишутся и читаются независимо.
    #[test]
    fn dynamic_reflections_and_ray_tracing_roundtrip() {
        let mut g = Graphics::default();
        assert_eq!(g.reflections, Reflections::Cubemap);
        assert!(g.ray_tracing);
        assert_eq!(g.ray_traced(), ray_tracing_supported());
        g.apply_str("reflections=3,ray_tracing=0");
        let disabled = g;
        assert!(g.apply_param("exm_ray_reflection_quality", "3"));
        assert_eq!(g, disabled);
        assert_eq!((g.reflections, g.ray_tracing), (Reflections::Dynamic, false));
        let mut back = Graphics::default();
        let attrs = g.attrs();
        assert!(!attrs.contains("exm_ray_reflection_quality"));
        for line in attrs.lines().filter(|l| !l.is_empty()) {
            let (k, v) = line.trim().split_once('=').unwrap();
            assert!(back.apply_param(k, v.trim_matches('"')));
        }
        assert_eq!(back, g);
        assert!(!back.ray_traced());
        assert!(back.apply_param("exm_ray_tracing", "1"));
        assert_eq!(back.ray_traced(), ray_tracing_supported());
    }

    /// Каскады по дальности детальных теней (№124): наименьшая — каскады до опции; на всём ползунке — не больше пяти,
    /// по возрастанию, конец теней прежний, детальные растут не больше чем в ~2,3 раза и доходят до выбранной дальности.
    #[test]
    fn shadow_cascades_follow_distance() {
        assert_eq!(crate::render::cascade_splits(SHADOW_DIST_MIN as f32), [40.0, 150.0, 520.0]);
        let mut prev = Vec::new();
        for d in (SHADOW_DIST_MIN..=SHADOW_DIST_MAX).step_by(SHADOW_DIST_STEP as usize) {
            let v = crate::render::cascade_splits(d as f32);
            assert!(v.len() <= 5 && v.windows(2).all(|w| w[0] < w[1]) && *v.last().unwrap() == 520.0, "{d}: {v:?}");
            let detail = v.iter().position(|&f| f >= d as f32).unwrap();
            assert!(v[..=detail].windows(2).all(|w| w[1] / w[0] <= 2.32), "{d}: {v:?}");
            assert_ne!(v, prev, "{d}: ползунок ничего не меняет");
            prev = v;
        }
    }

    #[test]
    fn samples_fall_back_to_supported() {
        // Без устройства видеокарта «умеет» 1 и 4: 8× и 2× из чужих настроек рисуются ближайшим меньшим.
        let at = |n| Graphics { antialiasing: n, ..Default::default() }.samples();
        assert_eq!((at(1), at(2), at(4), at(8)), (1, 1, 4, 4));
        let aa = CHOICES.iter().find(|c| c.key == "exm_antialiasing").unwrap();
        assert_eq!(aa.shown(), [0, 2, 4]);
        assert_eq!((aa.get)(&Graphics::default()), 2);
        // FXAA — сцена без выборок, номер в настройках — 4, туда и обратно.
        let mut g = Graphics::default();
        (aa.set)(&mut g, 4);
        assert!(g.fxaa() && g.samples() == 1 && (aa.get)(&g) == 4);
        assert!(g.attrs().contains("exm_antialiasing=\"4\""));
        let mut h = Graphics::default();
        h.apply_param("exm_antialiasing", "4");
        assert!(h.fxaa() && !Graphics::default().fxaa());
        // «MSAA 2x + FXAA» (№316) — номер 5; без 2 выборок у видеокарты (тут «умеет» 1 и 4) спрятан и рисуется FXAA.
        let mut m = Graphics::default();
        m.apply_param("exm_antialiasing", "5");
        assert!(m.fxaa() && m.samples() == 1 && (aa.get)(&m) == 5);
        assert!(m.attrs().contains("exm_antialiasing=\"5\""));
        assert!(!(aa.allowed)(5));
    }

    /// Ограничитель кадров (issue #26): выключен — без предела; «В фоне» — вне фокуса, и без основного (№146);
    /// пределы не ниже 60; запись и чтение настроек.
    #[test]
    fn frame_cap_rules() {
        let mut g = Graphics::default();
        g.bg_on = false;
        assert_eq!((g.frame_cap(true), g.frame_cap(false)), (None, None));
        g.bg_on = true;
        g.bg_fps = 75;
        assert_eq!((g.frame_cap(true), g.frame_cap(false)), (None, Some(75)));
        g.fps_on = true;
        (g.fps, g.bg_fps) = (120, 30);
        assert_eq!(g.frame_cap(true), Some(120));
        assert_eq!(g.frame_cap(false), Some(60));
        g.bg_on = false;
        assert_eq!(g.frame_cap(false), Some(120));
        let mut back = Graphics::default();
        for line in g.attrs().lines().filter(|l| l.contains('=')) {
            let (k, v) = line.trim().split_once('=').unwrap();
            back.apply_param(k, v.trim_matches('"'));
        }
        assert_eq!((back.fps_on, back.fps, back.bg_on, back.bg_fps), (true, 120, false, 60));
        assert!(back.vsync);
        g.vsync = false;
        for line in g.attrs().lines().filter(|l| l.contains('=')) {
            let (k, v) = line.trim().split_once('=').unwrap();
            back.apply_param(k, v.trim_matches('"'));
        }
        assert!(!back.vsync && back.present_mode() == wgpu::PresentMode::AutoNoVsync);
        (g.god_rays, g.god_rays_power) = (true, 30);
        (g.lighting, g.lighting_power) = (Lighting::Enhanced, 180);
        (g.fog, g.shadow_distance) = (Fog::Volumetric, 80);
        assert!(g.halo && g.chromatic_aberration);
        assert!(g.motion_blur && g.motion_blur_power == MOTION_BLUR_DEFAULT);
        assert_eq!(g.shadow_quality, ShadowQuality::Ultra);
        g.apply_str("shadow_quality=0,halo=0,chromatic_aberration=0,motion_blur=0,motion_blur_power=145");
        for line in g.attrs().lines().filter(|l| l.contains('=')) {
            let (k, v) = line.trim().split_once('=').unwrap();
            back.apply_param(k, v.trim_matches('"'));
        }
        assert_eq!((back.god_rays, back.god_rays_power), (true, 30));
        assert_eq!((back.lighting, back.lighting_power), (Lighting::Enhanced, 180));
        assert_eq!((back.fog, back.shadow_distance), (Fog::Volumetric, 80));
        assert_eq!(back.shadow_quality, ShadowQuality::Medium);
        assert!(!back.halo && !back.chromatic_aberration && !back.motion_blur);
        assert_eq!(back.motion_blur_power, 145);
        // Дальность теней — в пределах и по шагу ползунка.
        assert_eq!((shadow_distance(0), shadow_distance(63), shadow_distance(66), shadow_distance(9000)), (40, 60, 70, 100));
    }
}
