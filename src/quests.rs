//! Квесты (`server/quest.cpp`, `server/queststate.cpp`): описания из `Quests.xml` (путь —
//! атрибут `Quests` в `globalproperties.xml`) и их состояния (`QuestStateManager`, в Lua —
//! `g_QuestStateManager`) из `QuestStates.xml` карты.
//!
//! Квест — дерево: у составного подквесты, итог которых считается по условию `and`, `or` или `xor`
//! (`CheckAll` — ждать, пока решатся все); у любого — предшественники и условие выдачи
//! (`ConditionToGive`: `all`/`any` + `complete`/`failed`/`taken`). Квест можно дать, когда
//! предшественники в нужном состоянии (без них — сразу); `Automatic` берётся сам. Взаимоисключения
//! (`MutuallyExclusives`): выполненный квест проваливает остальные из своей группы. Обработчики
//! `OnCanBeGiven`, `OnTake`, `OnComplete`, `OnFail` — имя функции Lua или кусок кода.
//!
//! Обработчики исполняются посреди пересчёта и могут снова звать менеджер, поэтому состояния
//! лежат в `RefCell` и заимствуются только на миг — между заимствованиями идёт Lua.

use crate::formats::xml;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubCondition {
    And,
    Or,
    Xor,
}

/// Чего ждать от предшественников (`ConditionToGive::ConditionType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Precede {
    Complete,
    Failed,
    Taken,
}

#[derive(Clone, Debug)]
pub struct Quest {
    pub name: String,
    pub parent: i32,
    pub automatic: bool,
    pub sub: Vec<i32>,
    pub sub_condition: SubCondition,
    pub check_all: bool,
    pub subsequent: Vec<i32>,
    pub preceding: Vec<i32>,
    /// `all` — все предшественники, `any` — хоть один.
    pub all: bool,
    pub precede: Precede,
    pub on_complete: String,
    pub on_fail: String,
    pub on_take: String,
    pub on_can_be_given: String,
    /// Срок на выполнение, мс игрового времени (0 — без срока).
    pub time_for_complete: i64,
    /// Карты, на которых квест выполним (`Levels`): уехал на другую — провален.
    pub levels: Vec<String>,
    parent_name: String,
    sub_names: Vec<String>,
    preceding_names: Vec<String>,
}

/// Все квесты игры (`QuestManager`).
#[derive(Default, Debug)]
pub struct Quests {
    pub list: Vec<Quest>,
    pub mutexes: Vec<BTreeSet<i32>>,
}

impl Quests {
    /// `QuestManager::LoadFromXmlFile`.
    pub fn load(path: &Path) -> Quests {
        match xml::load(path) {
            Ok(doc) => Quests::from_xml(&doc),
            Err(e) => {
                println!("квесты: {}: {e:#}", path.display());
                Quests::default()
            }
        }
    }

    pub fn from_xml(doc: &xml::Element) -> Quests {
        let mut q = Quests::default();
        let root = if doc.name == "quests" { Some(doc) } else { doc.child("quests") };
        let Some(root) = root else {
            println!("квесты: нет корня quests");
            return q;
        };
        for n in root.children_named("quest") {
            let quest = q.read(n);
            q.add(quest);
        }
        // `Quest::PostLoad`: имена — в номера, у предшественника — список последователей.
        for i in 0..q.list.len() {
            let parent = q.id(&q.list[i].parent_name);
            let sub: Vec<i32> = q.list[i].sub_names.iter().map(|n| q.id(n)).collect();
            let mut preceding = Vec::new();
            for name in q.list[i].preceding_names.clone() {
                match q.id(&name) {
                    -1 => println!("квесты: квеста '{name}' нет"),
                    p => {
                        preceding.push(p);
                        q.list[p as usize].subsequent.push(i as i32);
                    }
                }
            }
            let quest = &mut q.list[i];
            quest.parent = parent;
            quest.sub = sub;
            quest.preceding = preceding;
        }
        if let Some(m) = root.child("MutuallyExclusives") {
            for mutex in m.children_named("mutex") {
                let mut set = BTreeSet::new();
                for name in mutex.attr("quests").unwrap_or("").split_whitespace() {
                    match q.id(name) {
                        -1 => println!("квесты: в взаимоисключении нет квеста '{name}'"),
                        id => {
                            set.insert(id);
                        }
                    }
                }
                q.mutexes.push(set);
            }
        }
        q
    }

    /// `Quest::LoadFromXml`: подквесты встают в список раньше родителя (`AddQuest` внутри загрузки).
    fn read(&mut self, n: &xml::Element) -> Quest {
        let s = |a: &str| n.attr(a).unwrap_or("").to_string();
        let flag = |a: &str| n.attr(a).is_some_and(|v| matches!(v.trim(), "1" | "true" | "True" | "TRUE"));
        let sub_cond_str = s("SubQuestsCondition");
        let sub_condition = match sub_cond_str.as_str() {
            "or" => SubCondition::Or,
            "xor" => SubCondition::Xor,
            "and" | "" => SubCondition::And,
            other => {
                println!("квесты: неизвестное условие подквестов '{other}'");
                SubCondition::And
            }
        };
        // `Str2ConditionToGive`: первые три буквы — `all`/`any`, с пятой — вид.
        let cond = s("ConditionToGive");
        let (all, precede) = if cond.is_empty() {
            (true, Precede::Complete)
        } else {
            let all = !cond.starts_with("any");
            let precede = match cond.get(4..).unwrap_or("") {
                "failed" => Precede::Failed,
                "taken" => Precede::Taken,
                _ => Precede::Complete,
            };
            (all, precede)
        };
        let name = s("Name");
        let mut quest = Quest {
            name: name.clone(),
            parent: -1,
            automatic: flag("Automatic"),
            sub: Vec::new(),
            sub_condition,
            check_all: flag("CheckAll"),
            subsequent: Vec::new(),
            preceding: Vec::new(),
            all,
            precede,
            on_complete: s("OnComplete"),
            on_fail: s("OnFail"),
            on_take: s("OnTake"),
            on_can_be_given: s("OnCanBeGiven"),
            time_for_complete: n.attr("TimeForComplete").and_then(|v| v.trim().parse().ok()).unwrap_or(0),
            levels: s("Levels").split(|c: char| "(), ;\t".contains(c)).filter(|t| !t.is_empty()).map(str::to_string).collect(),
            parent_name: String::new(),
            sub_names: Vec::new(),
            preceding_names: s("PrecedingQuests").split_whitespace().map(str::to_string).collect(),
        };
        for child in n.children_named("quest") {
            if sub_cond_str.is_empty() {
                println!("квесты: у '{name}' подквесты без условия");
            }
            let mut sub = self.read(child);
            sub.parent_name = name.clone();
            quest.sub_names.push(sub.name.clone());
            self.add(sub);
        }
        quest
    }

    fn add(&mut self, q: Quest) -> i32 {
        self.list.push(q);
        self.list.len() as i32 - 1
    }

    /// `GetQuestIdByName`: первый с таким именем, −1 — нет.
    pub fn id(&self, name: &str) -> i32 {
        self.list.iter().position(|q| q.name == name).map_or(-1, |i| i as i32)
    }

    fn mutex_of(&self, id: i32) -> Option<&BTreeSet<i32>> {
        self.mutexes.iter().find(|m| m.contains(&id))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    NotComplete,
    Complete,
    Failed,
}

/// Состояние квеста (`QuestState`).
#[derive(Clone, Copy, Debug, Default)]
pub struct State {
    pub status: Status,
    pub taken: bool,
    pub can_be_given: bool,
    pub take_time: i64,
}

/// Чем квестам пользоваться в игре: исполнить обработчик, игровое время.
pub trait Env {
    /// `_ExecuteFunctionCode`: `chunk` — имя куска кода для сообщений об ошибке.
    fn exec(&self, code: &str, chunk: &str);
    fn game_time(&self) -> i64;
}

/// Состояния квестов (`QuestStateManager`).
pub struct QuestStates {
    pub quests: std::rc::Rc<Quests>,
    states: RefCell<Vec<State>>,
    update_count: Cell<u32>,
    /// События для журнала (`66538` — взят, `66539` — решён): номер квеста и взят ли он.
    pub journal: RefCell<Vec<(i32, bool)>>,
}

impl QuestStates {
    pub fn new(quests: std::rc::Rc<Quests>) -> QuestStates {
        let n = quests.list.len();
        QuestStates { quests, states: RefCell::new(vec![State::default(); n]), update_count: Cell::new(0), journal: RefCell::new(Vec::new()) }
    }

    pub fn state(&self, id: i32) -> Option<State> {
        usize::try_from(id).ok().and_then(|i| self.states.borrow().get(i).copied())
    }

    fn set(&self, id: i32, f: impl FnOnce(&mut State)) {
        if let Some(s) = self.states.borrow_mut().get_mut(id as usize) {
            f(s);
        }
    }

    fn quest(&self, id: i32) -> &Quest {
        &self.quests.list[id as usize]
    }

    /// `QuestStateManager::LoadFromXml`: записи файла поверх пустых состояний, сообщения журналу
    /// по времени взятия, затем выдача от квестов без предшественников.
    pub fn load(&self, env: &dyn Env, doc: Option<&xml::Element>) {
        let n = self.quests.list.len();
        let states = self.parse(doc);
        *self.states.borrow_mut() = states;
        // `PostLoad` по времени взятия (устойчивая сортировка).
        let mut order: Vec<usize> = (0..n).collect();
        {
            let st = self.states.borrow();
            order.sort_by_key(|&i| st[i].take_time);
            let mut j = self.journal.borrow_mut();
            for i in order {
                if st[i].taken {
                    j.push((i as i32, true));
                }
                if st[i].status != Status::NotComplete {
                    j.push((i as i32, false));
                }
            }
        }
        let roots: Vec<i32> = (0..n as i32).filter(|&i| self.quest(i).preceding.is_empty()).collect();
        self.update_can_be_given(env, roots);
    }

    /// Сеть, гость (`worldsync`): состояния квестов хоста целиком — без обработчиков и выдачи (их итог уже посчитал
    /// хост, и награды его). Журналу — события того, что сменилось (взят, решён), по времени взятия, как в
    /// `PostLoad`. Сколько квестов сменилось.
    pub fn replace(&self, doc: &xml::Element) -> usize {
        let new = self.parse(Some(doc));
        let old = std::mem::replace(&mut *self.states.borrow_mut(), new.clone());
        let mut order: Vec<usize> = (0..new.len()).filter(|&i| old[i].taken != new[i].taken || old[i].status != new[i].status || old[i].can_be_given != new[i].can_be_given).collect();
        let changed = order.len();
        order.sort_by_key(|&i| new[i].take_time);
        let mut j = self.journal.borrow_mut();
        for i in order {
            if new[i].taken && !old[i].taken {
                j.push((i as i32, true));
            }
            if new[i].status != old[i].status && new[i].status != Status::NotComplete {
                j.push((i as i32, false));
            }
        }
        changed
    }

    /// Записи `QuestStateManager::LoadFromXml` поверх пустых состояний.
    fn parse(&self, doc: Option<&xml::Element>) -> Vec<State> {
        let n = self.quests.list.len();
        let mut states = vec![State::default(); n];
        let mut seen = BTreeSet::new();
        if let Some(root) = doc.and_then(|d| if d.name == "quests" { Some(d) } else { d.child("quests") }) {
            for (i, q) in root.children_named("quest").enumerate() {
                let name = q.attr("Name").unwrap_or("");
                let id = self.quests.id(name);
                if id == -1 {
                    println!("квесты: запись {}-я — квеста '{name}' нет", i + 1);
                    continue;
                }
                if !seen.insert(id) {
                    println!("квесты: запись о '{name}' повторяется");
                    continue;
                }
                let flag = |a: &str| q.attr(a).is_some_and(|v| matches!(v.trim(), "1" | "true"));
                let taken = flag("IsTaken");
                states[id as usize] = State {
                    can_be_given: flag("CanBeGiven"),
                    taken,
                    take_time: if taken { q.attr("TakeTime").and_then(|v| v.trim().parse().ok()).unwrap_or(0) } else { 0 },
                    status: match q.attr("CompleteStatus").unwrap_or("") {
                        "complete" => Status::Complete,
                        "failed" => Status::Failed,
                        _ => Status::NotComplete,
                    },
                };
            }
        }
        states
    }

    /// `_UpdateCanBeGiven`: очередь квестов, за каждым — его последователи.
    fn update_can_be_given(&self, env: &dyn Env, start: Vec<i32>) {
        let mut q: std::collections::VecDeque<i32> = start.into();
        while let Some(id) = q.pop_front() {
            self.recalc_can_be_given(env, id);
            q.extend(self.quest(id).subsequent.iter().copied());
        }
    }

    /// `QuestState::RecalcCanBeGiven`.
    fn recalc_can_be_given(&self, env: &dyn Env, id: i32) {
        let quest = self.quest(id);
        let old = self.state(id).unwrap_or_default().can_be_given;
        let can = if quest.preceding.is_empty() {
            true
        } else {
            let mut can = quest.all;
            for &p in &quest.preceding {
                let s = self.state(p).unwrap_or_default();
                let held = match quest.precede {
                    Precede::Complete => s.status == Status::Complete,
                    Precede::Failed => s.status == Status::Failed,
                    Precede::Taken => s.taken,
                };
                if quest.all {
                    can &= held;
                } else {
                    can |= held;
                }
            }
            can
        };
        self.set(id, |s| s.can_be_given = can);
        if can && !old {
            // `OnQuestCanBeGiven`.
            if !quest.on_can_be_given.is_empty() {
                env.exec(&quest.on_can_be_given, &format!("CAN_BE_GIVEN_{}", quest.name));
            }
            if quest.automatic {
                self.take_state(env, id);
            }
        }
    }

    /// `QuestState::Take`.
    fn take_state(&self, env: &dyn Env, id: i32) -> bool {
        let s = self.state(id).unwrap_or_default();
        if s.taken {
            return false;
        }
        if !s.can_be_given {
            println!("квесты: нельзя взять '{}' — его не дают", self.quest(id).name);
            return false;
        }
        let t = env.game_time();
        self.set(id, |s| {
            s.taken = true;
            s.take_time = t;
        });
        // `OnQuestTaken`.
        let quest = self.quest(id);
        if !quest.on_take.is_empty() {
            env.exec(&quest.on_take, &format!("TAKE_{}", quest.name));
        }
        self.journal.borrow_mut().push((id, true));
        println!("квест '{}' взят", quest.name);
        true
    }

    /// `_SetCompleteStatusUnsafe`: решённый квест своего итога не меняет.
    fn set_status(&self, env: &dyn Env, id: i32, status: Status) -> bool {
        if self.state(id).unwrap_or_default().status != Status::NotComplete {
            return false;
        }
        self.set(id, |s| s.status = status);
        self.on_status_changed(env, id);
        true
    }

    /// `OnQuestCompleteStatusChanged`.
    fn on_status_changed(&self, env: &dyn Env, id: i32) {
        let quest = self.quest(id);
        self.journal.borrow_mut().push((id, false));
        let (code, word) = match self.state(id).unwrap_or_default().status {
            Status::Complete => (&quest.on_complete, "выполнен"),
            Status::Failed => (&quest.on_fail, "провален"),
            Status::NotComplete => return,
        };
        println!("квест '{}' {word}", quest.name);
        if !code.is_empty() {
            env.exec(code, &format!("CHANGE_COMPLETE_STATUS_{}", quest.name));
        }
    }

    /// `QuestState::RecalcState`: итог по родителю и подквестам.
    fn recalc_state(&self, env: &dyn Env, id: i32) {
        let mut status = self.state(id).unwrap_or_default().status;
        if status != Status::NotComplete {
            return;
        }
        let quest = self.quest(id);
        if quest.parent >= 0 {
            let p = self.state(quest.parent).unwrap_or_default().status;
            if p == Status::Failed || (self.quest(quest.parent).sub_condition == SubCondition::Xor && p == Status::Complete) {
                status = Status::Failed;
            }
        }
        if status == Status::NotComplete && !quest.sub.is_empty() {
            let subs: Vec<Status> = quest.sub.iter().map(|&s| self.state(s).unwrap_or_default().status).collect();
            let not_complete = subs.contains(&Status::NotComplete);
            let all_complete = subs.iter().all(|&s| s == Status::Complete);
            let all_failed = subs.iter().all(|&s| s == Status::Failed);
            let some_complete = subs.contains(&Status::Complete);
            let some_failed = subs.contains(&Status::Failed);
            match quest.sub_condition {
                SubCondition::And => {
                    if !quest.check_all || !not_complete {
                        if all_complete {
                            status = Status::Complete;
                        } else if some_failed {
                            status = Status::Failed;
                        }
                    }
                }
                SubCondition::Or => {
                    if !(quest.check_all && not_complete) {
                        if all_failed {
                            status = Status::Failed;
                        } else if some_complete {
                            status = Status::Complete;
                        }
                    }
                }
                SubCondition::Xor => {
                    if subs.iter().filter(|&&s| s == Status::Complete).count() > 1 {
                        println!("квесты: у xor-квеста '{}' выполнены два подквеста", quest.name);
                    }
                    if all_failed {
                        status = Status::Failed;
                    } else if some_complete {
                        status = Status::Complete;
                    }
                }
            }
        }
        if status != Status::NotComplete {
            self.set(id, |s| s.status = status);
            self.on_status_changed(env, id);
        }
    }

    /// `_RecalcStates`: вверх по дереву от изменившегося квеста.
    fn recalc_states(&self, env: &dyn Env, start: i32) {
        let mut id = start;
        while id != -1 {
            self.recalc_state(env, id);
            self.update_can_be_given(env, vec![id]);
            let quest = self.quest(id);
            let status = self.state(id).unwrap_or_default().status;
            if quest.sub_condition == SubCondition::Xor || status == Status::Failed {
                for &s in &quest.sub {
                    self.recalc_state(env, s);
                }
            }
            if self.state(id).unwrap_or_default().status == Status::Complete {
                if let Some(m) = self.quests.mutex_of(id) {
                    for &other in m.iter().filter(|&&o| o != id) {
                        if self.set_status(env, other, Status::Failed) {
                            self.recalc_states(env, other);
                        }
                    }
                }
            }
            id = quest.parent;
        }
    }

    fn by_name(&self, name: &str, func: &str) -> Option<i32> {
        let id = self.quests.id(name);
        if id < 0 || id as usize >= self.quests.list.len() {
            println!("квесты: {func}(): нет квеста '{name}'");
            return None;
        }
        Some(id)
    }

    pub fn take(&self, env: &dyn Env, name: &str) {
        let Some(id) = self.by_name(name, "TakeQuest") else { return };
        if self.take_state(env, id) {
            self.recalc_states(env, id);
        }
    }

    /// `CompleteQuest`; `if_taken` — `CompleteQuestIfTaken`. Составной квест так не решается.
    pub fn complete(&self, env: &dyn Env, name: &str, if_taken: bool) {
        let Some(id) = self.by_name(name, "CompleteQuest") else { return };
        if if_taken && !self.state(id).unwrap_or_default().taken {
            return;
        }
        if !self.quest(id).sub.is_empty() {
            println!("квесты: COMPLETE напрямую для составного квеста '{name}'");
            return;
        }
        if self.set_status(env, id, Status::Complete) {
            self.recalc_states(env, id);
        }
    }

    pub fn fail(&self, env: &dyn Env, name: &str, if_taken: bool) {
        let Some(id) = self.by_name(name, "FailQuest") else { return };
        if if_taken && !self.state(id).unwrap_or_default().taken {
            return;
        }
        if self.set_status(env, id, Status::Failed) {
            self.recalc_states(env, id);
        }
    }

    pub fn is_taken(&self, name: &str) -> bool {
        self.by_name(name, "IsQuestTaken").is_some_and(|id| self.state(id).unwrap_or_default().taken)
    }

    pub fn is_complete(&self, name: &str) -> bool {
        self.by_name(name, "IsQuestComplete").is_some_and(|id| self.state(id).unwrap_or_default().status == Status::Complete)
    }

    pub fn is_failed(&self, name: &str) -> bool {
        self.by_name(name, "IsQuestFailed").is_some_and(|id| self.state(id).unwrap_or_default().status == Status::Failed)
    }

    /// `CanQuestBeGiven`: дают, не взят и не решён.
    pub fn can_be_given(&self, name: &str) -> bool {
        self.by_name(name, "CanQuestBeQiven").is_some_and(|id| {
            let s = self.state(id).unwrap_or_default();
            s.can_be_given && !s.taken && s.status == Status::NotComplete
        })
    }

    /// `QuestStateManager::Update`: раз в 101 шаг взятые квесты со сроком проверяют время.
    pub fn update(&self, env: &dyn Env) {
        if self.update_count.get() > 100 {
            let now = env.game_time();
            for id in 0..self.quests.list.len() as i32 {
                let s = self.state(id).unwrap_or_default();
                let limit = self.quest(id).time_for_complete;
                if s.taken && limit > 0 && now - s.take_time > limit && s.status == Status::NotComplete {
                    self.set(id, |s| s.status = Status::Failed);
                    self.on_status_changed(env, id);
                }
            }
            self.update_count.set(0);
        }
        self.update_count.set(self.update_count.get() + 1);
    }

    /// `OnPlayerPassToMap`: взятый квест с картами проваливается, если игрок уезжает не на них.
    pub fn on_pass_to_map(&self, env: &dyn Env, map: &str) {
        for id in 0..self.quests.list.len() as i32 {
            let q = self.quest(id);
            if !q.levels.is_empty() && self.state(id).unwrap_or_default().taken && !q.levels.iter().any(|l| l == map) {
                self.fail(env, &q.name.clone(), false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    struct Log(RefCell<Vec<String>>);
    impl Env for Log {
        fn exec(&self, code: &str, chunk: &str) {
            self.0.borrow_mut().push(format!("{chunk}: {code}"));
        }
        fn game_time(&self) -> i64 {
            1000
        }
    }

    fn book(text: &str) -> (QuestStates, Log) {
        let q = Rc::new(Quests::from_xml(&xml::parse(text).unwrap()));
        let s = QuestStates::new(q);
        let log = Log(RefCell::new(Vec::new()));
        s.load(&log, None);
        (s, log)
    }

    /// Цепочка, автоматический квест, составной `and`, взаимоисключение, обработчики.
    #[test]
    fn chain_and_tree() {
        let (s, log) = book(
            r#"<quests>
            <quest Name="A" OnTake="takeA" OnComplete="AddMoney(1)" />
            <quest Name="B" PrecedingQuests="A" ConditionToGive="all complete" Automatic="1" />
            <quest Name="P" SubQuestsCondition="and" CheckAll="0" OnComplete="doneP">
                <quest Name="P1" />
                <quest Name="P2" />
            </quest>
            <quest Name="X" />
            <quest Name="Y" />
            <MutuallyExclusives><mutex quests="X Y" /></MutuallyExclusives>
            </quests>"#,
        );
        assert!(s.can_be_given("A") && !s.can_be_given("B"));
        s.take(&log, "A");
        assert!(s.is_taken("A") && !s.can_be_given("A"));
        s.complete(&log, "A", false);
        assert!(s.is_complete("A"));
        // B взялся сам, как только его стали давать.
        assert!(s.is_taken("B"));
        s.complete(&log, "P", false);
        assert!(!s.is_complete("P"), "составной напрямую не решается");
        s.complete(&log, "P1", false);
        assert!(!s.is_complete("P"));
        s.complete(&log, "P2", false);
        assert!(s.is_complete("P"));
        s.complete(&log, "X", false);
        assert!(s.is_failed("Y"));
        let l = log.0.borrow();
        assert_eq!(l.as_slice(), ["TAKE_A: takeA", "CHANGE_COMPLETE_STATUS_A: AddMoney(1)", "CHANGE_COMPLETE_STATUS_P: doneP"]);
    }

    /// `xor`: выполнен один — родитель выполнен, остальные проваливаются; провал родителя
    /// проваливает подквесты; `any taken`.
    #[test]
    fn xor_and_any() {
        let (s, log) = book(
            r#"<quests>
            <quest Name="R" SubQuestsCondition="xor"><quest Name="R1" /><quest Name="R2" /></quest>
            <quest Name="F" SubQuestsCondition="and"><quest Name="F1" /></quest>
            <quest Name="G" PrecedingQuests="R1 R2" ConditionToGive="any taken" />
            </quests>"#,
        );
        assert!(!s.can_be_given("G"));
        s.take(&log, "R2");
        assert!(s.can_be_given("G"));
        s.complete(&log, "R1", false);
        assert!(s.is_complete("R") && s.is_failed("R2"));
        s.fail(&log, "F", false);
        assert!(s.is_failed("F1"));
    }

    #[test]
    fn game_quests() {
        let root = crate::game::Game::locate(None).expect("папка игры");
        let q = Quests::load(&root.join("data/gamedata/Quests.xml"));
        assert_eq!(q.list.len(), 285, "все узлы quest файла");
        assert_eq!(q.mutexes.len(), 3);
        let s = QuestStates::new(Rc::new(q));
        let log = Log(RefCell::new(Vec::new()));
        s.load(&log, None);
        // Первые квесты Глухого даются сразу.
        let given = (0..s.quests.list.len() as i32).filter(|&i| s.state(i).unwrap().can_be_given).count();
        let taken = (0..s.quests.list.len() as i32).filter(|&i| s.state(i).unwrap().taken).count();
        println!("квестов {}, дают {given}, взято само {taken}, обработчиков {}", s.quests.list.len(), log.0.borrow().len());
        assert!(given > 0);
    }
}
