//! Установка игры: корень с папкой `data` и общие реестры, не зависящие от карты.

use crate::formats::xml;
use crate::physics::Gravity;
use anyhow::{bail, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Game {
    /// Папка, в которой лежит `data`.
    pub root: PathBuf,
    /// id модели (в нижнем регистре) -> путь к `.gam` от корня игры.
    models: HashMap<String, String>,
    /// Скин и конфигурация, которые модели задаёт действие (`<action name skin cfg>` в `animmodels.xml`,
    /// `DynamicModel::m_effects[action].skinNum/cfgNum`; -1 — не задаёт).
    looks: HashMap<String, Vec<(usize, i32, i32)>>,
    /// Число скинов модели (`AnimatedModel::GetNumSkins`): файл читается один раз.
    skin_counts: std::sync::Mutex<HashMap<String, usize>>,
    /// Имя прототипа (как в данных) -> его описание из `gamedata/gameobjects`. Оригинал ищет имя с учётом
    /// регистра (`m_prototypeNamesToIds` — `map<CStr>`): машина `Tank01` и пушка `tank01` — разные прототипы.
    prototypes: HashMap<String, xml::Element>,
    /// Запасной путь: имя в нижнем регистре -> имя из данных (первое по загрузке), если точного нет — ссылки
    /// данных и скриптов с другим регистром, которые движок понимал раньше.
    lower_names: HashMap<String, String>,
    /// Имена прототипов (как в данных) по их номерам: в порядке загрузки из `gameobjects.xml`
    /// с вложенными по `<Folder File=…>` (`PrototypeManager::_LoadFromFolder`).
    order: Vec<String>,
    /// Номер по имени; ключи — имена из данных и (запасной путь) их нижний регистр.
    order_ids: HashMap<String, usize>,
    /// Имя общей текстуры (в нижнем регистре) -> путь от корня игры, из `ModelTextures.xml`.
    textures: HashMap<String, String>,
    relations: Relations,
    /// Уровни сложности из `globalproperties.xml` и выбранный.
    pub difficulty: Difficulty,
    original_gravity: AtomicBool,
    /// `DeathProperties` из `globalproperties.xml`: как разлетается убитая машина.
    pub death: DeathProps,
    /// `Articles DefaultRegenerationTime` из `globalproperties.xml`: период пополнения товара города.
    pub article_period: f32,
    /// Настройки движка из `data/config.cfg` (`ai_clash_coeff` и прочие).
    config: HashMap<String, String>,
}

/// Взрывная волна (прототип класса `BlastWave`): радиус шара и сила толчка и урона в центре.
#[derive(Clone, Copy)]
pub struct Blast {
    pub radius: f32,
    pub force: f32,
    pub damage: f32,
    /// Номер прототипа волны (`Effect` — её эффект).
    pub proto: Option<usize>,
}

impl Blast {
    /// Во сколько раз волна слабее на расстоянии `dist`: до десятой доли на краю радиуса.
    fn damping(&self, dist: f32) -> f32 {
        (dist / self.radius * -2.3).exp()
    }

    pub fn damage_at(&self, dist: f32) -> f32 {
        self.damping(dist) * self.damage
    }

    /// Толчок спадает так же, но уже в центре он вдвое слабее записанного.
    pub fn force_at(&self, dist: f32) -> f32 {
        ((dist * -2.3 - self.radius * 0.69) / self.radius).exp() * self.force
    }
}

/// Настройки `data/config.cfg`: имя (строчными) → значение без кавычек. Файл в cp1251, как все
/// данные игры (имя профиля бывает русским).
pub fn read_config(root: &std::path::Path) -> HashMap<String, String> {
    let mut config = HashMap::new();
    if let Ok(bytes) = std::fs::read(root.join("data/config.cfg")) {
        for line in encoding_rs::WINDOWS_1251.decode(&bytes).0.lines() {
            if let Some((name, value)) = line.split_once('=') {
                config.insert(name.trim().to_ascii_lowercase(), value.trim().trim_matches('"').to_string());
            }
        }
    }
    config
}

impl Game {
    pub fn gravity(&self) -> Gravity {
        if self.original_gravity.load(Ordering::Relaxed) { Gravity::Original } else { Gravity::ComRem }
    }

    pub fn set_gravity(&self, gravity: Gravity) {
        self.original_gravity.store(gravity == Gravity::Original, Ordering::Relaxed);
    }

    /// Найти корень: явный путь, иначе текущая папка и папка exe с их родителями.
    pub fn locate(explicit: Option<&Path>) -> Result<PathBuf> {
        let mut starts: Vec<PathBuf> = Vec::new();
        if let Some(p) = explicit {
            starts.push(p.to_path_buf());
        } else {
            starts.extend(std::env::current_dir().ok());
            starts.extend(std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)));
        }
        for start in &starts {
            for dir in start.ancestors() {
                if dir.join("data/maps").is_dir() {
                    return Ok(dir.to_path_buf());
                }
            }
        }
        bail!("не найдена папка игры (нужна data/maps); укажите её через --game <путь>")
    }

    pub fn open(root: PathBuf) -> Result<Self> {
        let mut models = HashMap::new();
        let mut looks = HashMap::new();
        let registry = xml::load(&root.join("data/models/animmodels.xml"))?;
        for m in registry.children_named("model") {
            if let (Some(id), Some(file)) = (m.attr("id"), m.attr("file")) {
                // Повтор id: движок берёт первую запись.
                let id = id.to_ascii_lowercase();
                if models.contains_key(&id) {
                    continue;
                }
                models.insert(id.clone(), file.to_string());
                let num = |a: &xml::Element, k: &str| a.attr(k).and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(-1);
                let acts: Vec<(usize, i32, i32)> = m
                    .children_named("action")
                    .filter_map(|a| Some((crate::anim::ACTIONS.iter().position(|&n| Some(n) == a.attr("name"))?, num(a, "skin"), num(a, "cfg"))))
                    .filter(|&(_, s, c)| s >= 0 || c >= 0)
                    .collect();
                if !acts.is_empty() {
                    looks.insert(id, acts);
                }
            }
        }

        // Прототипы — только из файлов, до которых `gameobjects.xml` доходит по `<Folder File>`
        // (`PrototypeManager::_LoadFromFolder`): лишние xml в папке (остатки снятого мода — `masteryguns.xml`
        // Upgrade 2.0 без своих моделей) оригинал не видит. Иначе генератор банд брал такие орудия, а машина
        // собиралась без них. Без `gameobjects.xml` — все xml папки.
        let mut prototypes = HashMap::new();
        let mut files = Vec::new();
        gameobject_files(&root.join("data/gamedata/gameobjects/gameobjects.xml"), &mut files);
        if files.is_empty() {
            if let Ok(dir) = std::fs::read_dir(root.join("data/gamedata/gameobjects")) {
                files = dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml"))).collect();
            }
        }
        for path in &files {
            match xml::load(path) {
                Ok(doc) => collect_prototypes(&doc, &mut prototypes),
                Err(e) => eprintln!("{}: {e:#}", path.display()),
            }
        }
        let mut order = Vec::new();
        prototype_order(&root.join("data/gamedata/gameobjects/gameobjects.xml"), &mut order);
        // Общие текстуры лежат не рядом с моделью, а по адресу из этого списка; повтор имени
        // перекрывает предыдущую запись.
        let mut textures = HashMap::new();
        if let Ok(doc) = xml::load(&root.join("data/models/modeltextures.xml")) {
            for f in doc.children_named("file") {
                if let (Some(name), Some(path)) = (f.attr("name"), f.attr("path")) {
                    textures.insert(name.to_ascii_lowercase(), path.to_string());
                }
            }
        }
        let relations = Relations::load(&root.join("data/gamedata/relationship.xml"));
        let difficulty = Difficulty::load(&root.join("data/gamedata/globalproperties.xml"));
        let death = DeathProps::load(&root.join("data/gamedata/globalproperties.xml"));
        let article_period = xml::load(&root.join("data/gamedata/globalproperties.xml"))
            .ok()
            .and_then(|d| d.child("Articles").and_then(|a| a.attr("DefaultRegenerationTime")).and_then(|v| v.trim().parse().ok()))
            .unwrap_or(100.0);
        let config = read_config(&root);
        // Раскладка интерфейса — оригинала или HD CR (#96).
        crate::ui::layout::choose(&config);
        let mut order_ids: HashMap<String, usize> = order.iter().enumerate().map(|(i, n)| (n.clone(), i)).collect();
        for (i, n) in order.iter().enumerate() {
            order_ids.entry(n.to_ascii_lowercase()).or_insert(i);
        }
        let mut lower_names = HashMap::new();
        for n in &order {
            lower_names.entry(n.to_ascii_lowercase()).or_insert_with(|| n.clone());
        }
        let mut rest: Vec<&String> = prototypes.keys().collect();
        rest.sort();
        for n in rest {
            lower_names.entry(n.to_ascii_lowercase()).or_insert_with(|| n.clone());
        }
        Ok(Self { root, models, looks, skin_counts: Default::default(), prototypes, lower_names, order, order_ids, textures, relations, difficulty, original_gravity: AtomicBool::new(false), death, article_period, config })
    }

    /// Путь из данных игры (`data\models\x.gam`) в путь на диске.
    pub fn resolve(&self, game_path: &str) -> PathBuf {
        self.root.join(game_path.replace('\\', "/"))
    }

    /// Все модели `animmodels.xml`: id и файл.
    pub fn model_files(&self) -> Vec<(String, PathBuf)> {
        self.models.iter().map(|(k, f)| (k.clone(), self.resolve(f))).collect()
    }

    /// Скин и конфигурация, которые модели задаёт действие (-1 — не задаёт); последняя запись действия побеждает.
    pub fn action_look(&self, id: &str, action: usize) -> (i32, i32) {
        let mut out = (-1, -1);
        for &(a, s, c) in self.looks.get(&id.to_ascii_lowercase()).map_or(&[][..], |v| v.as_slice()) {
            if a == action {
                out = (if s >= 0 { s } else { out.0 }, if c >= 0 { c } else { out.1 });
            }
        }
        out
    }

    /// Число скинов модели; нет модели — 0.
    pub fn skin_count(&self, id: &str) -> usize {
        let id = id.to_ascii_lowercase();
        if let Some(&n) = self.skin_counts.lock().unwrap().get(&id) {
            return n;
        }
        let n = self.model_file(&id).and_then(|p| crate::formats::gam::Model::load(&p).ok()).map_or(0, |m| m.skins.len());
        self.skin_counts.lock().unwrap().insert(id, n);
        n
    }

    /// Скин остова модели из `skins` (`AnimatedModel::GetWreckSkin`): всегда последний скин модели (решение
    /// пользователя 18.10.2026, а не скин действия `DEATH1`, как у retruxxextra) — так у колеса может быть два
    /// скина, а у кабины для раскраски сколько угодно.
    pub fn wreck_skin(&self, _id: &str, skins: usize) -> usize {
        skins.saturating_sub(1)
    }

    pub fn model_file(&self, id: &str) -> Option<PathBuf> {
        if let Some(f) = self.models.get(&id.to_ascii_lowercase()) {
            return Some(self.resolve(f));
        }
        // Имя — путь к файлу модели (`<Model Name>` систем частиц `ModelPS`: гильзы `data\models\ammo\*.gam`, №315):
        // оригинал грузит его `AnimatedModel::Load(m_PartsModelName)` прямо по пути, без `animmodels.xml`.
        let path = id.trim();
        if path.to_ascii_lowercase().ends_with(".gam") {
            let file = self.resolve(path);
            if file.is_file() {
                return Some(file);
            }
        }
        None
    }

    /// Где лежит текстура модели: по общему списку, иначе рядом с файлом модели.
    pub fn texture_path(&self, model_dir: &Path, file: &str) -> PathBuf {
        match self.textures.get(&file.to_ascii_lowercase()) {
            Some(path) => self.resolve(path),
            None => model_dir.join(file),
        }
    }

    /// Номер прототипа (`GetPrototypeId`) и прототипы по номерам.
    pub fn prototype_id(&self, name: &str) -> Option<usize> {
        self.order_ids.get(name).or_else(|| self.order_ids.get(&name.to_ascii_lowercase())).copied()
    }

    pub fn prototype_order(&self) -> &[String] {
        &self.order
    }

    pub fn prototype(&self, name: &str) -> Option<&xml::Element> {
        self.prototypes.get(name).or_else(|| self.prototypes.get(self.lower_names.get(&name.to_ascii_lowercase())?))
    }

    /// Прототип и его предки по `ParentPrototype`, от самого прототипа к корню.
    pub fn prototype_chain(&self, name: &str) -> Vec<&xml::Element> {
        let mut chain = Vec::new();
        let mut current = self.prototype(name);
        while let Some(proto) = current {
            if chain.len() >= 16 {
                break; // цикл в данных
            }
            chain.push(proto);
            current = proto.attr("ParentPrototype").and_then(|p| self.prototype(p));
        }
        chain
    }

    /// Атрибут прототипа с наследованием: свой, иначе ближайшего предка.
    pub fn prototype_attr(&self, name: &str, attr: &str) -> Option<&str> {
        self.prototype_chain(name).into_iter().find_map(|p| p.attr(attr))
    }

    pub fn prototype_f32(&self, name: &str, attr: &str) -> Option<f32> {
        self.prototype_attr(name, attr)?.trim().parse().ok()
    }

    /// Таблица отношений группировок из файла: бой и скрипты работают с её копией
    /// (`SharedRelations`), которая меняется по ходу игры.
    pub fn relations(&self) -> &Relations {
        &self.relations
    }

    /// Строка из `config.cfg`, если она там есть.
    pub fn config_str(&self, name: &str) -> Option<&str> {
        self.config.get(&name.to_ascii_lowercase()).map(String::as_str)
    }

    /// Переменная `config.cfg` на ходу (консоль: `/имя значение`); кто читает её при каждом обращении, видит сразу.
    pub fn set_config(&mut self, name: &str, value: &str) {
        self.config.insert(name.to_ascii_lowercase(), value.to_string());
    }

    /// Число из `config.cfg`; `default` — значение, зашитое в оригинал.
    pub fn config_f32(&self, name: &str, default: f32) -> f32 {
        // Числа там бывают и в записи C: `2.f`.
        self.config.get(&name.to_ascii_lowercase()).and_then(|v| v.trim().trim_end_matches(['f', 'F']).parse().ok()).unwrap_or(default)
    }

    /// Первая карта новой игры (`firstLevel`).
    pub fn first_level(&self) -> String {
        self.config_str("firstLevel").filter(|v| !v.is_empty()).unwrap_or("r1m1").to_string()
    }

    /// Взрывная волна по имени прототипа.
    pub fn blast(&self, prototype: &str) -> Option<Blast> {
        self.prototype(prototype)?;
        Some(Blast {
            radius: self.prototype_f32(prototype, "Radius").filter(|r| *r > 0.0)?,
            force: self.prototype_f32(prototype, "WaveForceIntensity").unwrap_or(0.0),
            damage: self.prototype_f32(prototype, "WaveDamageIntensity").unwrap_or(0.0),
            proto: self.prototype_id(prototype),
        })
    }

    /// Имена всех прототипов.
    pub fn prototype_names(&self) -> impl Iterator<Item = &str> {
        self.prototypes.values().filter_map(|p| p.attr("Name"))
    }

    pub fn prototype_model(&self, prototype: &str) -> Option<&str> {
        self.prototype_attr(prototype, "ModelFile").filter(|m| !m.is_empty())
    }
}

/// Отношение между группировками, как `eTolerance` оригинала.
pub const ENEMY: u8 = 1;
pub const NEUTRAL: u8 = 2;
pub const ALLY: u8 = 3;
pub const OWN: u8 = 4;

/// Таблица отношений из `relationship.xml` (`Relationship` оригинала): у каждой пары группировок —
/// дробное число от 0 до 3, которое меняется по ходу игры (скрипты, урон от игрока); «враг»,
/// «нейтрал», «союзник» — ближайшая к нему ступень. Пара без записи — по умолчанию
/// (`DefaultTolerance`, в игре это «враг»). Нетронутая таблица из файла хранится рядом.
#[derive(Clone, Default)]
pub struct Relations {
    min: i32,
    max: i32,
    default: u8,
    table: HashMap<(i32, i32), f32>,
    pristine: HashMap<(i32, i32), f32>,
    /// Группировка игрока, чьи двойники — `aliases`.
    base: i32,
    /// Сеть, у хоста: двойники игрока — группировки машин других игроков (#115).
    aliases: Vec<Alias>,
}

/// Первый номер группировки-двойника — выше любых номеров данных (у `relationship.xml` CR — 1000…1200).
pub const NET_ALIAS: i32 = 900_000;

/// Личные отношения игрока сети (#115, решение пользователя 18.11.2026): у хоста машина другого игрока — своя
/// группировка-двойник группировки игрока. Отношение к ней — как к игроку, кроме личных отклонений `values`
/// (группировка → число), которые даёт только этот игрок: свой урон (`DecToleranceWhenDamageFromPlayerInflicted`) и
/// своё поручение на мир. Сюжет (скрипты) меняет отношение к игроку у всех (`set_story`, `inc_story`); игроки друг к
/// другу и к игроку — свои. Без двойников (одиночная игра, гость) таблица — прежняя.
#[derive(Clone, Default)]
pub struct Alias {
    pub id: String,
    pub belong: i32,
    pub values: HashMap<i32, f32>,
    /// Отклонения пришли от самого игрока (из его сейва): дальше их ведёт хост.
    pub seeded: bool,
}

/// Общая для боя и скриптов таблица отношений: её меняют и те, и другие.
pub type SharedRelations = std::rc::Rc<std::cell::RefCell<Relations>>;

impl Relations {
    fn in_range(&self, a: i32, b: i32) -> bool {
        a >= self.min && a <= self.max && b >= self.min && b <= self.max
    }

    /// Число отношения `a` к `b` (`GetTolerance`): своим — 4.
    pub fn value(&self, a: i32, b: i32) -> f32 {
        self.alias_value(a, b).unwrap_or_else(|| self.value_in(&self.table, a, b))
    }

    fn alias_index(&self, b: i32) -> Option<usize> {
        if b < NET_ALIAS {
            return None;
        }
        self.aliases.iter().position(|a| a.belong == b)
    }

    /// Игрок или его двойник.
    fn is_player(&self, b: i32) -> bool {
        !self.aliases.is_empty() && (b == self.base || self.alias_index(b).is_some())
    }

    /// Пара с двойником: номер двойника и другая сторона.
    fn alias_pair(&self, a: i32, b: i32) -> Option<(usize, i32)> {
        self.alias_index(a).map(|i| (i, b)).or_else(|| self.alias_index(b).map(|i| (i, a)))
    }

    /// Число отношения для пары с двойником: к игрокам — свои, к прочим — личное отклонение или как к игроку.
    fn alias_value(&self, a: i32, b: i32) -> Option<f32> {
        let (i, other) = self.alias_pair(a, b)?;
        if a == b || self.is_player(other) {
            return Some(OWN as f32);
        }
        Some(self.aliases[i].values.get(&other).copied().unwrap_or_else(|| self.value_in(&self.table, self.base, other)))
    }

    /// Двойник игрока `id` (группировка игрока — `base`), новый — со следующим номером.
    pub fn alias_of(&mut self, id: &str, base: i32) -> i32 {
        self.base = base;
        if let Some(a) = self.aliases.iter().find(|a| a.id == id) {
            return a.belong;
        }
        let belong = NET_ALIAS + self.aliases.len() as i32 + 1;
        self.aliases.push(Alias { id: id.to_string(), belong, ..Default::default() });
        belong
    }

    /// Личные отклонения игрока `id` из его сейва — только первый раз за мир хоста: дальше их ведёт хост.
    pub fn seed(&mut self, id: &str, base: i32, values: HashMap<i32, f32>) -> bool {
        let belong = self.alias_of(id, base);
        let i = self.alias_index(belong).unwrap();
        if self.aliases[i].seeded {
            return false;
        }
        let in_range = |b: &i32| *b >= self.min && *b <= self.max && *b != base;
        self.aliases[i].values = values.into_iter().filter(|(b, _)| in_range(b)).collect();
        self.aliases[i].seeded = true;
        true
    }

    pub fn aliases(&self) -> &[Alias] {
        &self.aliases
    }

    /// Гость: свои личные отклонения (их ведёт хост) поверх таблицы хоста — в отношения к своей группировке `base`.
    pub fn overlay(&mut self, base: i32, values: &HashMap<i32, f32>) {
        for (&b, &v) in values {
            self.put(b, base, v);
        }
    }

    /// Отношение к игроку меняется у него одного: двойники без своего отклонения запоминают прежнее.
    fn freeze_aliases(&mut self, a: i32, b: i32) {
        if self.aliases.is_empty() {
            return;
        }
        let other = if a == self.base { b } else if b == self.base { a } else { return };
        let was = self.value_in(&self.table, self.base, other);
        for al in &mut self.aliases {
            al.values.entry(other).or_insert(was);
        }
    }

    /// Другая сторона пары с игроком (не двойником), если в паре он есть.
    fn base_other(&self, a: i32, b: i32) -> Option<i32> {
        if self.aliases.is_empty() || a == b {
            return None;
        }
        if a == self.base { Some(b) } else if b == self.base { Some(a) } else { None }
    }

    fn value_in(&self, table: &HashMap<(i32, i32), f32>, a: i32, b: i32) -> f32 {
        if a == b {
            return OWN as f32;
        }
        if !self.in_range(a, b) {
            return self.default as f32;
        }
        table.get(&(a, b)).copied().unwrap_or(self.default as f32)
    }

    /// Ступень, ближайшая к числу (`CheckTolerance`); при равенстве — та, что по умолчанию или раньше.
    fn step(&self, value: f32) -> u8 {
        let mut best = self.default;
        let mut min = (value - self.default as f32).abs();
        for t in [ENEMY, NEUTRAL, ALLY, OWN] {
            if min > (value - t as f32).abs() {
                (best, min) = (t, (value - t as f32).abs());
            }
        }
        best
    }

    /// Отношение группировки `a` к группировке `b` (`Relationship::CheckTolerance` оригинала).
    pub fn tolerance(&self, a: i32, b: i32) -> u8 {
        if a == b {
            return OWN;
        }
        if let Some(v) = self.alias_value(a, b) {
            return if v >= OWN as f32 { OWN } else { self.step(v) };
        }
        if !self.in_range(a, b) {
            return self.default;
        }
        self.step(self.value(a, b))
    }

    /// Отношение по нетронутой таблице из файла (`CheckDefaultTolerance`).
    pub fn default_tolerance(&self, a: i32, b: i32) -> u8 {
        let base = |x: i32| if self.alias_index(x).is_some() { self.base } else { x };
        let (a, b) = (base(a), base(b));
        if a == b {
            return OWN;
        }
        if !self.in_range(a, b) {
            return self.default;
        }
        self.step(self.value_in(&self.pristine, a, b))
    }

    /// Ячейки таблицы как есть: таблица симметрична, пишутся обе.
    fn put(&mut self, a: i32, b: i32, value: f32) {
        if a != b && self.in_range(a, b) {
            self.table.insert((a, b), value);
            self.table.insert((b, a), value);
        }
    }

    /// Задать отношение (`SetTolerance`) — личное: к двойнику — его отклонение, к игроку — только ему (у двойников
    /// остаётся прежнее).
    pub fn set(&mut self, a: i32, b: i32, value: f32) {
        if let Some((i, other)) = self.alias_pair(a, b) {
            if a != b && !self.is_player(other) && other >= self.min && other <= self.max {
                self.aliases[i].values.insert(other, value);
            }
            return;
        }
        self.freeze_aliases(a, b);
        self.put(a, b, value);
    }

    /// Сдвинуть отношение (`IncTolerance`), не выходя из 0…3 — личное, как `set`.
    pub fn inc(&mut self, a: i32, b: i32, delta: f32) {
        if a != b && (self.alias_pair(a, b).is_some() || self.in_range(a, b)) {
            let v = (self.value(a, b) + delta).clamp(0.0, 3.0);
            self.set(a, b, v);
        }
    }

    /// Сюжет (`SetTolerance` скриптов): отношение к игроку — у всех игроков сети, их отклонения от него снимаются.
    pub fn set_story(&mut self, a: i32, b: i32, value: f32) {
        if self.alias_pair(a, b).is_some() {
            self.set(a, b, value);
            return;
        }
        if let Some(other) = self.base_other(a, b) {
            for al in &mut self.aliases {
                al.values.remove(&other);
            }
        }
        self.put(a, b, value);
    }

    /// Сюжет (`IncTolerance` скриптов): сдвиг отношения к игроку — у всех игроков сети, с их отклонениями.
    pub fn inc_story(&mut self, a: i32, b: i32, delta: f32) {
        if self.alias_pair(a, b).is_some() {
            self.inc(a, b, delta);
            return;
        }
        if let Some(other) = self.base_other(a, b) {
            for al in &mut self.aliases {
                if let Some(v) = al.values.get_mut(&other) {
                    *v = (*v + delta).clamp(0.0, 3.0);
                }
            }
        }
        if a != b && self.in_range(a, b) {
            let v = (self.value_in(&self.table, a, b) + delta).clamp(0.0, 3.0);
            self.put(a, b, v);
        }
    }

    /// `Relationship::SaveToXML` полного сейва (`_SaveFormat1`): точные числа верхнего треугольника, кроме
    /// равных отношению по умолчанию.
    pub fn save_xml(&self) -> xml::Element {
        let mut r = xml::Element::new("relationship");
        let name = ["enemy", "neutral", "ally", "own"].get(self.default as usize).copied().unwrap_or("enemy");
        r.set("MinPlayerID", self.min).set("MaxPlayerID", self.max).set("DefaultTolerance", name).set("FormatType", 1);
        // Пределы бывают «до бесконечности» (нет файла) — тогда только записанные пары.
        let mut ids: Vec<i32> = self.table.keys().flat_map(|&(a, b)| [a, b]).collect();
        ids.sort();
        ids.dedup();
        for (i, &a) in ids.iter().enumerate() {
            let mut node = xml::Element::new("Belong");
            node.set("id", a);
            for &b in &ids[i + 1..] {
                let v = self.value(a, b);
                if (v - self.default as f32).abs() > 0.001 {
                    node.add(xml::Element::new("Belong")).set("id", b).set("tolerance", format!("{v:.3}"));
                }
            }
            if !node.children.is_empty() {
                r.children.push(node);
            }
        }
        r
    }

    /// `Relationship::LoadFromXML` сейва (`_LoadFormat1`): пары с точными числами поверх таблицы по
    /// умолчанию.
    pub fn load_format1(&mut self, e: &xml::Element) {
        self.table.clear();
        for a in e.children_named("Belong") {
            let Some(ia) = a.attr("id").and_then(|v| v.trim().parse::<i32>().ok()) else { continue };
            for b in a.children_named("Belong") {
                if let (Some(ib), Some(t)) = (b.attr("id").and_then(|v| v.trim().parse::<i32>().ok()), b.attr_f32("tolerance")) {
                    self.put(ia, ib, t);
                }
            }
        }
    }

    fn load(path: &Path) -> Self {
        let name = |s: &str| match s.trim().to_ascii_lowercase().as_str() {
            "enemy" => Some(ENEMY),
            "neutral" => Some(NEUTRAL),
            "ally" => Some(ALLY),
            "own" => Some(OWN),
            _ => None,
        };
        let mut r = Relations { min: 0, max: i32::MAX, default: ENEMY, ..Default::default() };
        let Ok(doc) = xml::load(path) else { return r };
        r.min = doc.attr("MinPlayerID").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        r.max = doc.attr("MaxPlayerID").and_then(|v| v.trim().parse().ok()).unwrap_or(i32::MAX);
        r.default = doc.attr("DefaultTolerance").and_then(name).unwrap_or(ENEMY);
        for set in doc.children_named("set") {
            let (Some(forwhom), Some(tolerance)) = (set.attr("forwhom").and_then(|v| v.trim().parse::<i32>().ok()), set.attr("tolerance").and_then(name)) else { continue };
            for who in set.attr("who").unwrap_or("").split_whitespace().filter_map(|v| v.parse::<i32>().ok()) {
                r.put(forwhom, who, tolerance as f32);
            }
        }
        r.pristine = r.table.clone();
        r
    }
}

pub struct DeathProps {
    /// Во сколько весов машины сила, подбрасывающая её при гибели.
    pub throw_coeff: f32,
    /// Средняя скорость отлетающей части и отлетающего колеса, м/с.
    pub flow_part_velocity: f32,
    pub flow_wheel_velocity: f32,
    /// Гибель от энергии: раз в столько секунд у остова отгорают части; шанс у части — один из
    /// `energy_part_chance` × число частей, у колеса — из `energy_wheel_chance` × число колёс.
    pub energy_blow_delta: f32,
    pub energy_part_chance: f32,
    pub energy_wheel_chance: f32,
    /// Из убитой машины выпадает ящик; шанс каждого орудия попасть в него.
    pub drop_chests: bool,
    pub drop_gun_probability: f32,
    /// Шанс каждого предмета кузова попасть в этот ящик (`ProbabilityToDropArticlesFromDeadVehicles`).
    pub drop_article_probability: f32,
    /// Наибольший разброс пуль (половина угла конуса), радианы.
    pub max_grouping_angle: f32,
    /// Сколько секунд держать врага на прицеле, чтобы ракеты его захватили.
    pub lock_timeout: f32,
    /// Конус сведений о цели: полуширина на экране в единицах интерфейса (`InfoAreaRadius`) и раз
    /// в сколько секунд ищется объект (`InfoObjUpdateTimeout`).
    pub info_area_radius: f32,
    pub info_update_timeout: f32,
    /// Цена единицы здоровья машины в мастерской (`HealthUnitPrice`).
    pub health_unit_price: f32,
    /// Обводка цели (`MainGameInterfaceWnd::UpdateContours`): цвета ARGB объекта сведений — своего и врага
    /// (`ColorFriend`, `ColorEnemy`), захваченного ракетами (`ColorTargetCaptured`), и ширины (`TargetInfoContourWidth`,
    /// `TargetCapturedContourWidth`) — доля экрана в `contour.fx`.
    pub color_friend: u32,
    pub color_enemy: u32,
    pub color_captured: u32,
    pub info_contour_width: f32,
    pub captured_contour_width: f32,
}

impl DeathProps {
    fn load(path: &Path) -> Self {
        let mut d = DeathProps {
            throw_coeff: 3.0,
            flow_part_velocity: 6.0,
            flow_wheel_velocity: 4.0,
            energy_blow_delta: 1.2,
            energy_part_chance: 5.0,
            energy_wheel_chance: 2.0,
            drop_chests: true,
            drop_gun_probability: 0.65,
            drop_article_probability: 0.8,
            max_grouping_angle: 2.5f32.to_radians(),
            lock_timeout: 1.5,
            info_area_radius: 70.0,
            info_update_timeout: 0.2,
            health_unit_price: 1.0,
            color_friend: 0xff87e400,
            color_enemy: 0xffff3300,
            color_captured: 0xffff8700,
            info_contour_width: 0.007,
            captured_contour_width: 0.007,
        };
        // Нужное свойство лежит в одном из разделов файла — ищем по имени атрибута.
        fn attr<'a>(el: &'a xml::Element, name: &str) -> Option<&'a str> {
            el.attr(name).or_else(|| el.children.iter().find_map(|c| attr(c, name)))
        }
        fn find<'a>(el: &'a xml::Element, name: &str) -> Option<&'a xml::Element> {
            if el.name == name {
                return Some(el);
            }
            el.children.iter().find_map(|c| find(c, name))
        }
        if let Ok(doc) = xml::load(path) {
            if let Some(el) = find(&doc, "DeathProperties") {
                d.throw_coeff = el.attr_f32("ThrowCoeff").unwrap_or(d.throw_coeff);
                d.flow_part_velocity = el.attr_f32("FlowVpVelocity").unwrap_or(d.flow_part_velocity);
                d.flow_wheel_velocity = el.attr_f32("FlowWheelVelocity").unwrap_or(d.flow_wheel_velocity);
                d.energy_blow_delta = el.attr_f32("EnergyBlowDeltaTime").unwrap_or(d.energy_blow_delta);
                d.energy_part_chance = el.attr_f32("EnergyVpBlowProbability").unwrap_or(d.energy_part_chance);
                d.energy_wheel_chance = el.attr_f32("EnergyWheelBlowProbability").unwrap_or(d.energy_wheel_chance);
            }
            let number = |name: &str| attr(&doc, name).and_then(|v| v.trim().parse::<f32>().ok());
            d.drop_chests = attr(&doc, "VehiclesDropChests").map_or(d.drop_chests, |v| v.trim().eq_ignore_ascii_case("true") || v.trim() == "1");
            d.drop_gun_probability = number("ProbabilityToDropGunsFromDeadVehicles").unwrap_or(d.drop_gun_probability);
            d.drop_article_probability = number("ProbabilityToDropArticlesFromDeadVehicles").unwrap_or(d.drop_article_probability);
            d.max_grouping_angle = number("MaxGroupingAngle").map_or(d.max_grouping_angle, |full| full.to_radians() * 0.5);
            d.lock_timeout = number("LockTimeout").unwrap_or(d.lock_timeout);
            d.info_area_radius = number("InfoAreaRadius").map_or(d.info_area_radius, f32::trunc);
            d.info_update_timeout = number("InfoObjUpdateTimeout").unwrap_or(d.info_update_timeout);
            d.health_unit_price = number("HealthUnitPrice").unwrap_or(d.health_unit_price);
            let color = |name: &str| attr(&doc, name).and_then(|v| u32::from_str_radix(v.trim(), 16).ok());
            d.color_friend = color("ColorFriend").unwrap_or(d.color_friend);
            d.color_enemy = color("ColorEnemy").unwrap_or(d.color_enemy);
            d.color_captured = color("ColorTargetCaptured").unwrap_or(d.color_captured);
            d.info_contour_width = number("TargetInfoContourWidth").unwrap_or(d.info_contour_width);
            d.captured_contour_width = number("TargetCapturedContourWidth").unwrap_or(d.captured_contour_width);
        }
        d
    }
}

/// Уровень сложности (`GlobalProperties::CoeffsForDifficultyLevel`).
#[derive(Clone, Debug)]
pub struct DifficultyLevel {
    /// Имя (`Name`) — оно же `id` строки интерфейса (`EasyLevel`…).
    pub name: String,
    /// Во сколько раз сильнее бьёт по игроку оружие врагов (`EnemyWeaponCoeff`).
    pub enemy_weapon_coeff: f32,
    /// На сколько секунд назад враги «видят» цель, когда целятся (`EnemyShootingDelay`).
    pub enemy_shooting_delay: f32,
}

/// Уровни сложности из `globalproperties.xml` (`DifficultyLevels`) и выбранный (`PP_DIFFICULTY_LEVEL`
/// профиля). Выбор меняют окна меню при неизменяемой `Game`, поэтому он атомарный.
pub struct Difficulty {
    pub levels: Vec<DifficultyLevel>,
    current: std::sync::atomic::AtomicUsize,
}

impl Difficulty {
    fn load(path: &Path) -> Self {
        let mut levels = Vec::new();
        if let Ok(doc) = xml::load(path) {
            if let Some(list) = doc.child("DifficultyLevels") {
                for el in list.children_named("Level") {
                    levels.push(DifficultyLevel {
                        name: el.attr("Name").unwrap_or("").to_string(),
                        enemy_weapon_coeff: el.attr_f32("EnemyWeaponCoeff").unwrap_or(0.0),
                        enemy_shooting_delay: el.attr_f32("EnemyShootingDelay").unwrap_or(0.0),
                    });
                }
            }
        }
        if levels.is_empty() {
            levels.push(DifficultyLevel { name: "MediumLevel".into(), enemy_weapon_coeff: 1.0, enemy_shooting_delay: 0.75 });
        }
        // `cp_defaultDifficulty`: с какого уровня начинает новый профиль (1, как в оригинале).
        Difficulty { levels, current: std::sync::atomic::AtomicUsize::new(1) }
    }

    /// Выбранный уровень (`GetCurDifficultyLevel`).
    pub fn current(&self) -> usize {
        self.current.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set(&self, level: usize) {
        self.current.store(level, std::sync::atomic::Ordering::Relaxed);
    }

    /// Числа выбранного уровня (`GetCoeffsForCurrentDifficultyLevel`): номер за пределами списка
    /// прижимается к крайнему.
    pub fn coeffs(&self) -> &DifficultyLevel {
        &self.levels[self.current().min(self.levels.len() - 1)]
    }
}

/// Порядок прототипов: элементы `<Prototypes>` по порядку, `<Folder>` с `File` — файл рядом, без
/// него — его дети; повтор имени не регистрируется (оригинал на нём падает).
fn prototype_order(path: &Path, out: &mut Vec<String>) {
    let Ok(doc) = xml::load(path) else { return };
    let dir = path.parent().unwrap_or(Path::new("."));
    fn walk(el: &xml::Element, dir: &Path, out: &mut Vec<String>) {
        for child in &el.children {
            if child.name.eq_ignore_ascii_case("Folder") {
                match child.attr("File") {
                    Some(f) if !f.is_empty() => prototype_order(&dir.join(f), out),
                    _ => walk(child, dir, out),
                }
            } else if let Some(name) = child.attr("Name") {
                // Как в данных: с учётом регистра (`Tank01` и `tank01` — два прототипа).
                let name = name.to_string();
                if !out.contains(&name) {
                    out.push(name);
                }
            }
        }
    }
    let root = if doc.name.eq_ignore_ascii_case("Prototypes") { Some(&doc) } else { doc.child("Prototypes") };
    if let Some(root) = root {
        walk(root, dir, out);
    }
}

/// Файлы прототипов по порядку обхода (`_LoadGameObjectsFolderFromXML`): сам файл, потом его `<Folder File>`
/// (путь — от папки файла), вложенные `<Folder>` без файла — внутри того же файла.
fn gameobject_files(path: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(doc) = xml::load(path) else { return };
    if out.iter().any(|p| p.as_os_str().eq_ignore_ascii_case(path.as_os_str())) {
        return;
    }
    out.push(path.to_path_buf());
    let dir = path.parent().unwrap_or(Path::new("."));
    fn walk(el: &xml::Element, dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for child in el.children.iter().filter(|c| c.name.eq_ignore_ascii_case("Folder")) {
            match child.attr("File") {
                Some(f) if !f.is_empty() => gameobject_files(&dir.join(f), out),
                _ => walk(child, dir, out),
            }
        }
    }
    let root = if doc.name.eq_ignore_ascii_case("Prototypes") { Some(&doc) } else { doc.child("Prototypes") };
    if let Some(root) = root {
        walk(root, dir, out);
    }
}

fn collect_prototypes(el: &xml::Element, out: &mut HashMap<String, xml::Element>) {
    if el.name.eq_ignore_ascii_case("Prototype") {
        if let Some(name) = el.attr("Name") {
            out.entry(name.to_string()).or_insert_with(|| el.clone());
        }
    }
    for child in &el.children {
        collect_prototypes(child, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relations() -> Relations {
        let mut r = Relations { min: 1000, max: 1200, default: ENEMY, ..Default::default() };
        r.set(1002, 1005, NEUTRAL as f32);
        r.pristine = r.table.clone();
        r
    }

    /// Прототипы — по `<Folder File>` от `gameobjects.xml`, а лишний xml рядом (остаток мода) не читается.
    #[test]
    fn prototype_files_follow_folders() {
        let dir = std::env::temp_dir().join(format!("exm_gameobjects_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("gameobjects.xml"), r#"<Prototypes><Folder Name="A" File="A.xml" /><Folder Name="B"><Folder Name="C" File="c.xml" /></Folder></Prototypes>"#).unwrap();
        std::fs::write(dir.join("a.xml"), r#"<Prototypes><Prototype Name="a1" /></Prototypes>"#).unwrap();
        std::fs::write(dir.join("c.xml"), r#"<Prototypes><Prototype Name="c1" /></Prototypes>"#).unwrap();
        std::fs::write(dir.join("stray.xml"), r#"<Prototypes><Prototype Name="s1" /></Prototypes>"#).unwrap();
        let mut files = Vec::new();
        gameobject_files(&dir.join("gameobjects.xml"), &mut files);
        let names: Vec<String> = files.iter().map(|p| p.file_name().unwrap().to_string_lossy().to_ascii_lowercase()).collect();
        assert_eq!(names, ["gameobjects.xml", "a.xml", "c.xml"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn nearest_step_and_ties_go_to_default() {
        let mut r = relations();
        assert_eq!(r.tolerance(1005, 1002), NEUTRAL);
        r.inc(1005, 1002, -0.4);
        assert_eq!(r.tolerance(1002, 1005), NEUTRAL);
        r.inc(1002, 1005, -0.1);
        // 1,5 — ровно между врагом и нейтралом: побеждает ступень по умолчанию.
        assert_eq!(r.tolerance(1002, 1005), ENEMY);
        assert_eq!(r.default_tolerance(1002, 1005), NEUTRAL);
        r.inc(1002, 1005, -9.0);
        assert_eq!(r.value(1002, 1005), 0.0);
        assert_eq!(r.tolerance(1002, 1002), OWN);
        assert_eq!(r.tolerance(900, 1002), ENEMY);
    }

    /// #115: личные отношения игроков сети — двойник игрока у хоста. Урон портит отношение только тому, кто бил; сюжет
    /// меняет у всех; игроки друг другу свои; в сейв мира двойники не идут.
    #[test]
    fn net_players_keep_personal_relations() {
        let mut r = relations();
        r.set(1002, 1100, 2.0);
        r.set(1005, 1100, 2.0);
        let saved = r.save_xml();
        let g = r.alias_of("GST1", 1100);
        assert_eq!(r.alias_of("GST1", 1100), g, "тот же игрок — тот же двойник");
        assert_eq!((r.tolerance(1002, g), r.tolerance(g, 1100), r.tolerance(1100, g)), (NEUTRAL, OWN, OWN));
        assert_eq!(r.default_tolerance(1002, g), r.default_tolerance(1002, 1100));
        // Гость бьёт 1002 — враг ему одному.
        r.inc(1002, g, -1.5);
        assert_eq!((r.tolerance(1002, g), r.tolerance(1002, 1100)), (ENEMY, NEUTRAL));
        // Хост бьёт 1005 — враг хосту, гостю прежний.
        r.inc(1005, 1100, -1.5);
        assert_eq!((r.tolerance(1005, 1100), r.tolerance(1005, g)), (ENEMY, NEUTRAL));
        // Мир по поручению гостя — только ему.
        r.set(g, 1005, 3.0);
        assert_eq!((r.tolerance(1005, g), r.tolerance(1005, 1100)), (ALLY, ENEMY));
        // Сюжет: `SetTolerance` к игроку — у всех, отклонения снимаются; `IncTolerance` — сдвиг у всех.
        r.set_story(1002, 1100, 3.0);
        assert_eq!((r.tolerance(1002, g), r.tolerance(1002, 1100)), (ALLY, ALLY));
        r.inc_story(1005, 1100, 1.2);
        assert_eq!((r.tolerance(1005, 1100), r.tolerance(1005, g)), (NEUTRAL, ALLY));
        // Из сейва гостя — только первый раз за мир.
        let h = r.alias_of("GST2", 1100);
        assert!(r.seed("GST2", 1100, [(1002, 0.0), (1100, 0.0)].into()));
        assert!(!r.seed("GST2", 1100, [(1002, 3.0)].into()));
        assert_eq!((r.tolerance(1002, h), r.tolerance(h, g)), (ENEMY, OWN));
        assert!(!r.aliases()[1].values.contains_key(&1100), "отношение к самому себе не берётся");
        // Двойники в таблицу мира не пишутся; без них таблица прежняя.
        let ids = |e: &xml::Element| e.children_named("Belong").flat_map(|a| std::iter::once(a).chain(a.children_named("Belong"))).filter_map(|b| b.attr("id")?.trim().parse::<i32>().ok()).collect::<Vec<_>>();
        assert!(ids(&r.save_xml()).iter().all(|&b| b < NET_ALIAS) && ids(&saved).iter().all(|&b| b < NET_ALIAS));
        // Гость: свои отклонения поверх таблицы хоста.
        let mut guest = relations();
        guest.set(1002, 1100, 2.0);
        guest.overlay(1100, &[(1002, 0.5)].into());
        assert_eq!(guest.tolerance(1002, 1100), ENEMY);
    }
}
