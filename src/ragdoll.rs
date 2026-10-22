//! Кукла (`JointedObj`, `lib/server/objects/base/jointedobj.cpp`): модель, разобранная на тела по геометриям костей
//! (`DRAFT_HierGeom`), сочленённые шарнирами `Universal` с упорами из пределов костей. Из неё сделаны тело погибшего
//! пешехода (`RagDoll`) и оборванный провод (`brokenRope`). Здесь — то, что не трогает физику: к чему цепляется каждая
//! геометрия, упоры, соседи сплайна у провода и поза костей по телам. Тела и шарниры заводит `Drive`.

use crate::formats::gam::Model;
use glam::{Mat4, Quat, Vec3};

/// Масса тела куклы распределена как шар радиуса «наибольшая сторона × это» (`GeomObj::SetGeom`, `bSameMassForm`
/// ложно): у человека 1,8, у провода звенья плотнее — 1,5.
pub const BODY_MASS_SIZE: f32 = 1.8;
pub const ROPE_MASS_SIZE: f32 = 1.5;

/// К чему цепляется шарнир геометрии: ближайшая вверх по костям кость с геометрией (её номер среди геометрий) или,
/// если такой нет, якорь корневой кости цепочки.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Link {
    Geom(usize),
    Root(usize),
}

/// Геометрия кости `i` (номер в `hier_geoms`): кость и место коробки в осях кости.
pub fn geom_offset(model: &Model, i: usize) -> (usize, Mat4, Vec3) {
    let (g, bone) = &model.hier_geoms[i];
    let [x, y, z, w] = g.rotation;
    let r = Quat::from_xyzw(x, y, z, w);
    let r = if r.length_squared() > 1e-6 { r.normalize() } else { Quat::IDENTITY };
    (*bone as usize, Mat4::from_rotation_translation(r, Vec3::from(g.translation)), Vec3::from(g.sizes))
}

/// Родитель кости, если он есть.
pub fn parent(model: &Model, bone: usize) -> Option<usize> {
    model.bones.get(bone).and_then(|b| usize::try_from(b.parent).ok()).filter(|&p| p < model.bones.len() && p != bone)
}

/// `JointedObj::Init`: вверх по костям до первой кости с геометрией (из нескольких — последняя по номеру); дошли до
/// корня — якорь корня.
pub fn link(model: &Model, i: usize) -> Link {
    let own = model.hier_geoms[i].1 as usize;
    let mut bone = own;
    for _ in 0..model.bones.len() {
        let Some(p) = parent(model, bone) else { break };
        bone = p;
        if let Some(j) = model.hier_geoms.iter().rposition(|(_, b)| *b as usize == p) {
            return Link::Geom(j);
        }
    }
    let mut root = own;
    while let Some(p) = parent(model, root) {
        root = p;
    }
    Link::Root(root)
}

/// Корневые кости (`m_parentIdx < 0`) — у каждой свой якорь.
pub fn roots(model: &Model) -> Vec<usize> {
    (0..model.bones.len()).filter(|&b| parent(model, b).is_none()).collect()
}

/// Есть ли у кости родитель — только тогда шарнир получает оси и упоры (иначе — оси ODE по умолчанию, без упоров).
pub fn has_parent(model: &Model, bone: usize) -> bool {
    parent(model, bone).is_some()
}

/// Упоры шарнира по двум осям (`GetBoneBounds`: `MinRot.y/z`, `MaxRot.y/z`), отодвинутые от нуля на 0,01 и не дальше
/// полуоборота: шарниру всегда есть куда двинуться.
pub fn limits(model: &Model, bone: usize) -> ([f32; 2], [f32; 2]) {
    let (min, max) = model.limits.iter().find(|l| l.0 as usize == bone).map_or(([-std::f32::consts::TAU; 3], [std::f32::consts::TAU; 3]), |l| (l.1, l.2));
    let pi = std::f32::consts::PI;
    let lo = |v: f32| v.clamp(-pi, -0.01);
    let hi = |v: f32| v.clamp(0.01, pi);
    ([lo(min[1]), hi(max[1])], [lo(min[2]), hi(max[2])])
}

/// Кость провода между звеньями с телами: четыре опорные кости сплайна (`bones[1]` и `bones[2]` — соседи по обе
/// стороны) и доля пути между ними по Z (`CalcSplineNeighbours`).
#[derive(Clone, Debug, PartialEq)]
pub struct Spline {
    pub bone: usize,
    pub bones: [usize; 4],
    pub t: f32,
}

/// `JointedObj::IsParent(i, j)`: `i` — предок `j`.
fn is_ancestor(model: &Model, i: usize, j: usize) -> bool {
    let mut b = j;
    for _ in 0..model.bones.len() {
        match parent(model, b) {
            Some(p) if p == i => return true,
            Some(p) => b = p,
            None => return false,
        }
    }
    false
}

/// `CalcSplineNeighbours`: кости с телами (`jointed`), корни и листья ведут сами; прочие — по сплайну через два
/// ближайших предка и двух ближайших потомков из них (с одной стороны один — он дважды).
pub fn spline_neighbours(model: &Model, jointed: &[usize]) -> Vec<Spline> {
    let n = model.bones.len();
    let poses: Vec<Vec3> = (0..n).map(|i| model.bone_matrix(i).w_axis.truncate()).collect();
    let mut fixed: Vec<usize> = jointed.to_vec();
    fixed.extend((0..n).filter(|&i| parent(model, i).is_none()));
    fixed.extend((0..n).filter(|&i| !(0..n).any(|j| parent(model, j) == Some(i))));
    fixed.sort_unstable();
    fixed.dedup();
    let mut out = Vec::new();
    for bone in 0..n {
        if fixed.contains(&bone) {
            continue;
        }
        let by_distance = |v: &mut Vec<usize>| v.sort_by(|&a, &b| (poses[a] - poses[bone]).length().total_cmp(&(poses[b] - poses[bone]).length()));
        let mut parents: Vec<usize> = fixed.iter().copied().filter(|&f| is_ancestor(model, f, bone)).collect();
        let mut childs: Vec<usize> = fixed.iter().copied().filter(|&f| is_ancestor(model, bone, f)).collect();
        by_distance(&mut parents);
        by_distance(&mut childs);
        let (Some(&p0), Some(&c0)) = (parents.first(), childs.first()) else { continue };
        let bones = [*parents.get(1).unwrap_or(&p0), p0, c0, *childs.get(1).unwrap_or(&c0)];
        let dz = poses[bones[2]].z - poses[bones[1]].z;
        // У оригинала деление без проверки: провод не вдоль Z даёт бесконечность. Здесь такой кости — середина.
        let t = if dz.abs() > 1e-6 { (poses[bone].z - poses[bones[1]].z) / dz } else { 0.5 };
        out.push(Spline { bone, bones, t });
    }
    out
}

/// `CatmullRomSubdivide`.
pub fn catmull_rom(t: f32, p1: Vec3, p2: Vec3, p3: Vec3, p4: Vec3) -> Vec3 {
    let (t2, t3) = (t * t, t * t * t);
    ((p2 * 2.0) + (p3 - p1) * t + (p1 * 2.0 - p2 * 5.0 + p3 * 4.0 - p4) * t2 + (p2 * 3.0 - p1 - p3 * 3.0 + p4) * t3) * 0.5
}

/// Поза костей в осях мира (`JointedObj::Update`): кость с телом — по нему (тело без смещения коробки в кости),
/// прочие — в позе покоя под родителем; у провода промежуточные — по сплайну, с поворотом покоя под родителем.
/// `bodies` — мир тела каждой геометрии (`None` — тела нет: его снесло за край карты), `origin` — место модели при
/// создании (кость-корень без тела встаёт от него).
pub fn pose(model: &Model, bodies: &[Option<Mat4>], origin: Mat4, splines: &[Spline]) -> Vec<Mat4> {
    let n = model.bones.len();
    let mut world: Vec<Option<Mat4>> = vec![None; n];
    for (i, body) in bodies.iter().enumerate() {
        let (bone, geom, _) = geom_offset(model, i);
        if let (Some(b), Some(w)) = (body, world.get_mut(bone)) {
            *w = Some(*b * geom.inverse());
        }
    }
    fn resolve(i: usize, model: &Model, origin: Mat4, world: &mut [Option<Mat4>], depth: usize) -> Mat4 {
        if let Some(m) = world[i] {
            return m;
        }
        let b = &model.bones[i];
        let local = Mat4::from_rotation_translation(Quat::from_array(b.rotation), Vec3::from(b.translation));
        let m = match parent(model, i).filter(|_| depth < 64) {
            Some(p) => resolve(p, model, origin, world, depth + 1) * local,
            None => origin * local,
        };
        world[i] = Some(m);
        m
    }
    let mut out: Vec<Mat4> = (0..n).map(|i| resolve(i, model, origin, &mut world, 0)).collect();
    for s in splines {
        let at = |b: usize| out[b].w_axis.truncate();
        let pos = catmull_rom(s.t, at(s.bones[0]), at(s.bones[1]), at(s.bones[2]), at(s.bones[3]));
        let Some(p) = parent(model, s.bone) else { continue };
        let (_, parent_rot, _) = out[p].to_scale_rotation_translation();
        let rot = parent_rot * Quat::from_array(model.bones[s.bone].rotation);
        out[s.bone] = Mat4::from_rotation_translation(rot, pos);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::gam::{Bone, Geom};
    use std::path::PathBuf;

    fn bone(name: &str, parent: i32, z: f32) -> Bone {
        Bone { name: name.into(), parent, translation: [0.0, 0.0, z], rotation: [0.0, 0.0, 0.0, 1.0], inv_bind: [0.0; 16] }
    }

    fn geom() -> Geom {
        Geom { kind: 0, translation: [0.0; 3], rotation: [0.0, 0.0, 0.0, 1.0], sizes: [0.2, 0.2, 1.0] }
    }

    /// Цепочка из шести костей по Z через метр; геометрии — у костей `with`.
    fn chain(with: &[i32]) -> Model {
        Model {
            dir: PathBuf::new(),
            bones: (0..6).map(|i| bone(&format!("B{i}"), i - 1, if i == 0 { 0.0 } else { 1.0 })).collect(),
            meshes: Vec::new(),
            skins: Vec::new(),
            groups: Vec::new(),
            collision: None,
            geoms: Vec::new(),
            hier_geoms: with.iter().map(|&b| (geom(), b)).collect(),
            limits: vec![(2, [0.0, -0.5, -9.0], [0.0, 0.0, 9.0])],
            bbox_min: [0.0; 3],
            bbox_max: [0.0; 3],
            animations: Vec::new(),
        }
    }

    /// Шарнир — к ближайшей вверх кости с геометрией, верхняя — к якорю корня.
    #[test]
    fn links_walk_up_to_geom_or_root() {
        let m = chain(&[1, 3, 4]);
        assert_eq!(link(&m, 0), Link::Root(0));
        assert_eq!(link(&m, 1), Link::Geom(0));
        assert_eq!(link(&m, 2), Link::Geom(1));
        assert_eq!(roots(&m), vec![0]);
    }

    /// Упоры отодвинуты от нуля и не дальше полуоборота; без записи — полуоборот.
    #[test]
    fn limits_are_clamped() {
        let m = chain(&[1]);
        assert_eq!(limits(&m, 2), ([-0.5, 0.01], [-std::f32::consts::PI, std::f32::consts::PI]));
        assert_eq!(limits(&m, 1).0, [-std::f32::consts::PI, std::f32::consts::PI]);
    }

    /// Кости провода между звеньями — по сплайну через соседей, доля — по Z.
    #[test]
    fn rope_bones_between_links_follow_spline() {
        let m = chain(&[1, 4]);
        let s = spline_neighbours(&m, &[1, 4]);
        assert_eq!(s.iter().map(|s| s.bone).collect::<Vec<_>>(), vec![2, 3]);
        assert_eq!(s[0].bones, [0, 1, 4, 5]);
        assert!((s[0].t - 1.0 / 3.0).abs() < 1e-5 && (s[1].t - 2.0 / 3.0).abs() < 1e-5);
        // На прямой сплайн даёт ту же прямую.
        let p = catmull_rom(0.5, Vec3::ZERO, Vec3::Z, Vec3::Z * 2.0, Vec3::Z * 3.0);
        assert!((p - Vec3::Z * 1.5).length() < 1e-5);
    }

    /// Кость с телом встаёт по телу, её потомки без тел — следом в позе покоя.
    #[test]
    fn pose_follows_bodies() {
        let m = chain(&[2]);
        let moved = Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0));
        let p = pose(&m, &[Some(moved)], Mat4::IDENTITY, &[]);
        assert!((p[2].w_axis.truncate() - Vec3::new(5.0, 0.0, 0.0)).length() < 1e-5);
        assert!((p[3].w_axis.truncate() - Vec3::new(5.0, 0.0, 1.0)).length() < 1e-5);
        assert!((p[1].w_axis.truncate() - Vec3::Z).length() < 1e-5);
    }
}
