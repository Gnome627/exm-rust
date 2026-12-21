//! М113 задаёт роли каждой машине через AllowedRoles. Командных TEAMTACTIC в аддоне нет.
use crate::combat::{Chase, Rand, RoleKind, RoleProto};
use crate::formats::xml::Element;
use crate::game::Game;
use glam::Vec3;
use std::collections::HashMap;

#[derive(Default)]
pub struct Allowed(HashMap<String, Vec<String>>);

impl Allowed {
    pub fn load(game: &Game) -> Self {
        let mut allowed = Self::default();
        if !game.prototype_names().any(|n| {
            game.prototype(n)
                .and_then(|p| p.attr("AllowedRoles"))
                .is_some()
        }) {
            return allowed;
        }
        for name in game.prototype_names() {
            if let Some(list) = game.prototype_attr(name, "AllowedRoles") {
                allowed.0.insert(
                    name.to_ascii_lowercase(),
                    list.split_whitespace().map(str::to_owned).collect(),
                );
            }
        }
        allowed
    }

    pub fn choose(&self, proto: &str, roles: &[RoleProto], rand: &mut Rand) -> Option<usize> {
        let names = self.0.get(&proto.to_ascii_lowercase())?;
        let ids: Vec<_> = names
            .iter()
            .filter_map(|n| roles.iter().position(|r| r.name.eq_ignore_ascii_case(n)))
            .collect();
        if ids.is_empty() {
            return None;
        }
        Some(ids[rand.next() as usize % ids.len()])
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Eight,
    Ram { min: f32, max: f32 },
}

pub fn parse(p: &Element) -> Option<RoleKind> {
    let kind = match p.attr("Class")? {
        "VehicleRoleMeat8" => Kind::Eight,
        "VehicleRoleRam" => {
            let min = p.attr_f32("MinDistToRam")?;
            let max = p.attr_f32("MaxDistToRam")?;
            if !(min > 0.0 && min <= max && max.is_finite()) {
                return None;
            }
            Kind::Ram { min, max }
        }
        _ => return None,
    };
    Some(RoleKind::Meridian(kind))
}

// Решение пользователя 21.12.2026. Для Meat8 берём штатную восьмёрку.
// Для тарана выбираем дистанцию один раз. Вблизи ведём машину сквозь цель,
// иначе водитель заранее затормозит у точки назначения и объедет противника.
pub(crate) fn start(kind: Kind, size: f32, rand: &mut Rand) -> Chase {
    match kind {
        Kind::Eight => Chase::eight(size, rand),
        Kind::Ram { min, max } => Chase::Ram {
            distance: min + rand.unit() * (max - min),
            active: false,
        },
    }
}

pub(crate) fn ram(me: Vec3, target: Vec3, distance: f32, active: &mut bool) -> Vec3 {
    let approach = (target - me).with_y(0.0);
    *active = approach.length_squared() <= distance * distance;
    if *active {
        target + approach.normalize_or_zero() * distance
    } else {
        target
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::xml;

    #[test]
    fn roles_are_resolved_for_each_vehicle() {
        let roles = ["sniper", "meat8", "ram"].map(|name| RoleProto {
            name: name.into(),
            kind: RoleKind::Meat,
            range_coeff: 1.0,
        });
        let mut allowed = Allowed::default();
        allowed.0.insert("robot".into(), vec!["Ram".into()]);
        allowed
            .0
            .insert("scout".into(), vec!["unknown".into(), "Meat8".into()]);
        let mut rand = Rand::new(1);
        assert_eq!(allowed.choose("Robot", &roles, &mut rand), Some(2));
        assert_eq!(allowed.choose("Scout", &roles, &mut rand), Some(1));
        assert_eq!(allowed.choose("missing", &roles, &mut rand), None);
    }

    #[test]
    fn meat8_uses_the_existing_eight_every_time() {
        let p = xml::parse(r#"<Prototype Class="VehicleRoleMeat8"/>"#).unwrap();
        let Some(RoleKind::Meridian(kind)) = parse(&p) else {
            panic!()
        };
        let mut rand = Rand::new(1);
        for _ in 0..12 {
            assert!(matches!(start(kind, 4.0, &mut rand), Chase::Eight { .. }));
        }
    }

    #[test]
    fn ram_drives_through_target_only_at_xml_distance() {
        let mut p = xml::parse(
            r#"<Prototype Class="VehicleRoleRam" MinDistToRam="12" MaxDistToRam="16"/>"#,
        )
        .unwrap();
        let Some(RoleKind::Meridian(kind)) = parse(&p) else {
            panic!()
        };
        let Chase::Ram {
            distance,
            mut active,
        } = start(kind, 4.0, &mut Rand::new(1))
        else {
            panic!()
        };
        assert!((12.0..=16.0).contains(&distance));
        let near = Vec3::new(0.0, 1.0, 10.0);
        let far = Vec3::Z * 20.0;
        assert!(!active);
        assert_eq!(
            ram(Vec3::ZERO, near, distance, &mut active),
            near + Vec3::Z * distance
        );
        assert!(active);
        assert_eq!(ram(Vec3::ZERO, far, distance, &mut active), far);
        assert!(!active);
        p.set("MaxDistToRam", "10");
        assert_eq!(parse(&p), None);
    }
}
