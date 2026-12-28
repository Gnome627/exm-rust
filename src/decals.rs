//! Дырки от пуль и вмятины на частях машин (`DecalsServer`, `DecalsList`, `Decal`; у части — `VehiclePart::_AddDecal`,
//! `_RecalcDecals`, `SaveDecalsRuntime`/`LoadDecalsRuntime`).
//!
//! Вид декали — `<Item id file>` сервера `DecalsServer` в `commonservers.xml`: `<Decal width height depth texture>`.
//! Орудие выбирает свой атрибутом `Decal` прототипа (`DC_GUN`, `DC_ROKET`…), удар машин — `DC_CLASH`, если скорость
//! сближения больше 10 м/с. Попадание (`BreakModel`) ставит декаль на меш, в который попал луч `_CalcMeshToBreak`, —
//! по нормали этого меша: треугольники меша, обращённые к нормали, режутся шестью плоскостями коробки декали
//! (Сазерленд — Ходжмен), текстурные координаты — по месту вершины в осях декали. У части свой список на каждый вид;
//! в нём не больше 1000 вершин и 2000 индексов, лишние вытесняют старые. Сменился вариант разбитой группы — декали
//! старого меша переносятся на новый (луч по нормали), ремонт снимает все.
//!
//! Рисуются без света, смешиванием по альфе, без записи глубины, с туманом (`decals.vs`/`decals.ps`); вершины раздуты
//! в 1,012 раза от начала части, чтобы не спорить с поверхностью. На меше, привязанном к кости, декаль идёт за ней.

use crate::formats::gam::{self, Model};
use crate::game::Game;
use glam::{Mat4, Vec2, Vec3, Vec4};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Пулы вершин и индексов одного списка (`VB_POOL_SIZE`, `IB_POOL_SIZE`).
const VB_POOL: usize = 1000;
const IB_POOL: usize = 2000;
/// Вершин в одной декали меньше этого (`Decal::vertexArray[100]`).
const MAX_VERTS: usize = 100;
/// Раздутие декали от начала части (`DecalsList::Render`).
pub const SCALE: f32 = 1.012;
/// Удар машин оставляет `DC_CLASH` быстрее этого, м/с (`SPARKLE_SPEED`).
pub const CLASH_SPEED: f32 = 10.0;

/// Описание вида (`DecalProto`): размеры коробки (без атрибута — 0,1) и текстура.
pub struct Proto {
    pub width: f32,
    pub height: f32,
    pub depth: f32,
    pub texture: Option<PathBuf>,
}

/// Виды декалей боя (`DynamicScene::m_decalsNames`): номер — порядок, в котором их называют (`DC_CLASH` первый, потом
/// орудия по порядку прототипов), и описание с сервера, если оно там есть (`GetItemByName`).
pub struct Catalog {
    pub names: Vec<String>,
    protos: Vec<Option<Proto>>,
}

impl Catalog {
    fn load(game: &Game) -> Catalog {
        let items = crate::render::lights::server_items(game, None, "DecalsServer", "Decal");
        let mut names = vec!["DC_CLASH".to_string()];
        for p in game.prototype_order() {
            if let Some(d) = game.prototype_attr(p, "Decal").map(str::trim).filter(|d| !d.is_empty()) {
                if !names.iter().any(|n| n.eq_ignore_ascii_case(d)) {
                    names.push(d.to_string());
                }
            }
        }
        let protos = names
            .iter()
            .map(|n| {
                let d = &items.iter().find(|(id, _)| id.eq_ignore_ascii_case(n))?.1;
                let num = |a: &str| d.attr(a).and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(0.1);
                let texture = d.attr("texture").map(str::trim).filter(|t| !t.is_empty()).map(|t| game.resolve(t));
                Some(Proto { width: num("width"), height: num("height"), depth: num("depth"), texture })
            })
            .collect();
        Catalog { names, protos }
    }

    /// Вид по номеру — если у него есть описание.
    pub fn proto(&self, id: u16) -> Option<&Proto> {
        self.protos.get(id as usize).and_then(Option::as_ref)
    }

    /// Номер вида по имени (сейв: `Name`), только с описанием.
    pub fn by_name(&self, name: &str) -> Option<u16> {
        let i = self.names.iter().position(|n| n.eq_ignore_ascii_case(name.trim()))?;
        self.protos[i].is_some().then_some(i as u16)
    }

    /// Вид орудия (`GunPrototypeInfo::m_decalId`).
    pub fn of_gun(&self, game: &Game, gun: &str) -> Option<u16> {
        self.by_name(game.prototype_attr(gun, "Decal")?)
    }

    /// Удар машин (`GetClashDecalId`).
    pub fn clash(&self) -> Option<u16> {
        self.proto(0).map(|_| 0)
    }
}

/// Виды декалей игры (читаются один раз).
pub fn catalog(game: &Game) -> Arc<Catalog> {
    static CACHE: Mutex<Option<Arc<Catalog>>> = Mutex::new(None);
    CACHE.lock().unwrap().get_or_insert_with(|| Arc::new(Catalog::load(game))).clone()
}

/// Где и как лежит декаль (`DecalSource` без размеров): середина, нормаль и касательная в осях части.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source {
    pub center: Vec3,
    pub normal: Vec3,
    pub tangent: Vec3,
}

impl Source {
    /// Касательная по нормали (`BreakModel`, `RecalcDecalsForMesh`): `normal × (normal + вверх)` в записи оригинала,
    /// у вертикальной нормали — ось x.
    pub fn new(center: Vec3, normal: Vec3) -> Source {
        let n = normal;
        let t = Vec3::new(n.y * n.z - n.z * (n.y + 1.0), n.z * n.x - n.z * n.x, (n.y + 1.0) * n.x - n.y * n.x);
        let tangent = if t.length() < 0.000_01 { Vec3::X } else { t.normalize() };
        Source { center, normal, tangent }
    }
}

/// Одна декаль в списке (`DecalInfo`): откуда, на каком меше модели части и её обрезанная геометрия.
#[derive(Clone, Debug)]
pub struct Stamp {
    pub source: Source,
    pub mesh: usize,
    pub verts: Vec<(Vec3, Vec2)>,
    pub tris: Vec<[u16; 3]>,
}

/// Декали одного вида на части (`SgDecalsNode` с `DecalsList`).
#[derive(Clone, Debug)]
pub struct List {
    /// Следы столкновения уже лежат на смятых треугольниках.
    on_panel: bool,
    pub id: u16,
    pub stamps: VecDeque<Stamp>,
    /// Середина последней поставленной (`m_workDecal.decalCenter`, сначала ноль).
    last: Vec3,
    /// Геометрия в осях части: движение машины меняет только мировую матрицу.
    local: Option<LocalGeometry>,
}

#[derive(Clone, Debug)]
struct LocalGeometry {
    shifts: Vec<Option<Mat4>>,
    bend: Option<crate::deform::Dents>,
    vertices: Vec<(Vec3, Vec2)>,
}

/// Плоскости коробки декали (`Decal::Init`): левая, правая, нижняя, верхняя, задняя, передняя.
fn planes(s: &Source, p: &Proto) -> [Vec4; 6] {
    let b = s.normal.cross(s.tangent);
    let d = s.tangent.dot(s.center);
    let bc = b.dot(s.center);
    let n = s.normal.dot(s.center);
    [
        s.tangent.extend(p.width * 0.5 - d),
        (-s.tangent).extend(p.width * 0.5 + d),
        b.extend(p.height * 0.5 - bc),
        (-b).extend(p.height * 0.5 + bc),
        s.normal.extend(p.depth - n),
        (-s.normal).extend(p.depth + n),
    ]
}

/// `ClipPolygonAgainstPlane`: часть многоугольника по эту сторону плоскости.
fn clip_plane(plane: Vec4, poly: &[Vec3]) -> Vec<Vec3> {
    let side = |v: Vec3| v.dot(plane.truncate()) + plane.w;
    let neg: Vec<bool> = poly.iter().map(|&v| side(v) < 0.0).collect();
    if neg.iter().all(|&n| n) {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(poly.len() + 2);
    for a in 0..poly.len() {
        let b = if a == 0 { poly.len() - 1 } else { a - 1 };
        let cross = |v1: Vec3, v2: Vec3| {
            let t = side(v1) / (v1 - v2).dot(plane.truncate());
            v1 * (1.0 - t) + v2 * t
        };
        if neg[a] {
            if !neg[b] {
                out.push(cross(poly[b], poly[a]));
            }
        } else {
            if neg[b] {
                out.push(cross(poly[a], poly[b]));
            }
            out.push(poly[a]);
        }
    }
    out
}

/// `Decal::Init`: треугольники меша, обращённые к нормали декали (в пределах ~75°), обрезанные коробкой, — веером
/// (`AddPolygon`, пока вершин меньше 100), и текстурные координаты по осям декали.
pub fn build(s: &Source, p: &Proto, mesh: &gam::Mesh) -> (Vec<(Vec3, Vec2)>, Vec<[u16; 3]>) {
    project(s, p, mesh, None)
}

fn project(s: &Source, p: &Proto, mesh: &gam::Mesh, panel: Option<&crate::deform::Dents>) -> (Vec<(Vec3, Vec2)>, Vec<[u16; 3]>) {
    let pl = planes(s, p);
    let mut verts = Vec::new();
    let binormal = s.normal.cross(s.tangent);
    let limit = if panel.is_some() { VB_POOL.min(IB_POOL / 3) } else { MAX_VERTS };
    let mut tris: Vec<[u16; 3]> = Vec::new();
    for tri in mesh.indices.chunks_exact(3) {
        let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| mesh.vertices.get(i as usize).map_or(Vec3::ZERO, |v| Vec3::from(v.pos)));
        let face = (b - a).cross(c - a);
        if face.dot(s.normal) <= face.length() * 0.25 {
            continue;
        }
        let mut poly = vec![a, b, c];
        for &plane in &pl {
            poly = clip_plane(plane, &poly);
            if poly.is_empty() {
                break;
            }
        }
        if poly.is_empty() {
            continue;
        }
        if verts.len() + poly.len() >= limit {
            break;
        }
        let first = verts.len() as u16;
        for i in 2..poly.len() as u16 {
            tris.push([first, first + i - 1, first + i]);
        }
        // После обрезки переносим точки на смятый треугольник по барицентрическим
        // координатам. Отдельный offset на точках внутри грани прячет рисунок под ней.
        let bent = panel.map(|d| {
            let [x, y, z] = [a, b, c].map(|v| v + d.offset(v));
            let lift = (y - x).cross(z - x).normalize_or_zero() * 0.003;
            (x + lift, y - x, z - x, face / face.length_squared())
        });
        for v in poly {
            let delta = v - s.center;
            let uv = Vec2::new(s.tangent.dot(delta) / p.width + 0.5, delta.dot(binormal) / p.height + 0.5);
            let pos = bent.map_or(v, |(x, ab, ac, n)| {
                x + ab * (v - a).cross(c - a).dot(n) + ac * (b - a).cross(v - a).dot(n)
            });
            verts.push((pos, uv));
        }
    }
    (verts, tris)
}

impl List {
    pub fn new(id: u16) -> List {
        List { id, stamps: VecDeque::new(), last: Vec3::ZERO, local: None, on_panel: false }
    }

    fn size(&self) -> (usize, usize) {
        self.stamps.iter().fold((0, 0), |(v, i), s| (v + s.verts.len(), i + s.tris.len() * 3))
    }

    /// `DecalsList::AddDecal`: почти на месте прошлой (ближе пятой доли меньшей стороны) — не ставится; пустая — тоже;
    /// не помещается в пулы — уходят самые старые. Пулы оригинала кольцевые и при переходе через конец теряют больше;
    /// у нас вытесняется ровно столько, сколько нужно.
    /// Поставлена ли.
    pub fn add(&mut self, p: &Proto, s: Source, mesh: usize, m: &gam::Mesh) -> bool {
        self.add_projected(p, s, mesh, m, None)
    }

    fn add_projected(&mut self, p: &Proto, s: Source, mesh: usize, m: &gam::Mesh, panel: Option<&crate::deform::Dents>) -> bool {
        if p.width.min(p.height) * 0.2 > s.center.distance(self.last) {
            return false;
        }
        self.last = s.center;
        let (verts, tris) = project(&s, p, m, panel);
        if verts.is_empty() || tris.is_empty() {
            return false;
        }
        let (nv, ni) = (verts.len(), tris.len() * 3);
        self.local = None;
        loop {
            let (v, i) = self.size();
            if v + nv <= VB_POOL && i + ni <= IB_POOL {
                break;
            }
            if self.stamps.pop_front().is_none() {
                return false;
            }
        }
        self.stamps.push_back(Stamp { source: s, mesh, verts, tris });
        true
    }

    /// `RecalcDecalsForMesh`: вариант группы сменился с меша `old` на `new` — декали старого переносятся лучом длиной
    /// 2 от `середина − нормаль` вдоль нормали на новый меш (ближайшее к прежней середине касание); не нашли — пропадают.
    /// Нормаль касания у нас — обращённая наружу, как у попадания (`_CalcMeshToBreak`), а не как вернёт луч ODE.
    pub fn recalc(&mut self, p: &Proto, old: usize, new: usize, m: Option<&gam::Mesh>) {
        self.local = None;
        let Some(m) = m else {
            self.stamps.retain(|s| s.mesh != old);
            return;
        };
        let mut kept = VecDeque::with_capacity(self.stamps.len());
        for mut st in std::mem::take(&mut self.stamps) {
            if st.mesh != old {
                kept.push_back(st);
                continue;
            }
            let start = st.source.center - st.source.normal;
            let mut best: Option<(f32, Vec3, Vec3)> = None;
            for tri in m.indices.chunks_exact(3) {
                let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| m.vertices.get(i as usize).map_or(Vec3::ZERO, |v| Vec3::from(v.pos)));
                let Some(t) = crate::breakage::ray_triangle(start, st.source.normal, a, b, c).filter(|&t| (0.0..=2.0).contains(&t)) else { continue };
                let hit = start + st.source.normal * t;
                let d = hit.distance(st.source.center);
                if best.is_none_or(|(bd, ..)| d < bd) {
                    let mut n = (b - a).cross(c - a).normalize_or(st.source.normal);
                    if n.dot(st.source.normal) < 0.0 {
                        n = -n;
                    }
                    best = Some((d, hit, n));
                }
            }
            let Some((_, hit, n)) = best else { continue };
            st.source = Source::new(hit, n);
            st.mesh = new;
            let (verts, tris) = build(&st.source, p, m);
            if verts.is_empty() || tris.is_empty() {
                continue;
            }
            st.verts = verts;
            st.tris = tris;
            kept.push_back(st);
        }
        // Переложенные не помещаются в пулы — эта и все после неё уходят.
        let (mut v, mut i) = (0, 0);
        let fit = kept.iter().take_while(|s| {
            v += s.verts.len();
            i += s.tris.len() * 3;
            v <= VB_POOL && i <= IB_POOL
        });
        let n = fit.count();
        kept.truncate(n);
        self.stamps = kept;
    }

    /// Геометрия кадра в мире: `at` — матрица части, `mesh` — сдвиг меша в осях части (у меша на кости — поза кости от
    /// покоя, `invBind × bone`; иначе единичная) или `None`, если меш сейчас не виден. У оригинала декали спрятанного
    /// меша (прежний вариант разбитой группы) висят в воздухе — у нас не рисуются. Треугольники вершинами подряд:
    /// (место, текстура).
    /// `bend` — смещение точки в осях модели (вмятины `deform.rs`; без них — `None`).
    pub fn world(&mut self, at: Mat4, mesh: impl Fn(usize) -> Option<Mat4>, bend: Option<&crate::deform::Dents>, out: &mut Vec<(Vec3, Vec2)>) {
        let bend = if self.on_panel { None } else { bend };
        // Мировая матрица не входит в ключ: при езде не меняются ни обрезка декали, ни вмятины под ней.
        let same = self.local.as_ref().is_some_and(|local| {
            local.bend.as_ref() == bend && local.shifts.len() == self.stamps.len()
                && self.stamps.iter().zip(&local.shifts).all(|(s, shift)| mesh(s.mesh) == *shift)
        });
        if !same {
            let shifts: Vec<_> = self.stamps.iter().map(|s| mesh(s.mesh)).collect();
            let mut vertices = Vec::new();
            let scale = if self.on_panel { Mat4::IDENTITY } else { Mat4::from_scale(Vec3::splat(SCALE)) };
            for (st, shift) in self.stamps.iter().zip(&shifts) {
                let Some(shift) = shift else { continue };
                let m = scale * *shift;
                for t in &st.tris {
                    for &k in t {
                        let (p, uv) = st.verts[k as usize];
                        let q = m.transform_point3(p);
                        vertices.push((bend.map_or(q, |d| q + d.offset(q)), uv));
                    }
                }
            }
            self.local = Some(LocalGeometry { shifts, bend: bend.cloned(), vertices });
        }
        out.extend(self.local.as_ref().unwrap().vertices.iter().map(|&(p, uv)| (at.transform_point3(p), uv)));
    }
}

pub type Saved = Vec<(String, Vec<(Source, usize)>)>;

/// Списки части — в запись сейва.
pub fn save(cat: &Catalog, lists: &[List]) -> Saved {
    lists.iter().filter(|l| !l.stamps.is_empty()).map(|l| (cat.names.get(l.id as usize).cloned().unwrap_or_default(), l.stamps.iter().map(|s| (s.source, s.mesh)).collect())).collect()
}

/// Декаль вида `id` на меш `mesh` модели части: в список своего вида (заводится при первой, `_AddDecal`). Поставлена ли.
pub fn stamp(cat: &Catalog, lists: &mut Vec<List>, id: u16, s: Source, model: &Model, mesh: usize) -> bool {
    let (Some(p), Some(m)) = (cat.proto(id), model.meshes.get(mesh)) else { return false };
    let i = lists.iter().position(|l| l.id == id).unwrap_or_else(|| {
        lists.push(List::new(id));
        lists.len() - 1
    });
    lists[i].add(p, s, mesh, m)
}

/// Записанные декали — снова на модель части (`_InternalCreateVisualPart` с `m_loadDecalsData`: каждая — `AddDecal`).
pub fn restore(cat: &Catalog, model: &Model, saved: &Saved) -> Vec<List> {
    let mut out = Vec::new();
    for (name, items) in saved {
        let Some(id) = cat.by_name(name) else { continue };
        let Some(p) = cat.proto(id) else { continue };
        let mut list = List::new(id);
        for &(s, mesh) in items {
            match model.meshes.get(mesh) {
                Some(m) => {
                    list.add(p, s, mesh, m);
                }
                None => println!("декаль сейва: нет меша {mesh} у модели части"),
            }
        }
        out.push(list);
    }
    out
}

/// Сдвиг меша на кости от покоя (`m_invBindtransforms[i] × m_transforms[i]`; у оригинала «покой» — поза кости при
/// первой декали, у нас — настоящий покой модели): только меш с одной костью (`m_meshType == 1`), у прочих —
/// единичная. `pose` — матрицы костей сейчас в осях модели.
pub fn bone_shift(model: &Model, mesh: usize, pose: Option<&[Mat4]>) -> Mat4 {
    let Some(m) = model.meshes.get(mesh).filter(|m| m.mesh_type == gam::MESH_TRI) else { return Mat4::IDENTITY };
    let Some(node) = usize::try_from(m.node).ok() else { return Mat4::IDENTITY };
    pose.and_then(|p| p.get(node)).map_or(Mat4::IDENTITY, |b| *b * model.bone_matrix(node).inverse())
}

/// Декали части в осях её модели по видам: текстура вида и треугольники вершинами подряд (место, текстура).
pub type Local = Vec<(Option<PathBuf>, Vec<(Vec3, Vec2)>)>;

/// Декали части для окна с моделью (`ComplexModelWnd::AddOneNode` части с детьми — её `SgDecalsNode`): на видимых
/// мешах конфигурации `cfg`, кости в покое (окно частей машины не анимирует), с вмятинами `bend`. Пусто — `None`.
pub fn local<'a>(cat: &Catalog, model: &Model, cfg: usize, lists: impl IntoIterator<Item = &'a mut List>, bend: Option<&crate::deform::Dents>) -> Option<Local> {
    let visible = model.visible_cfg(cfg);
    let mut out = Local::new();
    for list in lists {
        let Some(p) = cat.proto(list.id) else { continue };
        let mut tris = Vec::new();
        list.world(Mat4::IDENTITY, |m| visible.get(m).copied().unwrap_or(false).then(|| bone_shift(model, m, None)), bend, &mut tris);
        if !tris.is_empty() {
            out.push((p.texture.clone(), tris));
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Нужна ли поза костей: есть декаль на меше с костью.
pub fn needs_pose(model: &Model, lists: &[List]) -> bool {
    lists.iter().flat_map(|l| &l.stamps).any(|s| model.meshes.get(s.mesh).is_some_and(|m| m.mesh_type == gam::MESH_TRI && m.node >= 0))
}

/// Штатная DC_CLASH. На притирке сжимаем рисунок поперёк скольжения.
/// Проекция нужна только при смене вмятин или видимых мешей.
pub fn collision_marks(cat: &Catalog, model: &Model, cfg: usize, dents: &crate::deform::Dents) -> Option<List> {
    let id = cat.clash()?;
    let original = cat.proto(id)?;
    original.texture.as_ref()?;
    let mut list = List::new(id);
    // Центр модели тоже может быть точкой первого контакта.
    list.last = Vec3::splat(f32::INFINITY);
    list.on_panel = true;
    for d in dents.list.iter().filter(|d| !d.crush && d.fold > 0.0) {
        let Some(dir) = d.push.try_normalize() else { continue };
        let Some((_, mesh, hit, normal)) = crate::breakage::pick(model, cfg, Mat4::IDENTITY, d.center, dir, -dir) else { continue };
        if hit.distance(d.center) > d.radius.min(0.3) { continue; }
        let mut source = Source::new(hit, normal);
        source.tangent = (d.stretch - normal * normal.dot(d.stretch)).normalize_or(source.tangent);
        let scrape = d.stretch.length_squared() > 0.6;
        let size = (d.radius * 1.15 + d.push.length() * 2.0).clamp(0.28, 1.65);
        let p = Proto {
            width: if scrape { size * 2.0 } else { size },
            height: if scrape { size * 0.22 } else { size },
            depth: original.depth.max(size * 0.32),
            texture: None,
        };
        list.add_projected(&p, source, mesh, &model.meshes[mesh], Some(dents));
    }
    (!list.stamps.is_empty()).then_some(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Квадрат 2×2 в плоскости z = 0, лицом к +z.
    fn square() -> gam::Mesh {
        let v = |x: f32, y: f32| gam::Vertex { pos: [x, y, 0.0], ..bytemuck::Zeroable::zeroed() };
        let vertices = vec![v(-1.0, -1.0), v(1.0, -1.0), v(1.0, 1.0), v(-1.0, 1.0)];
        gam::Mesh { name: String::new(), mesh_type: 0, node: -1, material: 0, logo: false, vertices, indices: vec![0, 1, 2, 0, 2, 3], local: Vec::new(), influences: Vec::new() }
    }

    #[test]
    fn collision_marks_follow_slide_and_skip_frame_and_bullets() {
        let model = Model {
            dir: PathBuf::new(), bones: vec![], meshes: vec![square()], skins: vec![], groups: vec![],
            collision: None, geoms: vec![], hier_geoms: vec![], limits: vec![], bbox_min: [-1.0; 3],
            bbox_max: [1.0; 3], animations: vec![],
        };
        let cat = Catalog { names: vec!["DC_CLASH".into()], protos: vec![Some(Proto {
            width: 0.3, height: 0.3, depth: 0.1, texture: Some("decol_clash.dds".into()),
        })] };
        let mut dents = crate::deform::Dents::new(Vec3::ONE);
        dents.list.push(crate::deform::Dent {
            center: Vec3::ZERO, push: -Vec3::Z * 0.08, radius: 0.6, fold: 0.12,
            stretch: Vec3::Y * 0.866, crush: false, crush_up: Vec3::ZERO,
        });
        let marks = collision_marks(&cat, &model, 0, &dents).unwrap();
        let verts = &marks.stamps[0].verts;
        assert!(verts.iter().all(|(v, _)| v.x.abs() < 0.10));
        // Углы панели за радиусом вмятины. Вся обрезанная декаль остаётся на её плоскости.
        assert!(verts.iter().all(|(v, _)| (v.z - 0.003).abs() < 1e-5));
        assert!(verts.iter().any(|(v, _)| v.y > 0.3));
        dents.list[0].crush = true;
        assert!(collision_marks(&cat, &model, 0, &dents).is_none());
        dents.list[0].crush = false;
        dents.list[0].fold = 0.0;
        assert!(collision_marks(&cat, &model, 0, &dents).is_none());
    }

    /// Декаль 0,5 в середине квадрата: обрезанный квадрат 0,5×0,5 с координатами текстуры 0…1; обратной стороной меш не
    /// берётся.
    #[test]
    fn clips_square_and_maps_texture() {
        let p = Proto { width: 0.5, height: 0.5, depth: 0.5, texture: None };
        let s = Source::new(Vec3::ZERO, Vec3::Z);
        let (verts, tris) = build(&s, &p, &square());
        assert!(!tris.is_empty());
        for (v, uv) in &verts {
            assert!(v.x.abs() <= 0.2501 && v.y.abs() <= 0.2501, "{v}");
            assert!((-0.001..=1.001).contains(&uv.x) && (-0.001..=1.001).contains(&uv.y), "{uv}");
        }
        let area: f32 = tris.iter().map(|t| (verts[t[1] as usize].0 - verts[t[0] as usize].0).cross(verts[t[2] as usize].0 - verts[t[0] as usize].0).length() * 0.5).sum();
        assert!((area - 0.25).abs() < 1e-4, "площадь {area}");
        let back = Source::new(Vec3::ZERO, -Vec3::Z);
        assert!(build(&back, &p, &square()).1.is_empty());
    }

    /// Вторая декаль ближе пятой доли стороны к прошлой не ставится; пулы вытесняют старые.
    #[test]
    fn list_skips_near_and_evicts_old() {
        let p = Proto { width: 0.5, height: 0.5, depth: 0.5, texture: None };
        let m = square();
        let mut l = List::new(0);
        l.add(&p, Source::new(Vec3::new(0.5, 0.0, 0.0), Vec3::Z), 0, &m);
        l.add(&p, Source::new(Vec3::new(0.55, 0.0, 0.0), Vec3::Z), 0, &m);
        assert_eq!(l.stamps.len(), 1);
        for i in 0..2000 {
            let x = if i % 2 == 0 { -0.5 } else { 0.5 };
            l.add(&p, Source::new(Vec3::new(x, 0.0, 0.0), Vec3::Z), 0, &m);
        }
        let (v, i) = l.size();
        assert!(v <= VB_POOL && i <= IB_POOL && l.stamps.len() > 10);
    }

    /// Движение части не перестраивает локальные вершины, а изменения повреждений и костей — перестраивают.
    #[test]
    fn local_geometry_tracks_damage_pose_and_visibility() {
        let p = Proto { width: 0.5, height: 0.5, depth: 0.5, texture: None };
        let model = square();
        let mut list = List::new(0);
        assert!(list.add(&p, Source::new(Vec3::new(0.5, 0.0, 0.0), Vec3::Z), 0, &model));
        let mut dents = crate::deform::Dents::new(Vec3::ONE);
        let check = |list: &mut List, at: Mat4, shift: Option<Mat4>, bend: Option<&crate::deform::Dents>| {
            // Прежний путь: все операции по каждой вершине заново, без кэша.
            let mut expected = Vec::new();
            if let Some(shift) = shift {
                let m = Mat4::from_scale(Vec3::splat(SCALE)) * shift;
                for stamp in &list.stamps {
                    for tri in &stamp.tris {
                        for &i in tri {
                            let (p, uv) = stamp.verts[i as usize];
                            let q = m.transform_point3(p);
                            expected.push((at.transform_point3(bend.map_or(q, |d| q + d.offset(q))), uv));
                        }
                    }
                }
            }
            let mut actual = Vec::new();
            list.world(at, |_| shift, bend, &mut actual);
            assert_eq!(actual, expected);
        };
        check(&mut list, Mat4::IDENTITY, Some(Mat4::IDENTITY), None);
        let cached = list.local.as_ref().unwrap().vertices.as_ptr();
        check(&mut list, Mat4::from_translation(Vec3::new(20.0, 3.0, 9.0)), Some(Mat4::IDENTITY), None);
        assert_eq!(cached, list.local.as_ref().unwrap().vertices.as_ptr());
        dents.list.push(crate::deform::Dent { center: Vec3::new(0.5, 0.0, 0.0), push: -Vec3::Z * 0.1, radius: 1.0, fold: 0.5, stretch: Vec3::X * 0.67, crush: false, crush_up: Vec3::ZERO });
        check(&mut list, Mat4::IDENTITY, Some(Mat4::IDENTITY), Some(&dents));
        dents.list[0].push *= 2.0;
        check(&mut list, Mat4::IDENTITY, Some(Mat4::IDENTITY), Some(&dents));
        check(&mut list, Mat4::IDENTITY, Some(Mat4::from_rotation_y(0.4)), Some(&dents));
        check(&mut list, Mat4::IDENTITY, None, Some(&dents));
        check(&mut list, Mat4::IDENTITY, Some(Mat4::IDENTITY), None); // ремонт
        assert!(list.add(&p, Source::new(Vec3::new(-0.5, 0.0, 0.0), Vec3::Z), 0, &model));
        assert!(list.local.is_none());
        check(&mut list, Mat4::IDENTITY, Some(Mat4::IDENTITY), None);
        list.recalc(&p, 0, 1, Some(&model));
        assert!(list.local.is_none());
        check(&mut list, Mat4::IDENTITY, Some(Mat4::IDENTITY), None);
        list.recalc(&p, 1, 2, None);
        check(&mut list, Mat4::IDENTITY, Some(Mat4::IDENTITY), None);
        assert!(list.local.as_ref().unwrap().vertices.is_empty());
    }

    /// Виды игры: удар машин — `DC_CLASH` с текстурой, у пулемёта — свой вид.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn game_catalog() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let c = catalog(&game);
        let clash = c.clash().expect("DC_CLASH");
        assert!(c.proto(clash).unwrap().texture.as_ref().is_some_and(|t| t.is_file()));
        let gun = game.prototype_order().iter().find(|p| game.prototype_attr(p, "Decal").is_some()).expect("орудие с Decal");
        let id = c.of_gun(&game, gun).expect("вид орудия");
        assert!(c.proto(id).unwrap().width > 0.0);
    }

    /// №204: декали части для окна с моделью — те же вершины, что в бою при единичной матрице части, с текстурой вида;
    /// без декалей — ничего.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn window_decals_match_battle_geometry() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let cat = catalog(&game);
        let model = crate::breakage::model(&game, "bugcab01").expect("кабина Вэна");
        let clash = cat.clash().expect("DC_CLASH");
        let mut lists = Vec::new();
        assert!(local(&cat, &model, 0, &mut lists, None).is_none());
        let visible = model.visible_cfg(0);
        let (mesh, m) = model.meshes.iter().enumerate().find(|(i, m)| visible.get(*i).copied().unwrap_or(false) && m.indices.len() >= 3).expect("видимый меш");
        let p = |k: usize| Vec3::from(m.vertices[m.indices[k] as usize].pos);
        let (a, b, c) = (p(0), p(1), p(2));
        let source = Source::new((a + b + c) / 3.0, (b - a).cross(c - a).normalize());
        assert!(stamp(&cat, &mut lists, clash, source, &model, mesh));
        let got = local(&cat, &model, 0, &mut lists, None).expect("декаль в окне");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, cat.proto(clash).unwrap().texture);
        let mut battle = Vec::new();
        lists[0].world(Mat4::IDENTITY, |_| Some(Mat4::IDENTITY), None, &mut battle);
        assert!(!battle.is_empty());
        assert_eq!(got[0].1, battle);
    }
}
