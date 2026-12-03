//! Интерфейс езды (окна `TruxxUIManager` на карте): главная панель, радар, спидометр, здоровье и
//! топливо, оружие, прицел, сведения о цели, сообщения, таймер. Окна и их файлы — из
//! `uiwindows.xml` (путь `pathToUiWindows` в `config.cfg`), по `id`. Окна своих классов собираются
//! из заготовок, как `GameDataSetup` и `CreateFromPattern` оригинала: заготовка заменяется окном
//! класса, нужные дети переезжают под него.

use super::{Rect, Sprite, Ui, WS_IS_VISIBLE};
use crate::drive::{Drive, GunStatus, InfoStatus, PlayerStatus};
use crate::level::Level;
use crate::formats::xml;
use crate::game::Game;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

/// Главное окно езды (`MainGameInterfaceWnd`) и его дети в порядке вставки (`GameDataSetup`):
/// первый ребёнок рисуется поверх остальных.
const MAIN: &str = "IW_WND_MAIN_GAME_INTERFACE";
const CHILDREN: [&str; 11] = [
    "IW_WND_RADAR",
    "IW_WND_DAMAGEINFO",
    "IW_WND_WEAPON_INFO_LIST",
    "IW_WND_FADING_MSG_LIST",
    "IW_WND_IMPORTANT_FADING_MSG_LIST",
    "IW_WND_COUNTER",
    "IW_WND_TARGET_INFO_IN_MAIN_INTERFACE",
    "IW_WND_CURSOR_MAIN",
    "IW_WND_IGROKA_MOCHAT",
    "IW_WND_SPEEDOMETER",
    "IW_WND_BOSS_INDICATOR",
];

/// Сведения о цели (`TargetInfoWnd`): имя с сокращением группировки, полосы и числа здоровья и
/// прочности, значки стойкости, расстояние. Цель пропала — окно гаснет за секунду и вынимается.
struct TargetInfo {
    wnd: usize,
    health_bar: usize,
    health: usize,
    durability_bar: usize,
    durability: usize,
    distance: usize,
    name: usize,
    resist: [usize; 3],
    /// Окно и все его потомки — им `SetAlpha` меняет альфу.
    subtree: Vec<usize>,
    /// Цель есть; когда началось угасание (мс).
    shown: bool,
    fade: Option<u64>,
}

impl TargetInfo {
    fn new(ui: &Ui, wnd: usize) -> Option<TargetInfo> {
        let f = |n: &str| ui.find(wnd, n);
        let mut subtree = Vec::new();
        let mut stack = vec![wnd];
        while let Some(w) = stack.pop() {
            subtree.push(w);
            stack.extend(ui.wnds[w].children.iter().copied());
        }
        Some(TargetInfo {
            wnd,
            health_bar: f("pbHealth")?,
            health: f("lblHealth")?,
            durability_bar: f("pbDurability")?,
            durability: f("lblDurability")?,
            distance: f("wndDistance")?,
            name: f("wndName")?,
            resist: [f("wndPiercingIco")?, f("wndBlastIco")?, f("wndEnergyIco")?],
            subtree,
            shown: false,
            fade: None,
        })
    }

    /// `SetAlpha`: альфа фона и текста окна и всех его детей поверх их нынешних цветов — имя
    /// гаснет тем цветом, каким его окрасило отношение к цели.
    fn set_alpha(&self, ui: &mut Ui, alpha: u32) {
        for &w in &self.subtree {
            let (color, text) = (ui.resolve(ui.wnds[w].color), ui.resolve(ui.wnds[w].text_color));
            ui.wnds[w].color = (alpha << 24) | (color & 0xFF_FFFF);
            ui.wnds[w].text_color = (alpha << 24) | (text & 0xFF_FFFF);
        }
    }

    /// `UpdateName`: полное имя объекта (`object_names.xml`, иначе прототипа) и « (сокращение)»
    /// группировки (`Belong_<N>_abb`).
    fn name(ui: &Ui, st: &InfoStatus) -> String {
        let full = ui.object_names.get(&st.name.to_ascii_lowercase()).or_else(|| ui.model_names.get(&st.prototype.to_ascii_lowercase())).cloned().unwrap_or_default();
        // Сеть: машина другого игрока — «ник (машина)».
        if let Some(nick) = st.nick.as_ref() {
            return if full.is_empty() { nick.clone() } else { format!("{nick} ({full})") };
        }
        let abb = ui.string(&format!("Belong_{}_abb", st.belong));
        if abb.is_empty() { full } else { format!("{full} ({abb})") }
    }

    /// `OnNewFrameForce`: цель сменилась — окно встаёт или начинает гаснуть; пока цель есть, каждый
    /// кадр — здоровье, прочность, расстояние и цвет имени по отношению.
    fn update(&mut self, ui: &mut Ui, main: usize, st: Option<&InfoStatus>, now: u64) {
        match st {
            Some(st) => {
                if !self.shown || self.fade.is_some() {
                    // `CheckAndShowTargetInfoWnd`: поверх всех детей главного окна.
                    if ui.wnds[self.wnd].parent.is_none() {
                        ui.wnds[self.wnd].parent = Some(main);
                        ui.wnds[main].children.push(self.wnd);
                    }
                    ui.move_first(main, self.wnd);
                    self.fade = None;
                    self.set_alpha(ui, 0xFF);
                    self.shown = true;
                }
                ui.wnds[self.name].caption = Self::name(ui, st);
                // `UpdateResistance`: значок, если кабина и кузов вместе держат вид урона вдесятеро.
                for (i, &w) in self.resist.iter().enumerate() {
                    ui.show(w, st.resist[i] >= 10.0);
                }
                let round = |v: f32| if v <= 0.0 { 0 } else if v >= 1.0 { v as i32 } else { 1 };
                ui.show(self.health_bar, true);
                if let Some(bar) = ui.wnds[self.health_bar].progress.as_mut() {
                    bar.set_max(st.health.1);
                    bar.set_cur(st.health.0);
                }
                ui.wnds[self.health].caption = round(st.health.0).to_string();
                ui.show(self.durability_bar, st.durability.is_some());
                ui.wnds[self.durability].caption = String::new();
                if let Some((cur, max)) = st.durability {
                    if let Some(bar) = ui.wnds[self.durability_bar].progress.as_mut() {
                        bar.set_max(max);
                        bar.set_cur(cur);
                    }
                    ui.wnds[self.durability].caption = round(cur).to_string();
                }
                // `UpdateDistance`: до километра — метры, дальше — километры с десятыми.
                ui.wnds[self.distance].caption = if st.distance < 1000.0 {
                    format!("{} {}", st.distance as i32, ui.string("m"))
                } else {
                    format!("{:.1} {}", st.distance * 0.001, ui.string("Km"))
                };
                // `UpdateToleranceColor`: враг — красный, нейтрал, союзник и свой — зелёный.
                ui.wnds[self.name].text_color = match st.tolerance {
                    crate::game::ENEMY => 0xFFFF_0000,
                    t if t > crate::game::ENEMY && t <= crate::game::OWN => 0xFF88_FF00,
                    _ => 5,
                };
            }
            None if self.shown => {
                // `OnBeforeRemoveFromWndStation`: окно гаснет за секунду с последними сведениями.
                let start = *self.fade.get_or_insert(now);
                if now < start + 1000 {
                    let alpha = (255.0 - (now - start) as f32 * 0.001 * 254.0).clamp(1.0, 255.0) as u32;
                    self.set_alpha(ui, alpha);
                } else {
                    ui.detach(self.wnd);
                    self.set_alpha(ui, 0xFF);
                    (self.shown, self.fade) = (false, None);
                }
            }
            None => {}
        }
    }
}

/// Радар (`RadarWnd`): вверху — куда едет машина игрока; стороны света, конус взгляда камеры,
/// машины и турели в радиусе обзора по отношению их группировок к игроку.
struct Radar {
    wnd: usize,
    /// Иконки `RadarVehicleOwnSmall`… по порядку `RadarIco`.
    icons: Vec<Option<PathBuf>>,
    camera_sight: Option<PathBuf>,
    player_vehicle: Option<PathBuf>,
    highlight: Option<PathBuf>,
    /// Север карты (`levelinfo.xml`, без него — −Z).
    north: glam::Vec3,
    /// Значки кадра: стороны света, турели, машины — текстура, место, размер, угол.
    worldsides: Vec<RadarItem>,
    turrets: Vec<RadarItem>,
    vehicles: Vec<RadarItem>,
    /// Точки маршрута карты (`m_navPointItems`) и табло расстояния до них по видам
    /// (`m_distances`: главный квест, побочный, своя метка) — показано ли табло.
    nav_points: Vec<RadarItem>,
    distances: Vec<(Digital, bool)>,
    /// Что разрешили скрипты (`m_bNavPointsAllowed`).
    nav_allowed: bool,
    /// Взгляд камеры относительно курса машины (радианы, по часовой).
    camera_angle: f32,
}

struct RadarItem {
    texture: Option<PathBuf>,
    at: (f32, f32),
    size: (f32, f32),
    angle: f32,
}

/// Радиус обзора радара по умолчанию (`defaultRadarScanRadius`); прочие числа радара — `layout::UiLayout`.
const RADAR_DEFAULT_SCAN: f32 = 500.0;

const RADAR_ICONS: [&str; 24] = [
    "RadarVehicleOwnSmall",
    "RadarVehicleOwnLarge",
    "RadarVehicleEnemySmall",
    "RadarVehicleEnemyLarge",
    "RadarVehicleNeutralSmall",
    "RadarVehicleNeutralLarge",
    "RadarVehicleAllySmall",
    "RadarVehicleAllyLarge",
    "RadarTurretOwnSmall",
    "RadarTurretOwnLarge",
    "RadarTurretEnemySmall",
    "RadarTurretEnemyLarge",
    "RadarTurretNeutralSmall",
    "RadarTurretNeutralLarge",
    "RadarTurretAllySmall",
    "RadarTurretAllyLarge",
    "RadarQuestMainFar",
    "RadarQuestMainNear",
    "RadarQuestUserFar",
    "RadarQuestUserNear",
    "RadarNavPointFar",
    "RadarNavPointNear",
    "RadarWorldsideNord",
    "RadarWorldsideSouth",
];

impl Radar {
    /// `GameDataSetup`: иконки и табло расстояний до точек маршрута (`NpDistance`); табло сразу
    /// спрятаны (`Show(false)` вне дерева окон — сразу в конечную точку анимации скрытия).
    fn new(game: &Game, ui: &mut Ui, wnd: usize, level: &str) -> Radar {
        let mut distances = Vec::new();
        for name in ["wndDistance_MainQuest", "wndDistance_UserQuest", "wndDistance_UserLocation"] {
            let Some(pattern) = ui.find(wnd, name) else {
                println!("интерфейс: в радаре нет {name}");
                continue;
            };
            let digital = Digital::from_pattern(ui, pattern, false);
            if let Some(end) = ui.wnds[digital.wnd].hide_anim.as_ref().map(|a| a.end) {
                (ui.wnds[digital.wnd].bounds.x, ui.wnds[digital.wnd].bounds.y) = end;
            }
            distances.push((digital, false));
        }
        let path = game.config_str("pathToLevelInfo").unwrap_or("data\\if\\diz\\levelinfo.xml").to_string();
        let north = super::game_path(game, &path)
            .and_then(|p| xml::load(&p).ok())
            .and_then(|doc| {
                let info = doc.children_named("LevelInfo").find(|i| i.attr("name").is_some_and(|n| n.eq_ignore_ascii_case(level)))?;
                let v: Vec<f32> = info.attr("north")?.split_whitespace().filter_map(|t| t.parse().ok()).collect();
                (v.len() == 3).then(|| glam::Vec3::new(v[0], v[1], v[2]))
            })
            .unwrap_or(glam::Vec3::new(0.0, 0.0, -1.0));
        Radar {
            wnd,
            icons: RADAR_ICONS.iter().map(|n| ui.icon(n)).collect(),
            camera_sight: ui.icon("CameraSight"),
            player_vehicle: ui.icon("RadarPlayerVehicle"),
            highlight: ui.icon("RadarHighlight"),
            north,
            worldsides: Vec::new(),
            turrets: Vec::new(),
            vehicles: Vec::new(),
            nav_points: Vec::new(),
            distances,
            nav_allowed: true,
            camera_angle: 0.0,
        }
    }

    /// `NpDistance::Show`: табло выезжает (`AnimationOnShow`) или уезжает (`AnimationOnHide`);
    /// анимаций пока нет — сразу в конечную точку.
    fn show_distance(ui: &mut Ui, d: &mut (Digital, bool), show: bool) {
        if d.1 == show {
            return;
        }
        d.1 = show;
        let w = &mut ui.wnds[d.0.wnd];
        let anim = if show { w.show_anim.as_ref() } else { w.hide_anim.as_ref() };
        if let Some(end) = anim.map(|a| a.end) {
            (w.bounds.x, w.bounds.y) = end;
        }
        if !show {
            d.0.clear(ui);
        }
    }

    /// Точки маршрута (`UpdateNavPointsOnNewFrame`) и расстояния до них (`UpdateDistancesOnNewFrame`):
    /// высота точки — как у машины игрока (`FixCoord`); дальше радиуса обзора — стрелка у края
    /// (`…Far`), ближе — значок (`…Near`); значок повёрнут от середины радара. Табло: до километра —
    /// метры, дальше — километры.
    fn update_nav(&mut self, ui: &mut Ui, st: &PlayerStatus, nav: &[(crate::journal::NavKind, glam::Vec3)], settings: &crate::script::RadarSettings) {
        let scan = settings.scan_radius.unwrap_or(RADAR_DEFAULT_SCAN);
        let heading = st.forward.x.atan2(st.forward.z);
        self.nav_allowed = settings.nav_points;
        self.nav_points.clear();
        let mut by_kind: [Option<f32>; 3] = [None; 3];
        for &(kind, p) in nav {
            let fixed = glam::Vec3::new(p.x, st.position.y, p.z);
            let c = fixed - st.position;
            let far = c.length() > scan;
            let (ico, size) = match (kind, far) {
                (crate::journal::NavKind::MainQuest, true) => (16, (16.0, 16.0)),
                (crate::journal::NavKind::MainQuest, false) => (17, (12.0, 12.0)),
                (crate::journal::NavKind::UserQuest, true) => (18, (16.0, 16.0)),
                (crate::journal::NavKind::UserQuest, false) => (19, (12.0, 12.0)),
                (crate::journal::NavKind::UserLocation, true) => (20, (16.0, 16.0)),
                (crate::journal::NavKind::UserLocation, false) => (21, (12.0, 12.0)),
            };
            let at = Self::to_radar(c, scan, heading, far);
            let angle = -(crate::ui::layout::get().radar_center - at.0).atan2(crate::ui::layout::get().radar_center - at.1);
            self.nav_points.push(RadarItem { texture: self.icons[ico].clone(), at, size, angle });
            by_kind[kind as usize] = Some(c.length());
        }
        for (i, d) in self.distances.iter_mut().enumerate() {
            let dist = by_kind.get(i).copied().flatten().filter(|_| settings.distances && settings.nav_points);
            Self::show_distance(ui, d, dist.is_some());
            if let Some(dist) = dist {
                if (dist as i32) < 1000 {
                    d.0.show_number(ui, dist as i32, 3, false);
                    d.0.show_symbol(ui, SYMBOL_METER);
                } else {
                    d.0.show_number(ui, (dist * 0.001) as i32, 3, false);
                    d.0.show_symbol(ui, SYMBOL_KILOMETER);
                }
            }
        }
    }

    /// `WorldToRadarCoords`: точка мира в окне радара, повернув по курсу машины. Стороны света
    /// (и точки маршрута дальше радиуса) прижимаются к краю.
    fn to_radar(c: glam::Vec3, scan: f32, heading: f32, edge: bool) -> (f32, f32) {
        let c = if edge { c.normalize_or_zero() * scan } else { c };
        let (sn, cs) = heading.sin_cos();
        let forward = c.z * cs + c.x * sn;
        let x = (c.x * cs - c.z * sn) / scan * crate::ui::layout::get().radar_radius + crate::ui::layout::get().radar_center;
        let y = -forward / scan * crate::ui::layout::get().radar_radius + crate::ui::layout::get().radar_center;
        (x, y)
    }

    /// `UpdateOnNewFrame`: стороны света, машины и турели (если разрешены); высота у всех — как у
    /// машины игрока (`FixCoord`), в радиусе обзора — по расстоянию на плоскости.
    fn update(&mut self, st: &PlayerStatus, objects: &[crate::drive::RadarObject], settings: &crate::script::RadarSettings, camera_yaw: f32) {
        let scan = settings.scan_radius.unwrap_or(RADAR_DEFAULT_SCAN);
        let heading = st.forward.x.atan2(st.forward.z);
        self.camera_angle = camera_yaw.to_radians() - heading;
        let south = glam::Vec3::new(-self.north.x, self.north.y, -self.north.z);
        self.worldsides = [(self.north, 22), (south, 23)]
            .into_iter()
            .map(|(dir, ico)| {
                let at = Self::to_radar(dir, scan, heading, true);
                RadarItem { texture: self.icons[ico].clone(), at, size: (8.0, 16.0), angle: -(crate::ui::layout::get().radar_center - at.0).atan2(crate::ui::layout::get().radar_center - at.1) }
            })
            .collect();
        self.vehicles.clear();
        self.turrets.clear();
        for o in objects {
            if o.turret && !settings.turrets || !o.turret && !settings.vehicles {
                continue;
            }
            let mut c = o.pos - st.position;
            c.y = 0.0;
            if c.length() > scan {
                continue;
            }
            // `GetIcoForVehicle`/`GetIcoForTurret`: свои, враги, нейтралы, союзники; на прицеле — крупнее.
            let base = match o.tolerance {
                crate::game::OWN => 0,
                crate::game::ENEMY => 2,
                crate::game::NEUTRAL => 4,
                crate::game::ALLY => 6,
                _ => continue,
            };
            let (ico, size) = match (o.turret, o.targeted) {
                (false, false) => (base, (12.0, 12.0)),
                (false, true) => (base + 1, (16.0, 16.0)),
                (true, t) => (base + 8 + t as usize, (14.0, 14.0)),
            };
            let item = RadarItem { texture: self.icons[ico].clone(), at: Self::to_radar(c, scan, heading, false), size, angle: 0.0 };
            if o.turret { &mut self.turrets } else { &mut self.vehicles }.push(item);
        }
    }

    /// `OnPaintOverChildren`: конус камеры, стороны света, машина игрока, турели, машины, подсветка.
    fn sprites(&self, ui: &Ui, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        let (hw, hh) = (crate::ui::layout::get().radar_camera_sight.0 * 0.5, crate::ui::layout::get().radar_camera_sight.1 * 0.5);
        out.push(rotated_about(self.camera_sight.clone(), (crate::ui::layout::get().radar_center + original.x, crate::ui::layout::get().radar_center + original.y - hh), (hw, hh), 0xFFFF_FFFF, self.camera_angle, (0.0, hh)));
        for item in &self.worldsides {
            out.push(rotated(item.texture.clone(), (item.at.0 + original.x, item.at.1 + original.y), (item.size.0 * 0.5, item.size.1 * 0.5), 0xFFFF_FFFF, item.angle));
        }
        let me = Rect::new(crate::ui::layout::get().radar_center - 8.0, crate::ui::layout::get().radar_center - 8.0, 16.0, 16.0);
        ui.imaged(original, clipped, &me, 0xFFFF_FFFF, self.player_vehicle.clone(), [0.0, 0.0, 1.0, 1.0], out);
        let nav = if self.nav_allowed { &self.nav_points[..] } else { &[] };
        for item in self.turrets.iter().chain(&self.vehicles).chain(nav) {
            out.push(rotated(item.texture.clone(), (item.at.0 + original.x, item.at.1 + original.y), (item.size.0 * 0.5, item.size.1 * 0.5), 0xFFFF_FFFF, item.angle));
        }
        let hl = Rect::new(crate::ui::layout::get().radar_highlight.0, crate::ui::layout::get().radar_highlight.0, crate::ui::layout::get().radar_highlight.1, crate::ui::layout::get().radar_highlight.1);
        ui.imaged(original, clipped, &hl, 0xFFFF_FFFF, self.highlight.clone(), [0.0, 0.0, 1.0, 1.0], out);
    }
}

/// Заготовка строки оружия (`WeaponInfoWnd::Pattern`): окно строки и его дети, вынутые из списка;
/// места детей — от левого верха окна строки.
struct WeaponPattern {
    base: usize,
    ico: usize,
    charge: usize,
    ammo: usize,
    bg: usize,
    can_shot_bg: usize,
    group: usize,
}

/// Строка оружия (`WeaponInfoWnd`): гнездо, группа и её окна.
struct WeaponItem {
    slot: String,
    group: usize,
    wnd: usize,
    charge: usize,
    ammo: usize,
    can_shot_bg: usize,
}

/// Список оружия на экране езды (`WeaponInfoList`, вид `TYPE_IN_MAIN_INTERFACE`): по строке на
/// орудие, строки по группам сверху вниз между украшениями сверху и снизу.
struct WeaponList {
    wnd: usize,
    decor_top: usize,
    decor_bottom: usize,
    pattern: WeaponPattern,
    items: Vec<WeaponItem>,
    /// Орудия, под которые собраны строки (гнездо и прототип).
    built: Option<Vec<(String, String)>>,
    /// Полоса заряда: готово и перезарядка (иконка `ChargeBar`).
    bar_ready: Option<PathBuf>,
    bar_recharging: Option<PathBuf>,
}

/// Промежуток между группами (`m_bigSpace`), групп всего (`GetNumOfGroups`).
const WEAPON_BIG_SPACE: f32 = 5.0;
const WEAPON_GROUPS: usize = 5;

impl WeaponList {
    /// `GameDataSetup` и `WeaponInfoWnd::LoadPattern`: украшения, заготовка строки и её дети.
    fn new(ui: &mut Ui, wnd: usize) -> Option<WeaponList> {
        let decor_top = ui.find(wnd, "wndDecorTop")?;
        let decor_bottom = ui.find(wnd, "wndDecorBottom")?;
        let base = ui.find(wnd, "WeaponInfoWnd")?;
        ui.detach(base);
        let base_bounds = ui.wnds[base].bounds;
        let mut take = |name: &str| -> Option<usize> {
            let c = ui.find(wnd, name)?;
            ui.detach(c);
            ui.wnds[c].bounds.x -= base_bounds.x;
            ui.wnds[c].bounds.y -= base_bounds.y;
            Some(c)
        };
        let pattern = WeaponPattern { ico: take("wndIco")?, charge: take("wndCharge")?, ammo: take("wndAmmo")?, bg: take("wndBg")?, can_shot_bg: take("wndCanShotBg")?, group: take("wndGroup")?, base };
        Some(WeaponList {
            wnd,
            decor_top,
            decor_bottom,
            pattern,
            items: Vec::new(),
            built: None,
            bar_ready: ui.icon_at("ChargeBar", 0),
            bar_recharging: ui.icon_at("ChargeBar", 1),
        })
    }

    /// `CreateItems`: строки по орудиям в порядке имён гнёзд (части машины лежат в словаре по
    /// имени), каждая — поверх прежних; потом раскладка.
    fn rebuild(&mut self, ui: &mut Ui, guns: &[GunStatus]) {
        for item in self.items.drain(..) {
            ui.detach(item.wnd);
        }
        let mut order: Vec<&GunStatus> = guns.iter().collect();
        order.sort_by(|a, b| a.slot.as_bytes().cmp(b.slot.as_bytes()));
        for g in order {
            // Строки — по группам оружия (`WeaponInfoList::CreateItems` по менеджеру групп); орудие вне групп не
            // показывается.
            let Some(group) = g.group else { continue };
            // `SetupForGun` и `CreateChildren`: каждый ребёнок встаёт поверх прежних.
            let p = &self.pattern;
            let wnd = ui.clone_under(p.base, "WeaponInfoWnd", self.wnd);
            let charge = ui.clone_under(p.charge, "ProgressBarWnd", wnd);
            ui.clone_under(p.bg, "ImageWnd", wnd);
            let can_shot_bg = ui.clone_under(p.can_shot_bg, "ImageWnd", wnd);
            let ico = ui.clone_under(p.ico, "ImageWnd", wnd);
            let ammo = ui.clone_under(p.ammo, "Wnd", wnd);
            let label = ui.clone_under(p.group, "Wnd", wnd);
            ui.wnds[ico].image = ui.icon_at(&g.prototype, 1);
            ui.wnds[label].caption = (group + 1).to_string();
            if !g.with_charging {
                if let Some(bar) = ui.wnds[charge].progress.as_mut() {
                    bar.set_max(100.0);
                    bar.set_cur(100.0);
                    bar.texture = self.bar_ready.clone();
                }
            }
            self.items.push(WeaponItem { slot: g.slot.clone(), group, wnd, charge, ammo, can_shot_bg });
        }
        self.layout(ui);
    }

    /// `RecalcLayotInMainInterface`: строки группы — вплотную от низа верхнего украшения, группы —
    /// через промежуток; нижнее украшение — сразу за последней, список вытягивается до него.
    fn layout(&self, ui: &mut Ui) {
        if self.items.is_empty() {
            ui.wnds[self.wnd].bounds.h = 0.0;
            return;
        }
        let base = ui.wnds[self.pattern.base].bounds;
        let top = ui.wnds[self.decor_top].bounds;
        let mut y = top.y + top.h;
        for group in 0..WEAPON_GROUPS {
            let items: Vec<&WeaponItem> = self.items.iter().filter(|i| i.group == group).collect();
            for (i, item) in items.iter().enumerate() {
                let b = &mut ui.wnds[item.wnd].bounds;
                b.x = base.x;
                b.y = i as f32 * base.h + y;
            }
            if !items.is_empty() {
                y += items.len() as f32 * base.h + WEAPON_BIG_SPACE;
            }
        }
        let bottom_h = ui.wnds[self.decor_bottom].bounds.h;
        let h = y - WEAPON_BIG_SPACE + bottom_h;
        ui.wnds[self.wnd].bounds.h = h;
        ui.wnds[self.decor_bottom].bounds.y = h - bottom_h;
    }

    /// Кадр: строки пересобираются, если сменились орудия (`UpdateOnVehiclePartChanged`); у каждой —
    /// заряд, запас и подсветка «можно стрелять» (`WeaponInfoWnd::UpdateOnNewFrame`).
    fn update(&mut self, ui: &mut Ui, guns: &[GunStatus]) {
        let key: Vec<(String, String)> = guns.iter().map(|g| (g.slot.clone(), format!("{}:{:?}", g.prototype, g.group))).collect();
        if self.built.as_ref() != Some(&key) {
            self.rebuild(ui, guns);
            self.built = Some(key);
        }
        for item in &self.items {
            let Some(g) = guns.iter().find(|g| g.slot == item.slot) else { continue };
            // `UpdateCharge`: готово — обойма, иначе — ход перезарядки.
            if let Some(bar) = ui.wnds[item.charge].progress.as_mut() {
                if g.ready {
                    bar.set_max(g.charge_size as f32);
                    bar.set_cur(g.shells as f32);
                    bar.texture = self.bar_ready.clone();
                } else {
                    bar.set_max(g.recharging_time);
                    bar.set_cur(g.recharging);
                    bar.texture = self.bar_recharging.clone();
                }
            }
            // `UpdateAmmo`: запас и обойма — только у перезаряжаемых с ограниченным запасом.
            ui.wnds[item.ammo].caption = match (g.with_charging, g.pool) {
                (true, Some(pool)) => (pool + g.shells).to_string(),
                _ => String::new(),
            };
            ui.show(item.can_shot_bg, g.can_fire);
        }
    }
}

/// Индикатор урона по краям экрана (`IgrokaMochatWnd`): края слева, сверху, справа, снизу —
/// картинки и места взяты у детей-заготовок, сами дети убраны.
struct Borders {
    wnd: usize,
    texture: [Option<PathBuf>; 4],
    bounds: [Rect; 4],
    /// Альфа края: −1 — непрозрачный, 0 — не рисуется.
    alpha: [i32; 4],
    /// Когда край вспыхнул (мс).
    start: [Option<u64>; 4],
}

impl Borders {
    fn new(ui: &mut Ui, wnd: usize) -> Borders {
        let mut b = Borders { wnd, texture: Default::default(), bounds: [Rect::new(0.0, 0.0, 0.0, 0.0); 4], alpha: [-1; 4], start: [None; 4] };
        for (i, name) in ["borderLeft", "borderTop", "borderRight", "borderBottom"].into_iter().enumerate() {
            let Some(c) = ui.find(wnd, name).filter(|&c| ui.wnds[c].class == "ImageWnd") else {
                println!("интерфейс: нет {name} в индикаторе урона");
                continue;
            };
            b.texture[i] = ui.wnds[c].image.clone();
            b.bounds[i] = ui.wnds[c].bounds;
            ui.detach(c);
        }
        b
    }

    /// `OnPlayerVehicleDamaged`: вспыхивают края со стороны обидчика, без обидчика — все.
    /// Постэффектов урона (`DamageStatic`, `DamageBlast`…) в движке пока нет.
    fn hit(&mut self, from: Option<glam::Vec3>, camera: (glam::Vec3, f32), now: u64) {
        for i in Self::sides(from, camera) {
            self.alpha[i] = 0xFF;
            self.start[i] = Some(now);
        }
    }

    /// `GetBordersByAttackerId`: направление на обидчика от камеры относительно её взгляда —
    /// восемь секторов по 45°, прямо — верхний край, наискось — два соседних. В восстановленном
    /// оригинале сектор считается запутанно (ветвление не прочитано дословно); здесь — по его
    /// очевидному смыслу: сектор «вперёд» — с середины на взгляде.
    fn sides(from: Option<glam::Vec3>, camera: (glam::Vec3, f32)) -> Vec<usize> {
        const SECTORS: [[Option<usize>; 2]; 8] = [
            [Some(1), None],
            [Some(1), Some(2)],
            [Some(2), None],
            [Some(2), Some(3)],
            [Some(3), None],
            [Some(3), Some(0)],
            [Some(0), None],
            [Some(0), Some(1)],
        ];
        let Some(at) = from else { return vec![0, 1, 2, 3] };
        let d = at - camera.0;
        let tau = std::f32::consts::TAU;
        let angle = (d.x.atan2(d.z) - camera.1.to_radians()).rem_euclid(tau);
        let sector = ((angle + tau / 16.0) / (tau / 8.0)) as usize % 8;
        SECTORS[sector].iter().flatten().copied().collect()
    }

    /// `OnNewFrame`: через 310 мс вспышка кончается; первые 10 мс край непрозрачный, дальше гаснет
    /// за 300 мс.
    fn tick(&mut self, now: u64) {
        for i in 0..4 {
            if self.start[i].is_some_and(|s| now >= s + 310) {
                self.start[i] = None;
            }
            self.alpha[i] = match self.start[i] {
                None => 0,
                Some(s) if now >= s + 10 => {
                    let a = ((1.0 - (now - s - 10) as f64 * 0.003_333_333_4) * 255.0) as i32;
                    if a < 0 {
                        0
                    } else if a > 255 {
                        -1
                    } else {
                        a
                    }
                }
                Some(_) => -1,
            };
        }
    }
}

/// Символ табло (`ElectronicDigitalWnd::Symbol`): цифры 0…9, двоеточие, «м», «км».
const SYMBOL_COLON: u8 = 10;
const SYMBOL_METER: u8 = 11;
const SYMBOL_KILOMETER: u8 = 12;

/// Электронное табло (`ElectronicDigitalWnd`): окна-цифры, слева направо.
struct Digital {
    wnd: usize,
    slots: Vec<usize>,
    reserved: Vec<bool>,
    symbols: Vec<Option<u8>>,
    /// Крупные цифры (`DIGITAL_SIZE_LARGE`).
    large: bool,
}

impl Digital {
    /// `CreateFromPattern`: окна-цифры — дети родителя образца с именем, содержащим «имя_», по
    /// порядку имён; встают под табло, табло — в конец детей родителя.
    fn from_pattern(ui: &mut Ui, pattern: usize, large: bool) -> Digital {
        let parent = ui.wnds[pattern].parent.unwrap_or(ui.root);
        let base = format!("{}_", ui.wnds[pattern].name);
        let mut digits: Vec<(String, usize)> = ui.wnds[parent].children.iter().filter(|&&c| ui.wnds[c].class == "ImageWnd" && ui.wnds[c].name.contains(&base)).map(|&c| (ui.wnds[c].name.clone(), c)).collect();
        digits.sort();
        let wnd = ui.from_pattern(pattern, "ElectronicDigitalWnd");
        let color = ui.wnds[wnd].text_color;
        let mut slots = Vec::new();
        for (_, d) in digits {
            ui.reparent(d, wnd);
            ui.wnds[d].color = color;
            ui.show(d, false);
            ui.wnds[d].image = None;
            slots.push(d);
        }
        let n = slots.len();
        Digital { wnd, slots, reserved: vec![false; n], symbols: vec![None; n], large }
    }

    fn texture(ui: &Ui, symbol: u8, large: bool) -> Option<std::path::PathBuf> {
        let s = match symbol {
            0..=9 => symbol.to_string(),
            SYMBOL_COLON => "Colon".into(),
            SYMBOL_METER => "Meter".into(),
            SYMBOL_KILOMETER => "Kilometer".into(),
            _ => return None,
        };
        ui.icon(&format!("Symbol_{s}_{}", if large { "Large" } else { "Small" }))
    }

    fn set(&mut self, ui: &mut Ui, slot: usize, symbol: Option<u8>) {
        self.reserved[slot] = true;
        self.symbols[slot] = symbol;
        let w = self.slots[slot];
        ui.show(w, symbol.is_some());
        ui.wnds[w].image = symbol.and_then(|s| Self::texture(ui, s, self.large));
    }

    /// `Clear`: все цифры погашены.
    fn clear(&mut self, ui: &mut Ui) {
        for i in 0..self.slots.len() {
            self.reserved[i] = false;
            self.symbols[i] = None;
            let w = self.slots[i];
            ui.show(w, false);
            ui.wnds[w].image = None;
        }
    }

    /// `ShowNumber`: число вправо в `reserved` мест (`%*d`), лишнее обрезается; пустые места —
    /// погашены или нули (`pad`).
    fn show_number(&mut self, ui: &mut Ui, number: i32, reserved: usize, pad: bool) {
        self.clear(ui);
        self.append_number(ui, number, reserved, pad);
    }

    /// `ShowNumber(число, true, …)`: число дальше уже показанного, без очистки.
    fn append_number(&mut self, ui: &mut Ui, number: i32, reserved: usize, pad: bool) {
        let mut text = format!("{:>width$}", number.max(0), width = reserved);
        text.truncate(reserved);
        for ch in text.chars() {
            let symbol = match ch {
                ' ' => pad.then_some(0),
                c => c.to_digit(10).map(|d| d as u8),
            };
            if let Some(slot) = self.reserved.iter().position(|r| !r) {
                self.set(ui, slot, symbol);
            }
        }
    }

    /// `ShowSymbol(символ, true, 1, false)`: знак в первое свободное место.
    fn show_symbol(&mut self, ui: &mut Ui, symbol: u8) {
        if let Some(slot) = self.reserved.iter().position(|r| !r) {
            self.set(ui, slot, Some(symbol));
        }
    }

    fn set_color(&self, ui: &mut Ui, color: u32) {
        for &w in &self.slots {
            ui.wnds[w].color = color;
        }
    }
}

/// Мигающая лампа (`TwinklingLampWnd`): горит, когда доля ≤ 0,25, мигает раз в 300 мс, пока доля
/// больше нуля.
struct Lamp {
    wnd: usize,
    value: f32,
    max: f32,
}

impl Lamp {
    fn from_pattern(ui: &mut Ui, pattern: usize) -> Lamp {
        Lamp { wnd: ui.from_pattern(pattern, "TwinklingLampWnd"), value: 0.0, max: 0.0 }
    }

    /// `UpdateLamp` (из `OnTick`).
    fn tick(&self, ui: &mut Ui, now_ms: u64) {
        let share = if self.max == 0.0 { 0.0 } else { self.value / self.max };
        let show = if share <= 0.25 {
            if share > 0.0 { (now_ms / 300) & 1 == 1 } else { true }
        } else {
            false
        };
        ui.show(self.wnd, show);
    }
}

/// Индикатор здоровья или топлива на главной панели (`HealthIndicatorInMainInterfaceWnd`,
/// `FuelIndicatorInMainInterfaceWnd`): полоса, лампа, число.
struct Gauge {
    bar: usize,
    lamp: Option<Lamp>,
    value: Option<Digital>,
    prev: (f32, f32),
    /// Подпись подсказки «подпись: тек/макс» на полосе и числе — только в окне характеристик
    /// (`TYPE_IN_CHARACTERISTIC_WND` → `UpdateTooltip`; №332).
    tip: Option<String>,
}

impl Gauge {
    /// `CreateFromPattern`: из образца `pattern` (`wndHealth`, `wndFuel`) и окон накладки, лампы,
    /// полосы и числа его родителя — в этом порядке они встают под индикатор.
    fn from_pattern(ui: &mut Ui, pattern: usize, lamp: &str, bar: &str, value: &str, overlay: &str) -> Option<(usize, Gauge)> {
        let parent = ui.wnds[pattern].parent?;
        let me = {
            let mut w = ui.wnds[pattern].clone();
            w.class = "Indicator".into();
            w.children.clear();
            w.parent = None;
            ui.wnds.push(w);
            ui.wnds.len() - 1
        };
        let adopt = |ui: &mut Ui, child: usize| {
            ui.detach(child);
            let (px, py) = (ui.wnds[me].bounds.x, ui.wnds[me].bounds.y);
            ui.wnds[child].bounds.x -= px;
            ui.wnds[child].bounds.y -= py;
            ui.wnds[child].parent = Some(me);
            ui.wnds[me].children.push(child);
        };
        if let Some(o) = ui.find(parent, overlay) {
            adopt(ui, o);
        }
        let lamp = ui.find(parent, lamp).filter(|&l| ui.wnds[l].class == "ImageWnd").map(|l| Lamp::from_pattern(ui, l));
        if let Some(l) = &lamp {
            adopt(ui, l.wnd);
        }
        let bar = ui.find(parent, bar).filter(|&b| ui.wnds[b].progress.is_some())?;
        adopt(ui, bar);
        let value = ui.find(parent, value).map(|v| Digital::from_pattern(ui, v, true));
        if let Some(v) = &value {
            adopt(ui, v.wnd);
        }
        ui.detach(pattern);
        ui.wnds[me].parent = Some(parent);
        ui.wnds[parent].children.push(me);
        Some((me, Gauge { bar, lamp, value, prev: (f32::NAN, f32::NAN), tip: None }))
    }

    /// `FullUpdate`: полоса, число (округлённое к ближайшему), лампа — когда значение сменилось; в окне
    /// характеристик — и подсказка `UpdateTooltip` (числа округлены к ближайшему, как `lrintf`).
    fn update(&mut self, ui: &mut Ui, cur: f32, max: f32) {
        if (cur, max) != self.prev {
            if let Some(label) = &self.tip {
                let text = format!("{label}: {}/{}", cur.round_ties_even() as i32, max.round_ties_even() as i32);
                ui.wnds[self.bar].tip = text.clone();
                if let Some(v) = &self.value {
                    ui.wnds[v.wnd].tip = text;
                }
            }
            if let Some(p) = ui.wnds[self.bar].progress.as_mut() {
                p.set_max(max);
                p.set_cur(cur);
            }
            if let Some(v) = self.value.as_mut() {
                v.show_number(ui, cur.round_ties_even() as i32, 4, false);
            }
            if let Some(l) = self.lamp.as_mut() {
                (l.value, l.max) = (cur, max);
            }
        }
        self.prev = (cur, max);
    }
}

/// Окно повреждений (`DamageInfoWnd`: на главной панели и в окне характеристик машины игрока): здоровье и
/// топливо — индикаторы, прочность кабины и кузова — цветом картинки.
#[derive(Default)]
pub struct DamageInfo {
    health: Option<Gauge>,
    fuel: Option<Gauge>,
    cabin: Option<usize>,
    basket: Option<usize>,
    /// Окно характеристик (`TYPE_IN_CHARACTERISTIC_WND`): подписи подсказок прочности кабины и кузова
    /// (`CabinDurability`, `BasketDurability`) и прошлые числа, по смене которых подсказка пишется заново.
    part_tips: Option<[String; 2]>,
    part_prev: [Option<(f32, f32)>; 2],
}

impl DamageInfo {
    /// `DamageInfoWnd::GameDataSetup`: здоровье, прочность кабины и кузова, топливо; потом они подняты наверх в
    /// порядке здоровье, топливо, кабина, кузов. `characteristic` — окно характеристик машины (у его индикаторов
    /// подсказка «тек/макс», у главной панели — нет).
    pub fn setup(ui: &mut Ui, root: usize, characteristic: bool) -> DamageInfo {
        let health = ui.find(root, "wndHealth").and_then(|p| Gauge::from_pattern(ui, p, "wndLowHpLamp", "wndHpProgressBar", "wndHpValue", "wndHpProgressBarOverlay"));
        let cabin = ui.find(root, "wndCabinDurability").filter(|&c| ui.wnds[c].class == "ImageWnd").map(|c| ui.from_pattern(c, "ImageWnd"));
        let basket = ui.find(root, "wndBasketDurability").filter(|&c| ui.wnds[c].class == "ImageWnd").map(|c| ui.from_pattern(c, "ImageWnd"));
        let fuel = ui.find(root, "wndFuel").and_then(|p| Gauge::from_pattern(ui, p, "wndLowFuelLamp", "wndFuelProgressBar", "wndFuelValue", "wndFuelProgressBarOverlay"));
        for w in [health.as_ref().map(|h| h.0), fuel.as_ref().map(|f| f.0), cabin, basket].into_iter().flatten() {
            let parent = ui.wnds[w].parent.unwrap_or(root);
            ui.move_first(parent, w);
        }
        let (mut health, mut fuel) = (health.map(|h| h.1), fuel.map(|f| f.1));
        let mut part_tips = None;
        if characteristic {
            // Подписи — `GetStringByStringId0` (`Construction`, `Fuel`, `CabinDurability`, `BasketDurability`).
            if let Some(g) = health.as_mut() {
                g.tip = Some(ui.string("Construction"));
            }
            if let Some(g) = fuel.as_mut() {
                g.tip = Some(ui.string("Fuel"));
            }
            part_tips = Some([ui.string("CabinDurability"), ui.string("BasketDurability")]);
        }
        DamageInfo { health, fuel, cabin, basket, part_tips, part_prev: [None; 2] }
    }

    /// Кадр (`OnNewFrame`): индикаторы, лампы, цвет прочности частей.
    pub fn update(&mut self, ui: &mut Ui, st: &crate::drive::PlayerStatus, now: u64) {
        if let Some(g) = self.health.as_mut() {
            g.update(ui, st.health.0, st.health.1);
        }
        if let Some(g) = self.fuel.as_mut() {
            g.update(ui, st.fuel.0, st.fuel.1);
        }
        for g in [self.health.as_ref(), self.fuel.as_ref()].into_iter().flatten() {
            if let Some(l) = &g.lamp {
                l.tick(ui, now);
            }
        }
        for (i, (w, part)) in [(self.cabin, st.cabin), (self.basket, st.basket)].into_iter().enumerate() {
            if let Some(w) = w {
                let (cur, max) = part.unwrap_or((0.0, 0.0));
                ui.wnds[w].color = durability_color(cur, max);
                // `DurabilityIndicatorInMainInterfaceWnd::UpdateTooltip`: числа — отбрасыванием дробной части.
                if let Some(labels) = &self.part_tips {
                    if self.part_prev[i] != Some((cur, max)) {
                        ui.wnds[w].tip = format!("{}: {}/{}", labels[i], cur as i32, max as i32);
                        self.part_prev[i] = Some((cur, max));
                    }
                }
            }
        }
    }
}

/// Цвет прочности части (`DurabilityIndicatorInMainInterfaceWnd::GetColorByValue`).
fn durability_color(cur: f32, max: f32) -> u32 {
    if max == 0.0 {
        return 0xFF66_6666;
    }
    match cur / max {
        v if v < 0.001 => 0xFF66_6666,
        v if v <= 0.1 => 0xFFFF_3800,
        v if v <= 0.2 => 0xFFFF_5200,
        v if v <= 0.300_000_01 => 0xFFFF_6E00,
        v if v <= 0.400_000_01 => 0xFFFF_8F00,
        v if v <= 0.5 => 0xFFFF_A100,
        v if v <= 0.600_000_02 => 0xFFF2_B200,
        v if v <= 0.699_999_99 => 0xFFDD_C000,
        v if v <= 0.800_000_01 => 0xFFC3_CC00,
        v if v <= 0.899_999_98 => 0xFFA9_D700,
        v if v > 1.0 => 0xFFFF_FFFF,
        _ => 0xFF87_E400,
    }
}

/// Состояние сообщения (`FadingMsgItem`): показ, угасание, скрыто.
#[derive(Clone, Copy, PartialEq)]
enum MsgState {
    Show,
    Fade,
    Hide,
}

struct MsgItem {
    wnd: usize,
    state: MsgState,
    /// Мс в нынешнем состоянии.
    time: f32,
    /// Цвета фона и текста без угасания.
    color: u32,
    text_color: u32,
}

/// Список всплывающих сообщений (`FadingMsgList`): обычные — снизу вверх у левого края, до трёх;
/// важные — сверху вниз по центру, по одному.
struct FadingList {
    wnd: usize,
    important: bool,
    items: std::collections::VecDeque<MsgItem>,
    max_h: f32,
    extra_h: f32,
}

/// Числа сообщений (`AuxInfo`): промежуток, показ и угасание (мс), поля.
const MSG_SPACE: f32 = 8.0;
const MSG_SHOW_MS: f32 = 5000.0;
const MSG_FADE_MS: f32 = 1500.0;
const MSG_EDGE: (f32, f32) = (10.0, 5.0);
/// Кегль важных сообщений (`FadingMsgItem::AuxInfo::m_importantFontSize`).
const IMPORTANT_FONT_SIZE: f32 = 16.0;

impl FadingList {
    /// `GameDataSetup`: обычные — `IW_WND_FADING_MSG_LIST`, важные — `IW_WND_IMPORTANT_FADING_MSG_LIST`.
    fn new(ui: &Ui, wnd: usize, important: bool) -> FadingList {
        let extra_h = if important { 46.0 } else { 40.0 };
        FadingList { wnd, important, items: Default::default(), max_h: ui.wnds[wnd].bounds.h - extra_h, extra_h }
    }

    fn summary_h(&self, ui: &Ui) -> f32 {
        if self.items.is_empty() {
            return 0.0;
        }
        self.items.iter().map(|i| ui.wnds[i.wnd].bounds.h).sum::<f32>() + (self.items.len() - 1) as f32 * MSG_SPACE
    }

    /// `AddMsgT`: `SetupForMsg` и `InsertMsg`.
    fn add(&mut self, ui: &mut Ui, text: String) {
        let important = self.important;
        let w = ui.wnds[self.wnd].bounds.w;
        // Шрифт: обычные — 1, важные — шрифт 0, пересозданный кеглем 16 (`help::GetScaledFontId(0, m_importantFontSize)`).
        let font = if important { super::text::scaled_font(&mut ui.fonts, 0, IMPORTANT_FONT_SIZE) } else { 1 };
        let text_h = ui.fonts.get(font).map_or(0.0, |f| {
            let lines = super::text::wrap(f, &text, 0.0, 0.0, w - MSG_EDGE.0 * 2.0);
            lines.last().map_or(0.0, |l| l.y + super::text::extent(f, &l.text).1)
        });
        let h = (MSG_EDGE.1 * 2.0 + text_h).max(if important { 38.0 } else { 32.0 });
        let mut attrs = HashMap::new();
        attrs.insert("wrap".to_string(), "2".to_string());
        let item = super::Wnd {
            name: "FadingMsgItem".into(),
            class: "FadingMsgItem".into(),
            bounds: Rect::new(0.0, if important { 0.0 } else { ui.wnds[self.wnd].bounds.h - h }, w, h),
            style: if important { 3840 } else { 2816 },
            color: 0,
            text_color: 0xFFFF_FFFF,
            caption: text,
            tip: String::new(),
            font: font as i32,
            format: if important { super::text::TF_CENTER } else { super::text::TF_LEFT },
            pane: "defaultWnd".to_string(),
            pane_flags: 0,
            client_edges: [MSG_EDGE.0, MSG_EDGE.1, MSG_EDGE.0, MSG_EDGE.1],
            back: ui.icon("FadingMsgBg"),
            image: None,
            attrs,
            parent: None,
            children: Vec::new(),
            offset: (0.0, 0.0),
            show_anim: None,
            hide_anim: None,
            progress: None,
            model: None,
        };
        let id = ui.add(item, self.wnd);
        let color = ui.resolve(0);
        let new = MsgItem { wnd: id, state: MsgState::Show, time: 0.0, color, text_color: 0xFFFF_FFFF };
        // `InsertMsg`: место есть — в конец; список полон, но влезает с запасом — старейшее гаснет;
        // иначе старые выбрасываются.
        let max = if important { 1 } else { 3 };
        while !self.items.is_empty() {
            let needed = MSG_SPACE + self.summary_h(ui) + h;
            if self.max_h >= needed && self.items.len() < max {
                break;
            }
            if self.extra_h + self.max_h >= needed && self.items.len() == max {
                if let Some(old) = self.items.front_mut() {
                    if old.state != MsgState::Fade {
                        (old.state, old.time) = (MsgState::Fade, 0.0);
                    }
                }
                self.items.push_back(new);
                self.layout(ui);
                return;
            }
            self.pop_front(ui);
        }
        self.items.push_back(new);
        self.layout(ui);
    }

    fn pop_front(&mut self, ui: &mut Ui) {
        if let Some(i) = self.items.pop_front() {
            ui.detach(i.wnd);
        }
        self.layout(ui);
    }

    /// `RecalcLayot`: новейшее — у края (обычные — снизу, важные — сверху), старые дальше.
    fn layout(&self, ui: &mut Ui) {
        let down = self.important;
        let mut anchor = if down { 0.0 } else { ui.wnds[self.wnd].bounds.h };
        for i in self.items.iter().rev() {
            let b = &mut ui.wnds[i.wnd].bounds;
            if down {
                b.y = anchor;
                anchor += b.h + MSG_SPACE;
            } else {
                anchor -= b.h;
                b.y = anchor;
                anchor -= MSG_SPACE;
            }
        }
    }

    /// `OnNewFrame`: показ, угасание (альфа фона и текста), скрытые — прочь.
    fn tick(&mut self, ui: &mut Ui, dt_ms: f32) {
        for i in self.items.iter_mut() {
            i.time += dt_ms;
            match i.state {
                MsgState::Show if i.time >= MSG_SHOW_MS => (i.state, i.time) = (MsgState::Fade, 0.0),
                MsgState::Fade if i.time < MSG_FADE_MS => {
                    let alpha = ((1.0 - i.time / MSG_FADE_MS) * 255.0) as i32;
                    let a = alpha.clamp(1, 255) as u32;
                    ui.wnds[i.wnd].color = (a << 24) | (i.color & 0xFF_FFFF);
                    ui.wnds[i.wnd].text_color = (a << 24) | (i.text_color & 0xFF_FFFF);
                }
                MsgState::Fade => i.state = MsgState::Hide,
                _ => {}
            }
        }
        while self.items.front().is_some_and(|i| i.state == MsgState::Hide) {
            self.pop_front(ui);
        }
    }
}

#[cfg(test)]
mod fading_message_tests {
    use super::*;

    #[test]
    fn fading_message_opacity_applies_to_every_text_color() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let mut ui = Ui::new(&game, "r1m1", 1024.0, 768.0);
        let parent = ui.clone_under(ui.root, "Wnd", ui.root);
        ui.wnds[parent].bounds = Rect::new(0.0, 0.0, 350.0, 150.0);

        for important in [false, true] {
            let mut list = FadingList::new(&ui, parent, important);
            list.add(&mut ui, "A @ffff0000B|C @8000ff00D".into());
            let id = list.items[0].wnd;
            let draw = |ui: &Ui| {
                let wnd = &ui.wnds[id];
                let mut glyphs = Vec::new();
                ui.draw_wnd_text(wnd, &wnd.bounds, &wnd.bounds, &mut glyphs);
                glyphs
            };

            let shown = draw(&ui);
            assert!(shown.iter().any(|g| g.color == 0xFFFF_FFFF));
            assert!(shown.iter().any(|g| g.color == 0x8000_FF00));
            let red_rows: Vec<_> = shown.iter().filter(|g| g.color == 0xFFFF_0000).map(|g| g.rect.y).collect();
            assert!(red_rows.iter().any(|&y| y > red_rows[0]));

            list.tick(&mut ui, MSG_SHOW_MS);
            list.tick(&mut ui, MSG_FADE_MS / 2.0);
            let faded = draw(&ui);
            assert_eq!(shown.len(), faded.len());
            for (shown, faded) in shown.iter().zip(&faded) {
                let alpha = (shown.color >> 24) * 127 / 255;
                assert_eq!(faded.color, (alpha << 24) | (shown.color & 0xFF_FFFF), "important={important}");
            }

            list.tick(&mut ui, MSG_FADE_MS / 2.0);
            assert!(list.items.is_empty());
        }
    }
}

/// Спидометр (`SpeedometerWnd`): стрелка и число км/ч, вперёд зелёное, назад красное.
struct Speedometer {
    wnd: usize,
    number: Digital,
    pointer: Option<std::path::PathBuf>,
    /// Где стрелка (от левого верха окна) и угол.
    at: (f32, f32),
    angle: f32,
}

/// Прицел (`MainCursorWnd`): кольцо захвата цели ракетами — 12 секторов иконки `CursorCapture`
/// по кругу; все полупрозрачные, а доля захвата — поверх непрозрачными.
struct Cursor {
    wnd: usize,
    texture: Option<PathBuf>,
    /// Сектора кадра (`AuxDrawInfo`): номер и прозрачен ли.
    sectors: Vec<(usize, bool)>,
}

/// Число секторов кольца захвата; размер сектора и радиус — `layout::UiLayout`.
const CAPTURING_SECTORS: usize = 12;

impl Cursor {
    /// `OnNewFrame` и `UpdateCapturingTex`.
    fn update(&mut self, capturing: Option<f32>, lock_timeout: f32) {
        self.sectors.clear();
        let Some(time) = capturing else { return };
        self.sectors.extend((0..CAPTURING_SECTORS).map(|i| (i, true)));
        let filled = (time * (CAPTURING_SECTORS as f32 / lock_timeout)) as i32;
        self.sectors.extend((0..filled.clamp(0, CAPTURING_SECTORS as i32) as usize).map(|i| (i, false)));
    }

    /// `SmartCursorWnd::DrawTexture` с `FillCapturingDrawInfo`: сектор `i` повёрнут на `i/12`
    /// оборота и стоит на круге от середины окна (ноль — сверху, по часовой).
    fn sprites(&self, original: &Rect, out: &mut Vec<Sprite>) {
        let (cx, cy) = (original.x + original.w * 0.5, original.y + original.h * 0.5);
        for &(i, transparent) in &self.sectors {
            let angle = i as f32 / CAPTURING_SECTORS as f32 * std::f32::consts::TAU;
            let at = (cx + crate::ui::layout::get().capturing_radius * angle.sin(), cy - crate::ui::layout::get().capturing_radius * angle.cos());
            let color = if transparent { 0x80FF_FFFF } else { 0xFFFF_FFFF };
            out.push(rotated(self.texture.clone(), at, (crate::ui::layout::get().capturing_sz.0 * 0.5, crate::ui::layout::get().capturing_sz.1 * 0.5), color, angle));
        }
    }
}

/// Спрайт, повёрнутый вокруг своей середины (`PutSpriteRelRot`): середина, половины сторон, угол
/// по часовой.
fn rotated(texture: Option<PathBuf>, at: (f32, f32), half: (f32, f32), color: u32, angle: f32) -> Sprite {
    rotated_about(texture, at, half, color, angle, (0.0, 0.0))
}

/// Спрайт, повёрнутый вокруг точки `pivot` (от его середины).
pub(super) fn rotated_about(texture: Option<PathBuf>, at: (f32, f32), half: (f32, f32), color: u32, angle: f32, pivot: (f32, f32)) -> Sprite {
    let (cx, cy) = at;
    let (hw, hh) = half;
    let (sn, cs) = angle.sin_cos();
    let corner = |x: f32, y: f32| {
        let (dx, dy) = (x - pivot.0, y - pivot.1);
        [dx * cs - dy * sn + pivot.0 + cx, dy * cs + dx * sn + pivot.1 + cy]
    };
    Sprite {
        texture,
        rect: Rect::new(cx - hw, cy - hh, hw * 2.0, hh * 2.0),
        uv: [0.0, 0.0, 1.0, 1.0],
        color,
        quad: Some([corner(-hw, -hh), corner(hw, -hh), corner(hw, hh), corner(-hw, hh)]),
    }
}


pub struct Hud {
    pub ui: Ui,
    /// Интерфейс только что собран для карты (`LoadLevel`): окно сбрасывает музыку под карту.
    pub fresh: bool,
    /// Окна по `id` из `uiwindows.xml`.
    pub windows: HashMap<String, usize>,
    damage: DamageInfo,
    speedometer: Option<Speedometer>,
    cursor: Option<Cursor>,
    target: Option<TargetInfo>,
    radar: Option<Radar>,
    weapons: Option<WeaponList>,
    borders: Option<Borders>,
    /// Следующий ещё не показанный удар по игроку.
    hits_seen: u64,
    /// Главное окно и его значки «рядом ящики» и «рядом город» (`wndNearbyChestsIco`,
    /// `wndNearbyTownIco`): пока не нужны, вынуты.
    main: usize,
    nearby_chests: Option<usize>,
    nearby_town: Option<usize>,
    messages: Option<FadingList>,
    important: Option<FadingList>,
    started: Instant,
    last_ms: u64,
    /// Окно снаряжения (`MotherPanel`, вкладка «Инвентарь»).
    pub inventory: Option<super::inventory::Inventory>,
    /// Открытое окно сообщения (`MsgBox`): модальное, поверх всего.
    msgbox: Option<super::msgbox::MsgBox>,
    /// Окно сообщения открыто по просьбе триггера (`MsgManager:ShowMsgBox`) и ответ, который ещё не
    /// отдан скриптам.
    script_ask: bool,
    script_answer: Option<i32>,
    /// Затемнение перед другой картой (`FadePanelBeforeNextMap`): доля хода, `None` — переезда нет.
    passage_fade: Option<f32>,
    /// Затемнение катсцены лежит под панелью снаряжения: панель показана позже, чем оно поднялось наверх
    /// (`ShowWindow` ставит окно поверх, а затемнение уходит наверх только в начале — `MoveChildToFirstPosition`).
    /// Так разговор с Беном после катсцены на r1m2 виден над чёрным, пока под паузой стоит проявление.
    fade_under_panel: bool,
    /// Панель была открыта в прошлом кадре интерфейса.
    panel_was_open: bool,
    /// Открытое окно сообщения — вопрос панели.
    asking: bool,
    /// Таймер охоты (`CounterWnd`): окно и табло минут и секунд.
    counter: Option<(usize, Digital)>,
    /// Окно босса (`BossIndicatorWnd`): окно, значок, имя, полоса здоровья.
    boss: Option<(usize, usize, usize, usize)>,
    /// Окна катсцены: панель с полосами и сообщениями, затемнение.
    cinema: Option<super::cinema::Cinema>,
    /// Справка (`HelpManager`) и экран, для которого автосправка уже спрашивалась.
    help: super::help::Help,
    help_screen_seen: Option<&'static str>,
    /// Интерфейс спрятан игроком (`IM_UI_TOGGLE_INTERFACE`, `m_bIsHiddenByUser`).
    hidden_by_user: bool,
}

impl Hud {
    pub fn new(game: &Game, level: &str) -> Self {
        let mut ui = { let (w, h) = crate::ui::layout::space(); Ui::new(game, level, w, h) };
        let list = game.config_str("pathToUiWindows").map(str::to_string).unwrap_or_else(|| "data\\if\\dialogs_16_9\\uiwindows.xml".into());
        let mut files: HashMap<String, String> = HashMap::new();
        match super::game_path(game, &list).map(|p| xml::load(&p)) {
            Some(Ok(doc)) => {
                for item in doc.children_named("Item") {
                    if let (Some(id), Some(file)) = (item.attr("id"), item.attr("file")) {
                        files.insert(id.to_string(), file.to_string());
                    }
                }
            }
            _ => println!("интерфейс: не прочитан {list}"),
        }
        let mut windows = HashMap::new();
        let mut load = |ui: &mut Ui, id: &str, parent: usize| -> Option<usize> {
            let Some(file) = files.get(id) else {
                println!("интерфейс: в {list} нет {id}");
                return None;
            };
            let w = ui.load(game, file, parent)?;
            windows.insert(id.to_string(), w);
            Some(w)
        };
        let root = ui.root;
        let main = load(&mut ui, MAIN, root).unwrap_or(root);
        for id in CHILDREN {
            load(&mut ui, id, main);
        }
        let cinema = load(&mut ui, "IW_WND_CINEMA_PANEL", root).map(|w| super::cinema::Cinema::new(&mut ui, w));
        let help = super::help::Help::new(&mut ui, game, &files);
        // Окно прячется выниманием из родителя (`RemoveChild`), а не битом видимости: у окна со
        // снятым битом дети рисуются. Пока не нужны: значки «рядом ящики» и «рядом город»,
        // окно босса, таймер охоты (`CounterWnd::NeedShow`), сведения о цели (цели нет); индикатор
        // урона — поверх всех (`OnBeforeAddToWndStation`).
        let nearby_chests = ui.find(main, "wndNearbyChestsIco");
        let nearby_town = ui.find(main, "wndNearbyTownIco");
        for w in [nearby_chests, nearby_town].into_iter().flatten() {
            ui.detach(w);
        }
        for id in ["IW_WND_BOSS_INDICATOR", "IW_WND_COUNTER", "IW_WND_TARGET_INFO_IN_MAIN_INTERFACE"] {
            if let Some(&w) = windows.get(id) {
                ui.detach(w);
            }
        }
        let borders = windows.get("IW_WND_IGROKA_MOCHAT").map(|&w| {
            ui.move_first(main, w);
            Borders::new(&mut ui, w)
        });
        let messages = windows.get("IW_WND_FADING_MSG_LIST").map(|&w| FadingList::new(&ui, w, false));
        let important = windows.get("IW_WND_IMPORTANT_FADING_MSG_LIST").map(|&w| FadingList::new(&ui, w, true));
        let mut hud = Hud { ui, fresh: true, windows, damage: DamageInfo::default(), speedometer: None, cursor: None, target: None, radar: None, weapons: None, borders, hits_seen: 0, main, nearby_chests, nearby_town, messages, important, started: Instant::now(), last_ms: 0, inventory: None, msgbox: None, script_ask: false, script_answer: None, passage_fade: None, fade_under_panel: false, panel_was_open: false, asking: false, counter: None, boss: None, cinema, help, help_screen_seen: None, hidden_by_user: false };
        hud.inventory = super::inventory::Inventory::new(game, &mut hud.ui);
        hud.setup_damage_info();
        hud.setup_speedometer();
        // `MainCursorWnd::GameDataSetup`: иконка секторов кольца.
        hud.target = hud.windows.get("IW_WND_TARGET_INFO_IN_MAIN_INTERFACE").and_then(|&w| TargetInfo::new(&hud.ui, w));
        hud.radar = hud.windows.get("IW_WND_RADAR").map(|&w| Radar::new(game, &mut hud.ui, w, level));
        hud.weapons = hud.windows.get("IW_WND_WEAPON_INFO_LIST").and_then(|&w| {
            let list = WeaponList::new(&mut hud.ui, w);
            if list.is_none() {
                println!("интерфейс: в списке оружия нет заготовок");
            }
            list
        });
        // `CounterWnd::GameDataSetup`: табло из заготовки `wndCounter` (мелкие цифры).
        hud.counter = hud.windows.get("IW_WND_COUNTER").and_then(|&w| {
            let pattern = hud.ui.wnds[w].children.iter().copied().find(|&c| hud.ui.wnds[c].name == "wndCounter")?;
            Some((w, Digital::from_pattern(&mut hud.ui, pattern, false)))
        });
        // `BossIndicatorWnd::GameDataSetup`: значок, имя и полоса здоровья.
        hud.boss = hud.windows.get("IW_WND_BOSS_INDICATOR").and_then(|&w| {
            let f = |n: &str| hud.ui.find(w, n);
            Some((w, f("wndBossImage")?, f("wndBossName")?, f("pbBossHealth").filter(|&b| hud.ui.wnds[b].progress.is_some())?))
        });
        hud.cursor = hud.windows.get("IW_WND_CURSOR_MAIN").map(|&wnd| Cursor { wnd, texture: hud.ui.icon("CursorCapture"), sectors: Vec::new() });
        hud
    }

    fn setup_damage_info(&mut self) {
        let Some(&root) = self.windows.get("IW_WND_DAMAGEINFO") else { return };
        self.damage = DamageInfo::setup(&mut self.ui, root, false);
    }

    /// `SpeedometerWnd::GameDataSetup`: табло скорости из `wndSpeedNumber`, стрелка — иконка
    /// `SpeedPointer`.
    fn setup_speedometer(&mut self) {
        let Some(&wnd) = self.windows.get("IW_WND_SPEEDOMETER") else { return };
        let Some(pattern) = self.ui.find(wnd, "wndSpeedNumber") else { return };
        let number = Digital::from_pattern(&mut self.ui, pattern, false);
        let pointer = self.ui.icon("SpeedPointer");
        self.speedometer = Some(Speedometer { wnd, number, pointer, at: (0.0, 0.0), angle: 0.0 });
    }

    /// Показать или спрятать ребёнка главного окна (`CheckAndShow…`): вставить последним
    /// (`AddChild`) или вынуть (`RemoveChild`) — со своими анимациями показа и скрытия (таймер охоты).
    fn show_in_main(&mut self, w: usize, show: bool) {
        let attached = self.ui.wnds[w].parent.is_some() && !self.ui.is_hiding(w);
        if show && !attached {
            self.ui.show_animated(self.main, w, false);
        } else if !show && attached {
            self.ui.hide_animated(w);
        }
    }

    /// Обновить окна по состоянию игры (кадр интерфейса, `GameDataUpdate` 89).
    pub fn update(&mut self, drive: &Drive, game: &Game, level: &Level) {
        // События квестов за прошлый кадр — журналу (взятые, метки).
        if let Some(s) = drive.script.as_ref() {
            s.pump_journal();
        }
        // Катсцена закрывает модальные окна (`CloseAllModalWithCancelRet`) прямо в `CinematicFade`, до того как
        // триггеры получат её события, — поэтому раньше разговора из скрипта: Esc на затемнении входа даёт в одном
        // шаге и вход, и пропуск, и `StartConversation` из `GE_SKIP_CINEMATIC` иначе закрывался бы тут же, оставляя
        // интерфейс в разговоре без окна (issue #10, Лиса на r1m1).
        self.close_modals(drive);
        let open_before = self.panel_was_open;
        if let Some(inv) = self.inventory.as_mut() {
            if let Some(yes) = inv.answered.take() {
                inv.answer(&mut self.ui, drive, game, yes);
            }
            inv.poll_world_talk(&mut self.ui, drive);
            inv.refresh(&mut self.ui, drive, game);
            inv.update_info(&self.ui, drive, game);
        }
        self.show_message(game);
        // Катсцена: панель и затемнение; интерфейс игры она прячет (`InterfaceManager::Show(false)`).
        let cine = drive.cinema_view();
        if let Some(c) = self.cinema.as_mut() {
            let fade_before = c.fade.is_some();
            c.update(&mut self.ui, game, &cine);
            if c.fade.is_none() || !fade_before {
                self.fade_under_panel = false;
            }
        }
        if !open_before && self.inventory_open() && self.cinema.as_ref().is_some_and(|c| c.fade.is_some()) {
            self.fade_under_panel = true;
        }
        self.panel_was_open = self.inventory_open();
        // В городе и в катсцене главного окна нет (`ShowWindow(155, false)`); спрятанный игроком интерфейс уезжает и
        // приезжает анимацией (`toggle_interface`).
        let town_mode = drive.in_town.is_some() || cine.gui_hidden;
        let attached = self.ui.wnds[self.main].parent.is_some();
        if town_mode && attached {
            self.ui.detach(self.main);
        } else if !town_mode && !attached && !self.hidden_by_user {
            let root = self.ui.root;
            self.ui.wnds[self.main].parent = Some(root);
            self.ui.wnds[root].children.push(self.main);
        }
        // Справка: просьбы скриптов (`HelpManager:ShowHelp`), автосправка экрана, который только что встал (`UM_HELP`).
        if let Some(s) = drive.script.as_ref() {
            let mut sh = s.shared.borrow_mut();
            for (id, allow) in std::mem::take(&mut sh.help.requests) {
                self.help.show(&mut self.ui, &id, allow, &mut sh.help);
            }
            let screen = if self.help.open() { None } else { self.help_screen(drive) };
            if screen != self.help_screen_seen {
                self.help_screen_seen = screen;
                if screen.is_some_and(|s| s != super::help::HELP_IDS[0]) {
                    self.help.auto(&mut self.ui, screen, &mut sh.help);
                }
            }
        }
        // Таймер охоты (`CounterWnd`): виден, пока идёт взятая охота (`CheckAndShowCounterWnd`);
        // каждый кадр — минуты и секунды до конца сезона (`UpdateCounter`).
        let hunt = drive.script.as_ref().and_then(|s| {
            let sh = s.shared.borrow();
            let m = &sh.world.dynamic;
            m.active_hunt().map(|q| q.time_before_hunt_end(&m.protos))
        });
        if let Some((w, mut digits)) = self.counter.take() {
            self.show_in_main(w, hunt.is_some());
            match hunt {
                Some(left) => {
                    // `GetMinAndSecFromTime`.
                    let t = left as i32;
                    let min = (t % 3600) / 60;
                    let sec = t - 60 * (min + 60 * (t / 3600));
                    digits.show_number(&mut self.ui, min, 2, true);
                    digits.show_symbol(&mut self.ui, SYMBOL_COLON);
                    digits.append_number(&mut self.ui, sec, 2, true);
                }
                None => digits.clear(&mut self.ui),
            }
            self.counter = Some((w, digits));
        }
        // Окно босса (`CheckAndShowBossIndicator`, `BossIndicatorWnd::FullUpdate`): видно, пока скрипт держит босса;
        // значок — прототипа (`GetIcoByName(прототип, 0)`), имя — полное имя объекта, полоса — здоровье.
        if let Some((w, image, name, bar)) = self.boss {
            let boss = drive.boss_status();
            self.show_in_main(w, boss.is_some());
            if let Some(b) = boss {
                self.ui.wnds[image].image = self.ui.icon(&b.prototype);
                let full = self.ui.object_names.get(&b.name.to_ascii_lowercase()).or_else(|| self.ui.model_names.get(&b.prototype.to_ascii_lowercase())).cloned().unwrap_or_default();
                self.ui.wnds[name].caption = full;
                if let Some(p) = self.ui.wnds[bar].progress.as_mut() {
                    p.set_max(b.health.1);
                    p.set_cur(b.health.0);
                }
            }
        }
        // Значок «рядом город» (`CheckAndShowNearbyTownIco`).
        if let Some(w) = self.nearby_town {
            self.show_in_main(w, drive.town_nearby());
        }
        let st = drive.player_status();
        let now = self.started.elapsed().as_millis() as u64;
        let dt = (now - self.last_ms) as f32;
        self.last_ms = now;
        // Сообщения скриптов: текст по `id` строки и параметры (`AddMsgByStrId`, `FormatString`).
        let incoming = drive.script.as_ref().map(|s| std::mem::take(&mut s.shared.borrow_mut().messages)).unwrap_or_default();
        for m in incoming {
            let text = if m.by_id { self.ui.string(&m.text) } else { m.text.clone() };
            // Предмет — полным именем с аффиксами (`GetFullDescriptionWithAffixes`).
            let params: Vec<crate::script::MsgParam> = m
                .params
                .iter()
                .map(|p| match p {
                    crate::script::MsgParam::Obj(o) => crate::script::MsgParam::Str(drive.script.as_ref().map_or(String::new(), |s| super::iteminfo::full_name(&self.ui, &s.shared.borrow().world, *o))),
                    p => p.clone(),
                })
                .collect();
            let text = self.ui.format(&text, &params);
            let list = if m.important { self.important.as_mut() } else { self.messages.as_mut() };
            if let Some(list) = list {
                list.add(&mut self.ui, text);
            }
        }
        // Новый кадр (`IE_CUST_NEW_FRAME`) получают только окна в дереве (`GUI_NeedUpdateWndOnEvent`):
        // пока главное окно спрятано (город, катсцена), сообщения ждут и не угасают.
        // Обводки — тоже от нового кадра главного окна (`MainGameInterfaceWnd::OnNewFrame`), его уход их снимает.
        drive.interface_shown.set(self.ui.wnds[self.main].parent.is_some());
        if self.ui.wnds[self.main].parent.is_some() {
            for list in [self.messages.as_mut(), self.important.as_mut()].into_iter().flatten() {
                list.tick(&mut self.ui, dt);
            }
        }
        if let Some(c) = self.cursor.as_mut() {
            c.update(drive.capturing(), game.death.lock_timeout);
            // Катсцена прячет курсор-прицел с самого начала, ещё до затемнения (`CinematicInit`: `SetCursorShow(false)`),
            // а главное окно с остальным интерфейсом — только после него (issue #11).
            self.ui.show(c.wnd, !cine.cursor_hidden);
        }
        if let Some(w) = self.weapons.as_mut() {
            w.update(&mut self.ui, &drive.player_guns());
        }
        // `CheckAndShowNearbyChestsIco`: значок, пока рядом ящик (и нет босса).
        if let Some(w) = self.nearby_chests {
            self.show_in_main(w, drive.chests_nearby(game));
        }
        if let Some(t) = self.target.as_mut() {
            t.update(&mut self.ui, self.main, drive.info_status(level).as_ref(), now);
        }
        if let Some(r) = self.radar.as_mut() {
            let settings = drive.radar_settings();
            r.update(&st, &drive.radar_objects(), &settings, drive.camera_view().1);
            r.update_nav(&mut self.ui, &st, &drive.radar_nav_points(), &settings);
        }
        // Индикатор урона живёт по часам прогона: в них отмечены удары.
        if let Some(b) = self.borders.as_mut() {
            let seen = self.hits_seen;
            for hit in drive.player_hits.iter().filter(|h| h.seq >= seen) {
                b.hit(hit.from, drive.camera_view(), hit.ms);
                self.hits_seen = hit.seq + 1;
            }
            b.tick(drive.clock_ms());
        }
        let ui = &mut self.ui;
        self.damage.update(ui, &st, now);
        if let Some(s) = self.speedometer.as_mut() {
            Self::update_speedometer(ui, s, &st);
        }
    }

    /// `SpeedometerWnd::OnNewFrame`.
    fn update_speedometer(ui: &mut Ui, s: &mut Speedometer, st: &PlayerStatus) {
        // `GetVelocity`: скорость — длина вектора (кроме падения строго по вертикали), назад —
        // когда против хода и хотя бы 1 км/ч.
        let v = st.velocity;
        let speed = if v.y.abs() < 0.001 || v.x.abs() >= 0.001 || v.z.abs() >= 0.001 { v.length() } else { 0.0 };
        let backward = st.forward.dot(v) < 0.0 && (speed * 3.599_999_9) as i32 > 0;
        // Стрелка: от -π/4 до π/2 (назад — до -π/2) по доле предела скорости.
        let mut angle = 0.0f32;
        if st.max_speed != 0.0 {
            // Сперва `< 0 → 0`, потом `> max → max`, как у оригинала: предел бывает отрицательным (кабины мода nekto
            // без КПП, №325), и `f32::clamp` с `min > max` ронял игру.
            let share = crate::cpp::limit(speed, 0.0, st.max_speed) / st.max_speed;
            let end = if backward { -std::f32::consts::FRAC_PI_2 } else { std::f32::consts::FRAC_PI_2 };
            angle = (end + std::f32::consts::FRAC_PI_4) * share - std::f32::consts::FRAC_PI_4;
        }
        let (sn, cs) = angle.sin_cos();
        s.angle = angle;
        s.at = (crate::ui::layout::get().speed_pointer_center.0 + crate::ui::layout::get().speed_pointer_radius * sn, crate::ui::layout::get().speed_pointer_center.1 - crate::ui::layout::get().speed_pointer_radius * cs);
        if !st.alive {
            s.number.clear(ui);
        } else {
            s.number.show_number(ui, (speed * 3.599_999_9) as i32, 3, false);
            s.number.set_color(ui, if backward { 0xFFFF_0000 } else { 0xFF8C_D618 });
        }
    }

    /// Спрайты кадра.
    /// Затемнение катсцены (`CinemaFadePanel`), пока оно на экране.
    pub fn cinema_fade(&self) -> Option<Sprite> {
        self.cinema.as_ref().and_then(|c| c.fade_sprite(&self.ui))
    }

    pub fn sprites(&self) -> Vec<Sprite> {
        let speed = self.speedometer.as_ref().map(|s| (s.wnd, s.pointer.clone(), s.at, s.angle));
        let panel = self.inventory.as_ref().filter(|i| i.open && self.fade_under_panel).map(|i| i.panel_wnd());
        let (mut out, panel_at) = self.ui.paint_marked(&|id: usize, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>| {
            // Края индикатора урона (`IgrokaMochatWnd::OnPaint`): белые с альфой вспышки.
            if let Some(b) = self.borders.as_ref().filter(|b| b.wnd == id) {
                for i in 0..4 {
                    if b.alpha[i] != 0 {
                        let color = ((b.alpha[i] as u32) << 24) | 0xFF_FFFF;
                        self.ui.imaged(original, clipped, &b.bounds[i], color, b.texture[i].clone(), [0.0, 0.0, 1.0, 1.0], out);
                    }
                }
            }
            // Стрелка спидометра (`ArrowPointer::Draw` из `SpeedometerWnd::OnPaint`): поверх фона,
            // под детьми, повёрнута вокруг своей середины.
            if let Some((wnd, tex, at, angle)) = &speed {
                if *wnd == id && self.ui.wnds[id].style & WS_IS_VISIBLE != 0 {
                    let half = (crate::ui::layout::get().speed_pointer_sz.0 * 0.5, crate::ui::layout::get().speed_pointer_sz.1 * 0.5);
                    out.push(rotated(tex.clone(), (at.0 + original.x, at.1 + original.y), half, 0xFFFF_FFFF, *angle));
                }
            }
            // Кольцо захвата поверх креста прицела (`SmartCursorWnd::OnPaint`).
            if let Some(c) = self.cursor.as_ref().filter(|c| c.wnd == id && self.ui.wnds[id].style & WS_IS_VISIBLE != 0) {
                c.sprites(original, out);
            }
            if let Some(inv) = self.inventory.as_ref() {
                inv.paint(&self.ui, id, original, clipped, out);
            }
            if let Some(c) = self.cinema.as_ref() {
                c.paint(&self.ui, id, original, clipped, out);
            }
            self.help.paint(&self.ui, id, original, clipped, out);
        }, &|id: usize, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>| {
            if let Some(r) = self.radar.as_ref().filter(|r| r.wnd == id) {
                r.sprites(&self.ui, original, clipped, out);
            }
            if let Some(inv) = self.inventory.as_ref() {
                inv.paint_over(&self.ui, id, original, clipped, out);
            }
        }, panel);
        // Затемнение катсцены — над всеми окнами (`MoveChildToFirstPosition`), кроме панели, показанной после него.
        if let Some(fade) = self.cinema.as_ref().and_then(|c| c.fade_sprite(&self.ui)) {
            match panel_at {
                Some(i) => out.insert(i, fade),
                None => out.push(fade),
            }
        }
        // Затемнение перед другой картой (`FadePanelBeforeNextMap::CalcCurColor`): чёрный, прозрачность
        // растёт от 1 до 255 за `fadingTimeBeforeNextMap`, поверх всего.
        if let Some(f) = self.passage_fade {
            let a = ((f * 255.0) as u32).clamp(1, 255);
            out.push(Sprite { texture: None, rect: Rect::new(0.0, 0.0, self.ui.width, self.ui.height), uv: [0.0, 0.0, 1.0, 1.0], color: a << 24, quad: None });
        }
        out
    }
}

impl Hud {
    /// Катсцена началась вне города (`CloseAllModalWithCancelRet`): окно сообщения и панель закрываются.
    /// Прогон зовёт это каждый шаг: иначе просьба катсцены первой секунды дождалась бы кадра снимка.
    pub fn close_modals(&mut self, drive: &Drive) {
        if drive.take_close_modals() && drive.in_town.is_none() {
            if let Some(m) = self.msgbox.take() {
                m.close(&mut self.ui);
                self.msgbox_closed(0);
            }
            if let Some(inv) = self.inventory.as_mut().filter(|i| i.open) {
                inv.hide(&mut self.ui, drive);
            }
        }
    }

    /// Ход анимаций окон интерфейса на `dt` секунд (`Wnd::ProcessAnimation` по таймеру без замедления).
    pub fn animate(&mut self, dt: f32) {
        let removed = self.ui.animate(dt * 1000.0);
        if let Some(inv) = self.inventory.as_mut() {
            inv.on_removed(&mut self.ui, &removed);
            inv.tick_twinkles(&mut self.ui, dt * 1000.0);
        }
    }

    /// Открыто ли окно снаряжения.
    pub fn inventory_open(&self) -> bool {
        self.inventory.as_ref().is_some_and(|i| i.open)
    }

    /// Импульс интерфейса (`MotherPanel::GameDataUpdate`): `IM_UI_INVENTORY` закрывает открытое
    /// окно, а у закрытого сначала поднимает груз рядом (`PickUpItemsFromGround`) и открывает окно,
    /// только если поднимать нечего; `IM_UI_PICKUP_ALL` — «Взять всё» в открытом окне.
    pub fn impulse(&mut self, name: &str, drive: &mut Drive, game: &Game) {
        let Some(inv) = self.inventory.as_mut() else {
            if name == "IM_UI_INVENTORY" && drive.pick_up(game) {
                self.ui.play_control("SOUND_PICKUP_ITEMS_FROM_GROUND", Some(false));
            }
            return;
        };
        // Идёт разговор (`IsPanelPresent(IW_DLG_TALK_WITH_NPC)`) — ни одна клавиша панели ничего не делает: разговор
        // кончают только `EndConversation` и `LeaveTown`. Раньше `E` в разговоре вне города снимал панель вместе с ним.
        if inv.talking() {
            return;
        }
        match name {
            // В городе (`ToggleTab(TAB_INVENTORY_VS_SHOP)`): магазин или характеристики.
            "IM_UI_INVENTORY" if inv.town.is_some() => {
                inv.toggle_tab(&mut self.ui, drive, game, "Inventory");
            }
            // Открыта другая вкладка — на снаряжение (`ToggleTab(TAB_INVENTORY_VS_SHOP)`).
            "IM_UI_INVENTORY" if inv.open && inv.current_tab() != Some("Inventory") && !inv.talking() => inv.open_tab(&mut self.ui, drive, game, "Inventory"),
            "IM_UI_INVENTORY" if inv.open => inv.hide(&mut self.ui, drive),
            // Журнал заданий и журнал (`MotherPanel::GameDataUpdate` 4 и 5).
            "IM_UI_QUESTLOG" => {
                inv.toggle_tab(&mut self.ui, drive, game, "Questlog");
            }
            "IM_UI_JOURNAL" => {
                inv.toggle_tab(&mut self.ui, drive, game, "Journal");
            }
            // Характеристики машины (`MotherPanel::GameDataUpdate` 7: `ToggleTab(TAB_CHARACTERISTIC_VS_WORKSHOP)`).
            "IM_UI_VEHICLE_INFO" => {
                if inv.toggle_tab(&mut self.ui, drive, game, "Characteristic") {
                    println!("окно снаряжения закрыто");
                } else if inv.open {
                    println!("характеристики машины");
                }
            }
            // Карта (`MotherPanel::GameDataUpdate` 6: `ToggleTab(TAB_MAP)`).
            "IM_UI_MAP" => {
                inv.toggle_tab(&mut self.ui, drive, game, "Map");
            }
            "IM_UI_INVENTORY" => {
                // Поднялось — звук подбора (`m_pickUpSoundName`), иначе клавиша открывает окно.
                if drive.pick_up(game) {
                    self.ui.play_control("SOUND_PICKUP_ITEMS_FROM_GROUND", Some(false));
                } else {
                    inv.show(&mut self.ui, drive, game);
                    println!("окно снаряжения открыто");
                }
            }
            "IM_UI_PICKUP_ALL" if inv.open && self.msgbox.is_none() => inv.pick_up_all(&mut self.ui, drive, game),
            // Меню-книга (`GameDataUpdate` 3), бар и второе здание (12, 13: `ToggleTab(TAB_BAR)`…).
            "IM_UI_MENUBOOK" => inv.menubook(&mut self.ui, drive, game),
            "IM_UI_BAR" => {
                inv.toggle_tab(&mut self.ui, drive, game, "Bar");
            }
            "IM_UI_ADDITIONAL_BUILDING" => {
                inv.toggle_tab(&mut self.ui, drive, game, "AdditionalBuilding");
            }
            _ => {}
        }
        self.show_message(game);
    }

    /// Окно сообщения, о котором попросило окно снаряжения (`RunMsgBoxDlg` с кнопкой «ОК»).
    fn show_message(&mut self, game: &Game) {
        if self.msgbox.is_some() {
            return;
        }
        // Вопрос «Да/Нет» (`RunMsgBoxDlg(…, 2)`): ответ получит панель.
        if let Some(text) = self.inventory.as_mut().and_then(|i| i.question.take()) {
            self.msgbox = super::msgbox::MsgBox::show(&mut self.ui, game, "", &text, 2);
            self.asking = self.msgbox.is_some();
            return;
        }
        let Some(text) = self.inventory.as_mut().and_then(|i| i.message.take()) else { return };
        self.msgbox = super::msgbox::MsgBox::show(&mut self.ui, game, "", &text, super::msgbox::MB_OK);
    }

    /// Окно сообщения закрылось ответом `r` (номер кнопки): ответ на вопрос — панели.
    fn msgbox_closed(&mut self, r: i32) {
        if std::mem::take(&mut self.script_ask) {
            self.script_answer = Some(r);
            return;
        }
        if std::mem::take(&mut self.asking) {
            if let Some(inv) = self.inventory.as_mut() {
                inv.answered = Some(r == 1);
            }
        }
    }

    /// Окно сообщения триггера (`RunMsgBoxDlg` из `MsgManager::ShowMsgBox`): ответ на прежнее —
    /// скриптам, новая просьба — окном поверх всего (без заголовка, кнопки по строке). Заодно ход
    /// затемнения перед другой картой. Зовётся каждый кадр (и каждый шаг прогона).
    pub fn poll_ask(&mut self, drive: &mut Drive, game: &Game) {
        if let Some(r) = self.script_answer.take() {
            drive.answer(r);
        }
        self.passage_fade = drive.passage_fade();
        if self.msgbox.is_some() {
            return;
        }
        if let Some(ask) = drive.take_ask() {
            // Сеть: триггер спрашивает, пока открыто снаряжение в пути (мир под ним идёт, машина въехала в локацию), —
            // окно закрывается, как кнопкой, до вопроса (issue #21, решение пользователя 27.10.2026).
            if drive.net.is_some() && drive.in_town.is_none() {
                if let Some(inv) = self.inventory.as_mut().filter(|i| i.open && !i.talking()) {
                    inv.escape(&mut self.ui, drive);
                }
            }
            self.msgbox = super::msgbox::MsgBox::show(&mut self.ui, game, "", &ask.text, ask.buttons);
            self.script_ask = self.msgbox.is_some();
            if self.msgbox.is_none() {
                drive.answer(3);
            }
        }
    }

    /// Закрыть окна сообщений с ответом «Отмена» (`CloseAllModalWithCancelRet`).
    pub fn cancel_modal(&mut self) {
        if self.msgbox.take().is_some() {
            self.msgbox_closed(3);
        }
    }

    /// Открыто ли окно сообщения.
    pub fn msgbox_open(&self) -> bool {
        self.msgbox.is_some()
    }

    /// Открыто окно справки (модальное, поверх всего).
    pub fn help_open(&self) -> bool {
        self.help.open()
    }

    /// Справка экрана, который сейчас на виду (`CalcHelpIdForCurrentInterfaceState`): первая подходящая по порядку.
    fn help_screen(&self, drive: &Drive) -> Option<&'static str> {
        let modal = self.inventory_open() || self.msgbox.is_some() || self.help.open() || drive.modal();
        super::help::HELP_IDS[..28].iter().copied().find(|&id| match id {
            "HELP_ID_MAIN_GAME_INTERFACE" => self.ui.shown_still(self.main) && !modal,
            _ => self.inventory.as_ref().is_some_and(|i| i.help_valid(&self.ui, id)),
        })
    }

    /// `IM_UI_HELP` (`OnHelpImpulse`): открытая справка закрывается, иначе — справка экрана.
    pub fn help_impulse(&mut self, drive: &mut Drive, _game: &Game) {
        let id = self.help_screen(drive);
        let Some(s) = drive.script.as_ref() else { return };
        let mut sh = s.shared.borrow_mut();
        self.help.toggle(&mut self.ui, id, &mut sh.help);
    }

    /// `Esc` в справке — закрыть; `true` — справка была открыта.
    pub fn help_escape(&mut self, drive: &Drive) -> bool {
        let Some(s) = drive.script.as_ref() else { return false };
        let mut sh = s.shared.borrow_mut();
        self.help.escape(&mut self.ui, &mut sh.help)
    }

    /// `IM_UI_TOGGLE_INTERFACE` (`Show(IsHidden(), true)`, `GUI_ShowInterface`): окна интерфейса езды уезжают своей
    /// анимацией скрытия или возвращаются анимацией показа; курсор прячется вместе с ними.
    pub fn toggle_interface(&mut self) {
        self.hidden_by_user = !self.hidden_by_user;
        let root = self.ui.root;
        if self.hidden_by_user {
            self.ui.hide_animated(self.main);
        } else if self.ui.wnds[self.main].parent.is_none() || self.ui.is_hiding(self.main) {
            self.ui.show_animated(root, self.main, false);
        }
        println!("интерфейс {}", if self.hidden_by_user { "спрятан" } else { "показан" });
    }

    /// Интерфейс спрятан игроком: курсор не рисуется (`SetCursorShow(false)`).
    pub fn interface_hidden(&self) -> bool {
        self.hidden_by_user
    }

    /// `Enter` или `Esc` в окне сообщения: оно закрывается (ответ — кнопка по умолчанию).
    pub fn msgbox_key(&mut self, enter: bool) {
        if let Some(m) = self.msgbox.take() {
            let r = m.key(enter);
            m.close(&mut self.ui);
            self.msgbox_closed(r);
        }
    }

    /// `Esc` в панели (`MotherPanel::OnEscape`): в пути — закрыть, в городе — на площадь или выезд.
    pub fn close_inventory(&mut self, drive: &Drive) {
        if let Some(inv) = self.inventory.as_mut() {
            inv.escape(&mut self.ui, drive);
        }
    }

    /// Игрок въехал в город: панель на площади города (`MotherPanel::OnTown`).
    pub fn show_town(&mut self, drive: &Drive, game: &Game, t: usize) {
        if let Some(inv) = self.inventory.as_mut() {
            inv.show_town(&mut self.ui, drive, game, t);
        }
    }

    /// Смены шума здания с прошлого раза (`Some(false)` — магазин, `Some(true)` — мастерская, `None` — тишина).
    pub fn take_ambient(&mut self) -> Vec<Option<bool>> {
        self.inventory.as_mut().map(|i| std::mem::take(&mut i.ambient_changes)).unwrap_or_default()
    }

    /// Панель просит выехать из города (один раз): `Some(быстро)`.
    pub fn take_leave_town(&mut self) -> Option<bool> {
        self.inventory.as_mut().and_then(|i| i.leave_town.take())
    }

    /// Клавиша 1…0 в разговоре (`PlayerRepliesListBoxWnd::OnKey`, при отпускании): ответ с этим
    /// номером, если он есть. `true` — клавиша ушла разговору.
    pub fn talk_digit(&mut self, drive: &Drive, idx: usize) -> bool {
        let Some(inv) = self.inventory.as_mut().filter(|i| i.talking()) else { return false };
        inv.select_answer(&mut self.ui, drive, idx);
        true
    }

    /// Идёт разговор.
    pub fn talking(&self) -> bool {
        self.inventory.as_ref().is_some_and(|i| i.talking())
    }

    /// Мышь в окне снаряжения (координаты интерфейса 1920×1080): `move`, `down`, `up`, `right`,
    /// `wheel` (на `steps` щелчков).
    pub fn inventory_mouse(&mut self, drive: &Drive, game: &Game, x: f32, y: f32, action: &str, steps: f32) {
        self.ui.pointer(x, y, action);
        // Справка модальная и поверх всего: мышь — ей.
        if self.help.open() {
            if let Some(s) = drive.script.as_ref() {
                let mut sh = s.shared.borrow_mut();
                self.help.mouse(&mut self.ui, x, y, action, steps, &mut sh.help);
            }
            return;
        }
        // Окно сообщения модальное: мышь — только ему.
        if let Some(m) = self.msgbox.as_mut() {
            let down = match action {
                "down" => Some(true),
                "up" => Some(false),
                _ => None,
            };
            if let Some(r) = m.mouse(&self.ui, x, y, down) {
                self.msgbox.take().unwrap().close(&mut self.ui);
                self.msgbox_closed(r);
            }
            return;
        }
        let Some(inv) = self.inventory.as_mut().filter(|i| i.open) else { return };
        inv.mouse_move(&mut self.ui, drive, game, x, y);
        let close = match action {
            // Крестик и выход из города решает сама панель (`escape`).
            "down" => inv.mouse_button(&mut self.ui, drive, game, true),
            "up" => inv.mouse_button(&mut self.ui, drive, game, false),
            "right" => {
                inv.right_click(&mut self.ui, drive, game);
                false
            }
            "wheel" => {
                inv.wheel(&mut self.ui, drive, game, steps);
                false
            }
            _ => false,
        };
        if close && inv.open {
            inv.hide(&mut self.ui, drive);
        }
        self.show_message(game);
    }
}
