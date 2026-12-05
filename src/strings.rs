//! Строки движка, которых нет в данных игры: подписи своих опций, окно новой игры и кооператив, сообщения сети,
//! консоль. Номер строки и русский текст — таблица [`STRINGS`]; рядом с exe (в корне игры) — `exm-rust_strings.xml`
//! (решение пользователя 03.11.2026, №132). Нет файла — [`init`] выгружает в него всю таблицу; есть — его тексты в
//! приоритете, а строки, которых в нём нет (новые с обновлением движка), дописываются в конец по-русски. Английский
//! файл — `lang/exm-rust_strings_en.xml`: прикладывается к релизу, игрок кладёт его вместо своего.
//!
//! Текст с подстановкой — `{имя}` в строке, подставляет [`trf`]. Строки данных игры (`data/if/strings`) здесь не
//! дублируются: их переводит сама игра.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

/// Имя файла строк в корне игры.
pub const FILE: &str = "exm-rust_strings.xml";

/// Номер строки и текст по умолчанию (русский).
pub const STRINGS: &[(&str, &str)] = &[
    // Опции графики (`graphics::CHOICES`: подпись — ключ опции, значение — ключ и номер).
    ("exm_sun", "Солнце"),
    ("exm_sun.0", "Выкл"),
    ("exm_sun.1", "Вкл"),
    ("gfx.sun", "Солнце"),
    ("gfx.sun.0", "Из погоды"),
    ("gfx.sun.1", "Переопределить"),
    ("exm_reflections", "Отражения"),
    ("exm_materials", "Качество материалов"),
    ("exm_materials.0", "Среднее"),
    ("exm_materials.1", "Высокое"),
    ("exm_reflections.0", "Cubemap"),
    ("exm_reflections.1", "Небо"),
    ("exm_reflections.2", "SSR"),
    ("exm_reflections.3", "Динамические"),
    ("gfx.quality.lights", "Качество источников света"),
    ("gfx.quality.lights.0", "Низкое"),
    ("gfx.quality.lights.1", "Высокое"),
    ("gfx.quality.lights.2", "Ультра"),
    ("exm_antialiasing", "Сглаживание"),
    ("exm_antialiasing.0", "Выкл"),
    ("exm_antialiasing.1", "MSAA 2x"),
    ("exm_antialiasing.2", "MSAA 4x"),
    ("exm_antialiasing.3", "MSAA 8x"),
    ("exm_antialiasing.4", "FXAA"),
    ("exm_antialiasing.5", "MSAA 2x + FXAA"),
    ("exm_bloom", "Блум"),
    ("exm_bloom.0", "Выкл"),
    ("exm_bloom.1", "Низкий"),
    ("exm_bloom.2", "Высокий"),
    ("exm_filtering", "Фильтрация текстур"),
    ("exm_filtering.0", "Билинейная"),
    ("exm_filtering.1", "Трилинейная"),
    ("exm_filtering.2", "Анизотропная 2x"),
    ("exm_filtering.3", "Анизотропная 4x"),
    ("exm_filtering.4", "Анизотропная 8x"),
    ("exm_filtering.5", "Анизотропная 16x"),
    ("gfx.quality.water", "Качество воды"),
    ("gfx.quality.water.0", "Низкое"),
    ("gfx.quality.water.1", "Высокое"),
    ("gfx.quality.water.2", "Ультра"),
    ("gfx.quality.fog", "Качество тумана"),
    ("gfx.quality.fog.0", "Низкое"),
    ("gfx.quality.fog.1", "Высокое"),
    ("gfx.quality.fog.2", "Ультра"),
    ("exm_cloud_shadows", "Тени от облаков"),
    ("exm_cloud_shadows.0", "Выкл"),
    ("exm_cloud_shadows.1", "Слабые"),
    ("exm_cloud_shadows.2", "Сильные"),
    // Строки «флажок + ползунок» и прочее окна видео.
    ("gfx.ambient", "Ground Ambient"),
    ("gfx.halo", "Эффект гало"),
    ("gfx.chromatic_aberration", "Хроматическая аберрация"),
    ("gfx.motion_blur", "Размытие при езде"),
    ("gfx.god_rays", "Сумеречные лучи"),
    ("gfx.ambient_occlusion", "Ambient Occlusion"),
    ("gfx.ray_tracing", "Трассировка отражений"),
    ("gfx.vol_clouds", "Объёмные облака"),
    ("gfx.vol_clouds.0", "Из погоды"),
    ("gfx.vol_clouds.1", "Случайно"),
    ("gfx.shadow_dist", "Детальные тени"),
    ("gfx.fps_limit", "Огран. FPS"),
    ("gfx.fps_bg", "В фоне"),
    ("gfx.metres", " м"),
    ("gfx.fullscreen", "Полный экран"),
    ("gfx.vsync", "Верт. синхронизация"),
    ("gfx.brightness", "Яркость"),
    // Вкладка «Игра».
    ("game.day_cycle", "Динамическая смена времени суток"),
    ("game.day_smooth", "Постоянная смена времени суток"),
    ("game.weather_change", "Смена погоды"),
    ("game.gravity", "Гравитация"),
    ("game.gravity_original", "Оригинал"),
    ("game.deform", "Деформация машин: {v}%"),
    ("sound.gear_volume", "Звук передач: {v}%"),
    ("sound.device", "Устройство вывода"),
    ("sound.device_default", "Системное по умолчанию"),
    ("game.fov", "Угол обзора: {v}°"),
    // Меню игры и сохранения.
    ("menu.respawn", "Возродиться"),
    ("menu.respawn_in", "Возродиться (через {s} с)"),
    ("menu.respawn_ask", "Возродиться рядом с хостом? Все ресурсы будут потеряны: машина, груз и деньги. Новая машина — Bug01 и 100 монет."),
    ("menu.net_mark", "[Сеть] "),
    ("menu.net_save", "Сетевая игра"),
    // Окно «Новая игра».
    ("newgame.title", "Новая игра"),
    ("newgame.mode", "Режим игры"),
    ("newgame.single", "Одиночная игра"),
    ("newgame.host", "Кооператив: создать"),
    ("newgame.join", "Кооператив: присоединиться"),
    ("newgame.nick", "Ник"),
    ("newgame.addr", "Адрес хоста (IP)"),
    ("newgame.port", "Порт"),
    ("newgame.password", "Пароль"),
    ("newgame.id", "Идентификатор"),
    ("newgame.first", "впервые"),
    ("newgame.net_save", "Сетевое сохранение"),
    ("newgame.resume", "продолжить"),
    ("newgame.avatar", "Аватар"),
    ("newgame.avatar_pick", "Выбрать…"),
    ("newgame.avatar_change", "{model} — изменить"),
    ("newgame.start", "Начать"),
    ("newgame.err_nick", "Введите ник."),
    ("newgame.err_addr", "Введите адрес хоста (IP)."),
    ("newgame.err_port", "Порт — число от 1 до 65535."),
    ("newgame.err_host_password", "Задайте пароль сессии: без него хост не создаётся."),
    ("newgame.err_password", "Введите пароль сессии."),
    ("newgame.err_no_id", "Введите свой идентификатор или поставьте «впервые»."),
    ("newgame.err_id", "Идентификатор — ровно 4 символа: латинские буквы и цифры."),
    ("newgame.err_bad_id", "Идентификатор {id}: нужны 4 символа A-Z0-9."),
    ("newgame.err_host", "Не удалось создать игру: {e}."),
    ("newgame.err_join", "Не удалось подключиться: {e}."),
    ("newgame.wait_cancel", "{text} (ОК — отменить)"),
    // Окно аватара.
    ("avatar.title", "Аватар"),
    ("avatar.model", "Модель"),
    ("avatar.look", "Облик"),
    ("avatar.skin", "Скин"),
    ("avatar.random", "Случайно"),
    ("avatar.done", "Готово"),
    ("avatar.of", "{n} из {total}"),
    ("avatar.of_total", "из {total}"),
    ("avatar.mask", "Маска: {m}"),
    ("avatar.man", "Мужчина ({region})"),
    ("avatar.woman", "Женщина ({region})"),
    // Окно игроков сети.
    ("netplayers.title", "Игроки"),
    ("netplayers.teleport", "Телепортироваться к хосту"),
    ("netplayers.triggers", "Активация триггеров гостями"),
    ("netplayers.in_game", "в игре"),
    ("netplayers.off", "отключён"),
    ("netplayers.kick", "Выгнать"),
    // Подключение гостя.
    ("net.connecting", "Подключение к хосту…"),
    ("net.rejected", "Хост отказал: {text}"),
    ("net.closed", "Связь с хостом потеряна."),
    ("net.no_answer", "Хост не отвечает."),
    ("net.world_loading", "Загрузка мира хоста: {p}%"),
    ("net.world_stalled", "Хост перестал присылать мир."),
    ("net.world_missing", "Хост не прислал мир."),
    ("net.world_saving", "Хост сохраняет мир…"),
    // Сообщения сети в игре.
    ("net.joined", "К вашему путешествию присоединился {nick}"),
    ("net.left", "{nick} отключился"),
    // №285: сбои связи и гибель — важными сообщениями (`ImportantFadingMsg`).
    ("net.host_quit", "Хост завершил сетевую игру."),
    ("net.kicked", "Хост отключил вас от сетевой игры."),
    ("net.player_kicked", "Хост отключил игрока {nick}."),
    ("net.host_lost", "Связь с хостом потеряна."),
    ("net.player_lost", "Связь с игроком {nick} потеряна."),
    ("net.died", "{nick} погиб."),
    ("net.revived", "{nick} снова в пути."),
    ("net.skip_host_only", "Пропустить катсцену может только хост"),
    ("net.host_dead", "Хост погиб — ждём, пока он загрузит игру."),
    ("net.at_exit", "Вы у выезда — ждём остальных."),
    ("net.all_here", "Все в сборе — едем."),
    ("net.follow", "{nick} начал переезд — подъезжайте к нему (до него {d} м)."),
    ("net.host_waits", "Хост ждёт у выезда — подъезжайте к нему (до него {d} м)."),
    ("net.waiting", "Ждём игроков у выезда: {n} из {total} в сборе."),
    ("net.waiting_cancel", "Ждём игроков у выезда: {n} из {total} в сборе. Esc — отменить переезд."),
    ("net.started", "Вы начали переезд — ждём остальных ({n} в сборе). Esc — отменить."),
    ("net.pass_cancelled", "Переезд отменён."),
    ("net.chest_taken", "Этот предмет уже забрал другой игрок."),
    ("net.sold_out", "Этот товар уже раскупили."),
    ("net.bought", "Этот предмет уже купил другой игрок."),
    ("net.busy", "Сейчас этим занят игрок {nick}."),
    ("net.no_reply", "Хост не ответил — попробуйте ещё раз."),
    ("net.garage_busy", "занята"),
    // Бар и консоль.
    ("bar.waits_hero", "Персонаж ожидает Героя"),
    ("console.no_map", "Нет карты {name}"),
    ("console.no_scripts", "Скрипты не загружены"),
    ("console.no_save", "Нет сейва {path}"),
    ("console.saved", "Сохранено в {path}"),
];

static LOADED: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();

/// Строка по номеру: из файла строк, иначе из таблицы. Номера вне таблицы — `<номер>MISSING!` (видно, что забыто),
/// как `GetStringByStringId0` у строк игры.
pub fn tr(id: &str) -> &'static str {
    if let Some(s) = LOADED.get().and_then(|m| m.get(id)) {
        return s;
    }
    STRINGS.iter().find(|(k, _)| *k == id).map_or_else(|| &*Box::leak(format!("{id}MISSING!").into_boxed_str()), |(_, v)| v)
}

/// Строка с подстановками `{имя}`.
pub fn trf(id: &str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut s = tr(id).to_string();
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), &v.to_string());
    }
    s
}

/// Строки из файла в корне игры; нет файла — выгрузить таблицу, есть — дописать недостающие. Ошибка записи (папка
/// только для чтения) — не помеха: строки берутся из таблицы.
pub fn init(root: &Path) {
    let path = root.join(FILE);
    let text = std::fs::read(&path).ok().map(|b| String::from_utf8_lossy(&b).into_owned());
    let found = text.as_deref().map(parse).unwrap_or_default();
    let missing: Vec<_> = STRINGS.iter().filter(|(k, _)| !found.contains_key(*k)).collect();
    if !missing.is_empty() {
        let body = match text.as_deref().and_then(|t| t.rfind("</strings>").map(|i| t[..i].to_string())) {
            Some(head) if !found.is_empty() => head + &entries(missing.iter().copied()) + "</strings>\n",
            _ => document(STRINGS.iter()),
        };
        if let Err(e) = std::fs::write(&path, body) {
            eprintln!("строки: {} не записан: {e}", path.display());
        }
    }
    let map = STRINGS.iter().filter_map(|(k, _)| found.get(*k).map(|v| (*k, &*Box::leak(v.clone().into_boxed_str())))).collect();
    let _ = LOADED.set(map);
}

/// Файл строк целиком.
pub fn document<'a>(list: impl Iterator<Item = &'a (&'a str, &'a str)>) -> String {
    format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!-- Строки движка exm-rust. Меняйте value; id не трогать. -->\n<strings>\n{}</strings>\n", entries(list))
}

fn entries<'a>(list: impl Iterator<Item = &'a (&'a str, &'a str)>) -> String {
    list.map(|(k, v)| format!("\t<string id=\"{k}\" value=\"{}\" />\n", escape(v))).collect()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Номер — текст из файла строк.
pub fn parse(text: &str) -> HashMap<String, String> {
    let Ok(doc) = crate::formats::xml::parse(text) else { return HashMap::new() };
    doc.children_named("string").filter_map(|e| Some((e.attr("id")?.to_string(), e.attr("value")?.to_string()))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holes(s: &str) -> Vec<&str> {
        let mut v: Vec<&str> = s.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(k, _)| k)).collect();
        v.sort();
        v
    }

    /// Номера без повторов, у всех опций графики есть подпись и значения, файл читается обратно тем же.
    #[test]
    fn table_roundtrip() {
        let mut ids: Vec<&str> = STRINGS.iter().map(|(k, _)| *k).collect();
        ids.sort();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n, "повтор номера строки");
        for c in crate::graphics::CHOICES {
            assert!(STRINGS.iter().any(|(k, _)| *k == c.text), "{}", c.text);
            for i in 0..c.values.len() {
                assert!(STRINGS.iter().any(|(k, _)| *k == format!("{}.{i}", c.text)), "{}.{i}", c.text);
            }
        }
        let back = parse(&document(STRINGS.iter()));
        assert_eq!(back.len(), STRINGS.len());
        for (k, v) in STRINGS {
            assert_eq!(back[*k], *v);
        }
        assert_eq!(trf("game.fov", &[("v", &90)]), "Угол обзора: 90°");
    }

    /// Английский файл релиза: те же номера и те же подстановки, что в таблице.
    #[test]
    fn english_file_matches_table() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("lang/exm-rust_strings_en.xml");
        let en = parse(&std::fs::read_to_string(&path).expect("lang/exm-rust_strings_en.xml"));
        for (k, v) in STRINGS {
            let e = en.get(*k).unwrap_or_else(|| panic!("нет перевода {k}"));
            assert_eq!(holes(e), holes(v), "{k}");
        }
        assert_eq!(en.len(), STRINGS.len(), "лишние номера в английском файле");
    }

    /// Выгрузка при первом запуске и дописывание недостающего к своему файлу без потери правок.
    #[test]
    fn init_writes_and_completes() {
        let dir = std::env::temp_dir().join(format!("exm-strings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        let _ = std::fs::remove_file(&path);
        init(&dir);
        assert_eq!(parse(&std::fs::read_to_string(&path).unwrap()).len(), STRINGS.len());
        std::fs::write(&path, document([("exm_sun", "Sun")].iter())).unwrap();
        init(&dir);
        let got = parse(&std::fs::read_to_string(&path).unwrap());
        assert_eq!((got.len(), got["exm_sun"].as_str()), (STRINGS.len(), "Sun"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
