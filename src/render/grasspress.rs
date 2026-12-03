//! Приминание отдельных стеблей касаниями машины с землёй (решение пользователя 06.11.2026, №173;
//! с 08.11.2026, №193, — колёсами и любой коробкой корпуса).
//! Разреженный след в мире; шейдер получает его кольцевой текстурой 512 м (№300): клетка мира ложится в тексель по
//! остатку от деления, с меткой «какой это квадрат 512 м», так что камере не нужно своё окно — до №300 окно было
//! 128 м вокруг камеры, и отъехав на 64 м, трава вставала разом (видна она до 260 м). В текстуре — касание как есть
//! (направление, сила, когда, высота); затухание по времени считает шейдер, поэтому тексель пишется только при новом
//! касании. Полянки `.gam` шириной 8–10 м целиком не наклоняются. Часы — шаги мира, поэтому пауза останавливает и
//! восстановление.
use glam::{Vec2, Vec3};
use std::collections::HashMap;
use wgpu::util::DeviceExt;
const CELL: f32 = 0.5;
/// Сторона кольцевой текстуры в клетках (512 м): больше удвоенной дальности травы (`GRASS_DISTANCE` 260 м) почти не
/// нужно — две живые клетки в одном текселе бывают только в 512 м друг от друга, а видна из них одна.
const SIDE: u32 = 1024;
/// Как `CELL`, `SIDE`, `HOLD` и `RECOVER` — в `grasspress.wgsl`: затухание считается и здесь, и в шейдере.
const HOLD: f32 = 0.6;
const RECOVER: f32 = 8.0;
/// Колесо в воздухе ниже этого (низ колеса над рельефом, м) мнёт траву как касание (№277): примятый лист опущен на
/// 0,85 высоты (`grass_bend`), у листов 1,8–3 м остаётся 0,3–0,45 м — колесо ниже этого в лежащую траву упирается.
pub(crate) const REACH: f32 = 0.3;
/// Сколько касание может пропадать (колесо подпрыгнуло на кочке, кадр пришёлся на отрыв), чтобы след продолжился
/// от прежней точки, а не начался заново с разрывом (№277: на скорости колея шла пятнами).
const GAP: f32 = 0.25;
/// Кто мнёт траву: тело машины и номер точки касания у него (колесо или точка коробки корпуса).
type Presser = ((u32, u32), usize);
type Cell = (i32, i32);

pub(crate) struct Contact {
    pub key: Presser,
    pub point: Vec3,
    pub direction: Vec2,
    pub width: f32,
}
struct Bent { direction: Vec2, strength: f32, touched: f32, ground: f32, shadow: u8 }
pub(super) struct Press {
    cells: HashMap<Cell, Bent>,
    /// Последняя точка каждого касания и когда оно было.
    previous: HashMap<Presser, (Vec3, f32)>,
    seconds: Option<f32>,
    /// Что последним ушло в `rect`: часы и «след есть».
    uploaded: Option<(f32, bool)>,
    texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub rect: wgpu::Buffer,
    /// Копия текстуры: из неё пишутся строки с новыми касаниями.
    pixels: Vec<[u32; 4]>,
    /// Тексели с новыми касаниями с прошлой выгрузки: строка → наименьший и наибольший столбец.
    dirty: HashMap<u32, (u32, u32)>,
    enabled: bool,
    /// Наибольшее число касаний за текущую секунду — для отладочной печати (`EXM_DEBUG_GRASS`).
    peak: usize,
}
fn xz(p: Vec3) -> Vec2 { Vec2::new(p.x, p.z) }
fn cell(p: Vec3) -> Cell { ((p.x / CELL).floor() as i32, (p.z / CELL).floor() as i32) }
fn nearest(a: Vec3, b: Vec3, p: Vec2) -> Vec3 {
    let d = xz(b - a);
    a.lerp(b, ((p - xz(a)).dot(d) / d.length_squared().max(1e-6)).clamp(0.0, 1.0))
}
fn strength(age: f32) -> f32 {
    let t = ((age - HOLD) / RECOVER).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}
/// Тексель клетки в кольцевой текстуре и метка её квадрата `SIDE`×`SIDE` (`press_texel` в шейдере).
fn texel(c: Cell) -> (u32, u32, u32) {
    let side = SIDE as i32;
    let tag = (c.0.div_euclid(side) as u32 & 0xFFFF) | (c.1.div_euclid(side) as u32 & 0xFFFF) << 16;
    (c.0.rem_euclid(side) as u32, c.1.rem_euclid(side) as u32, tag)
}
/// Тексель касания: направление × сила (две snorm16, `unpack2x16snorm`), когда, высота земли, метка квадрата.
fn pack(c: Cell, b: &Bent) -> [u32; 4] {
    let d = b.direction * b.strength;
    let snorm = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16 as u32;
    [snorm(d.x) | snorm(d.y) << 16, b.touched.to_bits(), b.ground.to_bits(), texel(c).2]
}
fn leaf_roots(vertices: usize, indices: &[u16]) -> Vec<usize> {
    fn root(parent: &mut [usize], mut v: usize) -> usize {
        while parent[v] != v {
            parent[v] = parent[parent[v]];
            v = parent[v];
        }
        v
    }
    let mut parent: Vec<usize> = (0..vertices).collect();
    for t in indices.chunks(3) {
        let a = root(&mut parent, usize::from(t[0]));
        for &v in &t[1..] {
            let b = root(&mut parent, usize::from(v));
            parent[b] = a;
        }
    }
    (0..vertices).map(|v| root(&mut parent, v)).collect()
}

/// Протяжённость листа травы для шейдера (№277). Кустик — 20–40 вертикальных листов-четырёхугольников по 2–4,6 м, а
/// поле следа читается в вершине: лист, через середину которого прошла колея 0,5 м, с углами вне её стоял нетронутым
/// («травинки по бокам»). Верхней вершине листа (y > 0; нижние уходят в землю и не гнутся) в `uv1` кладётся смещение
/// (x, z) в осях модели до самой дальней верхней вершины её листа (связной группы треугольников; нет такой — до самой
/// дальней любой), и шейдер берёт наибольшую примятость вдоль этого отрезка (`grass_pressure_leaf`): обе вершины
/// листа видят одну и ту же колею и гнутся вместе. `uv1` трава не читает — у неё свой путь цвета (`grass_color`).
pub(super) fn mark_leaves(model: &mut crate::formats::gam::Model, variable_density: bool) {
    for mesh in &mut model.meshes {
        if variable_density {
            // У травы альфа цвета вершины свободна: 0 оставляет лист на всех расстояниях,
            // 1 — до перехода на 50%, 2 — до перехода на 75%. Те же метки режут буферы индексов.
            let medium = leaf_indices(mesh, 75);
            let sparse = leaf_indices(mesh, 50);
            for vertex in &mut mesh.vertices {
                vertex.color[3] = 2;
            }
            for (indices, level) in [(medium, 1), (sparse, 0)] {
                for index in indices {
                    mesh.vertices[usize::from(index)].color[3] = level;
                }
            }
        }
        let mut leaves: HashMap<usize, Vec<usize>> = HashMap::new();
        for (v, r) in leaf_roots(mesh.vertices.len(), &mesh.indices).into_iter().enumerate() {
            leaves.entry(r).or_default().push(v);
        }
        let at = |v: usize| Vec2::new(mesh.vertices[v].pos[0], mesh.vertices[v].pos[2]);
        let mut spans = vec![[0.0_f32; 2]; mesh.vertices.len()];
        for leaf in leaves.values() {
            for &v in leaf.iter().filter(|&&v| mesh.vertices[v].pos[1] > 0.0) {
                let farthest = |top: bool| leaf.iter().copied().filter(|&o| o != v && (!top || mesh.vertices[o].pos[1] > 0.0))
                    .max_by(|&a, &b| at(a).distance_squared(at(v)).total_cmp(&at(b).distance_squared(at(v))));
                if let Some(o) = farthest(true).or_else(|| farthest(false)) {
                    spans[v] = (at(o) - at(v)).to_array();
                }
            }
        }
        for (vertex, span) in mesh.vertices.iter_mut().zip(spans) {
            vertex.uv1 = span;
        }
        if variable_density {
            // Лист сжимается вокруг своей середины у земли. Все его вершины сходятся в одну точку.
            for leaf in leaves.values() {
                let center = leaf.iter().map(|&v| {
                    let [x, _, z] = mesh.vertices[v].pos;
                    Vec2::new(x, z)
                }).sum::<Vec2>() / leaf.len() as f32;
                for &v in leaf {
                    mesh.vertices[v].uv2 = center.to_array();
                }
            }
        }
    }
}

/// Убираем целые листы, сохраняя центры кустов и распределяя оставшиеся листы по площади.
pub(super) fn thin_leaves(model: &mut crate::formats::gam::Model, density: u32) {
    for mesh in &mut model.meshes {
        mesh.indices = leaf_indices(mesh, density);
    }
}

/// Подмножество исходных индексов. Более редкие варианты сохраняют те же листы, что и плотные.
pub(super) fn leaf_indices(mesh: &crate::formats::gam::Mesh, density: u32) -> Vec<u16> {
    let roots = leaf_roots(mesh.vertices.len(), &mesh.indices);
    let mut used = vec![false; roots.len()];
    for &index in &mesh.indices {
        used[usize::from(index)] = true;
    }
    let mut centers = vec![(Vec2::ZERO, 0u32); roots.len()];
    for ((vertex, root), used) in mesh.vertices.iter().zip(&roots).zip(used) {
        if used {
            centers[*root].0 += Vec2::new(vertex.pos[0], vertex.pos[2]);
            centers[*root].1 += 1;
        }
    }
    let leaves: Vec<_> = centers.into_iter().enumerate()
        .filter(|(_, (_, count))| *count != 0)
        .map(|(root, (sum, count))| (root, sum / count as f32))
        .collect();
    let keep = (leaves.len() * density as usize).div_ceil(100);
    if keep >= leaves.len() {
        return mesh.indices.clone();
    }
    let center = leaves.iter().map(|(_, p)| *p).sum::<Vec2>() / leaves.len() as f32;
    let mut highest: Vec<_> = leaves.iter().map(|(_, p)| -p.distance_squared(center)).collect();
    let mut selected = vec![false; roots.len()];
    for step in 0..keep {
        let Some((i, score)) = highest.iter().copied().enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1)) else { break };
        debug_assert!(score.is_finite());
        let (root, point) = leaves[i];
        selected[root] = true;
        highest[i] = f32::NEG_INFINITY;
        for (score, (_, other)) in highest.iter_mut().zip(&leaves) {
            let distance = other.distance_squared(point);
            *score = if step == 0 && score.is_finite() { distance } else { score.min(distance) };
        }
    }
    mesh.indices.iter().copied().filter(|&v| selected[roots[usize::from(v)]]).collect()
}
pub(super) fn layout() -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding: 7, visibility: wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Uint, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None }
}
impl Press {
    pub fn new(device: &wgpu::Device) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("примятая трава"), size: wgpu::Extent3d { width: SIDE, height: SIDE, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Uint,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] });
        let view = texture.create_view(&Default::default());
        let rect = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("место следа травы"), contents: bytemuck::cast_slice(&[0.0_f32; 4]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST });
        Self { cells: HashMap::new(), previous: HashMap::new(), seconds: None, uploaded: None,
            texture, view, rect, pixels: vec![[0; 4]; (SIDE * SIDE) as usize], dirty: HashMap::new(),
            enabled: std::env::var("EXM_GRASS_PRESS").as_deref() != Ok("0"), peak: 0 }
    }
    pub fn frame(&mut self, seconds: f32, contacts: Vec<Contact>) -> Vec<Vec3> {
        if self.seconds == Some(seconds) { return Vec::new(); }
        let report = self.seconds.is_none_or(|s| s.floor() != seconds.floor());
        self.seconds = Some(seconds);
        // Касание, пропавшее ненадолго (`GAP`), помнится: вернувшись, оно продолжит след от прежней точки.
        let mut previous: HashMap<Presser, (Vec3, f32)> = self.previous.iter().filter(|(_, &(_, t))| seconds - t <= GAP)
            .map(|(&k, &v)| (k, v)).collect();
        for c in contacts.into_iter().filter(|_| self.enabled) {
            let b = c.point;
            // Телепорт не прокладывает след между старым и новым местом. Касание, пропавшее дольше `GAP`, обрывает его.
            let a = previous.get(&c.key).map(|&(p, _)| p).filter(|p| p.distance(b) < 8.0).unwrap_or(b);
            previous.insert(c.key, (b, seconds));
            let travel = xz(b - a);
            let moving = if travel.length_squared() > 0.0025 { Some(travel.normalize()) }
                else if c.direction.length_squared() > 0.04 { Some(c.direction.normalize()) } else { None };
            let radius = c.width * 0.5 + 0.5;
            let lo = cell(a.min(b) - Vec3::splat(radius));
            let hi = cell(a.max(b) + Vec3::splat(radius));
            for z in lo.1..=hi.1 {
                for x in lo.0..=hi.0 {
                    let center = (Vec2::new(x as f32, z as f32) + Vec2::splat(0.5)) * CELL;
                    let q = nearest(a, b, center);
                    let amount = ((radius - (center - xz(q)).length()) / 0.5).clamp(0.0, 1.0);
                    if amount == 0.0 { continue; }
                    let entry = self.cells.entry((x, z)).or_insert(Bent { direction: moving.unwrap_or(Vec2::Y), strength: 0.0, touched: seconds, ground: q.y, shadow: 0 });
                    if amount >= entry.strength * strength(seconds - entry.touched) {
                        if let Some(direction) = moving { entry.direction = direction; }
                        entry.strength = amount;
                        entry.touched = seconds;
                        entry.ground = q.y;
                        let (tx, tz, _) = texel((x, z));
                        self.pixels[(tz * SIDE + tx) as usize] = pack((x, z), entry);
                        let row = self.dirty.entry(tz).or_insert((tx, tx));
                        *row = (row.0.min(tx), row.1.max(tx));
                    }
                }
            }
        }
        self.previous = previous;
        self.peak = self.peak.max(self.previous.values().filter(|&&(_, t)| t == seconds).count());
        // Тени фонарей кэшируются. При заметном изгибе обновляем только соседние фонари; клетки по 8 м объединены.
        let mut changed = HashMap::new();
        self.cells.retain(|&(x, z), b| {
            let a = b.strength * strength(seconds - b.touched);
            let shadow = (a * 10.0).round() as u8;
            if shadow != b.shadow {
                changed.insert((x.div_euclid(16), z.div_euclid(16)), Vec3::new((x as f32 + 0.5) * CELL, b.ground, (z as f32 + 0.5) * CELL));
                b.shadow = shadow;
            }
            a > 0.0
        });
        if report && std::env::var_os("EXM_DEBUG_GRASS").is_some() {
            println!("трава t={seconds:.1}: касаний до {}, клеток следа {}", self.peak, self.cells.len());
            self.peak = 0;
        }
        changed.into_values().collect()
    }
    pub fn upload(&mut self, queue: &wgpu::Queue) {
        for (z, (lo, hi)) in self.dirty.drain() {
            let row = (z * SIDE) as usize;
            queue.write_texture(wgpu::TexelCopyTextureInfo { texture: &self.texture, mip_level: 0,
                    origin: wgpu::Origin3d { x: lo, y: z, z: 0 }, aspect: wgpu::TextureAspect::All },
                bytemuck::cast_slice(&self.pixels[row + lo as usize..=row + hi as usize]),
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: None, rows_per_image: None },
                wgpu::Extent3d { width: hi - lo + 1, height: 1, depth_or_array_layers: 1 });
        }
        let now = self.seconds.unwrap_or(0.0);
        // Пустой след шейдер не читает вовсе (у травы до 17 точек листа на вершину).
        let any = !self.cells.is_empty();
        if self.uploaded == Some((now, any)) { return; }
        self.uploaded = Some((now, any));
        queue.write_buffer(&self.rect, 0, bytemuck::cast_slice(&[now, if any { 1.0 } else { 0.0 }, 0.0, 0.0]));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn swept_wheel_and_recovery() {
        assert_eq!(nearest(Vec3::ZERO, Vec3::new(0.0, 2.0, 4.0), Vec2::new(0.2, 2.0)), Vec3::new(0.0, 1.0, 2.0));
        assert_eq!(nearest(Vec3::ZERO, Vec3::ZERO, Vec2::ONE), Vec3::ZERO);
        assert_eq!(strength(0.5), 1.0);
        assert!((strength(4.6) - 0.5).abs() < 1e-5);
        assert_eq!(strength(8.6), 0.0);
        assert_eq!(cell(Vec3::new(-0.1, 0.0, 0.6)), (-1, 1));
    }
    /// №300: клетки в 512 м друг от друга делят тексель, но различаются меткой; отрицательные — с конца текстуры.
    #[test]
    fn ring_texels_tell_squares_apart() {
        let side = SIDE as i32;
        assert_eq!(texel((5, 7)), (5, 7, 0));
        assert_eq!(texel((5 + side, 7)).0, 5);
        assert_ne!(texel((5 + side, 7)).2, texel((5, 7)).2);
        assert_eq!(texel((-1, -side - 1)), (SIDE - 1, SIDE - 1, 0xFFFF | 0xFFFE << 16));
    }
    /// №277: у листа-четырёхугольника настоящей травы верхние вершины смотрят друг на друга на всю ширину листа,
    /// нижние (в земле) — без отрезка.
    #[test]
    fn leaf_tops_span_the_whole_leaf() {
        let game = crate::game::Game::open(crate::game::Game::locate(None).unwrap()).unwrap();
        let mut model = crate::formats::gam::Model::load(&game.root.join("data/models/grass/region1/dry_grass.gam")).unwrap();
        mark_leaves(&mut model, true);
        let mesh = &model.meshes[0];
        let at = |v: &crate::formats::gam::Vertex| Vec2::new(v.pos[0], v.pos[2]);
        let mut tops = 0;
        for v in &mesh.vertices {
            let span = Vec2::from(v.uv1);
            if v.pos[1] <= 0.0 {
                assert_eq!(span, Vec2::ZERO);
                continue;
            }
            tops += 1;
            assert!(span.length() > 1.0, "лист короче метра: {span}");
            // На другом конце отрезка — другая верхняя вершина, и её отрезок ведёт обратно.
            let end = at(v) + span;
            let other = mesh.vertices.iter().find(|o| o.pos[1] > 0.0 && at(o).distance(end) < 1e-4).expect("конец отрезка — вершина листа");
            assert!((Vec2::from(other.uv1) + span).length() < 1e-4);
            assert_eq!(v.uv2, other.uv2);
            assert_eq!(v.color[3], other.color[3]);
        }
        assert_eq!(tops, 74);
    }

    #[test]
    fn lower_density_keeps_complete_leaves() {
        let game = crate::game::Game::open(crate::game::Game::locate(None).unwrap()).unwrap();
        let mut model = crate::formats::gam::Model::load(&game.root.join("data/models/grass/region1/dry_grass.gam")).unwrap();
        let mesh = &model.meshes[0];
        let roots = leaf_roots(mesh.vertices.len(), &mesh.indices);
        let counts = |indices: &[u16]| {
            let mut out = vec![0; roots.len()];
            for &vertex in indices {
                out[roots[usize::from(vertex)]] += 1;
            }
            out
        };
        let half = leaf_indices(mesh, 50);
        let three_quarters = leaf_indices(mesh, 75);
        assert!(counts(&half).into_iter().zip(counts(&three_quarters)).all(|(sparse, dense)| sparse <= dense));
        let old = counts(&mesh.indices);
        mark_leaves(&mut model, true);
        let mesh = &model.meshes[0];
        for (level, expected) in [(0, &half), (1, &three_quarters)] {
            let marked: Vec<_> = mesh.indices.iter().copied().filter(|&v| mesh.vertices[usize::from(v)].color[3] <= level).collect();
            assert_eq!(&marked, expected);
        }
        thin_leaves(&mut model, 50);
        assert_eq!(model.meshes[0].indices, half);
        let new = counts(&model.meshes[0].indices);
        assert_eq!(new.iter().filter(|&&n| n != 0).count(), 19);
        assert!(new.into_iter().zip(old).all(|(a, b)| a == 0 || a == b));
    }
}
