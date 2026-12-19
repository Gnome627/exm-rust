//! Как ездят команды машин: карта проходимости, поиск пути и строй.
//!
//! Перенос из оригинала: `server/map.cpp` (карта `passmap.raw`: на каждую ячейку число «насколько
//! трудно проехать», 255 — стена), `server/path.cpp` (взвешенный Дейкстра по ячейкам с выпрямлением —
//! `ProceedSearchDijkstraStraightment`), `server/formations/formation.cpp` (строй идёт по пути с
//! разгоном и поворотом, машины держат свои места в нём).

use glam::{Vec2, Vec3};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::path::Path as FsPath;

/// Карта проходимости (`Map`).
pub struct PassMap {
    pub side: usize,
    pub cell: f32,
    cells: Vec<u8>,
    // Ближайшая точка на оси и боковой отступ полосы для встречного разъезда.
    road: Vec<(Vec2, f32)>,
}

/// За краем карты — стена (`OUT_OF_BOUNDS_VALUE`).
const OUT_OF_BOUNDS: u8 = 0xFF;

impl PassMap {
    pub(crate) fn navigation_cost(&self, p: Vec2) -> Option<u8> {
        let (x, z) = self.index(p);
        let cost = self.value(x, z);
        (cost < 0xFA).then_some(cost)
    }

    /// `passmap.raw` карты: сторона мира и размер ячейки (`PASSMAPCELLSIZE`, по умолчанию 16 м).
    pub fn load(file: &FsPath, world: f32, cell: f32) -> Option<Self> {
        let bytes = std::fs::read(file).ok()?;
        let side = (world / cell) as usize;
        let mut cells = vec![0; side * side];
        let n = cells.len().min(bytes.len());
        cells[..n].copy_from_slice(&bytes[..n]);
        Some(PassMap { side, cell, cells, road: Vec::new() })
    }

    /// Один раз при загрузке. Для каждой пересечённой ячейки сохраняем точку
    /// оси полотна, ближайшую к центру. В пределах ячейки маршрут остаётся
    /// на той же стороне стен passmap, даже если за ними проходит шоссе.
    pub fn index_roads(&mut self, axes: &[([Vec3; 2], f32)]) {
        self.road.clear();
        if axes.is_empty() || self.side == 0 {
            return;
        }
        self.road.resize(self.cells.len(), (Vec2::NAN, 0.0));
        let last = self.side as i32 - 1;
        for &([a, b], half_width) in axes {
            let lane = (half_width * 0.45).min(3.5);
            let a = Vec2::new(a.x, a.z);
            let d = Vec2::new(b.x, b.z) - a;
            let len2 = d.length_squared();
            if len2 < 0.001 {
                continue;
            }
            // Короткие отрезки даже для длинной диагонали через всю карту.
            let steps = (d.length() / self.cell).ceil() as usize;
            for k in 0..steps {
                let p = a + d * (k as f32 / steps as f32);
                let q = a + d * ((k + 1) as f32 / steps as f32);
                let lo = self.index(p.min(q));
                let hi = self.index(p.max(q));
                for y in lo.1.max(0)..=hi.1.min(last) {
                    for x in lo.0.max(0)..=hi.0.min(last) {
                        let center = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) * self.cell;
                        let point = a + d * ((center - a).dot(d) / len2).clamp(0.0, 1.0);
                        let slot = &mut self.road[y as usize * self.side + x as usize];
                        if (point - center).abs().max_element() <= self.cell * 0.5
                            && (!slot.0.is_finite() || point.distance_squared(center) < slot.0.distance_squared(center))
                        {
                            *slot = (point, lane);
                        }
                    }
                }
            }
        }
    }

    fn value(&self, x: i32, y: i32) -> u8 {
        if x < 0 || y < 0 || x as usize >= self.side || y as usize >= self.side {
            return OUT_OF_BOUNDS;
        }
        self.cells[y as usize * self.side + x as usize]
    }

    fn index(&self, p: Vec2) -> (i32, i32) {
        ((p.x / self.cell) as i32, (p.y / self.cell) as i32)
    }

    /// Прямая по четырёхсвязным шагам, с начальной ячейкой (`Map::Walk4`, `IsLine4Blocked`).
    fn line4_blocked(&self, x1: i32, y1: i32, x2: i32, y2: i32, limit: u8) -> bool {
        let (dx, dy) = ((x2 - x1).abs(), (y2 - y1).abs());
        let n = dx + dy;
        let (sx, sy) = (if x2 >= x1 { 1 } else { -1 }, if y2 >= y1 { 1 } else { -1 });
        if self.value(x1, y1) > limit {
            return true;
        }
        let (mut cx, mut cy, mut acc_x, mut acc_y, mut tx, mut ty) = (x1, y1, 0, 0, dx, dy);
        for _ in 1..=n {
            let (mut px, mut py) = (cx, cy);
            if acc_x - tx >= acc_y - ty {
                acc_y += n;
                py = cy + sy;
                cy += sy;
            } else {
                acc_x += n;
                px = cx + sx;
                cx += sx;
            }
            if self.value(px, py) > limit {
                return true;
            }
            tx += dx;
            ty += dy;
        }
        false
    }

    /// Полоса шириной в радиус (`Map::IsSolidBlocked`): прямая со сдвигами на радиус по осям.
    fn solid_blocked(&self, a: (i32, i32), b: (i32, i32), r: i32, limit: u8) -> bool {
        if self.line4_blocked(a.0 + r, a.1, b.0 + r, b.1, limit) {
            return true;
        }
        if r == 0 {
            return false;
        }
        self.line4_blocked(a.0 - r, a.1, b.0 - r, b.1, limit) || self.line4_blocked(a.0, a.1 + r, b.0, b.1 + r, limit) || self.line4_blocked(a.0, a.1 - r, b.0, b.1 - r, limit)
    }

    /// Путь из `from` в `to` (`Path::StartSearch` + `ProceedSearchDijkstraStraightment`): Дейкстра по
    /// ячейкам с ценой шага 10 (по диагонали 14) плюс трудность ячейки, ячейки от `blocked` —
    /// стены, диагональ не срезает угол между стенами. Недостижимая цель — путь до ближайшей
    /// достигнутой ячейки и `false`. Затем путь выпрямляется: от каждой точки — к самой дальней,
    /// до которой полоса шириной `radius` не задевает местность труднее той, на которой стоим.
    /// Для поручения бармена допускается ближайшая достижимая точка внутри зоны прибытия,
    /// если путь к её центру не нашёлся (решение пользователя 07.12.2026).
    /// В оригинале поиск растянут на кадры; здесь он идёт целиком — карта 256×256 считается быстро.
    pub fn find_path(&self, from: Vec2, to: Vec2, radius: f32, blocked: u8, arrival_area: Option<&dyn Fn(Vec2) -> bool>, caravan: bool) -> (Vec<Vec2>, bool) {
        let prefer_roads = caravan && !self.road.is_empty();
        let side = self.side as i32;
        let (s, e) = (self.index(from), self.index(to));
        let inside = |p: (i32, i32)| p.0 >= 0 && p.1 >= 0 && p.0 < side && p.1 < side;
        if !inside(s) || !inside(e) {
            return (Vec::new(), false);
        }
        if s == e && self.value(e.0, e.1) < blocked {
            return (vec![from, to], true);
        }
        const DIRS: [(i32, i32, u32); 8] = [(1, 0, 10), (0, 1, 10), (-1, 0, 10), (0, -1, 10), (1, 1, 14), (-1, 1, 14), (-1, -1, 14), (1, -1, 14)];
        let n = self.side * self.side;
        let id = |x: i32, y: i32| (y * side + x) as usize;
        let mut dist = vec![u32::MAX; n];
        let mut parent = vec![usize::MAX; n];
        let mut heap = BinaryHeap::new();
        let start = id(s.0, s.1);
        dist[start] = 0;
        heap.push(Reverse((0u32, start)));
        let goal = id(e.0, e.1);
        let dist_to_end = |v: usize| {
            let (x, y) = ((v % self.side) as i32, (v / self.side) as i32);
            (e.0 - x) * (e.0 - x) + (e.1 - y) * (e.1 - y)
        };
        let center = |v: usize| Vec2::new(((v % self.side) as f32 + 0.5) * self.cell, ((v / self.side) as f32 + 0.5) * self.cell);
        let (mut closest, mut min_dist) = (start, dist_to_end(start));
        let mut alternative = None;
        let mut alternative_dist = f32::INFINITY;
        let mut reached = false;
        while let Some(Reverse((d, v))) = heap.pop() {
            if d > dist[v] {
                continue;
            }
            let dv = dist_to_end(v);
            if dv < min_dist {
                min_dist = dv;
                closest = v;
            }
            if v == goal && v != start {
                reached = true;
                break;
            }
            let (cx, cy) = ((v % self.side) as i32, (v / self.side) as i32);
            if let Some(contains) = arrival_area {
                let point = center(v);
                let dist = point.distance_squared(to);
                if dist < alternative_dist && self.value(cx, cy) < blocked && contains(point) {
                    alternative = Some(v);
                    alternative_dist = dist;
                }
            }
            for (k, &(dx, dy, w)) in DIRS.iter().enumerate() {
                let (nx, ny) = (cx + dx, cy + dy);
                let diag_bad = k >= 4 && (self.value(cx, cy + dy) >= blocked || self.value(cx + dx, cy) >= blocked);
                if nx < 0 || ny < 0 || nx >= side || ny >= side || diag_bad || self.value(nx, ny) >= blocked {
                    continue;
                }
                let u = id(nx, ny);
                // Решение пользователя 18.12.2026. Каравану выгоден крюк по дороге.
                // Стены и диагональные проходы проверены выше без скидок.
                let cost = self.cells[u] as u32;
                let nd = d + w + if !prefer_roads {
                    cost
                } else if self.road[u].0.is_finite() {
                    cost / 3
                } else {
                    cost + 24
                };
                if nd < dist[u] {
                    dist[u] = nd;
                    parent[u] = v;
                    heap.push(Reverse((nd, u)));
                }
            }
        }
        let end = if reached { goal } else { alternative.unwrap_or(closest) };
        if end == start {
            return alternative.map_or_else(|| (Vec::new(), false), |v| (vec![from, center(v)], true));
        }
        let mut path = Vec::new();
        let mut on_road = false;
        let mut next = end;
        let mut v = end;
        while v != usize::MAX {
            if prefer_roads && v != start && v != end && self.road[v].0.is_finite() {
                // Путь собирается с конца. Касательная между соседями меняет
                // знак при обратной поездке, встречные получают разные полосы.
                let axis = |i: usize| if self.road[i].0.is_finite() { self.road[i].0 } else { center(i) };
                let (point, lane) = self.road[v];
                let dir = (axis(next) - axis(parent[v])).normalize_or_zero();
                let shifted = point + Vec2::new(dir.y, -dir.x) * lane;
                let (x, y) = self.index(shifted);
                let cell = ((v % self.side) as i32, (v / self.side) as i32);
                let clear = inside((x, y)) && self.value(x, y) < blocked
                    && self.value(cell.0, y) < blocked && self.value(x, cell.1) < blocked;
                path.push(if clear { shifted } else { point });
                on_road = true;
            } else {
                path.push(center(v));
            }
            next = v;
            v = parent[v];
        }
        path.reverse();
        path[0] = from;
        if reached {
            *path.last_mut().expect("путь") = to;
        }
        if on_road {
            // Обычное выпрямление срезало бы поворот через обочину.
            path.dedup();
        } else {
            self.straighten(&mut path, (radius / self.cell) as i32);
        }
        (path, reached || alternative.is_some())
    }

    /// Выпрямление (`Path::StraightenPath` для взвешенного поиска).
    fn straighten(&self, path: &mut Vec<Vec2>, r: i32) {
        if path.is_empty() {
            return;
        }
        let mut cur = 0;
        let mut p1 = self.index(path[0]);
        for (i, p) in path.iter().enumerate() {
            p1 = self.index(*p);
            cur = i;
            if !self.solid_blocked(p1, p1, r, 0xFA) {
                break;
            }
        }
        let mut out = cur + 1;
        while cur + 1 < path.len() {
            let limit = { let (x, y) = self.index(path[cur]); self.value(x, y) };
            let mut last = path.len() - 1;
            for j in cur + 1..path.len() {
                if self.solid_blocked(p1, self.index(path[j]), r, limit) {
                    last = j - 1;
                    break;
                }
            }
            if last == cur {
                last += 1;
            }
            if out < path.len() {
                path[out] = path[last];
            }
            p1 = self.index(path[last]);
            out += 1;
            cur = last;
        }
        path.truncate(out.min(path.len()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formation_advances_on_exact_step_and_after_loading_at_waypoint() {
        let mut f = super::Formation::new(vec![]);
        f.set_path(Some(vec![Vec2::ZERO, Vec2::X * 10.0, Vec2::X * 20.0]));
        f.update(0.05, &[]);
        assert_eq!(f.point, 1);
        f.update(0.05, &[]);
        assert_eq!(f.point, 2);
        assert_eq!(f.pos, glam::Vec3::X * 10.0);

        // Старый сейв мог сохранить уже достигнутую точку как текущую.
        f.point = 1;
        f.update(0.05, &[]);
        assert_eq!(f.point, 2);
        f.update(0.15, &[]);
        assert_eq!(f.point, 3);
        assert_eq!(f.pos, glam::Vec3::X * 20.0);
    }

    #[test]
    fn column_tracks_each_bend_and_keeps_moving_with_a_stalled_tail() {
        let mut f = super::Formation::new(vec![]);
        f.set_path(Some(vec![Vec2::ZERO, Vec2::X * 100.0, Vec2::splat(100.0)]));
        let cars = f.column(&[1, 2, 3], |id| {
            let pos = match id {
                1 => glam::Vec3::new(100.0, 0.0, 40.0),
                2 => glam::Vec3::X * 90.0,
                _ => glam::Vec3::X * 20.0,
            };
            (pos, 12.0)
        });
        assert_eq!(cars[0].goal, glam::Vec3::new(100.0, 0.0, 70.0));
        assert_eq!(cars[1].goal, glam::Vec3::new(100.0, 0.0, 20.0));
        assert_eq!(cars[2].goal, glam::Vec3::X * 50.0);
        assert!(cars[0].cruise > 6.0 && cars[0].cruise < cars[2].cruise);
        assert!(f.column(&[1], |_| unreachable!()).is_empty());
        assert!(!f.in_column());
    }

    #[test]
    fn caravan_prefers_road_fifty_metres_away_without_crossing_walls() {
        let mut map = PassMap { side: 32, cell: 16.0, cells: vec![0; 32 * 32], road: Vec::new() };
        let from = Vec2::new(24.0, 120.0);
        let to = Vec2::new(488.0, 120.0);
        let route = |m: &PassMap, caravan| m.find_path(from, to, 10.0, 250, None, caravan);
        let direct = route(&map, true);
        map.index_roads(&[([Vec3::new(24.0, 0.0, 70.0), Vec3::new(488.0, 0.0, 70.0)], 10.0)]);
        assert_eq!(route(&map, false), direct);
        let (path, reached) = route(&map, true);
        assert!(reached && path.iter().filter(|p| p.y == 66.5).count() > 20);
        let (back, _) = map.find_path(to, from, 10.0, 250, None, true);
        assert!(back.iter().filter(|p| p.y == 73.5).count() > 20);
        assert_eq!(path.first(), Some(&from));
        assert_eq!(path.last(), Some(&to));
        map.cells[4 * 32 + 15] = 255;
        let (detour, reached) = route(&map, true);
        assert!(reached && detour.iter().all(|&p| map.index(p) != (15, 4)));
        assert!(detour.iter().any(|&p| map.index(p).0 == 15));
    }

    #[test]
    fn convoy_uses_reachable_point_in_arrival_area() {
        let mut map = PassMap { side: 5, cell: 16.0, cells: vec![0; 25], road: Vec::new() };
        let from = Vec2::new(8.0, 40.0);
        let to = Vec2::new(58.0, 40.0);
        let inside = |p: Vec2| p.distance(to) <= 20.0;
        let find = |map: &PassMap, area: Option<&dyn Fn(Vec2) -> bool>| map.find_path(from, to, 10.0, 0xFA, area, true);
        assert_eq!(find(&map, Some(&inside)).0.last(), Some(&to));

        map.cells[13] = OUT_OF_BOUNDS;
        let (path, reached) = find(&map, Some(&inside));
        assert!(reached);
        assert!(path.last().is_some_and(|p| inside(*p) && p.distance(to) < 18.0));
        assert!(!find(&map, None).1);

        for row in map.cells.chunks_exact_mut(5) {
            row[2] = OUT_OF_BOUNDS;
        }
        assert!(!find(&map, Some(&inside)).1);
    }
}

/// Строй команды (`Formation`).
#[derive(Clone)]
pub struct Formation {
    /// Ломаная места машин из прототипа строя (`Polyline`), её длина и сдвиг головы.
    polyline: Vec<Vec2>,
    pub dist: f32,
    pub pos: Vec3,
    pub dir: Vec3,
    pub linear_velocity: f32,
    pub angular_velocity: f32,
    pub path: Option<Vec<Vec2>>,
    pub point: i32,
    slots: Vec<Vec2>,
    column: Vec<ColumnCar>,
    lengths: Vec<f32>,
}

#[derive(Clone)]
pub struct ColumnCar {
    pub id: i32,
    pub dir: Vec3,
    pub moving: bool,
    pub goal: Vec3,
    pub cruise: f32,
    segment: usize,
    progress: f32,
}

impl Formation {
    /// Строй по прототипу (`caravanFormation` у команды по умолчанию): поворот 0,5 рад/с, расстояние
    /// между машинами 30 м (`Team::_CreateFormation`).
    pub fn new(polyline: Vec<Vec2>) -> Self {
        Formation { polyline, dist: 30.0, pos: Vec3::ZERO, dir: Vec3::Z, linear_velocity: 100.0, angular_velocity: 0.5, path: None, point: -1, slots: Vec::new(), column: Vec::new(), lengths: Vec::new() }
    }

    pub fn set_path(&mut self, path: Option<Vec<Vec2>>) {
        self.column.clear();
        self.lengths.clear();
        self.point = if path.as_ref().is_some_and(|p| p.len() > 1) { 1 } else { -1 };
        self.path = path;
    }

    pub fn moving(&self) -> bool {
        self.path.as_ref().is_some_and(|p| self.point > 0 && (self.point as usize) < p.len())
    }

    pub fn in_column(&self) -> bool {
        !self.column.is_empty()
    }

    pub fn column_speed(&self, id: i32) -> Option<f32> {
        self.column.iter().find(|c| c.id == id).map(|c| c.cruise)
    }

    /// Караван (решение пользователя 18.12.2026). Вместо клина на склонах каждый
    /// водитель смотрит вперёд по своей части общего пути. Вызывается на такте
    /// команды. Полный поиск отрезка нужен только новичку и после загрузки.
    pub fn column(&mut self, ids: &[i32], vehicle: impl Fn(i32) -> (Vec3, f32)) -> &[ColumnCar] {
        let path = self.path.as_deref().unwrap_or_default();
        if ids.len() < 2 || path.len() < 2 {
            self.column.clear();
            return &self.column;
        }
        let lengths = &mut self.lengths;
        if lengths.is_empty() {
            lengths.push(0.0);
            for pair in path.windows(2) {
                lengths.push(lengths.last().unwrap() + pair[0].distance(pair[1]));
            }
        }
        let end = path.len() - 1;
        let project = |p: Vec2, i: usize| {
            let d = path[i] - path[i - 1];
            let t = ((p - path[i - 1]).dot(d) / d.length_squared().max(0.0001)).clamp(0.0, 1.0);
            (p.distance_squared(path[i - 1] + d * t), lengths[i - 1] + d.length() * t)
        };
        self.column.retain(|c| ids.contains(&c.id));
        let mut slowest = f32::MAX;
        for &id in ids {
            let (pos, speed) = vehicle(id);
            slowest = slowest.min(speed);
            let p = Vec2::new(pos.x, pos.z);
            let car = if let Some(c) = self.column.iter_mut().find(|c| c.id == id) {
                c
            } else {
                self.column.push(ColumnCar { id, segment: 0, progress: 0.0, goal: pos, cruise: speed, dir: Vec3::ZERO, moving: true });
                self.column.last_mut().unwrap()
            };
            let range = if car.segment == 0 { 1..=end } else { car.segment..=(car.segment + 2).min(end) };
            let (i, (_, progress)) = range.map(|i| (i, project(p, i)))
                .min_by(|a, b| a.1.0.total_cmp(&b.1.0)).unwrap();
            car.segment = i;
            car.progress = progress;
            car.cruise = speed;
        }
        self.column.sort_by(|a, b| b.progress.total_cmp(&a.progress));
        let lead = self.column[0].progress;
        // Интервал в полстроя. Оставляем запас скорости для догоняющих,
        // при разрыве сбавляем ход, но не ждём застрявшего бесконечно.
        let spacing = self.dist * 0.5;
        let lag = lead - self.column.last().unwrap().progress - spacing * (ids.len() - 1) as f32;
        let pace = slowest * (0.9 - lag.max(0.0) / (self.dist * 4.0)).max(0.55);
        for (rank, car) in self.column.iter_mut().enumerate() {
            let offset = spacing * rank as f32;
            car.cruise = car.cruise.min((pace + (lead - offset - car.progress) * 0.3).max(slowest * 0.5));
            let goal = (car.progress + self.dist).min((lengths[end] - offset).max(car.progress));
            let i = lengths.partition_point(|&l| l <= goal).min(end);
            let dir = (path[i] - path[i - 1]).normalize_or_zero();
            let p = path[i - 1] + dir * (goal - lengths[i - 1]);
            car.goal = Vec3::new(p.x, 0.0, p.y);
            car.dir = Vec3::new(dir.x, 0.0, dir.y);
            car.moving = goal < lengths[end] - offset;
            if rank == 0 {
                self.pos = car.goal;
                self.dir = Vec3::new(dir.x, 0.0, dir.y);
                self.point = if goal >= lengths[end] { path.len() } else { i } as i32;
            }
        }
        &self.column
    }

    fn angle(&self) -> f32 {
        self.dir.x.atan2(self.dir.z)
    }

    /// Места машин вдоль ломаной строя, по одному на единицу длины (`generatePositions`).
    fn generate(&mut self, total: usize) {
        self.slots.clear();
        if total <= 1 || self.polyline.len() < 2 {
            self.slots.push(Vec2::ZERO);
            return;
        }
        let length: f32 = self.polyline.windows(2).map(|w| w[0].distance(w[1])).sum();
        let half = (total - 1) as f32 * 0.5;
        // Сдвиг головы у строёв игры нулевой: голова — в начале ломаной, а строй целиком на ней.
        let start = if half > length - half { length - half } else { half };
        let mut offset = start - half;
        for w in self.polyline.windows(2) {
            let seg = w[1] - w[0];
            let len = seg.length();
            let dir = if len * len > 0.000_01 { seg / len } else { Vec2::ZERO };
            while len >= offset && self.slots.len() < total {
                self.slots.push(w[0] + dir * offset);
                let exhausted = len < offset + 1.0;
                offset += 1.0;
                if exhausted {
                    break;
                }
            }
            if self.slots.len() >= total {
                break;
            }
            offset -= len;
        }
        while self.slots.len() < total {
            let last = *self.slots.last().unwrap_or(&Vec2::ZERO);
            self.slots.push(last);
        }
    }

    /// Место машины `i` из `total` в мире (`GetPositionAndDirectionForVehicle`).
    pub fn slot(&mut self, i: usize, total: usize) -> Vec3 {
        if self.slots.len() != total.max(1) {
            self.generate(total);
        }
        let s = self.slots.get(i).copied().unwrap_or(Vec2::ZERO) * self.dist;
        let rel = Vec3::new(s.x, 0.0, s.y);
        self.pos + glam::Quat::from_rotation_y(self.angle()) * rel
    }

    /// Шаг строя по пути (`Formation::Update`): скорость, поворот, перемещение. `vehicles` —
    /// места машин и их крейсерские скорости по порядку в команде.
    pub fn update(&mut self, dt: f32, vehicles: &[(Vec3, f32)]) {
        let Some(point) = self.path.as_ref().and_then(|p| p.get(usize::try_from(self.point).ok()?)).copied() else { return };
        let target = Vec3::new(point.x, 0.0, point.y);
        let desired = (target - Vec3::new(self.pos.x, 0.0, self.pos.z)).normalize_or_zero();
        self.update_velocity(desired, vehicles);
        // Поворот к направлению на точку с угловой скоростью, перескок — сразу на него.
        let side = |d: Vec3| {
            let s = d.z * desired.x - desired.z * d.x;
            if s > 0.000_001 { 1.0 } else if s < -0.000_001 { -1.0 } else { 0.0 }
        };
        let turn = side(self.dir);
        let new = glam::Quat::from_rotation_y(turn * self.angular_velocity * dt) * self.dir;
        let new = if desired.length_squared() < 0.01 || side(new) * turn <= 0.0 { desired } else { new };
        self.dir = new.normalize_or(Vec3::Z);
        // Шаг вперёд; перескочив точку, строй встаёт на неё и берёт следующую.
        let next = self.pos + desired * self.linear_velocity * dt;
        // №504: при точном попадании следующий desired нулевой. С >= из
        // Formation::_UpdatePosition строй навсегда оставался на этой точке.
        if (target - next).dot(desired) > 0.0 {
            self.pos = Vec3::new(next.x, 0.0, next.z);
        } else {
            self.pos = target;
            self.point += 1;
        }
    }

    /// Разгон до двойной скорости самой медленной машины; если кто-то отстал от своего места
    /// больше чем на 3 расстояния строя (не больше 30 м) — скорость вдвое меньше.
    fn update_velocity(&mut self, desired: Vec3, vehicles: &[(Vec3, f32)]) {
        if vehicles.is_empty() {
            return;
        }
        let max = vehicles.iter().map(|v| v.1).fold(1_000_000.0, f32::min) * 2.0;
        let allowed = (self.dist * 3.0).min(30.0);
        let total = vehicles.len();
        let mut lagging = false;
        for (i, (pos, _)) in vehicles.iter().enumerate() {
            let want = self.slot(i, total);
            let lag = desired.x * (want.x - pos.x) + desired.y * want.y + desired.z * (want.z - pos.z);
            lagging |= lag > allowed;
        }
        if lagging {
            self.linear_velocity = (self.linear_velocity * 0.5).max(1.0);
        } else {
            self.linear_velocity = (self.linear_velocity * 1.2).min(max);
        }
    }
}
