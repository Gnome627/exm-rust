//! Дороги и обрывы: `roads.xml` (наборы моделей) и `levelroads.xml` (узлы).
//!
//! Дорога — цепочка узлов; на каждый узел кладётся модель-кусок, изогнутая по сплайну
//! Катмулла-Рома через соседние узлы и посаженная на рельеф. Тип куска задаёт число связей
//! узла: конец, прямой, T- или X-перекрёсток. Алгоритм — как в `RoadManager` оригинала, со сшивкой
//! швов: граничные вершины куска встают на вершины уже посчитанного соседа (`CalcNodeData`).

use crate::formats::{gam, xml};
use crate::game::Game;
use crate::level::Terrain;
use glam::Vec3;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Связи узла в порядке оригинала: вперёд, назад и две поперечные.
const LINKS: [&str; 4] = ["FwdZLink", "BackZLink", "FwdXLink", "BackXLink"];
const FWD: usize = 0;
const BACK: usize = 1;
/// Узлы ближе этого считаются одной точкой («друзья»): так стыкуются две цепочки.
const FRIEND_DISTANCE: f32 = 1.0;
/// Деталь полотна для наборов без своей (`road.fx`): общая `road_detail.dds` регионов 2–4 и шаг её повтора в мире, м
/// (у моделей регионов 2–4 — 15–35 м).
const PLANAR_DETAIL: &str = "data/models/roads/region2/dark_highway/road_detail.dds";
const PLANAR_DETAIL_STEP: f32 = 25.0;

/// В один буфер с 16-битными индексами больше не влезет.
const MAX_BATCH_VERTICES: usize = 60_000;

/// Готовая геометрия в мировых координатах, собранная по материалу.
pub struct RoadBatch {
    pub texture: Option<PathBuf>,
    /// Полотно дороги: красится лайтмапом ландшафта и смешивается по альфе. Иначе это обрыв —
    /// обычная освещённая модель.
    pub ground: bool,
    /// Деталь полотна (шейдер `road_detail` наборов регионов 2–4): текстура вида `TEX_DETAIL` по второму набору UV.
    pub detail: Option<PathBuf>,
    /// Деталь своя, не из материала (наборы `road.fx`): берётся только её яркость, вполсилы — цвет асфальта и
    /// разметка остаются.
    pub soft_detail: bool,
    /// Текстура следов колёс набора (`WheelTrace` в `roads.xml`; нет — `skidTexName`).
    pub trace: Option<String>,
    pub vertices: Vec<gam::Vertex>,
    pub indices: Vec<u16>,
}

struct Set {
    /// Модели по типу куска: 0 прямой, 1 T-перекрёсток, 2 X-перекрёсток, 3 конец.
    models: [Vec<gam::Model>; 4],
    min_x: [f32; 4],
    max_x: [f32; 4],
    size_z: [f32; 4],
    min_z: [f32; 4],
    max_z: [f32; 4],
    /// Граничные вершины каждой модели типа (`m_boundVerts`): [0] дальний торец (наибольший z), [1] ближний,
    /// [2] левая сторона (наименьший x), [3] правая; торцы — по x, стороны — по z. Повторы точек — в `fakes`.
    bounds: [Vec<[Vec<usize>; 4]>; 4],
    fakes: [Vec<[Vec<usize>; 4]>; 4],
    trace: Option<String>,
}

struct Node {
    org: Vec3,
    set: usize,
    skin: usize,
    model: usize,
    cliff: bool,
    links: [Option<usize>; 4],
    link_names: [String; 4],
    friend: Option<usize>,
    kind: usize,
    inverted: bool,
    min_x: f32,
    max_x: f32,
}

fn load_sets(game: &Game, path: &Path) -> (Vec<Set>, HashMap<String, usize>) {
    let mut sets = Vec::new();
    let mut names = HashMap::new();
    let Ok(root) = xml::load(path) else { return (sets, names) };
    for set_el in root.children_named("Set") {
        let trace = set_el.attr("WheelTrace").map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
        let mut set = Set { models: Default::default(), min_x: [0.0; 4], max_x: [0.0; 4], size_z: [1.0; 4], min_z: [0.0; 4], max_z: [0.0; 4], bounds: Default::default(), fakes: Default::default(), trace };
        for item in set_el.children_named("Item") {
            let kind = item.attr("type").and_then(|t| t.trim().parse::<usize>().ok()).unwrap_or(0);
            let Some(file) = item.attr("model") else { continue };
            if kind > 3 {
                continue;
            }
            let Ok(model) = gam::Model::load(&game.resolve(file)) else { continue };
            // Габариты типа задаёт его первая модель.
            if set.models[kind].is_empty() {
                if let Some(mesh) = model.meshes.first() {
                    let (mut min_x, mut max_x, mut min_z, mut max_z) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
                    for v in &mesh.vertices {
                        min_x = min_x.min(v.pos[0]);
                        max_x = max_x.max(v.pos[0]);
                        min_z = min_z.min(v.pos[2]);
                        max_z = max_z.max(v.pos[2]);
                    }
                    set.min_x[kind] = min_x;
                    set.max_x[kind] = max_x;
                    set.size_z[kind] = (max_z - min_z).max(0.001);
                    (set.min_z[kind], set.max_z[kind]) = (min_z, max_z);
                }
            }
            set.models[kind].push(model);
        }
        for kind in 0..4 {
            for model in &set.models[kind] {
                let (bounds, fakes) = border_vertices(model, set.min_x[kind], set.max_x[kind], set.min_z[kind], set.max_z[kind]);
                set.bounds[kind].push(bounds);
                set.fakes[kind].push(fakes);
            }
        }
        if let Some(name) = set_el.attr("name") {
            names.entry(name.to_ascii_lowercase()).or_insert(sets.len());
        }
        sets.push(set);
    }
    (sets, names)
}

/// Граничные вершины куска по сторонам (`RoadSet::ReadFromXmlNode`): вершина у торца или стороны встаёт в список по
/// порядку оси, если рядом (у дальнего торца — 0,01, у прочих — 0,1) нет такой же — иначе она в списке повторов.
/// Габариты — первой модели типа.
fn border_vertices(model: &gam::Model, min_x: f32, max_x: f32, min_z: f32, max_z: f32) -> ([Vec<usize>; 4], [Vec<usize>; 4]) {
    let mut bounds: [Vec<usize>; 4] = Default::default();
    let mut fakes: [Vec<usize>; 4] = Default::default();
    let Some(mesh) = model.meshes.first() else { return (bounds, fakes) };
    let at = |i: usize| Vec3::from(mesh.vertices[i].pos);
    let mut add = |side: usize, axis: usize, tolerance: f32, idx: usize| {
        let v = at(idx);
        let list = &mut bounds[side];
        let mut fresh = true;
        let mut pos = list.len();
        for (k, &other) in list.iter().enumerate() {
            let o = at(other);
            if o.distance(v) < tolerance {
                fresh = false;
            }
            if o[axis] > v[axis] {
                pos = k;
                break;
            }
        }
        if fresh {
            list.insert(pos, idx);
        } else {
            fakes[side].push(idx);
        }
    };
    for idx in 0..mesh.vertices.len() {
        let v = at(idx);
        if (v.z - min_z).abs() < 0.1 {
            add(1, 0, 0.1, idx);
        } else if (v.z - max_z).abs() < 0.1 {
            add(0, 0, 0.01, idx);
        } else if (v.x - min_x).abs() < 0.1 {
            add(2, 2, 0.1, idx);
        } else if (v.x - max_x).abs() < 0.1 {
            add(3, 2, 0.1, idx);
        }
    }
    (bounds, fakes)
}

/// Связь шва (`RoadManager::LinkToBorder`): узел за связью `link` и та его связь, что ведёт обратно сюда (через «друга»
/// — к его продолжению). `None` в `expected` — как `nullptr` оригинала: ищется пустая связь соседа.
fn link_to_border(nodes: &[Node], placed: &[Option<Vec<Vec3>>], sets: &[Set], rn: usize, idx: usize, link: usize) -> Option<Vec3> {
    let n = &nodes[rn];
    let (neighbour, expected) = match link {
        0 => {
            let next = n.links[0]?;
            match nodes[next].friend.filter(|&f| nodes[f].links[BACK].is_some()) {
                Some(f) => (nodes[f].links[BACK]?, Some(f)),
                None => (next, Some(rn)),
            }
        }
        1 => match n.links[1] {
            Some(back) => (back, Some(rn)),
            None => {
                let f = n.friend?;
                nodes[f].links[FWD]?;
                (f, None)
            }
        },
        2 | 3 => (n.links[link]?, Some(rn)),
        _ => return None,
    };
    let back = (0..4).find(|&i| nodes[neighbour].links[i] == expected)?;
    adjacent_point(nodes, placed, sets, neighbour, idx, back)
}

/// Вершина шва у соседа (`RoadManager::GetAdjPoint`): его граничная вершина номер `idx` со стороны `link`, если сосед
/// уже посчитан; стороны, которые соседи проходят навстречу, читаются с конца.
fn adjacent_point(nodes: &[Node], placed: &[Option<Vec<Vec3>>], sets: &[Set], rn: usize, idx: usize, link: usize) -> Option<Vec3> {
    let verts = placed[rn].as_ref()?;
    let n = &nodes[rn];
    let link = match (n.inverted, link) {
        (true, 0) => 1,
        (true, 1) => 0,
        _ => link,
    };
    let set = &sets[n.set];
    let models = &set.bounds[n.kind];
    let bound = &models.get(n.model.min(models.len().saturating_sub(1)))?[link];
    if idx >= bound.len() {
        return None;
    }
    let back = |other: Option<usize>| other.and_then(|o| (0..4).find(|&i| nodes[o].links[i] == Some(rn))).unwrap_or(4);
    let reversed = match (n.kind, link) {
        (2, 2) => back(n.links[2]) == 0,
        (2, 3) => back(n.links[3]) == 1,
        (1, 2) => match back(n.links[2]) {
            1 => n.inverted,
            0 => !n.inverted,
            _ => false,
        },
        (1, 3) => match back(n.links[3]) {
            0 => n.inverted,
            1 => !n.inverted,
            _ => false,
        },
        (0, 0) => n.links[0].is_some_and(|t| nodes[t].friend.is_some()),
        (0, 1) => n.friend.is_some(),
        _ => false,
    };
    verts.get(bound[if reversed { bound.len() - 1 - idx } else { idx }]).copied()
}

fn collect_nodes<'a>(el: &'a xml::Element, out: &mut Vec<&'a xml::Element>) {
    if el.name.eq_ignore_ascii_case("RoadNode") {
        out.push(el);
    }
    for child in &el.children {
        collect_nodes(child, out);
    }
}

/// Лужица на полотне дороги (№319, пользователь 20.11.2026: «на дорогах иногда небольшие лужицы, и чтобы не
/// обрезались краем дороги и не на изогнутых частях у обочины»): эллипс целиком в ровной середине прямого куска.
/// Шейдер берёт их таблицей по клеткам сетки высот (`puddles::road_spot_cells`).
#[derive(Clone, Copy, Debug)]
pub struct RoadSpot {
    pub x: f32,
    pub z: f32,
    /// Рыск длинной оси (вдоль дороги), радианы от +X к +Z.
    pub angle: f32,
    /// Полуоси вдоль и поперёк, м.
    pub along: f32,
    pub across: f32,
}

/// Ровная середина полотна — доля полуширины куска: у моделей наборов профиль выпуклый, середина ровная (грунтовка —
/// ±3,2 из ±9,8 м, шоссе — ±6,4 из ±16), дальше скат к обочине и прозрачный край.
const SPOT_BAND: f32 = 0.33;
/// Одна попытка лужицы на столько метров куска; доля попыток с лужицей; полуось вдоль, м.
const SPOT_STEP: f32 = 12.0;
const SPOT_SHARE: f32 = 0.35;
const SPOT_MIN: f32 = 1.0;
const SPOT_MAX: f32 = 2.4;

/// Случайное 0…1 по числу (повторяемо между запусками).
fn spot_hash(mut h: u32) -> f32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

pub fn build(game: &Game, roadset: &Path, roadmap: &Path, terrain: &Terrain) -> (Vec<RoadBatch>, Vec<RoadSpot>, Vec<([Vec3; 2], f32)>) {
    let (sets, set_names) = load_sets(game, roadset);
    let Ok(root) = xml::load(roadmap) else { return Default::default() };
    let mut elements = Vec::new();
    collect_nodes(&root, &mut elements);

    let mut nodes = Vec::new();
    let mut by_name = HashMap::new();
    for el in elements {
        let Some(&set) = el.attr("roadset").and_then(|s| set_names.get(&s.to_ascii_lowercase())) else { continue };
        let org = el.attr_floats("org").filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2])).unwrap_or(Vec3::ZERO);
        let num = |name: &str| el.attr(name).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
        if let Some(name) = el.attr("name") {
            by_name.entry(name.to_string()).or_insert(nodes.len());
        }
        nodes.push(Node {
            org,
            set,
            skin: num("skinNumber"),
            model: num("ModelNum"),
            cliff: el.attr("AsCliff").is_some_and(|v| v != "0" && !v.eq_ignore_ascii_case("false")),
            links: [None; 4],
            link_names: LINKS.map(|l| el.attr(l).unwrap_or("").to_string()),
            friend: None,
            kind: 0,
            inverted: false,
            min_x: 0.0,
            max_x: 0.0,
        });
    }

    // Высота узла: у дороги её нет (она ляжет на рельеф), обрыв без своей высоты стоит так,
    // чтобы середина модели пришлась на землю.
    for node in &mut nodes {
        if !node.cliff {
            node.org.y = 0.0;
        } else if node.org.y.abs() < 0.1 {
            let height = sets[node.set].models[0]
                .get(node.model)
                .or(sets[node.set].models[0].first())
                .map(|m| m.bbox_max[1] - m.bbox_min[1])
                .unwrap_or(0.0);
            node.org.y = terrain.height(node.org.x, node.org.z) - height * 0.5;
        }
    }

    // «Друзья» ищутся по сетке, а не перебором пар: узлов бывает несколько тысяч.
    let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    let cell = |p: Vec3| ((p.x / 4.0).floor() as i32, (p.z / 4.0).floor() as i32);
    for (i, node) in nodes.iter().enumerate() {
        grid.entry(cell(node.org)).or_default().push(i);
    }
    for i in 0..nodes.len() {
        let (cx, cz) = cell(nodes[i].org);
        for dx in -1..=1 {
            for dz in -1..=1 {
                for &j in grid.get(&(cx + dx, cz + dz)).into_iter().flatten() {
                    if j != i && nodes[i].org.distance_squared(nodes[j].org) < FRIEND_DISTANCE {
                        nodes[i].friend = Some(j);
                    }
                }
            }
        }
    }

    for i in 0..nodes.len() {
        let mut count = 0;
        for l in 0..4 {
            let found = by_name.get(&nodes[i].link_names[l]).copied();
            nodes[i].links[l] = found;
            count += found.is_some() as usize;
        }
        // Следующий узел, который сам никуда не ведёт, — конец дороги, и связью не считается.
        let next = nodes[i].links[FWD];
        if next.is_some_and(|n| nodes[n].link_names[FWD].is_empty()) {
            count -= 1;
        }
        let (kind, inverted) = match count {
            // Концевой кусок смотрит в сторону своей единственной связи.
            1 => (3, next.is_some() && nodes[i].links[BACK].is_some()),
            2 => (0, false),
            3 => {
                // T-перекрёсток зеркалится, если его ножка уходит в другую сторону.
                let stem = if nodes[i].links[BACK].is_some() { next } else { Some(i) };
                let inverted = match (nodes[i].links[2], nodes[i].links[3], stem) {
                    (Some(l), Some(r), Some(s)) => {
                        let (l, r, s) = (nodes[l].org, nodes[r].org, nodes[s].org);
                        (r.z - l.z) * (s.x - l.x) - (s.z - l.z) * (r.x - l.x) < 0.0
                    }
                    _ => false,
                };
                (1, inverted)
            }
            4 => (2, false),
            _ => (3, false),
        };
        // Узел, состыкованный с «другом», и узел, ведущий в такой, — всегда прямые куски.
        let straight = nodes[i].friend.is_some() || next.is_some_and(|n| nodes[n].friend.is_some());
        let node = &mut nodes[i];
        (node.kind, node.inverted) = if straight { (0, false) } else { (kind, inverted) };
        let set = &sets[node.set];
        node.min_x = set.min_x[node.kind];
        node.max_x = set.max_x[node.kind];
    }

    // Вершины кусков в мире (`CalcNodeData`): на сплайн и на рельеф, а вершины шва — на вершину уже посчитанного соседа
    // (`LinkToBorder`), иначе ответвления перекрёстков обрываются щелью. Порядок оригинала (`RebuildStructures`):
    // перекрёстки, потом концы, потом прямые — прямые подтягиваются к перекрёсткам. Повторы граничных точек
    // (`m_fakeBoundVerts`) встают на свою настоящую вершину.
    let mut placed: Vec<Option<Vec<Vec3>>> = vec![None; nodes.len()];
    let order = [&[1usize, 2][..], &[3], &[0]];
    for kinds in order {
        for i in 0..nodes.len() {
            let node = &nodes[i];
            if node.links[FWD].is_none() || !kinds.contains(&node.kind) {
                continue;
            }
            let set = &sets[node.set];
            let models = &set.models[node.kind];
            let m = node.model.min(models.len().saturating_sub(1));
            let Some(mesh) = models.get(m).and_then(|model| model.meshes.first()) else { continue };
            let size_z = set.size_z[node.kind];
            let bounds = &set.bounds[node.kind][m];
            let mut world = Vec::with_capacity(mesh.vertices.len());
            for (k, v) in mesh.vertices.iter().enumerate() {
                let mz = if node.inverted { -v.pos[2] } else { v.pos[2] };
                let t = ((size_z * 0.5 + mz) / size_z).clamp(0.0, 1.0);
                let (on_road, _) = link_point(&nodes, i, t, v.pos[0], 0);
                let y = if node.cliff { on_road.y + v.pos[1] } else { terrain.height(on_road.x, on_road.z) + v.pos[1] };
                let mut at = Vec3::new(on_road.x, y, on_road.z);
                if let Some((b, idx)) = (0..4).find_map(|b| bounds[b].iter().position(|&x| x == k).map(|idx| (b, idx))) {
                    let link = if node.inverted { [1, 0, 3, 2][b] } else { b };
                    if let Some(p) = link_to_border(&nodes, &placed, &sets, i, idx, link) {
                        at = p;
                    }
                }
                world.push(at);
            }
            let fakes = &set.fakes[node.kind][m];
            for k in 0..mesh.vertices.len() {
                let Some(f) = (0..4).find(|&f| fakes[f].contains(&k)) else { continue };
                let own = Vec3::from(mesh.vertices[k].pos);
                for &other in &bounds[f] {
                    if own.distance(Vec3::from(mesh.vertices[other].pos)) < 0.1 {
                        world[k] = world[other];
                    }
                }
            }
            placed[i] = Some(world);
        }
    }

    let mut batches: Vec<RoadBatch> = Vec::new();
    let mut spots: Vec<RoadSpot> = Vec::new();
    let mut axes = Vec::new();
    let mut open: HashMap<(Option<PathBuf>, bool, Option<PathBuf>, Option<String>), usize> = HashMap::new();
    for (i, node) in nodes.iter().enumerate() {
        let Some(world) = placed[i].as_ref() else { continue };
        let set = &sets[node.set];
        let models = &set.models[node.kind];
        let Some(model) = models.get(node.model.min(models.len().saturating_sub(1))) else { continue };
        let (Some(mesh), Some(_)) = (model.meshes.first(), model.skins.first()) else { continue };
        let skin = model.skins.get(node.skin).unwrap_or(&model.skins[0]);
        let Some(material) = skin.get(mesh.material) else { continue };
        let shader = material.shader.to_ascii_lowercase();
        let ground = shader.starts_with("road");
        if ground && !node.cliff {
            if let Some(next) = node.links[FWD] {
                axes.push(([node.org, nodes[next].org], (-node.min_x).min(node.max_x).max(0.0)));
            }
        }
        if ground && node.kind == 0 && !node.cliff {
            road_spots(&nodes, i, &mut spots);
        }
        let texture = material.diffuse_texture().map(|f| game.texture_path(&model.dir, f));
        // У `road.fx` (наборы региона 1) детали нет, и растянутый асфальт мылится. Своё улучшение (решение пользователя
        // 24.10.2026): та же деталь `road_detail.dds`, что у регионов 2–4, по второму набору UV из места в мире.
        let planar = shader == "road";
        let detail = if shader == "road_detail" {
            material.texture(gam::TEX_DETAIL).map(|f| game.texture_path(&model.dir, f))
        } else if planar {
            Some(game.root.join(PLANAR_DETAIL))
        } else {
            None
        };

        let key = (texture.clone(), ground, detail.clone(), set.trace.clone());
        let slot = match open.get(&key) {
            Some(&b) if batches[b].vertices.len() + mesh.vertices.len() <= MAX_BATCH_VERTICES => b,
            _ => {
                batches.push(RoadBatch { texture, ground, detail, soft_detail: planar, trace: set.trace.clone(), vertices: Vec::new(), indices: Vec::new() });
                open.insert(key, batches.len() - 1);
                batches.len() - 1
            }
        };
        let batch = &mut batches[slot];
        let base = batch.vertices.len() as u16;
        let size_z = set.size_z[node.kind];
        for (v, at) in mesh.vertices.iter().zip(world) {
            let mz = if node.inverted { -v.pos[2] } else { v.pos[2] };
            let t = ((size_z * 0.5 + mz) / size_z).clamp(0.0, 1.0);
            let (_, tangent) = link_point(&nodes, i, t, v.pos[0], 0);
            // Нормаль поворачивается вместе с куском: модель смотрит вдоль +Z.
            let n = Vec3::from(v.normal);
            let nz = if node.inverted { -n.z } else { n.z };
            let normal = Vec3::new(n.x * tangent.z + nz * tangent.x, n.y, nz * tangent.z - n.x * tangent.x);
            // В альфе цвета — подъём полотна над рельефом (до 2 м): по нему шейдер находит
            // точку земли под дорогой и берёт тень там же, где её берёт ландшафт.
            let lift = if node.cliff { 0.0 } else { v.pos[1].clamp(0.0, 2.0) };
            let color = [v.color[0], v.color[1], v.color[2], (lift * 127.5).round() as u8];
            let uv1 = if planar { [at.x / PLANAR_DETAIL_STEP, at.z / PLANAR_DETAIL_STEP] } else { v.uv1 };
            batch.vertices.push(gam::Vertex { pos: at.to_array(), normal: normal.into(), color, uv1, ..*v });
        }
        // Зеркальный кусок вывернут наизнанку, поэтому обход граней тоже меняется.
        for tri in mesh.indices.chunks_exact(3) {
            let (a, c) = if node.inverted { (tri[2], tri[0]) } else { (tri[0], tri[2]) };
            batch.indices.extend_from_slice(&[base + a, base + tri[1], base + c]);
        }
    }
    (batches, spots, axes)
}

/// Лужицы прямого куска `i`: попытка на каждые [`SPOT_STEP`] м, середина — в ровной середине полотна так, что эллипс
/// в неё влезает, и не ближе полуоси к торцам куска (на стыке соседний кусок может повернуть).
fn road_spots(nodes: &[Node], i: usize, out: &mut Vec<RoadSpot>) {
    let node = &nodes[i];
    let band = SPOT_BAND * (-node.min_x).min(node.max_x).max(0.0) * 1.05;
    let length = link_point(nodes, i, 0.0, 0.0, 0).0.distance(link_point(nodes, i, 1.0, 0.0, 0).0);
    if band < SPOT_MIN || length < 2.0 * SPOT_MIN + 1.0 {
        return;
    }
    let seed = (node.org.x * 10.0) as i32 as u32 ^ ((node.org.z * 10.0) as i32 as u32).wrapping_mul(0x9e37_79b9);
    let tries = (length / SPOT_STEP).floor().max(1.0) as u32;
    for j in 0..tries {
        let h = |k: u32| spot_hash(seed.wrapping_add(j.wrapping_mul(0x85eb_ca6b)).wrapping_add(k.wrapping_mul(0xc2b2_ae35)));
        if h(0) > SPOT_SHARE {
            continue;
        }
        let along = (SPOT_MIN + (SPOT_MAX - SPOT_MIN) * h(1)).min(0.5 * length - 0.5);
        let across = (along / (1.0 + 0.6 * h(2))).min(band - 0.3);
        if across < 0.6 {
            continue;
        }
        let margin = (along + 0.3) / length;
        let t = margin + (1.0 - 2.0 * margin) * (j as f32 + h(3)) / tries as f32;
        let x = (band - across) * (2.0 * h(4) - 1.0) / 1.05;
        let (at, tangent) = link_point(nodes, i, t, x, 0);
        out.push(RoadSpot { x: at.x, z: at.z, angle: tangent.z.atan2(tangent.x), along, across });
    }
}

/// Точка на куске узла: `t` вдоль (0 — сам узел, 1 — следующий), `x` — смещение поперёк.
/// Возвращает точку и единичную касательную в плоскости XZ.
fn link_point(nodes: &[Node], i: usize, t: f32, x: f32, depth: u8) -> (Vec3, Vec3) {
    let p1 = point1(nodes, i, depth);
    let p2 = nodes[i].org;
    let p3 = point3(nodes, i, depth);
    let p4 = point4(nodes, i, depth);
    let spline = |u: f32| {
        let c1 = ((2.0 - u) * u) * u - u;
        let c2 = u * u * u * 3.0 - u * u * 5.0 + 2.0;
        let c3 = ((4.0 - u * 3.0) * u + 1.0) * u;
        let c4 = u * u * u - u * u;
        (p1 * c1 + p2 * c2 + p3 * c3 + p4 * c4) * 0.5
    };
    let at = spline(t);
    let d = spline(t + 0.01) - at;
    let inv = 1.0 / (d.length_squared() + 1.1920929e-7).sqrt();
    let tangent = Vec3::new(d.x * inv, 0.0, d.z * inv);
    // Перпендикуляр к касательной; в какую сторону — решает знак смещения.
    let perp = if x <= 0.0 { Vec3::new(-tangent.z, 0.0, tangent.x) } else { Vec3::new(tangent.z, 0.0, -tangent.x) };
    (at + perp * x.abs() * 1.05, tangent)
}

/// Середина боковой стороны перекрёстка — точка, к которой примыкает поперечная дорога.
fn side_point(nodes: &[Node], i: usize, x: f32, depth: u8) -> Vec3 {
    if depth >= 3 {
        return nodes[i].org;
    }
    link_point(nodes, i, 0.5, x, depth + 1).0
}

/// Где узел `back` встречает идущий за ним `fwd`.
fn fwd_link(nodes: &[Node], back: usize, fwd: usize, depth: u8) -> Option<Vec3> {
    let b = &nodes[back];
    if b.links[FWD] == Some(fwd) {
        Some(b.org)
    } else if b.links[3] == Some(fwd) {
        Some(side_point(nodes, back, b.max_x, depth))
    } else if b.links[2] == Some(fwd) {
        Some(side_point(nodes, back, b.min_x, depth))
    } else {
        None
    }
}

/// Где узел `fwd` встречает идущий перед ним `back`.
fn back_link(nodes: &[Node], fwd: usize, back: usize, depth: u8) -> Option<Vec3> {
    let f = &nodes[fwd];
    if f.links[BACK] == Some(back) {
        Some(f.org)
    } else if f.links[3] == Some(back) {
        Some(side_point(nodes, fwd, f.max_x, depth))
    } else if f.links[2] == Some(back) {
        Some(side_point(nodes, fwd, f.min_x, depth))
    } else {
        None
    }
}

/// Продолжение через «друга», когда у самого узла связи в эту сторону нет.
fn through_friend(nodes: &[Node], i: usize, depth: u8) -> Option<Vec3> {
    let f = nodes[i].friend?;
    match (nodes[f].links[BACK], nodes[f].links[FWD]) {
        (Some(back), _) => fwd_link(nodes, back, f, depth),
        (None, Some(next)) => back_link(nodes, next, f, depth),
        _ => None,
    }
}

fn point1(nodes: &[Node], i: usize, depth: u8) -> Vec3 {
    match nodes[i].links[BACK] {
        Some(back) => fwd_link(nodes, back, i, depth),
        None => through_friend(nodes, i, depth),
    }
    .unwrap_or(nodes[i].org)
}

fn point3(nodes: &[Node], i: usize, depth: u8) -> Vec3 {
    match nodes[i].links[FWD] {
        Some(next) => back_link(nodes, next, i, depth),
        None => through_friend(nodes, i, depth),
    }
    .unwrap_or(nodes[i].org)
}

fn point4(nodes: &[Node], i: usize, depth: u8) -> Vec3 {
    let Some(next) = nodes[i].links[FWD] else { return nodes[i].org };
    let n = &nodes[next];
    if n.links[BACK] == Some(i) {
        point3(nodes, next, depth)
    } else if n.links[3] == Some(i) {
        side_point(nodes, next, n.min_x, depth)
    } else if n.links[2] == Some(i) {
        side_point(nodes, next, n.max_x, depth)
    } else {
        nodes[i].org
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Полотно наборов регионов 2–4 — шейдер `road_detail`: диффуз и деталь `road_detail.dds` по своему набору UV.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn road_detail_material() {
        let root = crate::test_snapshot();
        let dir = root.join("data/models/roads/region3/dark_highway");
        let file = std::fs::read_dir(&dir).expect("папка").filter_map(|e| e.ok()).map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "gam")).expect("модель");
        let model = gam::Model::load(&file).expect("gam");
        let mat = &model.skins[0][model.meshes[0].material];
        assert!(mat.shader.eq_ignore_ascii_case("road_detail"), "шейдер {}", mat.shader);
        let (file, uv_set) = mat.texture_uv(gam::TEX_DETAIL).expect("деталь");
        assert!(file.eq_ignore_ascii_case("road_detail.dds") && uv_set == 1, "деталь {file}, набор UV {uv_set}");
        // Второй набор UV у вершин свой — по нему деталь повторяется чаще диффуза.
        assert!(model.meshes[0].vertices.iter().any(|v| v.uv1 != v.uv));
    }
}
