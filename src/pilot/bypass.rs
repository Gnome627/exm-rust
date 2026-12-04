//! Плавный объезд кузова с проверкой всего коридора до точки, где проехал и хвост машины.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Bypass {
    origin: Vec3,
    forward: Vec3,
    shift: f32,
    entry: f32,
    end: f32,
    merge: f32,
}

impl Bypass {
    pub(super) fn progress(self, pos: Vec3) -> f32 {
        flat(pos - self.origin).dot(self.forward)
    }

    pub(super) fn finished(self, pos: Vec3) -> bool {
        self.progress(pos) >= self.end + self.merge
    }

    fn point(self, along: f32) -> Vec3 {
        let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
        let blend = smooth((along / self.entry).clamp(0.0, 1.0))
            - smooth(((along - self.end) / self.merge).clamp(0.0, 1.0));
        self.origin + self.forward * along + Vec3::Y.cross(self.forward) * (self.shift * blend)
    }

    pub(super) fn aim(self, pos: Vec3, look: f32) -> Vec3 {
        let along = self.progress(pos).max(0.0);
        let ahead = along + look;
        let target = if along < self.end && ahead > self.end {
            self.point(self.end) + self.forward * (ahead - self.end)
        } else {
            self.point(ahead)
        };
        flat(target - pos).normalize_or_zero()
    }

    pub(super) fn speed_limit(self, pos: Vec3, look: f32) -> f32 {
        let along = self.progress(pos);
        // Максимальная кривизна перехода smoothstep в начале и конце смещения.
        let speed = |length: f32| (LATERAL_ACCEL * length * length / (6.0 * self.shift.abs())).sqrt();
        if along < self.entry + look * 0.2 {
            return speed(self.entry);
        }
        if along + look * 0.5 > self.end {
            return brake_speed(self.end - along, speed(self.merge));
        }
        f32::INFINITY
    }

    pub(super) fn choose(probe: &Probe<'_>, forward: Vec3, blocker: &physics::PilotVehicle, traffic: &[physics::PilotVehicle], speed: f32) -> Option<Self> {
        let side = Vec3::Y.cross(forward);
        let offset = blocker.center - probe.origin;
        let nose = probe.hull.half.z + probe.hull.center.z;
        let tail = probe.hull.half.z - probe.hull.center.z;
        let depth = projected_half(blocker.half, blocker.forward, forward);
        let width = projected_half(blocker.half, blocker.forward, side);
        let along = offset.dot(forward);
        let entry = (along - depth - nose - 2.0).min(60.0);
        if entry < (probe.size.z * 0.95).max(5.0) {
            return None;
        }
        let end = along + depth + tail + 2.5;
        let across = offset.dot(side);
        // Помимо ширины обоих кузовов оставляем запас на поворот и ошибку следования.
        let tracking_margin = (probe.hull.half.z * 0.2 + 0.95).clamp(1.35, 2.40);
        let clearance = width + probe.hull.half.x + probe.hull.center.x.abs() + tracking_margin;
        let mut best = None;
        let mut best_score = f32::NEG_INFINITY;
        for sign in [1.0, -1.0] {
            let shift = across + sign * clearance;
            if shift * sign <= 0.0 || shift.abs() > 18.0 {
                continue;
            }
            let merge = (entry + 4.0).clamp(20.0, 42.0);
            let path = Self { origin: probe.origin, forward, shift, entry, end, merge };
            let route = path.trace(probe, traffic, speed, end + merge * 0.4);
            // Если обе стороны свободны, отдаём предпочтение меньшему смещению и дороге.
            let score = route.road * 0.07 - shift.abs();
            if route.clear && score > best_score {
                best = Some(path);
                best_score = score;
            }
        }
        best
    }

    pub(super) fn trace(self, probe: &Probe<'_>, traffic: &[physics::PilotVehicle], speed: f32, range: f32) -> Route {
        let start = self.progress(probe.origin).max(0.0);
        let distance = range.min((self.end + self.merge - start).max(0.0) + 0.5);
        let sections = (distance / 5.0).ceil().max(1.0) as u32;
        let stride = distance / sections as f32;
        let mut route = probe.start(self.forward, false);
        for section in 1..=sections {
            let to = self.point(start + stride * section as f32);
            let delta = flat(to - route.ground);
            let step = delta.length();
            if step < 0.01 {
                continue;
            }
            route.direction = delta / step;
            // Проверяем пересечение на всём отрезке, включая углы обоих кузовов.
            let from = route.ground;
            let time = route.distance / speed.max(4.0);
            let hit = traffic.iter().filter_map(|other| {
                sweep_hulls(probe.hull, from, delta, route.direction, other, time, step / speed.max(4.0))
            }).min_by(f32::total_cmp);
            if let Some(fraction) = hit {
                route.clear = false;
                route.distance += step * fraction;
                break;
            }
            probe.extend(&mut route, step, 1);
            if !route.clear {
                break;
            }
        }
        route.direction = self.aim(probe.origin, (probe.size.z * 0.65 + speed * 0.40).clamp(4.0, 16.0));
        route
    }
}

pub(super) fn collision_distance(probe: &Probe<'_>, vehicles: &[physics::PilotVehicle], forward: Vec3, velocity: Vec3) -> Option<f32> {
    let travel = velocity * 0.55;
    let from = probe.origin.with_y(probe.ground);
    vehicles.iter().filter_map(|other| sweep_hulls(probe.hull, from, travel, forward, other, 0.0, 0.55))
        .min_by(f32::total_cmp).map(|fraction| fraction * travel.length())
}

/// Интервал перекрытия проекций двух движущихся прямоугольников на каждой из четырёх осей.
fn sweep_hulls(hull: physics::PilotHull, from: Vec3, travel: Vec3, forward: Vec3, other: &physics::PilotVehicle, time: f32, duration: f32) -> Option<f32> {
    let side = Vec3::Y.cross(forward);
    let center = from + side * hull.center.x + forward * hull.center.z + Vec3::Y * (hull.half.y + 0.38);
    if (other.center.y - center.y).abs() > hull.half.y + other.half.y + 0.6 {
        return None;
    }
    let offset = center - other.center - flat(other.velocity) * time.min(1.5);
    let travel = travel - flat(other.velocity) * duration.min((1.5 - time).max(0.0));
    let own = hull.half + Vec3::new(0.60, 0.0, 0.40);
    let mut begin = 0.0_f32;
    let mut end = 1.0_f32;
    for axis in [forward, side, other.forward, Vec3::Y.cross(other.forward)] {
        let radius = projected_half(own, forward, axis) + projected_half(other.half, other.forward, axis);
        let start = offset.dot(axis);
        let step = travel.dot(axis);
        if step.abs() < 0.001 {
            if start.abs() > radius {
                return None;
            }
        } else {
            let low = (-radius - start) / step;
            let high = (radius - start) / step;
            begin = begin.max(low.min(high));
            end = end.min(low.max(high));
            if begin > end {
                return None;
            }
        }
    }
    Some(begin)
}
