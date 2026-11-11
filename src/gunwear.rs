//! Износ орудия снижает характеристики (решение пользователя 11.11.2026, №238; у оригинала орудие стреляет в полную
//! силу при любой прочности, кроме нуля — тогда молчит, `IsDurabilityEnoughForFiring`).
//!
//! Множитель `k = 0,5 + 0,5 · прочность/наибольшая` (вариант «мягко», выбор пользователя): у целого орудия 1, у почти
//! сломанного 0,5. Урон и скорострельность — × k, перезарядка — ÷ k, точность — × k (разброс пулемёта растёт к
//! наибольшему углу `MaxGroupingAngle`). Один расчёт на бой (`Drive::work_guns`) и окно сведений (`ui::iteminfo`).

/// Множитель износа по прочности `cur` из `max`; без прочности (`max` ≤ 0) — 1.
///
/// Недостача — в целых единицах ремонта мастерской (`garage::missing`, `lrintf` у `GarageWnd`): аффиксы дают дробную
/// наибольшую прочность (`advanced_gun` +10–15%: 27,4), а ремонт чинит целыми и недостачу меньше 0,5 не чинит
/// никогда — без этого починенное «27/27» оставалось изношенным (№245).
pub fn factor(cur: f32, max: f32) -> f32 {
    if max <= 0.0 {
        return 1.0;
    }
    let cur = max - (max - cur).round_ties_even();
    0.5 + 0.5 * (cur / max).clamp(0.0, 1.0)
}

/// Изношен ли (характеристики ниже, чем у целого).
pub fn worn(k: f32) -> bool {
    k < 1.0
}

/// Угол разброса при точности × k: точность — доля от наибольшего угла (`max − max · Accuracy/100`), значит
/// `max − (max − угол) · k`.
pub fn grouping_angle(angle: f32, max_angle: f32, k: f32) -> f32 {
    if angle >= max_angle {
        return angle;
    }
    max_angle - (max_angle - angle) * k
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factor_spans_half_to_one() {
        assert_eq!(factor(100.0, 100.0), 1.0);
        assert_eq!(factor(50.0, 100.0), 0.75);
        assert_eq!(factor(0.0, 100.0), 0.5);
        assert_eq!(factor(150.0, 100.0), 1.0);
        assert_eq!(factor(10.0, 0.0), 1.0);
        assert!(!worn(factor(100.0, 100.0)) && worn(factor(99.0, 100.0)));
    }

    /// №245: починенное мастерской орудие с дробной наибольшей прочностью (аффикс) — целое.
    #[test]
    fn workshop_repaired_gun_is_whole() {
        let max = 27.4;
        let mut cur = 13.0;
        // Ремонт мастерской — целыми единицами недостачи (`garage::missing`), не выше наибольшей.
        cur = (cur + ((max - cur) as f32).round_ties_even()).min(max);
        assert_eq!(cur, 27.0);
        assert!(!worn(factor(cur, max)));
        assert!(worn(factor(26.0, max)));
    }

    #[test]
    fn accuracy_scales_spread() {
        // Точность 80% при наибольшем угле 10°: угол 2°; у k = 0,5 — точность 40%, угол 6°.
        assert!((grouping_angle(2.0, 10.0, 0.5) - 6.0).abs() < 1e-5);
        assert_eq!(grouping_angle(2.0, 10.0, 1.0), 2.0);
        assert_eq!(grouping_angle(12.0, 10.0, 0.5), 12.0);
    }
}
