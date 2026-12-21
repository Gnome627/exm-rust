//! В М113 сама InfectionTeam задаёт список шасси и численность, сцена — границы
//! силы команды, а globalproperties.xml — доли затрат на оснащение.

use crate::combat::Rand;
use crate::formats::xml::Element;
use crate::game::Game;
use crate::generator::{tokens, Catalog, Description, GeneratorProto};
use crate::script::Shared;

#[derive(Clone, Copy)]
pub struct Shares {
    pub cabin: f32,
    pub basket: f32,
    pub guns: f32,
}

impl Shares {
    pub fn read(doc: &Element) -> Option<Self> {
        let g = doc.child("VehiclesGeneration")?;
        Some(Self {
            cabin: g.attr_f32("PartOfSchwartzForCabin")?,
            basket: g.attr_f32("PartOfSchwartzForBasket")?,
            guns: g.attr_f32("PartOfSchwartzForGuns")?,
        })
    }
}

#[derive(Clone, Copy)]
pub struct Limits {
    min: f32,
    max: f32,
}

impl Limits {
    pub fn read(zone: &Element) -> Option<Self> {
        let min = zone.attr_f32("MinTeamSchwartz")?;
        let max = zone.attr_f32("MaxTeamSchwartz")?;
        (min >= 0.0 && min <= max && max.is_finite()).then_some(Self { min, max })
    }

    // Решение пользователя 21.12.2026. Ограничиваем остаток силы всей волны
    // после вычета врагов. В генераторе делим его поровну на выпавшее число машин.
    pub fn budget(self, rest: f32) -> f32 {
        rest.clamp(self.min, self.max)
    }
}

/// Отдельный VehiclesGenerator и готовый состав Vehicles имеют приоритет.
fn vehicles(team: &Element) -> Option<&str> {
    if team.attr("Class")? != "InfectionTeam"
        || team.attr("VehiclesGenerator").is_some()
        || team.child("Vehicles").is_some()
    {
        return None;
    }
    team.attr("VehiclesPrototypes")
        .filter(|v| !v.trim().is_empty())
}

pub(crate) fn generator(team: &Element, shares: Shares, rand: &mut Rand) -> Option<GeneratorProto> {
    let vehicles: Vec<_> = tokens(vehicles(team)?, "(), ;\t")
        .map(str::to_string)
        .collect();
    if vehicles.is_empty() {
        return None;
    }
    let size = Catalog::desired_count(team, rand).filter(|&n| n > 0)?;
    Some(GeneratorProto {
        size,
        descriptions: vec![Description {
            vehicles,
            part_of_schwarz: 1.0 / size as f32,
            wares: Vec::new(),
        }],
        cabin: shares.cabin,
        basket: shares.basket,
        guns: shares.guns,
        wares: 0.0,
    })
}

/// В М113 генератор аффиксов записан у самой банды. Орудиям нужны объекты
/// в реестре, чтобы бой и сохранение видели одни и те же свойства (№327).
pub(crate) fn equip(
    game: &Game,
    sh: &mut Shared,
    team: &Element,
    vehicle: i32,
    refit: &[(String, String)],
) {
    let Some(generator) = team.attr("GunAffixGeneratorPrototype") else {
        return;
    };
    let world = &mut sh.world;
    if !world.affixes.has_generator(generator) {
        return;
    }
    let Some(car) = world.get(vehicle) else {
        return;
    };
    let mut parts = crate::generator::default_parts(game, &car.prototype);
    parts.extend(refit.iter().cloned());
    let mut parts: Vec<_> = parts.into_iter().filter(|(_, p)| !p.is_empty()).collect();
    parts.sort_unstable();
    world.live_parts.insert(vehicle, parts);
    world.ensure_default_parts(vehicle);
    for (slot, id) in world.parts_of(vehicle) {
        let Some(part) = world.get(id) else { continue };
        let Some(resource) = world.items.resource_of(&part.prototype) else {
            continue;
        };
        if world.items.resources.kind_of(resource, "GUN") {
            // VehiclesGeneratorPrototypeInfo::_ChangeVehiclePart вызывает GenerateAffixesForObj(newPart, 2).
            crate::affix::generate(world, generator, id, 2, &mut sh.rand);
            if std::env::var_os("EXM_DEBUG_CAR").is_some() {
                println!(
                    "орудие банды {vehicle} {slot}, {generator}: {:?}",
                    crate::affix::names(world, id)
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::xml::parse;

    #[test]
    fn meridian_team_shares_one_budget_and_draws_size_once() {
        let doc = parse(
            r#"<Properties><VehiclesGeneration PartOfSchwartzForCabin="0.2"
            PartOfSchwartzForBasket="0.1" PartOfSchwartzForGuns="0.7"/></Properties>"#,
        )
        .unwrap();
        let shares = Shares::read(&doc).unwrap();
        let team = parse(
            r#"<Prototype Class="InfectionTeam" DesiredCount="1-3"
            VehiclesPrototypes="Sml1 Sml2"/>"#,
        )
        .unwrap();
        let mut rand = Rand::new(7);
        let mut reference = Rand::new(7);
        let mut seen = [false; 3];
        for _ in 0..30 {
            let g = generator(&team, shares, &mut rand).unwrap();
            assert_eq!(g.size, 1 + reference.next() % 3);
            seen[g.size as usize - 1] = true;
            assert_eq!((g.cabin, g.basket, g.guns, g.wares), (0.2, 0.1, 0.7, 0.0));
            assert_eq!(g.descriptions.len(), 1);
            let d = &g.descriptions[0];
            assert_eq!(d.vehicles, ["Sml1", "Sml2"]);
            assert_eq!(d.part_of_schwarz * g.size as f32, 1.0);
        }
        assert!(seen.into_iter().all(|x| x));
    }

    #[test]
    fn bounds_apply_to_the_whole_wave() {
        let zone = parse(r#"<Object MinTeamSchwartz="5000" MaxTeamSchwartz="11000"/>"#).unwrap();
        let limits = Limits::read(&zone).unwrap();
        assert_eq!(limits.budget(1680.0), 5000.0);
        assert_eq!(limits.budget(9000.0), 9000.0);
        assert_eq!(limits.budget(30000.0), 11000.0);
        assert!(Limits::read(&Element::new("Object")).is_none());
        let bad = parse(r#"<Object MinTeamSchwartz="100" MaxTeamSchwartz="10"/>"#).unwrap();
        assert!(Limits::read(&bad).is_none());
    }

    #[test]
    fn explicit_team_composition_takes_priority() {
        let mut team =
            parse(r#"<Prototype Class="InfectionTeam" VehiclesPrototypes="Sml1 Sml2"/>"#).unwrap();
        assert_eq!(vehicles(&team), Some("Sml1 Sml2"));
        team.add(Element::new("Vehicles"));
        assert_eq!(vehicles(&team), None);
        team.children.clear();
        team.set("VehiclesGenerator", "named");
        assert_eq!(vehicles(&team), None);
    }
}
