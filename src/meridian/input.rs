//! М113 хранит раскладку по состояниям управления (CS_*), а базовая игра — по режимам (GS_*).

/// Только состояния, которым соответствует существующий режим движка.
/// CS_DOT и CS_TEAM_JOINING — отдельные состояния, не управление машиной.
pub(crate) fn base_mode(mode: &str) -> Option<&'static str> {
    match mode {
        "CS_VEHICLE" => Some("GS_GAME"),
        "CS_CINEMATIC" => Some("GS_CINEMATIC"),
        "CS_MAINMENU" => Some("GS_MAINMENU"),
        _ => None,
    }
}

/// Определяем формат самой раскладки, чтобы при перепривязке не записать в профиль GS_*.
pub(crate) fn is_mode(mode: &str) -> bool {
    base_mode(mode).is_some() || matches!(mode, "CS_DOT" | "CS_TEAM_JOINING" | "CS_NET_GAME_OVER")
}
