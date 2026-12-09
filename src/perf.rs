//! Замер кадра для поиска фризов: сколько времени ушло на чтение с диска (модели, текстуры, системы частиц, звуки) —
//! такие загрузки посреди игры и дают одиночные долгие кадры, которые в средних за секунду не видны.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Instant;

/// Журнал окна: открытие файла и запись идут на отдельном потоке.
pub struct Log {
    lines: Option<SyncSender<String>>,
    closed: Receiver<()>,
}

impl Log {
    pub fn new(root: &std::path::Path) -> Self {
        let path = root.join("exm_perf.log");
        let (lines, pending) = mpsc::sync_channel::<String>(256);
        let (done, closed) = mpsc::channel();
        let _ = std::thread::Builder::new().name("журнал кадров".into()).spawn(move || {
            use std::io::Write;

            let _ = std::fs::write(&path, "");
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                for mut line in pending {
                    line.push('\n');
                    if file.write_all(line.as_bytes()).is_err() {
                        break;
                    }
                }
            }
            let _ = done.send(());
        });
        Self { lines: Some(lines), closed }
    }

    pub fn write(&self, line: String) {
        if let Some(lines) = &self.lines {
            // Если диск перестал отвечать, журнал не должен задерживать кадр.
            let _ = lines.try_send(line);
        }
    }

    pub fn finish(&mut self) {
        self.lines.take();
        let _ = self.closed.recv_timeout(std::time::Duration::from_millis(100));
    }
}

/// Что читается с диска.
#[derive(Clone, Copy)]
pub enum Disk {
    Model,
    Texture,
    Particles,
    Sound,
    /// Текстуры интерфейса (проход `render/ui.rs`).
    Ui,
    /// Файлы XML.
    Xml,
}

const KINDS: usize = 6;
const NAMES: [&str; KINDS] = ["модели", "текстуры", "частицы", "звуки", "интерфейс", "xml"];

static NANOS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
static COUNT: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

thread_local! {
    /// Поток фонового чтения: его загрузки кадр не держат и в замер кадра не идут.
    static QUIET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Идёт засчитанная загрузка: вложенная (XML внутри загрузки окна) второй раз не считается.
    static INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Пометить поток как фоновый (чтение кадра, звук, прогрев).
pub fn quiet_thread() {
    QUIET.with(|q| q.set(true));
}

/// Выполнить загрузку с диска, засчитав её время.
pub fn disk<T>(kind: Disk, f: impl FnOnce() -> T) -> T {
    if QUIET.with(|q| q.get()) || INSIDE.with(|i| i.get()) {
        return f();
    }
    INSIDE.with(|i| i.set(true));
    let t = Instant::now();
    let out = f();
    INSIDE.with(|i| i.set(false));
    NANOS[kind as usize].fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
    COUNT[kind as usize].fetch_add(1, Ordering::Relaxed);
    out
}

/// То же для файла: `EXM_DEBUG_DISK=1` печатает каждое чтение не из фонового потока — путь и время. Так находится, кто
/// читает с диска в кадре (на прогретом диске время мало, но чтение видно).
pub fn file<T>(kind: Disk, path: &std::path::Path, f: impl FnOnce() -> T) -> T {
    let counted = !QUIET.with(|q| q.get()) && !INSIDE.with(|i| i.get());
    let t = Instant::now();
    let out = disk(kind, f);
    if counted && std::env::var_os("EXM_DEBUG_DISK").is_some() {
        println!("чтение: {} {} — {:.1} мс", NAMES[kind as usize], path.display(), t.elapsed().as_secs_f64() * 1000.0);
        // `EXM_DEBUG_DISK=2` — ещё и откуда (функции движка из стека).
        if std::env::var("EXM_DEBUG_DISK").is_ok_and(|v| v == "2") {
            let trace = std::backtrace::Backtrace::force_capture().to_string();
            let own: Vec<&str> = trace.lines().map(str::trim).filter(|l| (l.contains("exm::") || l.contains("exm_rust::")) && !l.contains("::perf::")).take(6).collect();
            println!("    {}", own.join(" ← "));
        }
    }
    out
}

/// Прогреть файловый кэш Windows: фоновый поток один раз за запуск читает (и выбрасывает) файлы интерфейса, моделей
/// окон (люди бара, предметы) и моделей и текстур машин, орудий и снарядов. Первая встреча машины (появление врагов,
/// остов после гибели) читала их с диска в кадре — на холодном диске до десятков мс; интерфейс и окна с моделью читают
/// фоном (`render::loader`), и прогрев лишь сокращает, сколько их картинки ждут. Сначала — интерфейс. Память —
/// файлового кэша системы, не игры.
pub fn warm(root: &std::path::Path) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let root = root.to_path_buf();
    ONCE.call_once(move || {
        let _ = std::thread::Builder::new().name("прогрев файлов".into()).spawn(move || {
            quiet_thread();
            // Стек: последнее читается первым.
            let mut stack: Vec<std::path::PathBuf> = ["vehicles", "guns", "ammo", "textures", "goods", "gadgets", "questitems", "masks"].iter().map(|d| root.join("data/models").join(d)).collect();
            stack.push(root.join("data/if"));
            let mut buf = vec![0u8; 1 << 20];
            while let Some(dir) = stack.pop() {
                let Ok(entries) = std::fs::read_dir(&dir) else { continue };
                for e in entries.flatten() {
                    let path = e.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if let Ok(mut f) = std::fs::File::open(&path) {
                        use std::io::Read;
                        while matches!(f.read(&mut buf), Ok(n) if n > 0) {}
                    }
                }
            }
        });
    });
}

/// Загрузки с прошлого вызова: всего миллисекунд и строка «модели 2 (14.1 мс), частицы 3 (6.0 мс)»; счётчики обнуляются.
pub fn take() -> (f64, String) {
    let mut total = 0.0;
    let mut parts = Vec::new();
    for k in 0..KINDS {
        let ms = NANOS[k].swap(0, Ordering::Relaxed) as f64 / 1e6;
        let n = COUNT[k].swap(0, Ordering::Relaxed);
        if n > 0 {
            total += ms;
            parts.push(format!("{} {n} ({ms:.1} мс)", NAMES[k]));
        }
    }
    (total, parts.join(", "))
}
