//! Приминание отдельных стеблей касаниями машины с землёй (решение пользователя 06.11.2026, №173;
//! с 08.11.2026, №193, — колёсами и любой коробкой корпуса).
//! Разреженный след в мире; шейдер получает квадрат 128 м вокруг камеры. Полянки `.gam` шириной 8–10 м
//! целиком не наклоняются. Часы — шаги мира, поэтому пауза останавливает и восстановление.
use glam::{Vec2, Vec3};
use std::collections::HashMap;
use wgpu::util::DeviceExt;
const CELL: f32 = 0.5;
const SIDE: u32 = 256;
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
    uploaded: Option<(Cell, f32)>,
    texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub rect: wgpu::Buffer,
    pixels: Vec<[f32; 4]>,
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
    let t = ((age - 0.6) / RECOVER).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}
/// Протяжённость листа травы для шейдера (№277). Кустик — 20–40 вертикальных листов-четырёхугольников по 2–4,6 м, а
/// поле следа читается в вершине: лист, через середину которого прошла колея 0,5 м, с углами вне её стоял нетронутым
/// («травинки по бокам»). Верхней вершине листа (y > 0; нижние уходят в землю и не гнутся) в `uv1` кладётся смещение
/// (x, z) в осях модели до самой дальней верхней вершины её листа (связной группы треугольников; нет такой — до самой
/// дальней любой), и шейдер берёт наибольшую примятость вдоль этого отрезка (`grass_pressure_leaf`): обе вершины
/// листа видят одну и ту же колею и гнутся вместе. `uv1` трава не читает — у неё свой путь цвета (`grass_color`).
pub(super) fn mark_leaves(model: &mut crate::formats::gam::Model) {
    for mesh in &mut model.meshes {
        let n = mesh.vertices.len();
        let mut parent: Vec<usize> = (0..n).collect();
        fn root(p: &mut [usize], mut x: usize) -> usize {
            while p[x] != x { p[x] = p[p[x]]; x = p[x]; }
            x
        }
        for t in mesh.indices.chunks(3) {
            let a = root(&mut parent, t[0] as usize);
            for &j in &t[1..] {
                let b = root(&mut parent, j as usize);
                parent[b] = a;
            }
        }
        let mut leaves: HashMap<usize, Vec<usize>> = HashMap::new();
        for v in 0..n {
            let r = root(&mut parent, v);
            leaves.entry(r).or_default().push(v);
        }
        let at = |v: usize| Vec2::new(mesh.vertices[v].pos[0], mesh.vertices[v].pos[2]);
        let mut spans = vec![[0.0_f32; 2]; n];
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
    }
}
pub(super) fn layout() -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding: 7, visibility: wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None }
}
impl Press {
    pub fn new(device: &wgpu::Device) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("примятая трава"), size: wgpu::Extent3d { width: SIDE, height: SIDE, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] });
        let view = texture.create_view(&Default::default());
        let rect = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("место следа травы"), contents: bytemuck::cast_slice(&[0.0_f32; 4]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST });
        Self { cells: HashMap::new(), previous: HashMap::new(), seconds: None, uploaded: None,
            texture, view, rect, pixels: vec![[0.0; 4]; (SIDE * SIDE) as usize],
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
    pub fn upload(&mut self, queue: &wgpu::Queue, eye: Vec3) {
        let now = self.seconds.unwrap_or(0.0);
        let center = cell(eye);
        let origin = (center.0 - SIDE as i32 / 2, center.1 - SIDE as i32 / 2);
        if self.uploaded == Some((origin, now)) { return; }
        self.uploaded = Some((origin, now));
        self.pixels.fill([0.0; 4]);
        let mut any = false;
        for (&(x, z), b) in &self.cells {
            let (x, z) = (x - origin.0, z - origin.1);
            if x < 0 || z < 0 || x >= SIDE as i32 || z >= SIDE as i32 { continue; }
            let a = b.strength * strength(now - b.touched);
            any |= a > 0.0;
            self.pixels[(z as u32 * SIDE + x as u32) as usize] = [b.direction.x * a, b.direction.y * a, a, b.ground * a];
        }
        if any {
            queue.write_texture(self.texture.as_image_copy(), bytemuck::cast_slice(&self.pixels),
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIDE * 16), rows_per_image: Some(SIDE) },
                wgpu::Extent3d { width: SIDE, height: SIDE, depth_or_array_layers: 1 });
        }
        queue.write_buffer(&self.rect, 0, bytemuck::cast_slice(&[origin.0 as f32 * CELL, origin.1 as f32 * CELL, if any { 1.0 / CELL } else { 0.0 }, SIDE as f32]));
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
    /// №277: у листа-четырёхугольника настоящей травы верхние вершины смотрят друг на друга на всю ширину листа,
    /// нижние (в земле) — без отрезка.
    #[test]
    fn leaf_tops_span_the_whole_leaf() {
        let game = crate::game::Game::open(crate::game::Game::locate(None).unwrap()).unwrap();
        let mut model = crate::formats::gam::Model::load(&game.root.join("data/models/grass/region1/dry_grass.gam")).unwrap();
        mark_leaves(&mut model);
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
        }
        assert_eq!(tops, 74);
    }
}
