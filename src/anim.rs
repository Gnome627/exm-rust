//! Анимация моделей `.gam` (`m3d::AnimInfo`, `AnimatedModel::Update`): ход кадров, переход к следующему
//! действию, плавная смена анимации за 7 кадров, матрицы костей и вершины мешей в текущей позе.
//!
//! Действия — 32 имени (`actions` в `skelmodel.cpp`); действие берёт первую анимацию модели со своим
//! именем. Модели грузятся с переходом к следующему действию (`bForceNextAnimation` у сервера моделей):
//! `STAND1` и `MOVE1` повторяются, `DEATH1` останавливается на последнем кадре, `ATTACK1` переходит в `BLOCK1`.
//! Время кадра у анимации — в миллисекундах (`m_fps`), шаг (`MoveFrame`) — тоже.

use crate::formats::gam::{Model, Vertex, MESH_SKIN, MESH_TRI};
use glam::{Mat4, Quat, Vec3};

/// Имена действий по номерам (`ActionType`).
pub const ACTIONS: [&str; 32] = [
    "STAND1", "STAND2", "MOVE1", "MOVE2", "ATTACK1", "ATTACK2", "PAIN1", "PAIN2", "DEATH1", "DEATH2", "BLOCK1", "BLOCK2", "RESERVED1", "RESERVED2", "RESERVED3", "RESERVED4", "SEL1RUS", "SEL2RUS",
    "SEL3RUS", "SEL4RUS", "AT1RUS", "AT2RUS", "AT3RUS", "AT4RUS", "WALK1RUS", "WALK2RUS", "WALK3RUS", "WALK4RUS", "MOVE1A", "MOVE2A", "UNREACH1RUS", "ALLFRAMES",
];
pub const STAND1: usize = 0;
pub const STAND2: usize = 1;
pub const MOVE1: usize = 2;
pub const MOVE2: usize = 3;
pub const ATTACK1: usize = 4;
pub const ATTACK2: usize = 5;
pub const DEATH1: usize = 8;
pub const DEATH2: usize = 9;
/// Фары машины (`LIGHT_ACTION`): выключены и включены.
pub const RESERVED1: usize = 12;
pub const RESERVED2: usize = 13;
/// Ворота города: открываются и закрываются (`RESERVED3`, `RESERVED4`).
pub const RESERVED3: usize = 14;
pub const RESERVED4: usize = 15;

/// Следующее действие после конца анимации (`nextAnims_0`); -1 — встать на последнем кадре.
const NEXT_ACTION: [i32; 32] = [0, -1, 2, 3, 10, 10, 10, 0, -1, -1, 10, 11, -1, 0, -1, -1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// Анимации модели по действиям (`m_animRemap`) и следующая анимация каждой (`m_nextAnimation`).
#[derive(Clone, Debug)]
pub struct Clips {
    pub remap: [i32; 32],
    pub next: Vec<i32>,
}

impl Clips {
    /// `LoadGAM` с `bForceNextAnimation`: действие — первая анимация своего имени; следующая — анимация
    /// следующего действия, или ничего (анимация без действия, действие без продолжения).
    pub fn new(model: &Model) -> Clips {
        let mut remap = [-1; 32];
        for (i, name) in ACTIONS.iter().enumerate() {
            remap[i] = model.animations.iter().position(|a| a.name == *name).map_or(-1, |j| j as i32);
        }
        let next = (0..model.animations.len())
            .map(|i| match remap.iter().position(|&r| r == i as i32) {
                Some(action) if NEXT_ACTION[action] >= 0 => remap[NEXT_ACTION[action] as usize],
                _ => -1,
            })
            .collect();
        Clips { remap, next }
    }

    pub fn has(&self, action: usize) -> bool {
        self.remap.get(action).is_some_and(|&r| r >= 0)
    }

    /// `AnimatedModel::SetNextForAnimation`: после анимации действия `action` — анимация действия `next`
    /// (`None` или действие без анимации — встать на последнем кадре).
    pub fn set_next(&mut self, action: usize, next: Option<usize>) {
        let Some(&idx) = self.remap.get(action) else { return };
        let to = next.and_then(|n| self.remap.get(n).copied()).unwrap_or(-1);
        if let Some(slot) = usize::try_from(idx).ok().and_then(|i| self.next.get_mut(i)) {
            *slot = to;
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct BoneAnim {
    rotation: Quat,
    translation: Vec3,
    parent: i32,
}

/// Состояние анимации одного экземпляра модели (`AnimInfo`).
#[derive(Clone, Debug)]
pub struct AnimInfo {
    cur: Option<usize>,
    frame: usize,
    /// Сколько мс до следующего кадра (`m_timeOutToNextFrame`).
    timeout: i32,
    stick: bool,
    /// Поза костей устарела (`m_lastInterpolationUpdate` = -1).
    dirty: bool,
    bones: Vec<BoneAnim>,
    prev: Vec<BoneAnim>,
    blending: bool,
    blend_frames: i32,
    /// Матрицы костей в осях модели в текущей позе.
    matrices: Vec<Mat4>,
    /// Поза, которую ставит хозяин (`SetBoneCurMatrix` обломков `CompositeObj`): анимация её не трогает.
    fixed: bool,
}

impl AnimInfo {
    /// `CreateFor`: кости в позе покоя; у модели без анимаций состояния нет (`m_Empty`).
    pub fn new(model: &Model) -> Option<AnimInfo> {
        if model.animations.is_empty() {
            return None;
        }
        let bones: Vec<BoneAnim> = model
            .bones
            .iter()
            .map(|b| BoneAnim { rotation: Quat::from_array(b.rotation), translation: Vec3::from(b.translation), parent: b.parent })
            .collect();
        let mut a = AnimInfo { cur: None, frame: 0, timeout: 0, stick: false, dirty: true, prev: bones.clone(), bones, blending: false, blend_frames: 0, matrices: Vec::new(), fixed: false };
        a.matrices = vec![Mat4::IDENTITY; a.bones.len()];
        Some(a)
    }

    pub fn current(&self) -> Option<usize> {
        self.cur
    }

    /// Текущий кадр (`CurAnimFrame`).
    pub fn frame(&self) -> usize {
        self.frame
    }

    /// Поставить позу костей самому (матрицы в осях модели); дальше анимация её не трогает.
    pub fn set_pose(&mut self, matrices: Vec<Mat4>) {
        if matrices.len() == self.matrices.len() {
            self.matrices = matrices;
            self.fixed = true;
        }
    }

    /// Встала ли анимация на последнем кадре (`GetStickToLastFrame`).
    pub fn stuck(&self) -> bool {
        self.stick
    }

    /// `SetAnimation`: анимация действия; нет такой — `false`.
    pub fn set_action(&mut self, model: &Model, clips: &Clips, action: usize) -> bool {
        let idx = clips.remap.get(action).copied().unwrap_or(-1);
        idx >= 0 && self.set_index(model, idx as usize)
    }

    /// `SetAnimationIdx`: с первого кадра, кости — в позе покоя с перестановками родителей анимации; если прежняя
    /// уже рисовалась, её поза уходит за 7 кадров.
    pub fn set_index(&mut self, model: &Model, idx: usize) -> bool {
        let Some(anim) = model.animations.get(idx) else { return false };
        if self.cur.is_none() || self.dirty {
            self.blending = false;
        } else {
            self.prev = self.bones.clone();
            self.blend_frames = 7;
            self.blending = true;
        }
        self.cur = Some(idx);
        self.frame = 0;
        self.stick = false;
        self.dirty = true;
        for (b, bone) in self.bones.iter_mut().zip(&model.bones) {
            b.parent = bone.parent;
            b.rotation = Quat::from_array(bone.rotation);
            b.translation = Vec3::from(bone.translation);
        }
        for &(kind, own, parent) in &anim.changes {
            if kind == 0 {
                if let Some(b) = self.bones.get_mut(own as usize) {
                    b.parent = parent as i32;
                }
            }
        }
        self.timeout = anim.fps;
        true
    }

    /// `MoveFrame`: шаг на `dt` мс; все наступившие кадры — за раз (правка ComMod), в конце — следующая
    /// анимация, повтор или остановка на последнем кадре.
    pub fn move_frame(&mut self, model: &Model, clips: &Clips, dt: u32) {
        let Some(anim) = self.cur.and_then(|c| model.animations.get(c)).filter(|a| a.fps >= 1) else {
            self.frame = 0;
            return;
        };
        self.dirty = true;
        self.timeout -= dt as i32;
        if self.timeout > 0 {
            return;
        }
        let fps = anim.fps;
        let steps = 1 - self.timeout / fps;
        self.frame += steps as usize;
        self.timeout += fps * steps;
        let frames = anim.frames;
        if self.frame + 1 >= frames {
            let cur = self.cur.unwrap_or(0);
            let next = clips.next.get(cur).copied().unwrap_or(-1);
            if next < 0 {
                self.stick = true;
                self.frame = frames.saturating_sub(1);
            } else if next as usize == cur {
                self.frame %= frames.max(1);
            } else {
                self.set_index(model, next as usize);
            }
        }
        self.blend_frames -= steps;
        if self.blending && self.blend_frames < 0 {
            self.blending = false;
        }
    }

    /// `SetCurFrame`: место в анимации долей 0…1.
    pub fn set_progress(&mut self, model: &Model, progress: f32) {
        let Some(anim) = self.cur.and_then(|c| model.animations.get(c)) else { return };
        let p = progress.clamp(0.0, 1.0);
        let (fps, frames) = (anim.fps, anim.frames as i32);
        let t = ((fps * frames) as f32 * p) as i32;
        self.frame = if fps > 0 { (t / fps).clamp(0, (frames - 2).max(0)) as usize } else { 0 };
        self.timeout = if fps > 0 { fps - t % fps - 1 } else { 0 };
        self.dirty = true;
    }

    /// `InterpolateBones`: поза между текущим кадром и следующим, при смене анимации — от прежней позы.
    fn interpolate(&mut self, model: &Model) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let Some(anim) = self.cur.and_then(|c| model.animations.get(c)) else { return };
        if anim.nodes == 0 || anim.frames == 0 {
            return;
        }
        let clamp01 = |v: f32| if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
        let frame = self.frame.min(anim.frames - 1);
        let cur = &anim.keys[frame * anim.nodes..(frame + 1) * anim.nodes];
        let (next, t) = if self.stick {
            (cur, 0.0)
        } else {
            let n = (frame + 1) % anim.frames;
            (&anim.keys[n * anim.nodes..(n + 1) * anim.nodes], clamp01(1.0 - self.timeout as f32 / anim.fps as f32))
        };
        for (a, b) in cur.iter().zip(next) {
            let Some(bone) = self.bones.get_mut(a.bone as usize) else { continue };
            bone.rotation = lerp(Quat::from_array(a.rotation), Quat::from_array(b.rotation), t);
            bone.translation = Vec3::from(a.translation).lerp(Vec3::from(b.translation), t);
        }
        if !self.blending {
            return;
        }
        let blend = clamp01(1.0 - (self.timeout + anim.fps * (self.blend_frames - 1)) as f32 / (7 * anim.fps) as f32);
        // Кости, сменившие родителя между анимациями, встают сразу.
        for i in 0..anim.nodes.min(self.bones.len()) {
            let prev = self.prev[i];
            let bone = &mut self.bones[i];
            if prev.parent != bone.parent {
                continue;
            }
            bone.rotation = lerp(prev.rotation, bone.rotation, blend);
            bone.translation = prev.translation.lerp(bone.translation, blend);
        }
    }

    /// Поза на этот кадр (`AnimatedModel::Update` без вершин): матрицы костей в осях модели
    /// (`MatrixForBone`: своя поверх родителя).
    pub fn pose(&mut self, model: &Model) -> &[Mat4] {
        if self.fixed || !self.dirty {
            return &self.matrices;
        }
        self.interpolate(model);
        let n = self.bones.len();
        let mut done = vec![false; n];
        for i in 0..n {
            self.matrix(i, &mut done, 0);
        }
        &self.matrices
    }

    fn matrix(&mut self, i: usize, done: &mut [bool], depth: usize) -> Mat4 {
        if done[i] || depth > 64 {
            return self.matrices[i];
        }
        let b = self.bones[i];
        let own = Mat4::from_rotation_translation(b.rotation, b.translation);
        let m = match usize::try_from(b.parent).ok().filter(|&p| p < self.bones.len() && p != i) {
            Some(p) => self.matrix(p, done, depth + 1) * own,
            None => own,
        };
        self.matrices[i] = m;
        done[i] = true;
        m
    }
}

/// `Quaternion::Lerp` оригинала: сферическая по кратчайшему пути, почти совпавшие — линейно.
fn lerp(q1: Quat, q2: Quat, k: f32) -> Quat {
    let mut cos = q1.x * q2.x + q1.y * q2.y + q1.z * q2.z + q1.w * q2.w;
    let flip = cos < 0.0;
    if flip {
        cos = -cos;
    }
    let (mut b, a) = if 1.0 - cos >= 0.001 {
        let angle = cos.acos();
        let inv = 1.0 / (1.0 - cos * cos).sqrt();
        (((angle * k).sin()) * inv, ((angle - angle * k).sin()) * inv)
    } else {
        (k, 1.0 - k)
    };
    if flip {
        b = -b;
    }
    Quat::from_xyzw(q1.x * a + q2.x * b, q1.y * a + q2.y * b, q1.z * a + q2.z * b, q1.w * a + q2.w * b)
}

/// Матрицы костей в позе покоя (`Bone::translation`/`rotation`, своя поверх родителя — как `AnimInfo::matrix`): в ней
/// вершины мешей стоят в осях модели (`Mesh::vertices`).
pub fn rest_pose(model: &Model) -> Vec<Mat4> {
    fn get(model: &Model, i: usize, out: &mut [Option<Mat4>], depth: usize) -> Mat4 {
        if let Some(m) = out[i] {
            return m;
        }
        let b = &model.bones[i];
        let own = Mat4::from_rotation_translation(Quat::from_array(b.rotation), Vec3::from(b.translation));
        let m = match usize::try_from(b.parent).ok().filter(|&p| p < out.len() && p != i && depth < 64) {
            Some(p) => get(model, p, out, depth + 1) * own,
            None => own,
        };
        out[i] = Some(m);
        m
    }
    let mut out = vec![None; model.bones.len()];
    (0..out.len()).map(|i| get(model, i, &mut out, 0)).collect()
}

/// Анимированный меш, смятый в покое (№242): вершины в осях кости (`MESH_TRI`) или смещения по костям (`MESH_SKIN`)
/// со сдвигом и поворотом нормали от вмятин. Поза таким мешем — обычная поза, и вмятина едет с жестью, а не стоит в
/// осях модели, пока кузов шевелится; считается раз на смену вмятин, а не каждый кадр.
#[derive(Clone, Debug)]
pub enum Dented {
    Tri(Vec<([f32; 3], [f32; 3])>),
    Skin(Vec<crate::formats::gam::Influences>),
}

/// Смятый меш `mesh` по вершинам покоя после вмятин `dented` (те же, что `Mesh::vertices`, со сдвигом и нормалью
/// `Dents::deform`): сдвиг места и нормали в покое переводится в оси каждой кости поворотом её матрицы покоя — в позе
/// покоя итог ровно `dented`. Меш, который не двигает анимация, — `None`.
pub fn dent_mesh(model: &Model, mesh: usize, rest: &[Mat4], dented: &[Vertex]) -> Option<Dented> {
    let m = model.meshes.get(mesh)?;
    let delta = |i: usize| -> (Vec3, Vec3) {
        let (a, b) = (&m.vertices[i], &dented[i]);
        (Vec3::from(b.pos) - Vec3::from(a.pos), Vec3::from(b.normal) - Vec3::from(a.normal))
    };
    let back = |bone: i64| rest.get(usize::try_from(bone).ok()?).map(|r| r.inverse());
    match m.mesh_type {
        MESH_TRI if !m.local.is_empty() && dented.len() == m.local.len() => {
            let inv = back(m.node as i64)?;
            Some(Dented::Tri(
                m.local
                    .iter()
                    .enumerate()
                    .map(|(i, (p, n))| {
                        let (dp, dn) = delta(i);
                        ((Vec3::from(*p) + inv.transform_vector3(dp)).into(), (Vec3::from(*n) + inv.transform_vector3(dn)).into())
                    })
                    .collect(),
            ))
        }
        MESH_SKIN if m.node != -1 && !m.influences.is_empty() && dented.len() == m.influences.len() => {
            let inv: Vec<Option<Mat4>> = (0..rest.len() as i64).map(back).collect();
            Some(Dented::Skin(
                m.influences
                    .iter()
                    .enumerate()
                    .map(|(i, inf)| {
                        let (dp, dn) = delta(i);
                        let mut inf = *inf;
                        for x in &mut inf.list[..inf.count as usize] {
                            let Some(Some(r)) = usize::try_from(x.bone).ok().and_then(|k| inv.get(k)) else { continue };
                            x.offset = (Vec3::from(x.offset) + r.transform_vector3(dp)).into();
                            x.normal = (Vec3::from(x.normal) + r.transform_vector3(dn)).into();
                        }
                        inf
                    })
                    .collect(),
            ))
        }
        _ => None,
    }
}

/// Вершины меша в позе (`RenderMesh`, `VertsForSkinmesh`) в осях модели: меш на кости — его вершины в осях кости
/// через её матрицу; меш с весами — взвешенная сумма по костям. Неподвижный меш — `None` (рисуется как есть).
/// `dented` — тот же меш, смятый в покое (`dent_mesh`).
pub fn deform(model: &Model, mesh: usize, bones: &[Mat4], dented: Option<&Dented>) -> Option<Vec<Vertex>> {
    let m = model.meshes.get(mesh)?;
    match m.mesh_type {
        MESH_TRI if !m.local.is_empty() => {
            let b = *usize::try_from(m.node).ok().and_then(|n| bones.get(n))?;
            let local = match dented {
                Some(Dented::Tri(l)) if l.len() == m.local.len() => l,
                _ => &m.local,
            };
            Some(m.vertices.iter().zip(local).map(|(v, (p, n))| Vertex { pos: b.transform_point3(Vec3::from(*p)).into(), normal: b.transform_vector3(Vec3::from(*n)).into(), ..*v }).collect())
        }
        MESH_SKIN if m.node != -1 && !m.influences.is_empty() => Some(
            m.vertices
                .iter()
                .zip(match dented {
                    Some(Dented::Skin(l)) if l.len() == m.influences.len() => l,
                    _ => &m.influences,
                })
                .map(|(v, inf)| {
                    let (mut p, mut n) = (Vec3::ZERO, Vec3::ZERO);
                    for i in &inf.list[..inf.count as usize] {
                        let Some(b) = usize::try_from(i.bone).ok().and_then(|k| bones.get(k)) else { continue };
                        p += b.transform_point3(Vec3::from(i.offset)) * i.weight;
                        n += b.transform_vector3(Vec3::from(i.normal)) * i.weight;
                    }
                    Vertex { pos: p.into(), normal: n.into(), ..*v }
                })
                .collect(),
        ),
        _ => None,
    }
}

/// Меши, которые анимация двигает.
pub fn animated_meshes(model: &Model) -> Vec<usize> {
    (0..model.meshes.len()).filter(|&i| matches!(model.meshes[i].mesh_type, MESH_TRI | MESH_SKIN)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// №242: поза покоя из костей ставит вершины мешей ровно на `Mesh::vertices` (иначе смятие в покое легло бы не
    /// туда), а смятый в покое меш в позе покоя — то же, что вмятины по вершинам покоя (как у неподвижных мешей и как
    /// прежняя вмятина поверх позы в покое). В другой позе вмятина едет с костью: сдвиг повёрнут её поворотом.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn dented_in_rest_pose() {
        let root = crate::test_snapshot();
        let mut checked = 0;
        for file in ["vehicles/small_car/cab01.gam", "vehicles/small_car/cab03.gam", "vehicles/small_car/chassis01.gam", "guns/big_omega01_gun.gam"] {
            let Ok(model) = Model::load(&root.join("data/models").join(file)) else { continue };
            let rest = rest_pose(&model);
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for v in model.meshes.iter().flat_map(|m| &m.vertices) {
                lo = lo.min(Vec3::from(v.pos));
                hi = hi.max(Vec3::from(v.pos));
            }
            let mut dents = crate::deform::Dents::new((hi - lo) * 0.5);
            for (k, v) in model.meshes.iter().flat_map(|m| m.vertices.iter().step_by(97)).take(12).enumerate() {
                dents.add(crate::deform::Dent {
                    center: Vec3::from(v.pos),
                    push: Vec3::new(0.1, -0.2, 0.15) * (k as f32 % 3.0 + 1.0) * 0.3,
                    radius: 0.4,
                    fold: if k % 2 == 0 { 0.8 } else { 0.0 },
                    stretch: Vec3::ZERO,
                    crush: false,
                    crush_up: Vec3::ZERO,
                }, false);
            }
            for mesh in animated_meshes(&model) {
                let m = &model.meshes[mesh];
                let Some(plain) = deform(&model, mesh, &rest, None) else { continue };
                for (a, b) in plain.iter().zip(&m.vertices) {
                    assert!(Vec3::from(a.pos).distance(Vec3::from(b.pos)) < 2e-3, "{file} меш {mesh}: поза покоя не на вершинах");
                }
                let mut want = m.vertices.clone();
                dents.deform(&mut want);
                let Some(d) = dent_mesh(&model, mesh, &rest, &want) else { continue };
                let got = deform(&model, mesh, &rest, Some(&d)).unwrap();
                // Сравнение — сдвига от вмятины: сама поза покоя расходится с вершинами на округление файла.
                for i in 0..got.len() {
                    let shift_got = Vec3::from(got[i].pos) - Vec3::from(plain[i].pos);
                    let shift_want = Vec3::from(want[i].pos) - Vec3::from(m.vertices[i].pos);
                    assert!(shift_got.distance(shift_want) < 1e-4, "{file} меш {mesh} вершина {i}: сдвиг {shift_got} вместо {shift_want}");
                    let n_got = Vec3::from(got[i].normal) - Vec3::from(plain[i].normal);
                    let n_want = Vec3::from(want[i].normal) - Vec3::from(m.vertices[i].normal);
                    assert!(n_got.distance(n_want) < 1e-4, "{file} меш {mesh} вершина {i}: нормаль");
                }
                checked += 1;
                // В повороте кости сдвиг поворачивается вместе с ней: длина сдвига та же.
                let turned: Vec<Mat4> = rest.iter().map(|r| Mat4::from_rotation_y(0.7) * *r).collect();
                let (a, b) = (deform(&model, mesh, &turned, None).unwrap(), deform(&model, mesh, &turned, Some(&d)).unwrap());
                for i in 0..a.len() {
                    let s = Vec3::from(b[i].pos) - Vec3::from(a[i].pos);
                    let w = Vec3::from(want[i].pos) - Vec3::from(m.vertices[i].pos);
                    assert!(s.distance(Mat4::from_rotation_y(0.7).transform_vector3(w)) < 1e-4);
                }
            }
        }
        assert!(checked > 0, "ни одного смятого анимированного меша");
    }

    /// Выстрел медленного орудия — `STAND1` и тут же `MOVE1` в одном шаге (`Gun::_UpdateNodeFiringAction`):
    /// вторая постановка подряд идёт без смеси с прежней позой (у оригинала — по `m_lastInterpolationUpdate` = -1).
    /// Иначе барабан миномёта omega01 после каждого выстрела пятился бы со 120° к началу анимации и обратно
    /// (проворот 0→120° за 660 мс успевает кончиться к следующему выстрелу с темпом 90, и мгновенный сброс
    /// 120°→0° незаметен из-за трёх одинаковых стволов — выглядит проворотом на ствол вперёд).
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn omega_barrel_restart() {
        let root = crate::test_snapshot();
        let model = Model::load(&root.join("data/models/guns/big_omega01_gun.gam")).unwrap();
        let clips = Clips::new(&model);
        let mut info = AnimInfo::new(&model).unwrap();
        let joint = |info: &mut AnimInfo| {
            info.pose(&model);
            let q = info.bones[1].rotation.normalize(); // joint1: поворот барабана вокруг Z, в покое 0
            2.0 * q.w.abs().clamp(-1.0, 1.0).acos()
        };
        // Выстрел: MOVE1 доигрывает почти до конца (проворот на 120°), кадр отрисован.
        info.set_action(&model, &clips, MOVE1);
        info.move_frame(&model, &clips, 660);
        let turned = joint(&mut info);
        assert!((turned - 2.0 * std::f32::consts::FRAC_PI_3).abs() < 0.2, "MOVE1 за 660 мс: {turned} рад");
        // Следующий выстрел: STAND1 и MOVE1 подряд без кадра между ними — поза в начало, без отката.
        info.set_action(&model, &clips, STAND1);
        info.set_action(&model, &clips, MOVE1);
        let snapped = joint(&mut info);
        assert!(snapped < 0.2, "после пары STAND1+MOVE1 поза {snapped} рад, ждём начало анимации");
        // Контроль: одна постановка MOVE1 после отрисованного кадра идёт со смесью (старое поведение, качание).
        info.move_frame(&model, &clips, 660);
        joint(&mut info);
        info.set_action(&model, &clips, MOVE1);
        let eased = joint(&mut info);
        assert!(eased > 1.0, "одиночный MOVE1 после кадра: поза {eased} рад — ждём смесь с прежней (120°)");
    }

    /// Все модели игры: чанк анимаций читается, поза покоя через кости совпадает с вершинами в осях модели.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn all_models_animate() {
        let root = crate::test_snapshot();
        let mut files = Vec::new();
        let mut stack = vec![root.join("data/models")];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("gam")) {
                    files.push(p);
                }
            }
        }
        let (mut animated, mut checked, mut off) = (0, 0, 0);
        for f in &files {
            let model = Model::load(f).unwrap_or_else(|e| panic!("{}: {e:#}", f.display()));
            for a in &model.animations {
                assert_eq!(a.keys.len(), a.frames * a.nodes, "{}: {}", f.display(), a.name);
            }
            let Some(mut info) = AnimInfo::new(&model) else { continue };
            animated += 1;
            // Поза покоя (до первой анимации) даёт вершины мешей на костях в осях модели.
            let bones = info.pose(&model).to_vec();
            for i in animated_meshes(&model) {
                if model.meshes[i].mesh_type != MESH_TRI {
                    continue;
                }
                if let Some(v) = deform(&model, i, &bones, None) {
                    let mut w = 0.0f32;
                    for (a, b) in v.iter().zip(&model.meshes[i].vertices) {
                        w = w.max((Vec3::from(a.pos) - Vec3::from(b.pos)).length());
                    }
                    // У нескольких моделей (качалки `oilmine1/2`) первая копия вершин — не поза покоя костей: оригинал
                    // рисует вторую копию через кость, как и мы.
                    if w > 0.05 {
                        off += 1;
                    }
                    checked += 1;
                }
            }
            let clips = Clips::new(&model);
            if clips.has(STAND1) {
                assert!(info.set_action(&model, &clips, STAND1));
                info.move_frame(&model, &clips, 5000);
                info.pose(&model);
            }
        }
        println!("моделей {}, с анимациями {animated}, мешей на костях проверено {checked}, с другой позой покоя {off}", files.len());
        assert!(off * 50 < checked, "поза покоя через кости расходится с вершинами модели у {off} мешей из {checked}");
    }
}
