//! Параксиальная модель трёхлинзового объектива для солнечных бликов.

use std::sync::OnceLock;

// Виртуальный объектив. Расстояния и радиусы кривизны в миллиметрах.
const Z: [f32; 6] = [0.0, 4.0, 12.0, 15.0, 23.0, 28.0];
const R: [f32; 6] = [106.0, -37.0, 40.0, 77.0, -41.0, -72.0];
const INDEX: [f32; 7] = [1.0, 1.53, 1.0, 1.62, 1.0, 1.56, 1.0];
const DISPERSION: [f32; 7] = [0.0, 0.006, 0.0, 0.011, 0.0, 0.007, 0.0];
const STOP_Z: f32 = 6.0;
const STOP_RADIUS: f32 = 1.75;

// Пропускание антибликового покрытия зависит от стекла и длины волны.
// Здесь указаны множители остаточной отражательной способности для RGB.
const COATING: [[f32; 3]; 6] = [
    [0.52, 0.45, 0.42],
    [0.45, 0.43, 0.58],
    [0.87, 0.67, 0.43],
    [0.46, 0.74, 0.92],
    [0.48, 0.73, 0.93],
    [0.84, 0.62, 0.52],
];

#[derive(Clone, Copy)]
struct Ray {
    height: f32,
    slope: f32,
    z: f32,
    stop: f32,
    reflection: f32,
}

impl Ray {
    fn at(self, z: f32) -> f32 {
        self.height + self.slope * (z - self.z)
    }
}

fn trace(height: f32, slope: f32, index: &[f32; 7], pair: Option<(usize, usize)>) -> Ray {
    let mut ray = Ray { height, slope, z: Z[0], stop: 0.0, reflection: 0.0 };
    let mut surface = 0isize;
    let mut direction = 1;
    let mut reflections = 0;
    while (0..Z.len() as isize).contains(&surface) {
        let i = surface as usize;
        let z = Z[i];
        if ray.z < STOP_Z && z > STOP_Z {
            ray.stop = ray.at(STOP_Z);
        }
        ray.height = ray.at(z);
        ray.z = z;
        let bounce = pair.is_some_and(|(rear, front)| {
            (reflections == 0 && i == rear) || (reflections == 1 && i == front)
        });
        if bounce {
            if reflections == 0 {
                ray.reflection = ray.height;
            }
            // Наклон отражённого луча по той же оси z, ход вдоль z меняет знак.
            ray.slope = -ray.slope - 2.0 * ray.height / R[i];
            direction = -direction;
            reflections += 1;
        } else {
            let (from, to) = if direction > 0 { (index[i], index[i + 1]) } else { (index[i + 1], index[i]) };
            ray.slope = (from * ray.slope - (to - from) * ray.height / R[i]) / to;
        }
        surface += direction;
    }
    ray
}

pub(super) fn ghosts() -> &'static [[[f32; 4]; 3]; 3] {
    static GHOSTS: OnceLock<[[[f32; 4]; 3]; 3]> = OnceLock::new();
    GHOSTS.get_or_init(|| {
        let axial = trace(1.0, 0.0, &INDEX, None);
        let sensor = axial.z - axial.height / axial.slope;
        let focal = trace(0.0, 1.0, &INDEX, None).at(sensor);
        // Пары границ за диафрагмой. Остальные пути опускаем в этой модели реального времени.
        [(5, 3, 17.0), (4, 3, 12.8), (5, 2, 15.4)].map(|(rear, front, clear_radius)| {
            let mut projection = [0.0; 4];
            let mut radiance = [0.0; 4];
            let mut barrel = [0.0; 4];
            for (channel, shift) in [-0.60, 0.0, 1.0].into_iter().enumerate() {
                let index = std::array::from_fn(|i| INDEX[i] + DISPERSION[i] * shift);
                let pupil = trace(1.0, 0.0, &index, Some((rear, front)));
                let field = trace(0.0, 1.0, &index, Some((rear, front)));
                let chief = -field.stop / pupil.stop;
                let sensor_pupil = pupil.at(sensor);
                projection[channel] = (field.at(sensor) + sensor_pupil * chief) / focal;
                let reflectance = |i: usize| {
                    ((index[i + 1] - index[i]) / (index[i + 1] + index[i])).powi(2) * COATING[i][channel]
                };
                // Диск солнца ярче диапазона готового кадра. Масштаб задаёт экспозицию виртуального объектива.
                radiance[channel] = 320.0 * reflectance(rear) * reflectance(front);
                if channel == 1 {
                    projection[3] = sensor_pupil * STOP_RADIUS / (pupil.stop * focal);
                    barrel[0] = pupil.reflection * STOP_RADIUS / (pupil.stop * clear_radius);
                    barrel[1] = (field.reflection + pupil.reflection * chief) / clear_radius;
                }
            }
            [projection, radiance, barrel]
        })
    })
}
