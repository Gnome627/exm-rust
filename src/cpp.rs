//! Числа так, как их считает C++ оригинала, — без паник Rust на данных модов (№328).
//!
//! `f32::clamp`/`Ord::clamp` паникуют при `нижняя > верхняя` (и `f32::clamp` — при NaN в границе), а у оригинала такой
//! случай — обычное число: границы из прототипов, конфига, моделей и систем частиц моды задают любыми. Где граница
//! берётся из данных, ограничивать этими функциями, а не `clamp` Rust.

/// `std::clamp(v, lo, hi)` (MSVC): `v < lo ? lo : (hi < v ? hi : v)` — при `lo > hi` значение ниже `lo` даёт `lo`,
/// выше — `hi`; NaN проходит как есть.
pub fn clamp<T: PartialOrd>(v: T, lo: T, hi: T) -> T {
    if v < lo {
        lo
    } else if hi < v {
        hi
    } else {
        v
    }
}

/// Ручная пара проверок оригинала `if (v < lo) v = lo; if (v > hi) v = hi;` (спидометр, дальность камеры): при
/// `lo > hi` побеждает верхняя.
pub fn limit<T: PartialOrd>(v: T, lo: T, hi: T) -> T {
    let v = if v < lo { lo } else { v };
    if v > hi {
        hi
    } else {
        v
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn inverted_bounds_do_not_panic() {
        assert_eq!(super::clamp(5.0, 0.0, -12.21), -12.21);
        assert_eq!(super::clamp(-1.0, 0.0, -12.21), 0.0);
        assert_eq!(super::limit(-1.0, 0.0, -12.21), -12.21);
        assert_eq!(super::clamp(3, 0, -1), -1);
        assert!(super::clamp(f32::NAN, 0.0, 1.0).is_nan());
        assert_eq!(super::clamp(f32::NAN.max(2.0), 0.0, 1.0), 1.0);
        assert_eq!(super::clamp(0.5, 0.0, 1.0), 0.5);
        assert_eq!(super::limit(0.5, 0.0, 1.0), 0.5);
    }
}
