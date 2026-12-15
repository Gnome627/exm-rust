//! Ночная подсветка воздуха над поселениями.

use super::{loader, Globals};
use crate::{formats::gam, game::Game, world::World};
use glam::{Vec3, Vec4};
use std::collections::HashMap;

pub(super) const MAX_TOWNS: usize = 16;
// Ореол захватывает ближайшие окраины и поднимается над крышами.
const FOG_SCALE: Vec3 = Vec3::new(1.65, 1.25, 1.65);

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct Volume {
    // xyz — центр ореола, w — обратная высота подсветки фасадов.
    center: [f32; 4],
    // xyz — обратные полуоси ореола, w — обратный радиус подсветки фасадов.
    inverse_radii: [f32; 4],
}

#[derive(Default)]
pub(super) struct TownFog {
    bounds: HashMap<String, Option<([f32; 3], [f32; 3])>>,
    volumes: Vec<(Vec3, Vec3)>,
}

impl TownFog {
    pub(super) fn sync(&mut self, game: &Game, world: &World) {
        self.volumes.clear();
        for town in world.town_entities() {
            let model = town.model.as_deref().or_else(|| game.prototype_model(&town.prototype));
            let bounds = model.map(str::trim).filter(|name| !name.is_empty()).and_then(|name| {
                if let Some(&bounds) = self.bounds.get(name) {
                    return bounds;
                }
                let bounds = game.model_file(name).and_then(|path| {
                    loader::with_model(&path, gam::Model::visible_bounds)
                        .unwrap_or_else(|| gam::Model::load(&path).ok().and_then(|m| m.visible_bounds()))
                });
                self.bounds.insert(name.to_owned(), bounds);
                bounds
            });
            let (offset, radii) = dimensions(bounds, town.scale);
            let center = town.pos + town.rot * offset + Vec3::Y * (radii.y * 0.60);
            if center.is_finite() {
                self.volumes.push((center, radii));
            }
        }
    }

    pub(super) fn fill(&self, globals: &mut Globals, planes: &[Vec4; 4]) {
        globals.blend[3] = 0.0;
        if globals.blend[1] <= 0.0 || globals.fog_opts[0] < 0.5 || globals.lights[1] < 1.5 {
            return;
        }

        let eye = Vec4::from(globals.camera).truncate();
        let forward = Vec4::from(globals.forward).truncate();
        let far = globals.fog[3];
        // Оставляем ближайшие видимые объёмы. Порядок определяется расстоянием до края, чтобы большой город
        // рядом с камерой не вытеснялся более близкими к её центру деревнями.
        let mut nearest = [(f32::INFINITY, 0); MAX_TOWNS];
        let mut count = 0;
        for (i, &(center, radii)) in self.volumes.iter().enumerate() {
            let radii = radii * FOG_SCALE;
            let offset = center - eye;
            let extent = (forward * radii).length();
            let depth = offset.dot(forward);
            if depth < -extent || depth - extent >= far || planes.iter().any(|p| {
                p.dot(center.extend(1.0)) < -(p.truncate() * radii).length()
            }) {
                continue;
            }
            let dist = (offset.length() - radii.max_element()).max(0.0);
            let rank = nearest[..count].partition_point(|&(d, _)| d <= dist);
            if rank < MAX_TOWNS {
                count = (count + 1).min(MAX_TOWNS);
                nearest.copy_within(rank..count - 1, rank + 1);
                nearest[rank] = (dist, i);
            }
        }
        for (dst, &(_, i)) in globals.town_fog.iter_mut().zip(&nearest[..count]) {
            let (center, radii) = self.volumes[i];
            dst.center = center.extend(radii.y.recip()).into();
            dst.inverse_radii = (radii * FOG_SCALE).recip().extend(radii.x.recip()).into();
        }
        globals.blend[3] = count as f32;
    }
}

fn dimensions(bounds: Option<([f32; 3], [f32; 3])>, scale: f32) -> (Vec3, Vec3) {
    let (lo, hi) = bounds.map_or((Vec3::ZERO, Vec3::ZERO), |(a, b)| (Vec3::from(a), Vec3::from(b)));
    let scale = if scale.is_finite() { scale.abs() } else { 1.0 };
    let size = (hi - lo) * scale;
    let footprint = Vec3::new(size.x, 0.0, size.z).length();
    let radius = (32.0 + footprint * 0.85).max(92.0);
    let height = 32.0 + radius * 0.42 + ((size.y - 10.0).max(0.0) * 0.35).min(radius * 0.35);
    let midpoint = (lo + hi) * 0.5 * scale;
    // У маленькой модели и пустышки ореол укладывается в один и тот же объём от позиции Town.
    let offset = Vec3::new(midpoint.x, 0.0, midpoint.z) * ((footprint - 15.0) / 45.0).clamp(0.0, 1.0);
    (offset, Vec3::new(radius, height, radius))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn town_fog_uses_village_minimum_and_scales_with_the_model() {
        let minimum = dimensions(None, 1.0);
        assert_eq!(dimensions(Some(([2.0, 0.0, 2.0], [3.0, 1.0, 3.0])), 1.0), minimum);
        assert_eq!(dimensions(Some(([-5.0, 0.0, -5.0], [5.0, 9.0, 5.0])), 1.0), minimum);

        let city = Some(([-20.0, 0.0, -30.0], [80.0, 28.0, 30.0]));
        let (center, radii) = dimensions(city, 1.0);
        let (center_scaled, radii_scaled) = dimensions(city, 2.0);
        assert_eq!(center, Vec3::new(30.0, 0.0, 0.0));
        assert_eq!(center_scaled, center * 2.0);
        assert!(radii.cmpgt(minimum.1).all());
        assert!(radii_scaled.cmpgt(radii).all());
    }

    #[test]
    fn town_fog_culls_and_uploads_the_wider_air_volume() {
        let (_, radii) = dimensions(None, 1.0);
        let town_fog = TownFog {
            volumes: vec![(Vec3::Z * 500.0, radii)],
            ..TownFog::default()
        };
        let mut globals: Globals = bytemuck::Zeroable::zeroed();
        globals.blend[1] = 1.0;
        globals.fog_opts[0] = 1.0;
        globals.lights[1] = 2.0;
        globals.forward[2] = 1.0;
        globals.fog[3] = 1000.0;
        // В кадр входит мягкая окраина ореола за пределами радиуса подсветки фасадов (92 м).
        let mut planes = [Vec4::new(1.0, 0.0, 0.0, -140.0), Vec4::ZERO, Vec4::ZERO, Vec4::ZERO];
        town_fog.fill(&mut globals, &planes);

        assert_eq!(globals.blend[3], 1.0);
        assert_eq!(globals.town_fog[0].center[3], radii.y.recip());
        assert_eq!(globals.town_fog[0].inverse_radii, [
            (1.65 * radii.x).recip(),
            (1.25 * radii.y).recip(),
            (1.65 * radii.z).recip(),
            radii.x.recip(),
        ]);

        planes[0].w = -160.0;
        town_fog.fill(&mut globals, &planes);
        assert_eq!(globals.blend[3], 0.0);
    }
}
