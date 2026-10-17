//! Статистика игрока (`server/statistic/`): менеджер `StatisticManager` и пять видов чисел. У каждой
//! статистики есть общая (`Global="1"`, имя как есть) и по карте (`Global="0"`, к имени приписано имя
//! карты) — обе пополняются вместе. Окно `StatsWnd` журнала показывает общие; сейв пишет все
//! (`<Statistics>` в `currentmap.xml`).

use crate::formats::xml::Element;
use std::collections::BTreeMap;

pub const REAL_TIME: &str = "RealTime";
pub const GAME_TIME: &str = "GameTime";
pub const PEOPLES_KILLED: &str = "PeoplesKilled";
pub const PATH_ELAPSED: &str = "PathElapsed";
pub const GDP: &str = "GDP";
pub const DEATH_COUNTER: &str = "DeathCounter";
pub const VEHICLE_KILLED: &str = "VehiclesKilled";
pub const SHELLS_EMITTED: &str = "ShellsEmitted";
pub const FAVORITE_GUN: &str = "FavoriteGun";
pub const HIT_RATIO: &str = "HitRatio";
pub const WARES: &str = "Wares";

/// Число статистики по её классу.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// `TimeStatistic`: миллисекунды.
    Time(i64),
    /// `FloatStatistic`.
    Float(f32),
    /// `IntStatistic`.
    Int(i32),
    /// `IntIntRatioStatistic`: числитель и знаменатель.
    Ratio(i32, i32),
    /// `FavoriteStringStatistic`: счётчики по строкам (`std::map` — по порядку строк).
    Favorite(BTreeMap<String, u32>),
}

impl Value {
    fn class(&self) -> &'static str {
        match self {
            Value::Time(_) => "TimeStatistic",
            Value::Float(_) => "FloatStatistic",
            Value::Int(_) => "IntStatistic",
            Value::Ratio(..) => "IntIntRatioStatistic",
            Value::Favorite(_) => "FavoriteStringStatistic",
        }
    }

    /// `Zero`.
    fn zero(&mut self) {
        *self = match self {
            Value::Time(_) => Value::Time(0),
            Value::Float(_) => Value::Float(0.0),
            Value::Int(_) => Value::Int(0),
            Value::Ratio(..) => Value::Ratio(0, 0),
            Value::Favorite(_) => Value::Favorite(BTreeMap::new()),
        };
    }

    /// `FavoriteStringStatistic::GetValue`: строка с наибольшим счётчиком (первая по порядку при равных).
    pub fn favorite(&self) -> Option<&str> {
        let Value::Favorite(m) = self else { return None };
        let mut best: (Option<&str>, u32) = (None, 0);
        for (k, &v) in m {
            if v > best.1 {
                best = (Some(k.as_str()), v);
            }
        }
        best.0
    }

    /// `IntIntRatioStatistic::GetValueAsAIParam`: проценты (без знаменателя — 100).
    pub fn ratio_percent(&self) -> f32 {
        match *self {
            Value::Ratio(n, d) if d != 0 => n as f32 * 100.0 / d as f32,
            _ => 100.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Statistic {
    pub value: Value,
    pub global: bool,
}

/// `StatisticManager`: статистики по имени.
#[derive(Clone, Debug, Default)]
pub struct Statistics {
    pub map: BTreeMap<String, Statistic>,
}

impl Statistics {
    /// `GetStatistic(name, className)`: заводит, если её нет; флаг общей ставится каждый раз, как у оригинала.
    fn get(&mut self, name: &str, empty: Value, global: bool) -> &mut Value {
        let s = self.map.entry(name.to_string()).or_insert(Statistic { value: empty, global });
        s.global = global;
        &mut s.value
    }

    /// Общая и по карте `level` разом (у оригинала — две строки в каждом месте пополнения).
    fn both(&mut self, name: &str, level: &str, empty: Value, f: impl Fn(&mut Value)) {
        f(self.get(name, empty.clone(), true));
        f(self.get(&format!("{name}{level}"), empty, false));
    }

    /// `TimeStatistic::IncreaseByMilliseconds`.
    pub fn add_time(&mut self, name: &str, level: &str, ms: i64) {
        self.both(name, level, Value::Time(0), |v| {
            if let Value::Time(t) = v {
                *t += ms;
            }
        });
    }

    /// `IntStatistic::Increase`.
    pub fn add_int(&mut self, name: &str, level: &str, d: i32) {
        self.both(name, level, Value::Int(0), |v| {
            if let Value::Int(i) = v {
                *i += d;
            }
        });
    }

    /// `FloatStatistic::Increase`.
    pub fn add_float(&mut self, name: &str, level: &str, d: f32) {
        self.both(name, level, Value::Float(0.0), |v| {
            if let Value::Float(f) = v {
                *f += d;
            }
        });
    }

    /// `IntIntRatioStatistic::IncreaseNumerator` / `IncreaseDenominator`.
    pub fn add_ratio(&mut self, name: &str, level: &str, numerator: i32, denominator: i32) {
        self.both(name, level, Value::Ratio(0, 0), |v| {
            if let Value::Ratio(n, d) = v {
                (*n, *d) = (*n + numerator, *d + denominator);
            }
        });
    }

    /// `FavoriteStringStatistic::Increase`.
    pub fn add_favorite(&mut self, name: &str, level: &str, key: &str) {
        self.both(name, level, Value::Favorite(BTreeMap::new()), |v| {
            if let Value::Favorite(m) = v {
                *m.entry(key.to_string()).or_insert(0) += 1;
            }
        });
    }

    /// Число статистики по карте, если есть (`VehiclesKilled<карта>` для ящика с грузом).
    pub fn level_int(&self, name: &str, level: &str) -> i32 {
        match self.map.get(&format!("{name}{level}")).map(|s| &s.value) {
            Some(Value::Int(i)) => *i,
            _ => 0,
        }
    }

    /// `ZeroStatisticsForLevel`: обнулить статистики карты (при выезде через локацию перехода).
    pub fn zero_level(&mut self, level: &str) {
        for name in [WARES, GAME_TIME, REAL_TIME, PEOPLES_KILLED, PATH_ELAPSED, GDP, DEATH_COUNTER, VEHICLE_KILLED, SHELLS_EMITTED, FAVORITE_GUN, HIT_RATIO] {
            if let Some(s) = self.map.get_mut(&format!("{name}{level}")) {
                s.value.zero();
            }
        }
    }

    /// `StatisticManager::SaveToXml`: узлы `Statistic` по порядку имён.
    pub fn save_xml(&self, n: &mut Element) {
        for (name, s) in &self.map {
            let e = n.add(Element::new("Statistic"));
            e.set("ClassName", s.value.class()).set("Name", name).set("Global", s.global as i32);
            match &s.value {
                Value::Time(ms) => {
                    e.set("Milliseconds", ms);
                }
                Value::Float(f) => {
                    e.set("Value", format!("{f:.3}"));
                }
                Value::Int(i) => {
                    e.set("Value", i);
                }
                Value::Ratio(num, den) => {
                    e.set("Numerator", num).set("Denominator", den);
                }
                Value::Favorite(m) => {
                    for (k, v) in m {
                        e.add(Element::new("Counter")).set("Name", k).set("Value", v);
                    }
                }
            }
        }
    }

    /// `StatisticManager::LoadFromXml`: всё заново из узлов `Statistic`.
    pub fn load_xml(n: &Element) -> Statistics {
        let mut out = Statistics::default();
        for e in n.children_named("Statistic") {
            let Some(name) = e.attr("Name") else { continue };
            let int = |k: &str| e.attr(k).and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(0);
            let value = match e.attr("ClassName").unwrap_or("") {
                "TimeStatistic" => Value::Time(int("Milliseconds")),
                "FloatStatistic" => Value::Float(e.attr_f32("Value").unwrap_or(0.0)),
                "IntStatistic" => Value::Int(int("Value") as i32),
                "IntIntRatioStatistic" => Value::Ratio(int("Numerator") as i32, int("Denominator") as i32),
                "FavoriteStringStatistic" => {
                    // Счётчик без числа берёт прежнее (переменная разбора у оригинала не сбрасывается).
                    let mut last = 0u32;
                    let mut m = BTreeMap::new();
                    for c in e.children_named("Counter") {
                        if let Some(v) = c.attr("Value").and_then(|v| v.trim().parse::<i64>().ok()).filter(|&v| v >= 0) {
                            last = v as u32;
                        }
                        m.insert(c.attr("Name").unwrap_or("").to_string(), last);
                    }
                    Value::Favorite(m)
                }
                _ => continue,
            };
            let global = e.attr("Global").is_some_and(|v| matches!(v.trim(), "1" | "true"));
            out.map.insert(name.to_string(), Statistic { value, global });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Общая и по карте пополняются вместе, обнуление карты не трогает общую, XML — туда и обратно.
    #[test]
    fn roundtrip() {
        let mut s = Statistics::default();
        s.add_time(GAME_TIME, "r1m1", 1500);
        s.add_int(VEHICLE_KILLED, "r1m1", 2);
        s.add_float(PATH_ELAPSED, "r1m1", 12.5);
        s.add_ratio(HIT_RATIO, "r1m1", 0, 4);
        s.add_ratio(HIT_RATIO, "r1m1", 1, 0);
        s.add_favorite(FAVORITE_GUN, "r1m1", "hornet01");
        s.add_favorite(FAVORITE_GUN, "r1m1", "hornet01");
        s.add_favorite(FAVORITE_GUN, "r1m1", "vector01");
        assert_eq!(s.map[HIT_RATIO].value.ratio_percent(), 25.0);
        assert_eq!(s.map[FAVORITE_GUN].value.favorite(), Some("hornet01"));
        assert_eq!(s.level_int(VEHICLE_KILLED, "r1m1"), 2);
        s.zero_level("r1m1");
        assert_eq!(s.level_int(VEHICLE_KILLED, "r1m1"), 0);
        assert_eq!(s.map[VEHICLE_KILLED].value, Value::Int(2));
        let mut n = Element::new("Statistics");
        s.save_xml(&mut n);
        let back = Statistics::load_xml(&n);
        assert_eq!(back.map, s.map);
    }
}
