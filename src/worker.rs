//! Постоянные потоки для работы кадра (№266): отрисовка идёт в одном, пока главный поток делает шаги мира (Lua и всё,
//! что не `Send`, остаётся в главном); тени солнца пишутся во втором, пока поток отрисовки пишет остальное. Поток на кадр
//! (`std::thread::scope`) стоил дороже выигрыша — ~0,8 мс на создание, завершение и новую кучу распределителя каждый
//! кадр; эти потоки живут весь запуск.
//!
//! `run` — как `std::thread::scope` с одним потоком: замыкание может брать заимствования кадра, потому что `run` не
//! возвращается (и не разматывает стек при панике главной работы), пока поток его не закончил.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, MutexGuard, OnceLock};

type Job = Box<dyn FnOnce() + Send + 'static>;

struct Worker {
    jobs: Sender<Job>,
    done: Receiver<()>,
}

/// Поток отрисовки кадра.
pub const DRAW: usize = 0;
/// Поток записи теней солнца.
pub const SHADOWS: usize = 1;
/// Поток расчёта проекций контактных теней машин.
pub const VEHICLE_SKY: usize = 2;
const NAMES: [&str; 3] = ["отрисовка", "тени", "контактные тени"];

fn worker(slot: usize) -> MutexGuard<'static, Worker> {
    static WORKERS: [OnceLock<Mutex<Worker>>; NAMES.len()] = [const { OnceLock::new() }; NAMES.len()];
    let w = WORKERS[slot].get_or_init(|| {
        let (jobs, inbox) = channel::<Job>();
        let (finished, done) = channel::<()>();
        std::thread::Builder::new()
            .name(NAMES[slot].into())
            .spawn(move || {
                for job in inbox {
                    job();
                    if finished.send(()).is_err() {
                        break;
                    }
                }
            })
            .expect("поток кадра");
        Mutex::new(Worker { jobs, done })
    });
    w.lock().unwrap_or_else(|e| e.into_inner())
}

/// `side` — в потоке отрисовки, `here` — в этом, одновременно; возвращает итоги обеих. Паника в `side` всплывает здесь.
pub fn run<A: Send, B>(side: impl FnOnce() -> A + Send, here: impl FnOnce() -> B) -> (A, B) {
    // SAFETY: `pending` ждётся здесь же — `join` ниже или `Drop` при панике `here`, до конца заимствований `side`.
    let pending = unsafe { start(DRAW, side) };
    let b = here();
    (pending.join(), b)
}

/// Работа `side` в постоянном потоке `slot`, уже запущенная; итог — `join`. Пока она идёт, поток занят: второй `start`
/// на тот же поток ждёт её конца.
pub struct Pending<'a, A> {
    worker: Option<MutexGuard<'static, Worker>>,
    out: Box<Option<std::thread::Result<A>>>,
    _side: std::marker::PhantomData<&'a mut ()>,
}

/// Запустить `side` в постоянном потоке `slot` и сразу вернуться.
///
/// # Safety
/// Вызывающий не даёт `Pending` утечь (`mem::forget`, цикл `Rc`): только `join` или `Drop` ждут конца работы, а она
/// держит заимствования `'a`. Обычное `let` с `join` или выходом из области — безопасно.
pub unsafe fn start<'a, A: Send + 'a>(slot: usize, side: impl FnOnce() -> A + Send + 'a) -> Pending<'a, A> {
    let guard = worker(slot);
    let mut out: Box<Option<std::thread::Result<A>>> = Box::new(None);
    let ptr = SendPtr(&mut *out as *mut Option<std::thread::Result<A>>);
    let job: Box<dyn FnOnce() + Send + 'a> = Box::new(move || {
        let ptr = ptr;
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(side));
        // SAFETY: ящик `out` живёт в `Pending`, а тот не уходит, не дождавшись конца этой работы.
        unsafe { *ptr.0 = Some(r) };
    });
    // SAFETY: время жизни стирается, но работа кончается до конца `Pending` (условие функции).
    let job: Job = unsafe { std::mem::transmute::<Box<dyn FnOnce() + Send + 'a>, Job>(job) };
    if guard.jobs.send(job).is_err() {
        panic!("поток кадра завершился");
    }
    Pending { worker: Some(guard), out, _side: std::marker::PhantomData }
}

impl<A> Pending<'_, A> {
    fn wait(&mut self) {
        if let Some(w) = self.worker.take() {
            let _ = w.done.recv();
        }
    }

    /// Дождаться и взять итог; паника работы всплывает здесь.
    pub fn join(mut self) -> A {
        self.wait();
        match self.out.take().expect("работа потока без итога") {
            Ok(a) => a,
            Err(p) => std::panic::resume_unwind(p),
        }
    }
}

impl<A> Drop for Pending<'_, A> {
    fn drop(&mut self) {
        self.wait();
    }
}

struct SendPtr<T>(*mut T);
// SAFETY: указатель читает только поток работы, пока `run` ждёт её конца.
unsafe impl<T> Send for SendPtr<T> {}

#[cfg(test)]
mod tests {
    #[test]
    fn side_borrows_and_both_run() {
        let mut data = vec![1, 2, 3];
        let main_value = 10;
        let (sum, here) = super::run(|| { data.push(4); data.iter().sum::<i32>() }, || main_value * 2);
        assert_eq!((sum, here), (10, 20));
        assert_eq!(data, vec![1, 2, 3, 4]);
        // Поток тот же и после второго вызова.
        let (a, _) = super::run(|| std::thread::current().name().map(str::to_string), || ());
        let (b, _) = super::run(|| std::thread::current().name().map(str::to_string), || ());
        assert_eq!(a, b);
        assert_eq!(a.as_deref(), Some("отрисовка"));
    }

    #[test]
    fn side_panic_surfaces_after_both() {
        let r = std::panic::catch_unwind(|| super::run(|| panic!("в потоке"), || 1));
        assert!(r.is_err());
        // Два потока сразу: тени и отрисовка заняты одновременно.
        let mut a = 1;
        let mut b = 2;
        let p = unsafe { super::start(super::SHADOWS, || { a += 10; a }) };
        let (x, y) = super::run(|| { b += 20; b }, || 0);
        assert_eq!((p.join(), x, y), (11, 22, 0));
        // Поток жив для следующей работы.
        assert_eq!(super::run(|| 5, || ()).0, 5);
    }
}
