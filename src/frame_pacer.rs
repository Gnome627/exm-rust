//! Сроки начала кадров для ограничения FPS по часам, независимо от времени показа.

use std::time::{Duration, Instant};

// Оставляем циклу окна время доставить перерисовку после пробуждения таймера.
const REDRAW_LEAD: Duration = Duration::from_micros(1500);

#[derive(Default)]
pub struct FramePacer {
    next: Option<(u32, Instant)>,
}

impl FramePacer {
    fn deadline(&self, cap: Option<u32>) -> Option<Instant> {
        self.next.filter(|&(fps, _)| Some(fps) == cap).map(|(_, at)| at)
    }

    pub fn wake_at(&self, cap: Option<u32>) -> Option<Instant> {
        self.deadline(cap).and_then(|at| at.checked_sub(REDRAW_LEAD))
    }

    pub fn begin_frame(&mut self, cap: Option<u32>) -> Option<Instant> {
        let mut now = Instant::now();
        if let Some(at) = self.deadline(cap) {
            // Слишком ранняя перерисовка может прийти от самого окна (например, при смене размера).
            if at.saturating_duration_since(now) > REDRAW_LEAD {
                return None;
            }
            while now < at {
                std::hint::spin_loop();
                now = Instant::now();
            }
        }
        self.start(now, cap);
        Some(now)
    }

    /// Разрешает рисовать кадр и ставит срок следующего. Небольшая задержка доставки события
    /// окна не должна сдвигать расписание, а после долгого кадра начинаем новый отсчёт.
    fn start(&mut self, now: Instant, cap: Option<u32>) -> bool {
        let deadline = self.deadline(cap);
        if deadline.is_some_and(|at| now < at) {
            return false;
        }
        self.next = cap.map(|fps| {
            let period = Duration::from_secs_f64(1.0 / f64::from(fps));
            let anchor = deadline.filter(|&at| now - at <= period / 4).unwrap_or(now);
            (fps, anchor + period)
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_pacer_keeps_target_rate_with_redraw_delivery_delay() {
        let start = Instant::now();
        let cap = Some(144);
        let period = Duration::from_secs_f64(1.0 / 144.0);
        let delivery = Duration::from_micros(400);
        let mut pacer = FramePacer::default();
        assert!(pacer.start(start, cap));
        for frame in 1..=144 {
            let due = start + period * frame;
            assert_eq!(pacer.deadline(cap), Some(due));
            assert!(!pacer.start(due - delivery, cap));
            assert!(pacer.start(due + delivery, cap));
        }
    }

    #[test]
    fn frame_pacer_restarts_after_a_long_frame_or_a_cap_change() {
        let start = Instant::now();
        let mut pacer = FramePacer::default();
        assert!(pacer.start(start, Some(180)));
        let stalled = start + Duration::from_millis(35);
        assert!(pacer.start(stalled, Some(180)));
        assert!(!pacer.start(stalled, Some(180)));
        assert_eq!(pacer.deadline(Some(120)), None);
        assert!(pacer.start(stalled, Some(120)));
        assert_eq!(pacer.deadline(Some(120)), Some(stalled + Duration::from_secs_f64(1.0 / 120.0)));
        assert!(pacer.start(stalled, None));
        assert_eq!(pacer.deadline(Some(120)), None);
    }
}
