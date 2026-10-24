//! Замер кадра для поиска фризов: сколько времени ушло на чтение с диска (модели, текстуры, системы частиц, звуки) —
//! такие загрузки посреди игры и дают одиночные долгие кадры, которые в средних за секунду не видны.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Что читается с диска.
#[derive(Clone, Copy)]
pub enum Disk {
    Model,
    Texture,
    Particles,
    Sound,
}

const KINDS: usize = 4;
const NAMES: [&str; KINDS] = ["модели", "текстуры", "частицы", "звуки"];

static NANOS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
static COUNT: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// Выполнить загрузку с диска, засчитав её время.
pub fn disk<T>(kind: Disk, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let out = f();
    NANOS[kind as usize].fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
    COUNT[kind as usize].fetch_add(1, Ordering::Relaxed);
    out
}

/// Загрузки с прошлого вызова: всего миллисекунд и строка «модели 2 (14.1 мс), частицы 3 (6.0 мс)»; счётчики обнуляются.
pub fn take() -> (f64, String) {
    let mut total = 0.0;
    let mut parts = Vec::new();
    for k in 0..KINDS {
        let ms = NANOS[k].swap(0, Ordering::Relaxed) as f64 / 1e6;
        let n = COUNT[k].swap(0, Ordering::Relaxed);
        if n > 0 {
            total += ms;
            parts.push(format!("{} {n} ({ms:.1} мс)", NAMES[k]));
        }
    }
    (total, parts.join(", "))
}
