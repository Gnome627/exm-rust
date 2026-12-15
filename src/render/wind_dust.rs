//! Низкие шлейфы пыли. Порыв в мировых координатах поднимает пыль на сухой земле,
//! затем шлейф движется вместе с воздухом и рассеивается. Цвет берётся в шейдере из лайтмапа.

use crate::level::{TileMap, TILE};
use crate::particles::{Blend, Draw, Frame, Ground, Vertex};
use crate::weather::Airflow;
use glam::{Vec2, Vec3};

const SPAWN_STEP: f32 = 0.2;
const PATCH: f32 = 16.0;
const RANGE: f32 = 112.0;
const MAX_PUFFS: usize = 96;

struct Puff {
    origin: Vec2,
    travel: Vec2,
    born: f32,
    life: f32,
    strength: f32,
    seed: u32,
}

pub(super) struct Dust {
    tiles: Vec<u8>,
    side: usize,
    loose: Vec<f32>,
    puffs: Vec<Puff>,
    tick: Option<i32>,
}

impl Dust {
    pub fn new(tiles: &TileMap) -> Self {
        let loose = tiles.palette.iter().map(|name| {
            let name = name.rsplit(['/', '\\']).next().unwrap_or(name).to_ascii_lowercase();
            if ["snow", "ice", "swamp", "water", "concrete", "asphalt", "techno", "covering"]
                .iter().any(|part| name.contains(part))
            {
                0.0
            } else if name.contains("grass") || name.contains("rock") {
                0.24
            } else {
                1.0
            }
        }).collect();
        Self { tiles: tiles.cells.clone(), side: tiles.side, loose, puffs: Vec::new(), tick: None }
    }

    pub fn clear(&mut self) {
        self.puffs.clear();
        self.tick = None;
    }

    fn loose_at(&self, p: Vec2) -> f32 {
        let cell = (p / TILE).round().as_ivec2();
        if cell.x < 0 || cell.y < 0 || cell.x as usize >= self.side || cell.y as usize >= self.side {
            return 0.0;
        }
        self.loose.get(self.tiles[cell.y as usize * self.side + cell.x as usize] as usize).copied().unwrap_or(0.0)
    }

    fn spawn(&mut self, ground: &Ground, camera: Vec2, air: Airflow, tick: i32, dry: f32) {
        let speed = air.velocity.length();
        if speed < 1.6 || dry <= 0.0 {
            return;
        }
        let start = ((camera - RANGE) / PATCH).floor().as_ivec2().max(glam::IVec2::ZERO);
        let end = ((camera + RANGE) / PATCH).floor().as_ivec2();
        for z in start.y..=end.y {
            for x in start.x..=end.x {
                if self.puffs.len() >= MAX_PUFFS {
                    return;
                }
                let seed = hash((x as u32).wrapping_mul(73856093) ^ (z as u32).wrapping_mul(19349663)
                    ^ (tick as u32).wrapping_mul(83492791));
                if unit(seed) > 0.065 {
                    continue;
                }
                let p = (Vec2::new(x as f32, z as f32) + Vec2::new(unit(hash(seed)), unit(hash(seed ^ 29)))) * PATCH;
                let gust = gust_at(p - air.travel);
                let strength = smooth(2.0, 6.5, speed * (0.65 + 0.95 * gust));
                let loose = self.loose_at(p);
                if unit(hash(seed ^ 71)) > loose * dry * strength || p.distance_squared(camera) > RANGE * RANGE {
                    continue;
                }
                let y = ground.terrain.surface(p.x, p.y);
                let slope = (y - ground.terrain.surface(p.x + 2.0, p.y)).abs()
                    .max((y - ground.terrain.surface(p.x, p.y + 2.0)).abs());
                let water = ground.water.level_at(p.x, p.y);
                if (water > 0.0 && water > y - 0.15) || slope > 1.2 || ground.on_road(p) {
                    continue;
                }
                self.puffs.push(Puff {
                    origin: p, travel: air.travel, born: tick as f32 * SPAWN_STEP,
                    life: 3.4 + 2.8 * unit(hash(seed ^ 89)), strength, seed,
                });
            }
        }
    }

    pub fn draw(&mut self, ground: &Ground, camera: Vec3, fwd: Vec3, right: Vec3, up: Vec3,
        air: Airflow, seconds: f32, wet: f32, out: &mut Frame,
    ) {
        let dry = 1.0 - smooth(0.03, 0.28, wet);
        let camera_xz = Vec2::new(camera.x, camera.z);
        let tick = (seconds / SPAWN_STEP).floor() as i32;
        if self.tick.is_some_and(|prev| prev > tick) {
            self.clear();
        }
        self.puffs.retain(|p| seconds < p.born + p.life
            && p.origin.distance_squared(camera_xz) < (RANGE + 42.0).powi(2));
        let prev = self.tick.replace(tick).unwrap_or(tick - 1);
        for step in (prev + 1).max(tick - 4)..=tick {
            let lag = (seconds - step as f32 * SPAWN_STEP).max(0.0);
            let at_step = Airflow { travel: air.travel - air.velocity * lag, ..air };
            self.spawn(ground, camera_xz, at_step, step, dry);
        }
        let axis = air.velocity.normalize_or_zero().dot(Vec2::new(right.x, right.z));
        let mut visible = Vec::new();
        for p in &self.puffs {
            let age = ((seconds - p.born) / p.life).clamp(0.0, 1.0);
            let at = p.origin + (air.travel - p.travel) * 0.83;
            let y = ground.terrain.surface(at.x, at.y);
            let water = ground.water.level_at(at.x, at.y);
            let shore = if water > 0.0 { smooth(-1.2, 0.25, y - water) } else { 1.0 };
            let pos = Vec3::new(at.x, y + 0.38 + 1.24 * age, at.y);
            let dist = pos.distance(camera);
            let depth = (pos - camera).dot(fwd);
            let span = (2.8 + (5.8 + 4.2 * axis.abs()) * age) * (0.8 + 0.6 * unit(hash(p.seed ^ 17)));
            if depth < 0.5 || dist > RANGE + span {
                continue;
            }
            let life = smooth(0.0, 0.16, age) * (1.0 - smooth(0.25, 1.0, age));
            let fade = smooth(3.0, 9.0, dist) * (1.0 - smooth(0.72 * RANGE, RANGE, dist));
            let alpha = (110.0 * p.strength * life * dry * fade * shore) as u32;
            if alpha > 1 {
                visible.push((depth, pos, span, age, alpha, p.seed));
            }
        }
        visible.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        let first = out.vertices.len() as u32;
        for (_, pos, span, age, alpha, seed) in visible {
            // Неровный низкий шлейф: высота растёт по мере рассеивания, верх уносит дальше по ветру.
            let cross = right * span;
            let rise = up * (0.88 + 1.30 * age) + right * (axis * 0.24 * span);
            let corners = [pos - cross - rise, pos + cross - rise, pos + cross + rise, pos - cross + rise];
            let uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
            let vertices = corners.map(|point| Vertex {
                pos: point.to_array(), color: alpha << 24 | 0x00ff_ffff, uv: [0.0; 2],
                shader: -1.0 - (seed % 32) as f32,
                // У этих частиц атрибут передаёт высоту земли для выборки её тени.
                glow_depth: ground.terrain.surface(point.x, point.z),
            });
            out.vertices.extend([0, 1, 2, 2, 3, 0].map(|i| Vertex { uv: uv[i], ..vertices[i] }));
        }
        let count = out.vertices.len() as u32 - first;
        if count != 0 {
            out.draws.push(Draw { texture: None, blend: Blend::Alpha, soft_glow: true, first, count });
        }
    }
}

fn gust_at(p: Vec2) -> f32 {
    0.5 + 0.30 * p.dot(Vec2::new(0.086, 0.061)).sin()
        + 0.20 * (p.dot(Vec2::new(0.048, -0.095)) + 1.7).sin()
}

fn smooth(lo: f32, hi: f32, value: f32) -> f32 {
    let t = ((value - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn hash(mut n: u32) -> u32 {
    n = (n ^ (n >> 16)).wrapping_mul(0x7feb_352d);
    n = (n ^ (n >> 15)).wrapping_mul(0x846c_a68b);
    n ^ (n >> 16)
}

fn unit(n: u32) -> f32 {
    (n >> 8) as f32 / (1 << 24) as f32
}
