//! Постоянный поток для работы кадра (№266): отрисовка идёт в нём, пока главный поток делает шаги мира (Lua и всё, что
//! не `Send`, остаётся в главном). Поток на кадр (`std::thread::scope`) стоил дороже выигрыша — ~0,8 мс на создание,
//! завершение и новую кучу распределителя каждый кадр; этот поток живёт весь запуск.
//!
//! `run` — как `std::thread::scope` с одним потоком: замыкание может брать заимствования кадра, потому что `run` не
//! возвращается (и не разматывает стек при панике главной работы), пока поток его не закончил.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

type Job = Box<dyn FnOnce() + Send + 'static>;

struct Worker {
    jobs: Sender<Job>,
    done: Receiver<()>,
}

fn worker() -> &'static Mutex<Worker> {
    static WORKER: OnceLock<Mutex<Worker>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (jobs, inbox) = channel::<Job>();
        let (finished, done) = channel::<()>();
        std::thread::Builder::new()
            .name("отрисовка".into())
            .spawn(move || {
                for job in inbox {
                    job();
                    if finished.send(()).is_err() {
                        break;
                    }
                }
            })
            .expect("поток отрисовки");
        Mutex::new(Worker { jobs, done })
    })
}

/// Ждёт конца работы потока, даже если главная работа паникует: заимствования работы живы, пока она идёт.
struct Wait<'a>(&'a Receiver<()>);

impl Drop for Wait<'_> {
    fn drop(&mut self) {
        let _ = self.0.recv();
    }
}

/// `side` — в постоянном потоке, `here` — в этом, одновременно; возвращает итоги обеих. Паника в `side` всплывает здесь.
pub fn run<A: Send, B>(side: impl FnOnce() -> A + Send, here: impl FnOnce() -> B) -> (A, B) {
    let guard = worker().lock().unwrap_or_else(|e| e.into_inner());
    let mut out: Option<std::thread::Result<A>> = None;
    let slot = SendPtr(&mut out as *mut Option<std::thread::Result<A>>);
    let job: Box<dyn FnOnce() + Send + '_> = Box::new(move || {
        let slot = slot;
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(side));
        // SAFETY: `out` живёт в кадре `run`, а `run` не выходит, пока `Wait` не получил сигнал конца этой работы.
        unsafe { *slot.0 = Some(r) };
    });
    // SAFETY: время жизни стирается, но работа гарантированно кончается до выхода из `run` (`Wait` ниже ждёт её и при
    // панике `here`), так что заимствования `side` её переживают.
    let job: Job = unsafe { std::mem::transmute::<Box<dyn FnOnce() + Send + '_>, Job>(job) };
    if guard.jobs.send(job).is_err() {
        panic!("поток отрисовки завершился");
    }
    let b = {
        let _wait = Wait(&guard.done);
        here()
    };
    drop(guard);
    match out.take().expect("работа потока без итога") {
        Ok(a) => (a, b),
        Err(p) => std::panic::resume_unwind(p),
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
        // Поток жив для следующей работы.
        assert_eq!(super::run(|| 5, || ()).0, 5);
    }
}
