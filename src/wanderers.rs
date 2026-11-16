//! Караваны и бродяги (`WanderersManager`, `CaravanTeam`, `VagabondTeam` оригинала). Менеджер на
//! карте держит до `TeamCount` команд: раз в `RebornTimeout` секунд, пока есть место, он с равной
//! вероятностью выпускает караван или бродягу. Караван выезжает с первой точки своего маршрута
//! (`Locations`), если игрок её не видит, и едет от точки к точке; на последней ждёт, пока игрок
//! отъедет дальше `DistanceFromPlayerToMoveout`, и исчезает. Бродяга въезжает с точки-выезда
//! (`Transition`) и едет к любой другой; на выезде исчезает, на обычной точке отдыхает 30–120 с и
//! едет дальше. Между точками команда идёт по ручному пути (`Paths`), если он задан.
//!
//! Караван врагов не замечает, а подбитый — пускает охрану отдельной командой на обидчика и сам
//! отстреливается; когда обидчик уничтожен, охрана возвращается. Бродяга замечать врагов тоже не
//! умеет, но подбитый — отвечает.
//!
//! Здесь — правила; машины ставит, точки проверяет и команды водит `drive.rs` (`Host`).

use crate::formats::xml;
use crate::game::Game;
use crate::generator::tokens;
use glam::Vec2;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Радиус локации точки маршрута (`_InternalPostLoad`).
pub const WAYPOINT_RADIUS: f32 = 30.0;

pub struct WayPoint {
    pub name: String,
    pub pos: Vec2,
    pub transition: bool,
    /// Локация точки из сцены (`LocationId`); без неё менеджер заводит свою.
    pub location: Option<i32>,
}

pub struct CaravanInfo {
    pub prototype: String,
    pub points: Vec<usize>,
}

/// Где команда на маршруте (`WandererState`).
#[derive(Clone, Default)]
pub struct State {
    /// Номер точки маршрута каравана, к которой он едет.
    pub waypoint: usize,
    /// Номер точки ручного пути, куда послана команда.
    pub path_index: usize,
    pub caravan: usize,
    /// Концы текущего пути (номера точек) и сам путь.
    pub begin: usize,
    pub end: usize,
    pub path: Vec<Vec2>,
    /// Сколько бродяге ещё отдыхать.
    pub timeout: f32,
}

/// Что за команда у менеджера.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Caravan,
    Vagabond,
}

/// Команда каравана или бродяги (`CaravanTeam`, `VagabondTeam`).
pub struct Team {
    pub kind: Kind,
    /// Менеджер (номер в списке `Drive`).
    pub manager: usize,
    /// Убрать команду, когда в ней не осталось машин (`RemoveWhenChildrenDead`; у каравана нет —
    /// он решает сам, его охрана может быть в другой команде).
    pub remove_when_empty: bool,
    /// Караван ждёт, пока игрок отъедет (`m_waitingForPlayerToMoveout`).
    pub waiting: bool,
    /// Охрана: команда, куда она уходит в бой, и её машины.
    pub guard_team: Option<i32>,
    pub guards: Vec<i32>,
    /// Кто напал на караван (`m_curAttackerId`).
    pub attacker: Option<i32>,
}

/// Что менеджер просит у мира.
pub trait Host {
    /// Игрок видит клетку видимости (128 м) с этой точкой (`IsCellVisible`).
    fn visible(&self, at: Vec2) -> bool;
    /// `rand()` оригинала.
    fn rand(&mut self) -> u32;
    /// Создать команду прототипа под менеджером и поставить её машины у точки
    /// (`CreateNewObject` + `GenerateAndPlace`); номер команды.
    fn spawn(&mut self, manager: usize, prototype: &str, kind: Kind, at: Vec2) -> Option<i32>;
    /// Послать команду в точку (`Team::SetDestination`).
    fn send(&mut self, team: i32, to: Vec2);
    /// Убрать команду с машинами (`Remove`).
    fn remove(&mut self, team: i32);
    /// Каравану ждать игрока (`SetWaitingPlayerToMoveout`).
    fn set_waiting(&mut self, team: i32);
    /// Какая это команда.
    fn kind(&self, team: i32) -> Option<Kind>;
}

pub struct Manager {
    pub name: String,
    pub belong: i32,
    max_teams: usize,
    reborn: f32,
    timer: f32,
    pub points: Vec<WayPoint>,
    paths: HashMap<(usize, usize), Vec<Vec2>>,
    pub caravans: Vec<CaravanInfo>,
    pub vagabonds: Vec<String>,
    transitions: Vec<usize>,
    /// Команды в пути, по номерам (`std::map` оригинала).
    pub states: BTreeMap<i32, State>,
    /// Бродяги на отдыхе, в порядке прихода.
    waiting: Vec<i32>,
}

/// `atof`/`SafeVector2Attrib`: «x y».
fn vec2(text: &str) -> Option<Vec2> {
    let v: Vec<f32> = text.split_whitespace().filter_map(|t| t.parse().ok()).collect();
    (v.len() >= 2).then(|| Vec2::new(v[0], v[1]))
}

/// Менеджеры странников карты: объекты класса `WanderersManager` на любой глубине сцены.
pub fn load(game: &Game, map_dir: &Path) -> Vec<Manager> {
    fn walk(game: &Game, el: &xml::Element, out: &mut Vec<Manager>) {
        for o in el.children_named("Object") {
            let proto = o.attr("Prototype").unwrap_or("");
            if game.prototype_attr(proto, "Class") == Some("WanderersManager") {
                if let Some(m) = Manager::load(game, o) {
                    out.push(m);
                }
            }
            walk(game, o, out);
        }
    }
    let mut out = Vec::new();
    if let Ok(doc) = crate::level::read_scene(game, &crate::level::map_file(map_dir, "dynamicscene.xml")) {
        walk(game, &doc, &mut out);
    }
    out
}

impl Manager {
    /// `WanderersManager::LoadFromXML`. Там, где оригинал падает с «Critical error» (нет имени,
    /// нет точек, у каравана меньше двух точек), менеджер или караван пропускается с сообщением.
    fn load(game: &Game, o: &xml::Element) -> Option<Manager> {
        let name = o.attr("Name").unwrap_or("").to_string();
        if name.is_empty() {
            println!("странники: у менеджера нет имени — пропущен");
            return None;
        }
        let mut m = Manager {
            name,
            belong: o.attr("Belong").and_then(|b| b.trim().parse().ok()).unwrap_or(-1),
            max_teams: o.attr("TeamCount").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0).max(0) as usize,
            reborn: o.attr_f32("RebornTimeout").unwrap_or(10.0),
            timer: o.attr_f32("TimeBeforeReborn").unwrap_or(0.0),
            points: Vec::new(),
            paths: HashMap::new(),
            caravans: Vec::new(),
            vagabonds: Vec::new(),
            transitions: Vec::new(),
            states: BTreeMap::new(),
            waiting: Vec::new(),
        };
        let mut index: HashMap<String, usize> = HashMap::new();
        for p in o.child("Points").into_iter().flat_map(|p| p.children_named("Point")) {
            let name = p.attr("Name").unwrap_or("").to_string();
            if name.is_empty() || index.contains_key(&name) {
                println!("странники {}: точка без имени или с повтором имени «{name}» — пропущена", m.name);
                continue;
            }
            let transition = p.attr("Transition").is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1"));
            index.insert(name.clone(), m.points.len());
            if transition {
                m.transitions.push(m.points.len());
            }
            m.points.push(WayPoint {
                name,
                pos: p.attr("Coord").and_then(vec2).unwrap_or(Vec2::ZERO),
                transition,
                location: p.attr("LocationId").and_then(|v| v.trim().parse().ok()).filter(|&id: &i32| id >= 0),
            });
        }
        if m.points.is_empty() {
            println!("странники {}: нет точек — менеджер пропущен", m.name);
            return None;
        }
        // Ручные пути: точка без `Coord` повторяет прошлую.
        for path in o.child("Paths").into_iter().flat_map(|p| p.children_named("Path")) {
            let (Some(&b), Some(&e)) = (index.get(path.attr("Begin").unwrap_or("")), index.get(path.attr("End").unwrap_or(""))) else {
                // В оригинале путь с неизвестной точкой ложится под номер -1 и не используется.
                continue;
            };
            let mut last = Vec2::ZERO;
            let points: Vec<Vec2> = path
                .children_named("Point")
                .map(|p| {
                    last = p.attr("Coord").and_then(vec2).unwrap_or(last);
                    last
                })
                .collect();
            if !points.is_empty() {
                m.paths.entry((b, e)).or_insert(points);
            }
        }
        for c in o.child("Caravans").into_iter().flat_map(|c| c.children_named("Caravan")) {
            let names: Vec<&str> = tokens(c.attr("Locations").unwrap_or(""), "(), ;\t").collect();
            let points: Vec<usize> = names.iter().filter_map(|n| index.get(*n).copied()).collect();
            if points.len() < 2 || points.len() != names.len() {
                println!("странники {}: у каравана {:?} неизвестные точки или их меньше двух — пропущен", m.name, c.attr("Locations"));
                continue;
            }
            m.caravans.push(CaravanInfo { prototype: c.attr("Prototype").unwrap_or("").to_string(), points });
        }
        if let Some(v) = o.child("Vagabonds") {
            for p in tokens(v.attr("Prototypes").unwrap_or(""), "(), ;\t") {
                if game.prototype(p).is_some() {
                    m.vagabonds.push(p.to_string());
                } else {
                    println!("странники {}: нет прототипа бродяги «{p}»", m.name);
                }
            }
        }
        if m.transitions.is_empty() && !m.vagabonds.is_empty() {
            println!("странники {}: есть бродяги, но нет выездов — бродяги убраны", m.name);
            m.vagabonds.clear();
        }
        if m.caravans.is_empty() && m.vagabonds.is_empty() {
            println!("странники {}: нет ни караванов, ни бродяг — менеджер пропущен", m.name);
            return None;
        }
        // Сейв: время до новой команды (`LoadRuntimeValues`) и команды в пути
        // (`_LoadWanderersStatesFromXML`; путь строится заново по концам).
        if let Some(t) = o.child("Runtime").and_then(|r| r.attr_f32("TimeBeforeReborn")) {
            m.timer = t;
        }
        if let Some(ws) = o.child("Wanderers") {
            m.waiting = tokens(ws.attr("WaitingVagabonds").unwrap_or(""), ",").filter_map(|t| t.trim().parse().ok()).collect();
            let mut team = -1;
            for st in ws.children_named("TeamState") {
                let int = |k: &str| st.attr(k).and_then(|v| v.trim().parse::<i64>().ok());
                team = int("TeamId").map_or(team, |v| v as i32);
                let mut state = State {
                    waypoint: int("WayPointIndex").unwrap_or(0).max(0) as usize,
                    path_index: int("PrecisePathIndex").unwrap_or(0).max(0) as usize,
                    caravan: int("CaravanInfoIndex").unwrap_or(0).max(0) as usize,
                    timeout: st.attr_f32("Timeout").unwrap_or(0.0),
                    ..Default::default()
                };
                let (b, e) = (int("PrecisePathBegin").unwrap_or(0).max(0) as usize, int("PrecisePathEnd").unwrap_or(0).max(0) as usize);
                if b < m.points.len() && e < m.points.len() {
                    m.set_path(&mut state, b, e);
                }
                m.states.insert(team, state);
            }
        }
        Some(m)
    }

    /// В сейв (`SaveRuntimeValues`, `_SaveWanderersStatesToXML`): время до новой команды и команды в пути.
    pub fn save_into(&self, n: &mut xml::Element) {
        n.child_or_add("Runtime").set("TimeBeforeReborn", format!("{:.3}", self.timer));
        n.children.retain(|c| c.name != "Wanderers");
        if self.states.is_empty() {
            return;
        }
        let ws = n.add(xml::Element::new("Wanderers"));
        if !self.waiting.is_empty() {
            ws.set("WaitingVagabonds", self.waiting.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(","));
        }
        for (team, s) in &self.states {
            ws.add(xml::Element::new("TeamState"))
                .set("TeamId", team)
                .set("WayPointIndex", s.waypoint)
                .set("PrecisePathIndex", s.path_index)
                .set("CaravanInfoIndex", s.caravan)
                .set("PrecisePathBegin", s.begin)
                .set("PrecisePathEnd", s.end)
                .set("Timeout", format!("{:.3}", s.timeout));
        }
    }

    /// Команды менеджера из сейва: в пути и отдыхающие бродяги.
    pub fn saved_teams(&self) -> Vec<i32> {
        self.states.keys().chain(self.waiting.iter()).copied().collect()
    }

    /// Шаг (`WanderersManager::Update`): новая команда раз в `RebornTimeout`, пока есть место, и
    /// первый отдохнувший бродяга — в путь.
    pub fn update(&mut self, me: usize, dt: f32, host: &mut dyn Host) {
        if self.states.len() >= self.max_teams {
            self.timer = 0.0;
        } else if self.reborn <= self.timer {
            // Отсчёт начинается заново, даже если точка была видна и никто не выехал.
            self.spawn(me, host);
            self.timer = 0.0;
        } else {
            self.timer += dt;
        }
        // Отдых убывает у бродяг до первого отдохнувшего; за шаг уходит один.
        for n in 0..self.waiting.len() {
            let team = self.waiting[n];
            let Some(state) = self.states.get_mut(&team) else { continue };
            state.timeout -= dt;
            if state.timeout < 0.0 {
                state.path_index = 1;
                let to = state.path[1];
                host.send(team, to);
                self.waiting.remove(n);
                return;
            }
        }
    }

    /// `_SpawnWanderer`: караваны и прототипы бродяг равновероятны.
    fn spawn(&mut self, me: usize, host: &mut dyn Host) {
        let (caravans, vagabonds) = (self.caravans.len(), self.vagabonds.len());
        let index = host.rand() as usize % (caravans + vagabonds);
        if index < caravans {
            self.spawn_caravan(me, index, host);
        } else {
            self.spawn_vagabond(me, index - caravans, host);
        }
    }

    /// `_SpawnCaravanTeam`: на первой точке маршрута, если игрок её не видит.
    fn spawn_caravan(&mut self, me: usize, index: usize, host: &mut dyn Host) {
        let points = self.caravans[index].points.clone();
        let start = self.points[points[0]].pos;
        if host.visible(start) {
            return;
        }
        let proto = self.caravans[index].prototype.clone();
        let Some(team) = host.spawn(me, &proto, Kind::Caravan, start) else { return };
        let mut state = State { caravan: index, ..Default::default() };
        self.set_path(&mut state, points[0], points[1]);
        (state.waypoint, state.path_index) = (1, 1);
        host.send(team, state.path[1]);
        println!("странники {}: караван {proto} выехал у {}", self.name, self.points[points[0]].name);
        self.states.insert(team, state);
    }

    /// `_SpawnVagabondTeam`: с случайного выезда к любой другой точке, если игрок выезд не видит.
    fn spawn_vagabond(&mut self, me: usize, index: usize, host: &mut dyn Host) {
        let begin = self.transitions[host.rand() as usize % self.transitions.len()];
        let n = self.points.len();
        if n < 2 {
            // В оригинале с одной точкой выбор другой не кончается никогда.
            return;
        }
        let mut end = host.rand() as usize % n;
        while end == begin {
            end = host.rand() as usize % n;
        }
        let start = self.points[begin].pos;
        if host.visible(start) {
            return;
        }
        let proto = self.vagabonds[index].clone();
        let Some(team) = host.spawn(me, &proto, Kind::Vagabond, start) else { return };
        let mut state = State::default();
        self.set_path(&mut state, begin, end);
        (state.waypoint, state.path_index) = (1, 1);
        host.send(team, state.path[1]);
        println!("странники {}: бродяга {proto} въехал у {}", self.name, self.points[begin].name);
        self.states.insert(team, state);
    }

    /// `_SetStatePrecisePath`: ручной путь между точками (или обратный, пройденный задом наперёд),
    /// который начинается и кончается на самих точках.
    fn set_path(&self, state: &mut State, begin: usize, end: usize) {
        let (from, to) = (self.points[begin].pos, self.points[end].pos);
        let mut path = self.paths.get(&(begin, end)).cloned().unwrap_or_default();
        if path.is_empty() {
            path = self.paths.get(&(end, begin)).cloned().unwrap_or_default();
            path.reverse();
        }
        if path.first().is_none_or(|p| p.distance(from) > 1.0) {
            path.insert(0, from);
        }
        if path.last().is_some_and(|p| p.distance(to) > 1.0) {
            path.push(to);
        }
        (state.begin, state.end, state.path) = (begin, end, path);
    }

    /// `_OnTargetReached`: команда дошла до точки пути (`at` нет) или въехала в локацию точки в
    /// конце пути (`at` — номер точки).
    pub fn target_reached(&mut self, team: i32, at: Option<usize>, host: &mut dyn Host) {
        let Some(mut state) = self.states.get(&team).cloned() else {
            println!("странники {}: незнакомая команда {team} дошла до цели", self.name);
            return;
        };
        state.path_index += 1;
        if state.path_index < state.path.len() && at.is_none() {
            host.send(team, state.path[state.path_index]);
            self.states.insert(team, state);
            return;
        }
        match host.kind(team) {
            Some(Kind::Caravan) => {
                if at.is_none() {
                    self.states.insert(team, state);
                    return;
                }
                // Караван едет к следующей точке маршрута, на последней ждёт игрока.
                println!("странники {}: караван {team} у точки {}", self.name, self.points[state.end].name);
                state.waypoint += 1;
                let route = &self.caravans[state.caravan].points;
                if state.waypoint >= route.len() {
                    self.states.insert(team, state);
                    host.set_waiting(team);
                    return;
                }
                let next = route[state.waypoint];
                let end = state.end;
                self.set_path(&mut state, end, next);
                state.path_index = 1;
                host.send(team, state.path[1]);
                self.states.insert(team, state);
            }
            Some(Kind::Vagabond) if at.is_some() => {
                // На выезде бродяга покидает карту, на обычной точке отдыхает и едет к случайной.
                let end = state.end;
                println!("странники {}: бродяга {team} у точки {}", self.name, self.points[end].name);
                if self.points[end].transition {
                    self.states.insert(team, state);
                    host.remove(team);
                    return;
                }
                let n = self.points.len();
                let mut next = host.rand() as usize % n;
                while next == end {
                    next = host.rand() as usize % n;
                }
                self.set_path(&mut state, end, next);
                // `RandomUniformFloat(30, 120)`.
                state.timeout = (host.rand() as f64 * 0.000_030_518_509 * 90.0 + 30.0) as f32;
                self.states.insert(team, state);
                self.waiting.push(team);
            }
            _ => {
                self.states.insert(team, state);
            }
        }
    }

    /// Команда убрана (`_OnObjectDie`).
    pub fn team_gone(&mut self, team: i32) {
        self.states.remove(&team);
        self.waiting.retain(|&t| t != team);
    }

    /// `_OnLostGuardsNeedDirection`: караван без торговцев, охрана осталась. Новую цель получает
    /// только команда, ушедшая за конец пути, — обратно к его последней точке; оригинал так и
    /// делает, остальных не трогает.
    pub fn lost_guards(&mut self, team: i32, host: &mut dyn Host) {
        let Some(state) = self.states.get_mut(&team) else {
            println!("странники {}: незнакомой охране нужна цель", self.name);
            return;
        };
        if state.path_index >= state.path.len() {
            state.path_index = state.path.len() - 1;
            host.send(team, state.path[state.path_index]);
        }
    }

    /// Точка, в локацию которой надо въехать команде, чтобы кончился её путь.
    pub fn end_of(&self, team: i32) -> Option<usize> {
        self.states.get(&team).map(|s| s.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::Rand;

    struct Fake {
        rand: Rand,
        sent: Vec<(i32, Vec2)>,
        removed: Vec<i32>,
        waiting: Vec<i32>,
        next: i32,
        kinds: HashMap<i32, Kind>,
    }

    impl Host for Fake {
        fn visible(&self, _: Vec2) -> bool {
            false
        }
        fn rand(&mut self) -> u32 {
            self.rand.next()
        }
        fn spawn(&mut self, _: usize, _: &str, kind: Kind, _: Vec2) -> Option<i32> {
            self.next += 1;
            self.kinds.insert(self.next, kind);
            Some(self.next)
        }
        fn send(&mut self, team: i32, to: Vec2) {
            self.sent.push((team, to));
        }
        fn remove(&mut self, team: i32) {
            self.removed.push(team);
        }
        fn set_waiting(&mut self, team: i32) {
            self.waiting.push(team);
        }
        fn kind(&self, team: i32) -> Option<Kind> {
            self.kinds.get(&team).copied()
        }
    }

    fn manager() -> Manager {
        let p = |name: &str, x: f32, transition| WayPoint { name: name.into(), pos: Vec2::new(x, 0.0), transition, location: None };
        Manager {
            name: "m".into(),
            belong: 1003,
            max_teams: 2,
            reborn: 5.0,
            timer: 0.0,
            points: vec![p("a", 0.0, true), p("b", 100.0, false), p("c", 200.0, true)],
            paths: HashMap::from([((0, 1), vec![Vec2::new(0.0, 0.0), Vec2::new(50.0, 10.0), Vec2::new(100.0, 0.0)])]),
            caravans: vec![CaravanInfo { prototype: "car".into(), points: vec![0, 1, 2] }],
            vagabonds: Vec::new(),
            transitions: vec![0, 2],
            states: BTreeMap::new(),
            waiting: Vec::new(),
        }
    }

    #[test]
    fn caravan_drives_its_route_and_waits() {
        let mut m = manager();
        let mut host = Fake { rand: Rand::new(1), sent: Vec::new(), removed: Vec::new(), waiting: Vec::new(), next: 0, kinds: HashMap::new() };
        for _ in 0..7 {
            m.update(0, 1.0, &mut host);
        }
        assert_eq!(m.states.len(), 1);
        let team = *m.states.keys().next().unwrap();
        // Первая цель — вторая точка ручного пути.
        assert_eq!(host.sent[0], (team, Vec2::new(50.0, 10.0)));
        m.target_reached(team, None, &mut host);
        assert_eq!(host.sent.last().unwrap().1, Vec2::new(100.0, 0.0));
        // Въезд в локацию конца пути — к следующей точке маршрута, путь из двух точек.
        m.target_reached(team, Some(1), &mut host);
        assert_eq!(host.sent.last().unwrap().1, Vec2::new(200.0, 0.0));
        m.target_reached(team, Some(2), &mut host);
        assert_eq!(host.waiting, vec![team]);
        m.team_gone(team);
        assert!(m.states.is_empty());
    }
}
