//! Фоновое чтение файлов для кадра: текстуры интерфейса и модели окон с моделью (бар, предмет под курсором) читаются и
//! разбираются в потоках, а кадр забирает готовое и рисует без них, пока они читаются. Иначе первое открытие окна
//! после запуска читало десятки файлов с холодного диска прямо в кадре (бар Южного — 265 мс), а второе шло гладко —
//! файлы уже были в кэше видеокарты.
//!
//! Режим общий на процесс (`set_async`): окно включает его, снимок `--shot` ждёт загрузку — кадр снимка один, без
//! картинок он остался бы пустым.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::Poll;

use crate::formats::{dds, gam};

/// Что читается и что вышло.
enum Job {
    Texture(PathBuf),
    Model(PathBuf),
    /// Своя работа (`spawn`): результат она кладёт сама.
    Run(Box<dyn FnOnce() + Send>),
}

enum State {
    Pending,
    Texture(anyhow::Result<dds::Texture>),
    Model(anyhow::Result<gam::Model>),
}

struct Loader {
    tx: Mutex<Sender<Job>>,
    done: Mutex<HashMap<PathBuf, State>>,
}

/// Потоков чтения: два — пока один ждёт диск, другой разбирает прочитанное.
const THREADS: usize = 2;

static ASYNC: AtomicBool = AtomicBool::new(false);

/// Включить фоновую загрузку (окно) или ждать её в кадре (снимок).
pub fn set_async(on: bool) {
    ASYNC.store(on, Ordering::Relaxed);
}

pub fn is_async() -> bool {
    ASYNC.load(Ordering::Relaxed)
}

fn loader() -> &'static Loader {
    static LOADER: OnceLock<Loader> = OnceLock::new();
    LOADER.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for n in 0..THREADS {
            let rx: Arc<Mutex<Receiver<Job>>> = rx.clone();
            let _ = std::thread::Builder::new().name(format!("чтение кадра {n}")).spawn(move || loop {
                crate::perf::quiet_thread();
                let Ok(job) = rx.lock().unwrap().recv() else { return };
                let (path, state) = match job {
                    Job::Run(f) => {
                        f();
                        continue;
                    }
                    Job::Texture(p) => {
                        let t = dds::load(&p);
                        (p, State::Texture(t))
                    }
                    Job::Model(p) => {
                        let m = gam::Model::load(&p);
                        (p, State::Model(m))
                    }
                };
                loader().done.lock().unwrap().insert(path, state);
            });
        }
        Loader { tx: Mutex::new(tx), done: Mutex::new(HashMap::new()) }
    })
}

/// Выполнить работу в потоке чтения (разбор моделей окон заранее — `ui::model::prefetch`).
pub fn spawn(f: impl FnOnce() + Send + 'static) {
    let _ = loader().tx.lock().unwrap().send(Job::Run(Box::new(f)));
}

/// Попросить файл: `true`, если он уже прочитан (ждёт, чтобы его забрали).
fn request(path: &Path, job: impl FnOnce(PathBuf) -> Job) -> bool {
    let l = loader();
    let mut done = l.done.lock().unwrap();
    match done.get(path) {
        Some(State::Pending) => false,
        Some(_) => true,
        None => {
            done.insert(path.to_path_buf(), State::Pending);
            let _ = l.tx.lock().unwrap().send(job(path.to_path_buf()));
            false
        }
    }
}

/// Текстура для кадра: в фоновом режиме — `Pending`, пока читается (первый вызов ставит её в очередь); иначе — сразу.
pub fn texture(path: &Path) -> Poll<anyhow::Result<dds::Texture>> {
    if !is_async() {
        return Poll::Ready(texture_sync(path));
    }
    if !request(path, Job::Texture) {
        return Poll::Pending;
    }
    take_texture(path).map_or(Poll::Pending, Poll::Ready)
}

pub fn texture_sync(path: &Path) -> anyhow::Result<dds::Texture> {
    take_texture(path).unwrap_or_else(|| dds::load(path))
}

/// Попросить текстуру заранее; `true` — уже прочитана.
pub fn prefetch_texture(path: &Path) -> bool {
    request(path, Job::Texture)
}

/// Забрать прочитанную текстуру, если она готова (не просит чтения).
pub fn take_texture(path: &Path) -> Option<anyhow::Result<dds::Texture>> {
    let mut done = loader().done.lock().unwrap();
    if !matches!(done.get(path), Some(State::Texture(_))) {
        return None;
    }
    match done.remove(path) {
        Some(State::Texture(t)) => Some(t),
        _ => None,
    }
}

/// Попросить модель заранее; `true` — уже прочитана.
pub fn prefetch_model(path: &Path) -> bool {
    request(path, Job::Model)
}

/// Забрать прочитанную модель, если она готова.
pub fn take_model(path: &Path) -> Option<anyhow::Result<gam::Model>> {
    let mut done = loader().done.lock().unwrap();
    if !matches!(done.get(path), Some(State::Model(_))) {
        return None;
    }
    match done.remove(path) {
        Some(State::Model(m)) => Some(m),
        _ => None,
    }
}

/// Посмотреть прочитанную модель, не забирая её.
pub fn with_model<T>(path: &Path, f: impl FnOnce(&gam::Model) -> T) -> Option<T> {
    match loader().done.lock().unwrap().get(path) {
        Some(State::Model(Ok(m))) => Some(f(m)),
        _ => None,
    }
}
