//! Личные триггеры сетевой игры (№282, issue #114, решение пользователя 17.11.2026). В сети сюжет идёт у хоста, у гостя
//! триггеры карты молчат (`Script::muted`), а событие локации от машины гостя хост выполняет «от его лица» (`acting`).
//! Но бывают триггеры, чьё состояние у каждого игрока своё: Пешт r1m3 — город-мост, на каком берегу игрок, помнит
//! глобальная переменная `globalEnterToPesht`, переезд стоит денег игрока, а выезд — облёт и перенос его машины. Такие
//! триггеры и их переменные перечислены в файле `exm_net/personal_triggers.xml` (не в коде — его правят моды); нет файла
//! — при первой сетевой игре пишется стандартный (`DEFAULT`). Личный триггер:
//! - у гостя выполняется у него самого, а итог сюжета хоста (`worldsync`) не трогает ни его ход, ни личные переменные;
//! - у хоста и у гостя срабатывает только от своей машины, а не от чужой (`acting`);
//! - начатая им катсцена — своя: хост её гостям не шлёт и их машины не прячет, гость её не глушит (`Cinematic::personal`).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

/// Имя файла в `exm_net/`.
pub const FILE: &str = "personal_triggers.xml";

/// Стандартный файл: Пешт r1m3.
pub const DEFAULT: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!--
  Личные триггеры сетевой игры Ex Machina on Rust (exm-rust).
  В сети сюжет ведёт хост; у гостей триггеры карты не выполняются, а их итог приходит от хоста.
  Триггеры из этого списка у каждого игрока свои: гость выполняет их сам, и от чужой машины они не срабатывают.
  Var — переменная, которую итог хоста у гостя не перезаписывает (глобальные SetVar/GetVar скриптов — переменные
  триггера GlobalVar; переменная с этим именем у любого триггера карты).
  Файл можно править (моды); удалённый файл пишется заново при запуске сетевой игры.
-->
<PersonalTriggers>
	<Map Name="r1m3">
		<!-- Пешт — город-мост: переезжает, решает и платит каждый игрок сам. -->
		<Trigger Name="tr_PeshtTrue" />
		<Trigger Name="tr_PeshtFalse" />
		<Trigger Name="tr_LeavePesht" />
		<Trigger Name="tr_RolikAndPosLeavePesht" />
		<Trigger Name="tr_RolikAndPosLeavePesht_true" />
		<Trigger Name="tr_RolikAndPosLeavePesht_false" />
		<Var Name="globalEnterToPesht" />
	</Map>
</PersonalTriggers>
"#;

/// Личное одной карты.
#[derive(Default, Debug, Clone)]
pub struct Rules {
    pub triggers: HashSet<String>,
    pub vars: HashSet<String>,
}

/// Личное по картам (имя карты — в нижнем регистре).
#[derive(Default, Debug)]
pub struct Personal {
    maps: HashMap<String, Rules>,
}

impl Personal {
    pub fn parse(text: &str) -> Personal {
        let mut out = Personal::default();
        let Ok(doc) = crate::formats::xml::parse(text) else { return out };
        for m in doc.children_named("Map") {
            let Some(map) = m.attr("Name").map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty()) else { continue };
            let rules = out.maps.entry(map).or_default();
            let names = |tag: &str| m.children_named(tag).filter_map(|t| t.attr("Name")).map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect::<Vec<_>>();
            rules.triggers.extend(names("Trigger"));
            rules.vars.extend(names("Var"));
        }
        out
    }

    /// Личное карты `map` (пусто — нет).
    pub fn map(&self, map: &str) -> Option<&Rules> {
        self.maps.get(&map.to_ascii_lowercase())
    }

    pub fn trigger(&self, map: &str, name: &str) -> bool {
        self.map(map).is_some_and(|r| r.triggers.contains(name))
    }
}

/// Файл в `exm_net/` под корнем игры — один раз за запуск; нет файла — пишется стандартный.
pub fn get(root: &Path) -> &'static Personal {
    static P: OnceLock<Personal> = OnceLock::new();
    P.get_or_init(|| {
        let path = crate::netsave::dir(root).join(FILE);
        match std::fs::read(&path) {
            Ok(bytes) => Personal::parse(&String::from_utf8_lossy(&bytes)),
            Err(_) => {
                let _ = std::fs::create_dir_all(crate::netsave::dir(root));
                if !cfg!(test) {
                    match std::fs::write(&path, DEFAULT) {
                        Ok(()) => println!("сеть: личные триггеры — записан стандартный {}", path.display()),
                        Err(e) => eprintln!("сеть: не записать {}: {e}", path.display()),
                    }
                }
                Personal::parse(DEFAULT)
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Стандартный файл разбирается: Пешт r1m3 — шесть триггеров и переменная берега; имя карты — без учёта регистра.
    #[test]
    fn default_file_lists_pesht() {
        let p = Personal::parse(DEFAULT);
        let r = p.map("R1M3").expect("r1m3");
        assert_eq!(r.triggers.len(), 6);
        assert!(p.trigger("r1m3", "tr_LeavePesht"));
        assert!(!p.trigger("r1m3", "GlobalVar"));
        assert!(r.vars.contains("globalEnterToPesht"));
        assert!(p.map("r1m1").is_none());
    }
}
