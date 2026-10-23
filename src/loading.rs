//! Ход загрузки карты для заставки (`Application::PutSplash` → `SplashWnd::ShowSplash`). Загрузка в любом месте
//! зовёт `put(процент, стадия)`, как серверы оригинала свой `m_fnLoadCallback`; окно на время загрузки ставит
//! приёмник (`scope`), который рисует заставку. Без приёмника (прогон `--shot`, тесты) `put` ничего не делает.
//!
//! Стадия — номера строк интерфейса через `+`, они склеиваются пробелом: `"Loading+StaticModelsServer"` —
//! «Загрузка статических объектов» (`GetStringByStringId0("Loading") + " " + m_diz`).

use std::cell::Cell;

type Sink<'a> = dyn FnMut(i32, &str) + 'a;

thread_local! {
    static SINK: Cell<Option<*mut Sink<'static>>> = const { Cell::new(None) };
}

/// Выполнить `f` с приёмником хода загрузки `sink`; по выходе — прежний приёмник.
pub fn scope<R>(sink: &mut Sink<'_>, f: impl FnOnce() -> R) -> R {
    let ptr: *mut Sink<'_> = sink;
    // Время жизни стирается только на время `f`: по выходе (и при панике) указатель снимает `Reset`.
    let ptr: *mut Sink<'static> = unsafe { std::mem::transmute(ptr) };
    struct Reset(Option<*mut Sink<'static>>);
    impl Drop for Reset {
        fn drop(&mut self) {
            SINK.with(|s| s.set(self.0));
        }
    }
    let _reset = Reset(SINK.with(|s| s.replace(Some(ptr))));
    f()
}

/// Ход загрузки: `proc` — процент стадии (0–100), `stage` — её строки.
pub fn put(proc: i32, stage: &str) {
    // Пока приёмник работает, он снят: `put` изнутри него ничего не делает.
    let Some(ptr) = SINK.with(|s| s.take()) else { return };
    unsafe { (*ptr)(proc, stage) };
    SINK.with(|s| s.set(Some(ptr)));
}

/// Ход цикла по `n` элементам стадии: зовёт `put` только при смене процента.
pub struct Counter<'a> {
    stage: &'a str,
    n: usize,
    last: i32,
}

impl<'a> Counter<'a> {
    pub fn new(stage: &'a str, n: usize) -> Self {
        put(0, stage);
        Counter { stage, n: n.max(1), last: 0 }
    }

    /// Готово `i` элементов.
    pub fn at(&mut self, i: usize) {
        let proc = (100 * i / self.n).min(100) as i32;
        if proc != self.last {
            self.last = proc;
            put(proc, self.stage);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_reaches_sink_only_in_scope() {
        let mut seen = Vec::new();
        put(5, "before");
        scope(&mut |p, s: &str| seen.push((p, s.to_string())), || {
            put(0, "LoadingDots");
            let mut c = Counter::new("Loading+StaticModelsServer", 4);
            for i in 1..=4 {
                c.at(i);
            }
        });
        put(7, "after");
        let procs: Vec<i32> = seen.iter().map(|s| s.0).collect();
        assert_eq!(procs, vec![0, 0, 25, 50, 75, 100]);
        assert_eq!(seen[1].1, "Loading+StaticModelsServer");
    }
}
