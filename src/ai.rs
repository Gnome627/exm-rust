//! Каркас ИИ оригинала (`server/ai/`): матрицы решений и их исполнитель.
//!
//! Матрица — конечный автомат: состояния с функциями, сигналы, таблица переходов «состояние ×
//! сигнал → список новых состояний» и подматрицы. Описания лежат в `data/gamedata/lua/*.lua`;
//! строит матрицу сам скрипт игры `aireader.lua` через объект `g_AIManager` — здесь этот объект и
//! исполнитель (`AI::AIUpdate`): два уровня (внешний автомат и подматрица его состояния), у каждого
//! стек состояний; сигнал приходит из очереди команд скрипта (`SetDestination`, `StackLoop`…), из
//! ответа функции состояния или из очереди сообщений.
//!
//! Функции состояний и параметров (`TeamAIOnMove`, `TeamAIGetCurPos`…) — поведение объектов; их
//! исполняет вызывающий код через `Actions`.

use glam::Vec3;

/// «Нет»: состояния, сигнала, функции (`0xFFFF` оригинала).
pub const NONE: usize = 0xFFFF;
/// Сигнал «снять состояние со стека» (`STACK_POP`).
pub const STACK_POP: usize = 65534;
/// Команда «вернуться к началу очереди» (`StackLoop`).
pub const CMD_LOOP: usize = 17;
/// Внешние сигналы по номерам `S0`…`S15`.
pub const SCHEMES: usize = 16;

/// Значение параметра ИИ (`AIParam`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Param {
    #[default]
    Undefined,
    Id(i32),
    Float(f32),
    Vec(Vec3),
}

impl Param {
    pub fn id(&self) -> i32 {
        match *self {
            Param::Id(v) => v,
            Param::Float(v) => v as i32,
            _ => 0,
        }
    }
}

/// Переход: в какое состояние и какими функциями посчитать его параметры.
#[derive(Clone, Default)]
pub struct Passage {
    pub state: usize,
    pub params: Vec<usize>,
}

#[derive(Clone)]
pub struct State {
    pub name: String,
    pub func: usize,
    /// Ответ функции состояния (номер схемы) → сигнал.
    pub signals: [usize; SCHEMES],
    pub child: Option<usize>,
}

#[derive(Clone)]
pub struct Signal {
    pub name: String,
    pub func: usize,
}

#[derive(Clone)]
pub struct Element {
    pub passages: Vec<Passage>,
    /// Бит 1 — перед переходом очистить стек (`STACK_SAVE` его снимает).
    pub clear: bool,
}

#[derive(Clone, Default)]
pub struct Matrix {
    pub name: String,
    pub states: Vec<State>,
    pub signals: Vec<Signal>,
    pub elements: Vec<Element>,
    pub default: Passage,
    pub exit: usize,
    /// Внешний сигнал (номер схемы) → сигнал матрицы.
    pub extern_map: [usize; SCHEMES],
    tmp_params: Vec<usize>,
}

impl Matrix {
    pub fn new() -> Self {
        Matrix { exit: NONE, extern_map: [NONE; SCHEMES], ..Default::default() }
    }

    pub fn state_num(&self, name: &str) -> usize {
        self.states.iter().position(|s| s.name == name).unwrap_or(NONE)
    }

    pub fn signal_num(&self, name: &str) -> usize {
        self.signals.iter().position(|s| s.name == name).unwrap_or(NONE)
    }

    fn element(&self, state: usize, signal: usize) -> Option<&Element> {
        self.elements.get(state + signal * self.states.len())
    }

    pub fn add_signal(&mut self, name: &str, scheme: Option<usize>, func: usize) {
        if self.signal_num(name) == NONE {
            self.signals.push(Signal { name: name.to_string(), func });
        }
        if let Some(s) = scheme.filter(|s| *s < SCHEMES) {
            self.extern_map[s] = self.signal_num(name);
        }
    }

    pub fn add_state(&mut self, name: &str, func: usize) {
        if self.state_num(name) == NONE {
            self.states.push(State { name: name.to_string(), func, signals: [NONE; SCHEMES], child: None });
        }
    }

    pub fn set_ret_value(&mut self, state: &str, scheme: usize, signal: &str) {
        let s = self.state_num(state);
        let signal = if signal == "STACK_POP" { STACK_POP } else { self.signal_num(signal) };
        if s != NONE && scheme < SCHEMES && signal != NONE {
            self.states[s].signals[scheme] = signal;
        }
    }

    pub fn set_default(&mut self, state: &str) {
        let s = self.state_num(state);
        if s != NONE {
            self.default = Passage { state: s, params: Vec::new() };
        }
    }

    pub fn add_default_param(&mut self, func: usize) {
        self.default.params.push(func);
    }

    pub fn set_exit(&mut self, state: &str) {
        self.exit = self.state_num(state);
    }

    pub fn fit(&mut self) {
        self.elements = vec![Element { passages: Vec::new(), clear: true }; self.states.len() * self.signals.len()];
    }

    pub fn save_stack(&mut self, state: &str, signal: &str) {
        let (s, g) = (self.state_num(state), self.signal_num(signal));
        let n = self.states.len();
        if let Some(e) = (s != NONE && g != NONE).then(|| self.elements.get_mut(s + g * n)).flatten() {
            e.clear = false;
        }
    }

    pub fn clear_tmp(&mut self) {
        self.tmp_params.clear();
    }

    pub fn add_tmp(&mut self, func: usize) {
        self.tmp_params.push(func);
    }

    pub fn add_command(&mut self, state: &str, signal: &str, new_state: &str) {
        let (s, g, t) = (self.state_num(state), self.signal_num(signal), self.state_num(new_state));
        let n = self.states.len();
        if s != NONE && g != NONE && t != NONE && self.elements.len() == n * self.signals.len() {
            let params = std::mem::take(&mut self.tmp_params);
            self.elements[s + g * n].passages.push(Passage { state: t, params });
        }
    }

    pub fn add_sublevel(&mut self, state: &str, child: usize) {
        let s = self.state_num(state);
        if s != NONE {
            self.states[s].child = Some(child);
        }
    }
}

/// Состояние на стеке с посчитанными параметрами (`AIPassageState`).
#[derive(Clone, Debug)]
pub struct StackState {
    pub state: usize,
    pub params: Vec<Param>,
}

/// Команда или сообщение (`AIMessage`): номер внешнего сигнала и параметры.
#[derive(Clone, Debug)]
pub struct Message {
    pub num: usize,
    pub params: Vec<Param>,
    pub remove_after: bool,
}

/// Исполнение функций ИИ: поведение объекта. `func` — номер в реестре функций.
pub trait Actions {
    fn action(&mut self, func: usize, ai: &Ai) -> Param;
    /// Новое состояние подматрицы снимает отсчёт ожидания объекта (`Obj::StopTimeOut`).
    fn stop_timeout(&mut self) {}
}

/// ИИ одного объекта (`AI`): матрица, два стека состояний, очереди сообщений и команд.
#[derive(Clone, Default)]
pub struct Ai {
    pub matrix: Option<usize>,
    pub stack1: Vec<StackState>,
    pub stack2: Vec<StackState>,
    pub messages1: Vec<Message>,
    pub messages2: Vec<Message>,
    pub commands: Vec<Message>,
    pub stack2_changed: bool,
    pub command_stack_open: bool,
    pub cur_command: usize,
    pub command_processed: bool,
}

impl Ai {
    pub fn new(matrix: usize) -> Self {
        Ai { matrix: Some(matrix), ..Default::default() }
    }

    /// Узел `<AI>` сейва (`AI::SaveAIToXML`): флаги, очередь команд и оба стека; очереди сообщений
    /// оригинал не пишет.
    pub fn save_xml(&self) -> crate::formats::xml::Element {
        use crate::formats::xml::Element;
        let mut n = Element::new("AI");
        n.set("StateStack2Changed", self.stack2_changed as i32)
            .set("CommandProcessed", self.command_processed as i32)
            .set("CommandStackOpen", self.command_stack_open as i32)
            .set("CurCommand", self.cur_command);
        fn params(n: &mut Element, ps: &[Param]) {
            for (i, p) in ps.iter().enumerate() {
                let e = n.add(Element::new(&format!("Param_{i}")));
                match *p {
                    Param::Undefined => e.set("GAIParam_Type", "AIPARAM_UNDEFINE"),
                    Param::Id(v) => e.set("GAIParam_Type", "AIPARAM_ID").set("GAIParam_Value", v),
                    Param::Float(v) => e.set("GAIParam_Type", "AIPARAM_FLOAT").set("GAIParam_Value", format!("{v:.3}")),
                    Param::Vec(v) => e.set("GAIParam_Type", "AIPARAM_VECTOR").set("GAIParam_Value", format!("{:.3} {:.3} {:.3}", v.x, v.y, v.z)),
                };
            }
        }
        for (i, c) in self.commands.iter().enumerate() {
            let e = n.add(Element::new(&format!("Command_{i}")));
            e.set("Num", c.num).set("Remove", c.remove_after as i32);
            params(e, &c.params);
        }
        for (name, stack) in [("Stack1Element_", &self.stack1), ("Stack2Element_", &self.stack2)] {
            for (i, s) in stack.iter().enumerate() {
                let e = n.add(Element::new(&format!("{name}{i}")));
                e.set("StateNum", s.state);
                params(e, &s.params);
            }
        }
        n
    }

    /// `AI::LoadAIFromXML`: всё, что записал `save_xml`; номер текущей команды вне очереди — 0.
    pub fn load_xml(&mut self, n: &crate::formats::xml::Element) {
        use crate::formats::xml::Element;
        let flag = |k: &str| n.attr(k).is_some_and(|v| v.trim() != "0");
        self.stack2_changed = flag("StateStack2Changed");
        self.command_processed = flag("CommandProcessed");
        self.command_stack_open = flag("CommandStackOpen");
        fn params(e: &Element) -> Vec<Param> {
            (0..)
                .map_while(|i| e.child(&format!("Param_{i}")))
                .map(|p| {
                    let v = p.attr("GAIParam_Value").unwrap_or("");
                    match p.attr("GAIParam_Type").unwrap_or("") {
                        "AIPARAM_ID" => Param::Id(v.trim().parse().unwrap_or(-1)),
                        "AIPARAM_FLOAT" => Param::Float(v.trim().parse().unwrap_or(0.0)),
                        "AIPARAM_VECTOR" => {
                            let f: Vec<f32> = v.split_whitespace().filter_map(|t| t.parse().ok()).collect();
                            Param::Vec(Vec3::new(f.first().copied().unwrap_or(0.0), f.get(1).copied().unwrap_or(0.0), f.get(2).copied().unwrap_or(0.0)))
                        }
                        _ => Param::Undefined,
                    }
                })
                .collect()
        }
        let num = |e: &Element, k: &str| e.attr(k).and_then(|v| v.trim().parse::<usize>().ok());
        self.commands = (0..)
            .map_while(|i| n.child(&format!("Command_{i}")))
            .map(|c| Message { num: num(c, "Num").unwrap_or(NONE), params: params(c), remove_after: c.attr("Remove").is_some_and(|v| v.trim() != "0") })
            .collect();
        self.cur_command = num(n, "CurCommand").filter(|&c| c < self.commands.len()).unwrap_or(0);
        let stack = |name: &str| (0..).map_while(|i| n.child(&format!("{name}{i}"))).map(|s| StackState { state: num(s, "StateNum").unwrap_or(NONE), params: params(s) }).collect();
        self.stack1 = stack("Stack1Element_");
        self.stack2 = stack("Stack2Element_");
        self.messages1.clear();
        self.messages2.clear();
    }

    /// Команда скрипта (`PutCommand`): открытая очередь дописывается, закрытая начинается заново.
    pub fn put_command(&mut self, num: usize, params: Vec<Param>) {
        if !self.command_stack_open {
            self.commands.clear();
        }
        self.cur_command = 0;
        self.command_processed = false;
        self.commands.push(Message { num, params, remove_after: false });
    }

    /// Срочная команда движка (`InsCommand`): встаёт перед текущей и снимается, когда исполнена;
    /// та же команда подряд второй раз не вставляется.
    pub fn ins_command(&mut self, num: usize, params: Vec<Param>) {
        let command = Message { num, params, remove_after: true };
        self.command_processed = false;
        match self.commands.get(self.cur_command) {
            Some(c) if c.num == command.num && c.params == command.params && c.remove_after => {}
            Some(_) => self.commands.insert(self.cur_command, command),
            None => {
                self.commands.push(command);
                self.cur_command = self.commands.len() - 1;
            }
        }
    }

    /// Параметр текущей команды (`AIGetCmdParam1` и далее).
    pub fn cmd_param(&self, n: usize) -> Param {
        self.commands.get(self.cur_command).and_then(|c| c.params.get(n)).copied().unwrap_or_default()
    }

    /// Параметр текущего состояния внешнего и внутреннего уровня.
    pub fn state_param(&self, n: usize) -> Param {
        self.stack2.last().and_then(|s| s.params.get(n)).copied().unwrap_or_default()
    }

    pub fn sub_state_param(&self, n: usize) -> Param {
        self.stack1.last().and_then(|s| s.params.get(n)).copied().unwrap_or_default()
    }

    /// Имя текущего состояния внешнего уровня и подматрицы — для отладки.
    pub fn state_names(&self, matrices: &[Matrix]) -> (String, String) {
        let Some(m) = self.matrix.and_then(|m| matrices.get(m)) else { return Default::default() };
        let outer = self.stack2.last().and_then(|s| m.states.get(s.state));
        let inner = outer.and_then(|o| o.child).and_then(|c| matrices.get(c)).and_then(|c| self.stack1.last().and_then(|s| c.states.get(s.state)));
        (outer.map(|s| s.name.clone()).unwrap_or_default(), inner.map(|s| s.name.clone()).unwrap_or_default())
    }

    fn push(&mut self, outer: bool, passage: &Passage, actions: &mut dyn Actions) {
        let params = passage.params.iter().map(|&f| actions.action(f, self)).collect();
        let s = StackState { state: passage.state, params };
        if outer {
            self.stack2.push(s);
        } else {
            self.stack1.push(s);
        }
    }

    /// Один шаг двухуровневого автомата (`AI::AIUpdate`).
    pub fn update(&mut self, matrices: &[Matrix], actions: &mut dyn Actions) {
        let Some(dm) = self.matrix.and_then(|m| matrices.get(m)) else { return };
        if self.stack2.is_empty() {
            let d = dm.default.clone();
            self.push(true, &d, actions);
            self.stack2_changed = true;
        }
        let mut signal = NONE;
        let mut have = false;
        // Сначала — команда из очереди скрипта.
        if !self.command_processed {
            if self.cur_command >= self.commands.len() {
                self.commands.clear();
                self.cur_command = 0;
            } else {
                if self.commands[self.cur_command].num == CMD_LOOP {
                    self.cur_command = 0;
                }
                if self.commands[0].num == CMD_LOOP {
                    self.commands.clear();
                } else {
                    let num = self.commands[self.cur_command].num;
                    signal = if num < SCHEMES { dm.extern_map[num] } else { NONE };
                    self.command_processed = true;
                    if signal != NONE {
                        let func = dm.signals[signal].func;
                        if func != NONE && actions.action(func, self).id() != 0 {
                            self.command_processed = false;
                        }
                        have = true;
                    } else {
                        self.command_processed = false;
                    }
                }
            }
        }
        // Иначе — ответ функции текущего состояния, а затем сообщения (последнее решает).
        if !have {
            if let Some(top) = self.stack2.last() {
                let state = &dm.states[top.state];
                let answer = actions.action(state.func, self).id();
                if answer != 0 {
                    signal = state.signals.get(answer as usize).copied().unwrap_or(NONE);
                    if signal != NONE {
                        have = true;
                    } else {
                        self.command_processed = false;
                    }
                }
            }
            if !have {
                while let Some(message) = self.messages2.pop() {
                    if message.num < SCHEMES {
                        signal = dm.extern_map[message.num];
                        if signal != NONE && dm.signals[signal].func != NONE {
                            actions.action(dm.signals[signal].func, self);
                        }
                    }
                }
                have = signal != NONE;
            }
        }
        if have {
            if signal == STACK_POP {
                self.stack2.pop();
                self.stack2_changed = true;
            } else if let Some(top) = self.stack2.last().map(|s| s.state) {
                match dm.element(top, signal) {
                    Some(e) if !e.passages.is_empty() => {
                        let e = e.clone();
                        if e.clear {
                            self.stack2.clear();
                        }
                        for p in e.passages.iter().rev() {
                            self.push(true, p, actions);
                        }
                        self.stack2_changed = true;
                    }
                    _ => self.command_processed = false,
                }
            }
        }
        // Новое внешнее состояние начинает свою подматрицу заново.
        if self.stack2_changed {
            self.stack1.clear();
            self.stack2_changed = false;
        }
        let child = self.stack2.last().and_then(|s| dm.states.get(s.state)).and_then(|s| s.child).and_then(|c| matrices.get(c));
        if let Some(child) = child {
            let mut child_signal = NONE;
            if self.stack1.is_empty() {
                let d = child.default.clone();
                self.push(false, &d, actions);
            }
            let inner = self.stack1.last().map_or(0, |s| s.state);
            let answer = child.states.get(inner).map_or(0, |s| actions.action(s.func, self).id());
            let drain = |ai: &mut Ai, actions: &mut dyn Actions, sig: &mut usize| {
                while let Some(message) = ai.messages1.pop() {
                    if message.num < SCHEMES {
                        *sig = child.extern_map[message.num];
                        if *sig != NONE && child.signals[*sig].func != NONE {
                            actions.action(child.signals[*sig].func, ai);
                        }
                    }
                }
            };
            if inner == child.exit {
                // Подматрица закончила — закончилось и внешнее состояние.
                self.stack2.pop();
                self.stack2_changed = true;
                self.command_processed = false;
                drain(self, actions, &mut child_signal);
            } else {
                if answer != 0 {
                    child_signal = child.states[inner].signals.get(answer as usize).copied().unwrap_or(NONE);
                }
                if child_signal == NONE {
                    drain(self, actions, &mut child_signal);
                }
            }
            if child_signal != NONE {
                if child_signal == STACK_POP {
                    self.stack1.pop();
                } else if let Some(top) = self.stack1.last().map(|s| s.state) {
                    if let Some(e) = child.element(top, child_signal).filter(|e| !e.passages.is_empty()).cloned() {
                        if e.clear {
                            self.stack1.clear();
                        }
                        for p in e.passages.iter().rev() {
                            self.push(false, p, actions);
                        }
                        actions.stop_timeout();
                    }
                }
            }
        } else {
            self.command_processed = false;
        }
        // Выполненная команда остаётся в очереди (берётся следующая) или удаляется.
        if !self.command_processed {
            if self.cur_command >= self.commands.len() || !self.commands[self.cur_command].remove_after {
                self.cur_command += 1;
            } else {
                self.commands.remove(self.cur_command);
            }
        }
    }
}
