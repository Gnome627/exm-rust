//! Следы колёс (`m3d::WheelTraceMgr`): 512 полос по 64 поперечных сечения. Скользящее колесо (`TraceSkid` из
//! `CollideWheelAndAsphalt`/`CollideWheelAndLandscape`) сначала заводит полосу, потом каждый шаг кладёт сечение
//! поперёк колеса в точке касания; новое сечение — только когда колесо ушло от предпоследнего дальше `skidMinDist`,
//! до того последнее едет за колесом. Пропущенный шаг (колесо перестало скользить) или смена почвы обрывают полосу,
//! полная полоса продолжается в новой. Свободная полоса не стирается: её берёт новый след, давно освобождённые — первыми.

use glam::Vec3;
use std::collections::HashMap;

const STRIPS: usize = 512;
const SECTIONS: usize = 64;

/// Чей след: тело машины и номер колеса.
pub type Owner = (u64, usize);

/// Поперечное сечение полосы: концы, прозрачность (`skidOpaque`, у плавных начала и конца — 0) и `v` текстуры.
#[derive(Clone, Copy, Default)]
pub struct Section {
    pub p1: Vec3,
    pub p2: Vec3,
    pub alpha: u8,
    pub v: f32,
}

#[derive(Clone, Default)]
struct Strip {
    sections: Vec<Section>,
    /// Последнее и предпоследнее сечение (`m_last`).
    last: [(Vec3, Vec3); 2],
    in_use: bool,
    /// Когда освобождена (`m_timeStamp`): новая полоса берёт самую давнюю свободную.
    released: u64,
    /// Шаг последнего сечения (`m_lastFramestamp`).
    last_step: u64,
    soil: u16,
    tex: f32,
}

pub struct WheelTraces {
    strips: Vec<Strip>,
    owners: HashMap<Owner, usize>,
    /// Счётчик освобождений — часы `m_timeStamp`.
    clock: u64,
}

impl Default for WheelTraces {
    fn default() -> Self {
        WheelTraces { strips: vec![Strip::default(); STRIPS], owners: HashMap::new(), clock: 0 }
    }
}

impl WheelTraces {
    /// `IsSkiddingStarted`.
    pub fn started(&self, owner: Owner) -> bool {
        self.owners.contains_key(&owner)
    }

    /// `StartSkidding`: самая давно освобождённая свободная полоса (все заняты — последняя, из-под хозяина).
    pub fn start(&mut self, owner: Owner, soil: u16, step: u64) -> usize {
        let mut index = STRIPS - 1;
        let mut oldest = u64::MAX;
        for (i, s) in self.strips.iter().enumerate() {
            if !s.in_use && s.released < oldest {
                index = i;
                oldest = s.released;
            }
        }
        self.owners.insert(owner, index);
        let s = &mut self.strips[index];
        s.in_use = true;
        s.tex = 0.0;
        s.sections.clear();
        s.last_step = step;
        s.soil = soil;
        index
    }

    /// `EndSkidding`: полоса свободна; `smooth` — последнее сечение прозрачное (след тает).
    pub fn end(&mut self, owner: Owner, smooth: bool) {
        let Some(index) = self.owners.remove(&owner) else { return };
        self.clock += 1;
        let s = &mut self.strips[index];
        s.in_use = false;
        s.released = self.clock;
        if smooth {
            if let Some(last) = s.sections.last_mut() {
                last.alpha = 0;
            }
        }
    }

    /// `AddTrace`: сечение в точке `org` поперёк колеса (ось `axle` в мире, ширина `width` — по трети в каждую
    /// сторону), высота — точки касания. `smooth_start` — первое сечение прозрачное.
    #[allow(clippy::too_many_arguments)]
    pub fn add(&mut self, org: Vec3, axle: Vec3, width: f32, owner: Owner, soil: u16, smooth_start: bool, step: u64, min_dist: f32, opaque: u8) {
        let mut smooth_start = smooth_start;
        loop {
            let Some(&index) = self.owners.get(&owner) else { return };
            let s = &self.strips[index];
            if step.saturating_sub(s.last_step) > 1 || s.soil != soil {
                self.end(owner, true);
                return;
            }
            self.strips[index].last_step = step;
            let half = width * (1.0 / 3.0);
            let across = Vec3::new(axle.x * half, 0.0, axle.z * half);
            let quad = (org + across, org - across);
            let section = |alpha: u8, v: f32| Section { p1: quad.0, p2: quad.1, alpha, v };

            if self.strips[index].sections.len() >= SECTIONS - 1 {
                // Полоса полна: след идёт дальше новой, начатой последним сечением полной; это сечение — на следующем
                // круге.
                let (soil, last) = (self.strips[index].soil, self.strips[index].last[0]);
                self.end(owner, false);
                let fresh = self.start(owner, soil, step);
                let s = &mut self.strips[fresh];
                s.sections.push(Section { p1: last.0, p2: last.1, alpha: opaque, v: 0.0 });
                s.last[1] = s.last[0];
                s.last[0] = last;
                smooth_start = false;
                continue;
            }

            let s = &mut self.strips[index];
            if s.sections.len() <= 1 {
                s.sections.push(section(if smooth_start { 0 } else { opaque }, 0.0));
                s.last[1] = s.last[0];
                s.last[0] = quad;
                return;
            }
            let mid = |q: (Vec3, Vec3)| (q.0 + q.1) * 0.5;
            let here = mid(quad);
            // Текстура повторяется на каждую половину ширины колеса пройденного пути.
            s.tex += (mid(s.last[0]) - here).length() / half.max(0.001);
            if (mid(s.last[1]) - here).length_squared() <= min_dist * min_dist {
                // Слишком близко к предпоследнему: последнее сечение переезжает сюда.
                if let Some(last) = s.sections.last_mut() {
                    *last = section(opaque, s.tex);
                }
            } else {
                s.sections.push(section(opaque, s.tex));
                s.last[1] = s.last[0];
            }
            s.last[0] = quad;
            return;
        }
    }

    /// Полосы для рисования: почва (номер текстуры) и сечения; меньше двух сечений — нечего рисовать.
    pub fn strips(&self) -> impl Iterator<Item = (u16, &[Section])> {
        self.strips.iter().filter(|s| s.sections.len() >= 2).map(|s| (s.soil, s.sections.as_slice()))
    }
}
