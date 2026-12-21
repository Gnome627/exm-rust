//! Звук (`snd::CM3DSoundManager` поверх FMOD 3, `Sound3DServer`, `MusicServer`).
//!
//! Свой микшер вместо FMOD: каналы с образцами (`wav` PCM16 и `ogg` целиком в памяти) и потоками (музыка — `ogg`
//! по кускам), громкость канала — громкость его группы (`SoundGroup`: настройка × множитель `volume` из
//! `SoundGroups.xml`, 0…255 — шкала FMOD), 3D — затухание FMOD 3 (`minDist / расстояние` за `minDist`, до `maxDist`)
//! и панорама по слушателю (камере). Музыка сменяется затуханием группы `MUSIC` за `m_musicFadeTime` (2 с).
//! Без устройства вывода (и в прогоне со снимком — чтобы прогон не звучал) звук молчит, а вызовы ничего не делают.

use crate::game::Game;
use glam::Vec3;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex};

/// Номера корневых групп (`SND_MUSIC_GROUP` 0, 2D 1, 3D 2).
pub const GROUP_MUSIC: usize = 0;
pub const GROUP_2D: usize = 1;
pub const GROUP_3D: usize = 2;

/// Группа звуков (`SoundGroup`).
#[derive(Clone, Debug)]
pub struct Group {
    pub name: String,
    parent: Option<usize>,
    mult: f32,
    pub min_dist: f32,
    pub max_dist: f32,
    /// Слышна на любом расстоянии: группа `WEATHER` и её дети (гром).
    unlimited: bool,
    /// `m_currentVolume`, 0…255.
    volume: u8,
}

/// Дальность 3D-звука в его `minDist`: дальше `HEARING_END` звук молчит, от `HEARING_FADE` стихает. Решение пользователя
/// 25.10.2026: по затуханию FMOD 3 (`min/dist`, за `maxDist` — постоянная громкость) огонь, вода и кран r1m4 были слышны
/// за сотни метров; у оригинала далёкие узлы звука отсекает сцена, а её правило не восстановлено. Гром — без предела.
const HEARING_FADE: f32 = 4.5;
const HEARING_END: f32 = 6.0;

/// Звук из `sounds.xml` (`Sound3DServer::SoundItem`): файлы (у `DOUBLE` — начало и конец, у `TRIPLE` — начало,
/// петля, конец) и группа.
#[derive(Clone, Debug)]
pub struct Item {
    pub files: Vec<PathBuf>,
    pub group: usize,
}

/// Отсчёты образца: частота, каналы, PCM16 вперемешку.
struct Pcm {
    rate: u32,
    channels: u16,
    data: Vec<i16>,
}

/// Образец, который читает и декодирует фоновый поток: пусто — ещё грузится (голос молчит и ждёт), `None` — не
/// прочитался. Декодирование на главном потоке давало фриз на первом выстреле или взрыве каждого вида (OGG — десятки мс).
type Slot = std::sync::OnceLock<Option<Pcm>>;

enum Source {
    Sample(Arc<Slot>),
    /// Поток: отсчёты подкладывает главный поток (музыка — `Sound::update`, ролик — проигрыватель). Декодировать в
    /// потоке вывода нельзя: он держит замок микшера и не успевает — в звуке щелчки и шум.
    Queue(Arc<Mutex<Feed>>),
}

/// Очередь отсчётов потока: частота, каналы, отсчёты вперемешку, кончился ли поток.
#[derive(Default)]
pub struct Feed {
    pub rate: u32,
    pub channels: u16,
    pub data: std::collections::VecDeque<f32>,
    pub ended: bool,
}

struct OggStream {
    reader: lewton::inside_ogg::OggStreamReader<std::io::BufReader<std::fs::File>>,
    path: PathBuf,
    rate: u32,
    channels: u16,
    buf: Vec<i16>,
    at: usize,
}

impl OggStream {
    fn open(path: &Path) -> Option<OggStream> {
        let f = std::fs::File::open(path).ok()?;
        let reader = lewton::inside_ogg::OggStreamReader::new(std::io::BufReader::new(f)).ok()?;
        let (rate, channels) = (reader.ident_hdr.audio_sample_rate, reader.ident_hdr.audio_channels as u16);
        Some(OggStream { reader, path: path.to_path_buf(), rate, channels, buf: Vec::new(), at: 0 })
    }

    /// Дописать в очередь, пока в ней меньше `want` отсчётов; по концу файла — сначала (петля) или конец потока.
    fn fill(&mut self, feed: &Mutex<Feed>, looped: bool, want: usize, cancelled: Option<&AtomicBool>) {
        loop {
            if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) { return; }
            {
                let mut f = feed.lock().unwrap();
                if f.ended || f.data.len() >= want {
                    return;
                }
                if self.at < self.buf.len() {
                    f.data.extend(self.buf[self.at..].iter().map(|&x| x as f32 / 32768.0));
                    self.at = self.buf.len();
                    continue;
                }
            }
            match self.reader.read_dec_packet_itl() {
                Ok(Some(p)) => {
                    self.buf = p;
                    self.at = 0;
                }
                _ => {
                    let reopened = if looped { OggStream::open(&self.path) } else { None };
                    match reopened {
                        Some(o) => *self = o,
                        None => {
                            feed.lock().unwrap().ended = true;
                            return;
                        }
                    }
                }
            }
        }
    }
}

/// Декодирование музыки не занимает кадр игры. Отмена не ждёт диск или декодер в главном потоке;
/// очередь принадлежит только этой дорожке, поэтому смена музыки не смешивает старые и новые отсчёты.
struct MusicStream {
    #[cfg(test)]
    path: PathBuf,
    cancelled: Arc<AtomicBool>,
}

impl MusicStream {
    fn start(path: &Path, looped: bool) -> Option<(Self, Arc<Mutex<Feed>>)> {
        let feed = Arc::new(Mutex::new(Feed { rate: 48000, channels: 2, ..Default::default() }));
        let cancelled = Arc::new(AtomicBool::new(false));
        let (queue, stop, file) = (feed.clone(), cancelled.clone(), path.to_path_buf());
        std::thread::Builder::new().name("exm-music".into()).spawn(move || {
            if stop.load(Ordering::Relaxed) { return; }
            let Some(mut stream) = OggStream::open(&file) else {
                eprintln!("музыка: не открыть {}", file.display());
                queue.lock().unwrap().ended = true;
                return;
            };
            let want = music_ahead(stream.rate, stream.channels);
            {
                let mut q = queue.lock().unwrap();
                q.rate = stream.rate;
                q.channels = stream.channels;
            }
            while !stop.load(Ordering::Relaxed) {
                stream.fill(&queue, looped, want, Some(&stop));
                if queue.lock().unwrap().ended { break; }
                // Готова секунда вперёд: пауза музыки не заставляет поток декодировать весь файл.
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }).ok()?;
        Some((Self { #[cfg(test)] path: path.to_path_buf(), cancelled }, feed))
    }
}

impl Drop for MusicStream {
    fn drop(&mut self) { self.cancelled.store(true, Ordering::Relaxed); }
}

/// Канал микшера.
struct Voice {
    id: u64,
    source: Source,
    /// Позиция в кадрах (у образца — дробная, для смены частоты).
    pos: f64,
    looped: bool,
    group: usize,
    /// Своя громкость поверх групповой (`SetChannelVolume`), 0…1.
    volume: f32,
    /// Множитель частоты (`SetChannelFrequency` / базовая).
    freq: f32,
    at: Option<Vec3>,
    paused: bool,
    /// Мимо групп игры и `PauseAllSounds` (звук ролика).
    raw: bool,
    /// Поток: два соседних кадра для линейной интерполяции между ними (`pos` — доля пути от первого ко второму).
    pair: Option<[[f32; 2]; 2]>,
}

struct Mixer {
    rate: u32,
    /// Каналы добавляются с растущими номерами, удаление сохраняет порядок сведения.
    voices: Vec<Voice>,
    groups: Vec<Group>,
    listener: (Vec3, Vec3, Vec3),
    /// `PauseAllSounds`: окно неактивно или идёт ролик — всё стоит.
    all_paused: bool,
}

impl Mixer {
    fn voice_index(&self, id: u64) -> Option<usize> {
        self.voices.binary_search_by_key(&id, |voice| voice.id).ok()
    }

    /// Громкость и панорама канала: группа (0…255 → 0…1), своя, 3D — затухание FMOD 3 и сторона.
    fn gains(&self, v: &Voice) -> (f32, f32) {
        if v.raw {
            return (v.volume, v.volume);
        }
        let g = &self.groups[v.group];
        let base = g.volume as f32 / 255.0 * v.volume;
        let Some(at) = v.at else { return (base, base) };
        let (pos, fwd, up) = self.listener;
        let d = at - pos;
        let dist = d.length();
        let mut att = if dist <= g.min_dist { 1.0 } else { g.min_dist / dist.min(g.max_dist) };
        if !g.unlimited {
            let (fade, end) = (g.min_dist * HEARING_FADE, g.min_dist * HEARING_END);
            att *= ((end - dist) / (end - fade)).clamp(0.0, 1.0);
        }
        let right = up.cross(fwd).normalize_or_zero();
        // Левая система координат игры: «вправо» — up × forward.
        let pan = if dist > 0.001 { (d / dist).dot(right).clamp(-1.0, 1.0) } else { 0.0 };
        let a = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
        (base * att * a.cos() * std::f32::consts::SQRT_2, base * att * a.sin() * std::f32::consts::SQRT_2)
    }

    fn render(&mut self, out: &mut [f32], channels: usize) {
        out.iter_mut().for_each(|s| *s = 0.0);
        let frames = out.len() / channels;
        let rate = self.rate as f64;
        let mut done = Vec::new();
        for i in 0..self.voices.len() {
            let (gl, gr) = self.gains(&self.voices[i]);
            let all_paused = self.all_paused;
            let v = &mut self.voices[i];
            // Голос с NaN в громкости (место или слушатель в NaN, №281) молчит: иначе сумма всех голосов — NaN, и
            // устройство молчит целиком, пока такой голос не на паузе.
            if v.paused || (all_paused && !v.raw) || !(gl.is_finite() && gr.is_finite()) {
                continue;
            }
            for f in 0..frames {
                let s = match &mut v.source {
                    Source::Sample(slot) => {
                        let p = match slot.get() {
                            // Ещё грузится: голос ждёт с начала.
                            None => break,
                            Some(None) => {
                                done.push(v.id);
                                break;
                            }
                            Some(Some(p)) => p,
                        };
                        let n = p.data.len() / p.channels as usize;
                        if n == 0 {
                            done.push(v.id);
                            break;
                        }
                        let mut idx = v.pos as usize;
                        if idx >= n {
                            if !v.looped {
                                done.push(v.id);
                                break;
                            }
                            v.pos %= n as f64;
                            idx = v.pos as usize;
                        }
                        // Линейная интерполяция между соседними кадрами (частота образца и вывода разные: без неё — звон).
                        let c = p.channels as usize;
                        let next = if idx + 1 < n { idx + 1 } else if v.looped { 0 } else { idx };
                        let t = (v.pos - idx as f64) as f32;
                        let get = |i: usize, ch: usize| p.data[i * c + ch.min(c - 1)] as f32 / 32768.0;
                        let l = get(idx, 0) + (get(next, 0) - get(idx, 0)) * t;
                        let r = get(idx, 1) + (get(next, 1) - get(idx, 1)) * t;
                        v.pos += p.rate as f64 / rate * v.freq as f64;
                        [l, r]
                    }
                    Source::Queue(q) => {
                        let mut q = q.lock().unwrap();
                        let c = q.channels.max(1) as usize;
                        let mut pop = |q: &mut Feed| -> Option<[f32; 2]> {
                            if q.data.len() < c {
                                return None;
                            }
                            let l = q.data.pop_front().unwrap_or(0.0);
                            let r = if c > 1 { q.data.pop_front().unwrap_or(l) } else { l };
                            for _ in 2..c {
                                q.data.pop_front();
                            }
                            Some([l, r])
                        };
                        if v.pair.is_none() {
                            match (pop(&mut q), pop(&mut q)) {
                                (Some(a), Some(b)) => v.pair = Some([a, b]),
                                (Some(a), None) => v.pair = Some([a, a]),
                                _ => {
                                    if q.ended {
                                        done.push(v.id);
                                        break;
                                    }
                                    continue;
                                }
                            }
                        }
                        let [a, b] = v.pair.unwrap_or_default();
                        let t = v.pos as f32;
                        let out = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                        v.pos += q.rate as f64 / rate;
                        let mut ended = false;
                        while v.pos >= 1.0 {
                            v.pos -= 1.0;
                            let [_, b] = v.pair.unwrap_or_default();
                            match pop(&mut q) {
                                Some(n) => v.pair = Some([b, n]),
                                // Очередь пуста: конец потока — или главный поток не успел (ждём на месте).
                                None if q.ended => {
                                    ended = true;
                                    break;
                                }
                                None => {
                                    v.pos = 0.0;
                                    break;
                                }
                            }
                        }
                        if ended {
                            done.push(v.id);
                            break;
                        }
                        out
                    }
                };
                // Моно образец в 3D — по панораме; стерео — каналы как есть.
                let (l, r) = if v.at.is_some() { let m = (s[0] + s[1]) * 0.5; (m * gl, m * gr) } else { (s[0] * gl, s[1] * gr) };
                if channels >= 2 {
                    out[f * channels] += l;
                    out[f * channels + 1] += r;
                } else {
                    out[f * channels] += (l + r) * 0.5;
                }
            }
        }
        if !done.is_empty() {
            // Номера завершённых каналов уже в порядке обхода voices.
            let mut done = done.into_iter().peekable();
            self.voices.retain(|voice| {
                if done.peek() == Some(&voice.id) {
                    done.next();
                    return false;
                }
                true
            });
        }
        for s in out.iter_mut() {
            // `clamp` NaN пропускает: последняя защита вывода (№281).
            *s = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
        }
    }
}

/// Звуковая система.
pub struct Sound {
    mixer: Option<Arc<Mutex<Mixer>>>,
    _stream: Option<cpal::Stream>,
    /// Звук включён (`snd_Enable` и окно), и устройство вывода, которое просили (пусто — системное по умолчанию).
    on: bool,
    device: String,
    pub groups: Vec<Group>,
    group_ids: HashMap<String, usize>,
    pub items: HashMap<String, Item>,
    cache: HashMap<PathBuf, Arc<Slot>>,
    /// Очередь фонового потока чтения образцов (заводится при первом звуке).
    loader: Option<std::sync::mpsc::Sender<(PathBuf, Arc<Slot>)>>,
    next_id: u64,
    /// Музыка (`PlayMusic`): играющий канал, следующая и её петля, затухание (`m_CurValue`, `m_MaxValue`).
    music: Option<u64>,
    next_music: Option<(PathBuf, bool)>,
    fade: Option<f32>,
    max_music: i32,
    fade_time: f32,
    /// Файл играющей музыки и отмена её фонового декодера.
    music_src: Option<MusicStream>,
}

/// Сколько отсчётов музыки держать готовыми: секунда (кадр игры может затянуться).
fn music_ahead(rate: u32, channels: u16) -> usize {
    rate as usize * channels.max(1) as usize
}

impl Sound {
    /// `CM3DSoundManager::Init` и `Sound3DServer`: группы из `SoundGroups.xml`, звуки из `sounds.xml`; `device` —
    /// открыть устройство вывода с этим именем (пусто — системное по умолчанию), `None` — без звука.
    pub fn new(game: &Game, device: Option<&str>) -> Sound {
        let mut groups = Vec::new();
        let path = game.config_str("snd_pathToSoundGroups").unwrap_or("data\\sounds\\SoundGroups.xml").to_string();
        if let Ok(doc) = crate::formats::xml::load(&game.resolve(&path)) {
            for g in doc.children_named("group") {
                load_group(g, None, &mut groups);
            }
        }
        let group_ids: HashMap<String, usize> = groups.iter().enumerate().map(|(i, g)| (g.name.to_ascii_uppercase(), i)).collect();
        let mut items = HashMap::new();
        let path = game.config_str("snd_pathToSounds").unwrap_or("data\\sounds\\sounds.xml").to_string();
        if let Ok(doc) = crate::formats::xml::load(&game.resolve(&path)) {
            for m in doc.children_named("model") {
                let Some(id) = m.attr("id") else { continue };
                let group = m.attr("group").and_then(|g| group_ids.get(&g.to_ascii_uppercase())).copied().unwrap_or(GROUP_3D.min(groups.len().saturating_sub(1)));
                let files: Vec<PathBuf> = match m.attr("type").map(str::trim) {
                    Some("DOUBLE") => ["file_start", "file_end"].iter().filter_map(|k| m.attr(k)).map(|f| game.resolve(f)).collect(),
                    Some("TRIPLE") => ["file_start", "file_loop", "file_end"].iter().filter_map(|k| m.attr(k)).map(|f| game.resolve(f)).collect(),
                    Some("FAKE") => Vec::new(),
                    _ => m.attr("file").map(|f| vec![game.resolve(f)]).unwrap_or_default(),
                };
                items.insert(id.to_ascii_lowercase(), Item { files, group });
            }
        }
        let mut s = Sound { mixer: None, _stream: None, on: false, device: String::new(), groups, group_ids, items, cache: HashMap::new(), loader: None, next_id: 1, music: None, next_music: None, fade: None, max_music: 255, fade_time: 2.0, music_src: None };
        if let Some(name) = device {
            if game.config_str("snd_Enable").is_none_or(|v| v.trim().eq_ignore_ascii_case("true") || v.trim() == "1") {
                s.on = true;
                s.open_device(name);
            }
        }
        s
    }

    /// Сменить устройство вывода на ходу (своё, у FMOD 3 оригинала выбора нет — решение пользователя 21.11.2026,
    /// №322): микшер с голосами, музыкой и громкостями тот же, новым становится только поток вывода. Пусто — системное.
    pub fn set_device(&mut self, name: &str) {
        if self.on && (name != self.device || self._stream.is_none()) {
            self.open_device(name);
        }
    }

    /// Открыть устройство `name` (нет такого — системное по умолчанию). Прежний поток закрывается до нового: оба
    /// разом звали бы `render` одного микшера и вели голоса вдвое быстрее.
    fn open_device(&mut self, name: &str) {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        self._stream = None;
        self.device = name.to_string();
        let host = cpal::default_host();
        let named = if name.is_empty() { None } else { host.output_devices().ok().and_then(|mut all| all.find(|d| d.name().is_ok_and(|n| n == name))) };
        if !name.is_empty() && named.is_none() {
            eprintln!("звук: устройства «{name}» нет — системное по умолчанию");
        }
        let Some(device) = named.or_else(|| host.default_output_device()) else {
            eprintln!("звук: нет устройства вывода");
            return;
        };
        let Ok(config) = device.default_output_config() else { return };
        let channels = config.channels() as usize;
        let rate = config.sample_rate().0;
        // Частота устройства нужна микшеру только в `render` (шаг голоса — частота образца к ней).
        let mixer = match &self.mixer {
            Some(m) => {
                m.lock().unwrap().rate = rate;
                m.clone()
            }
            None => Arc::new(Mutex::new(Mixer { rate, voices: Vec::new(), groups: self.groups.clone(), listener: (Vec3::ZERO, Vec3::Z, Vec3::Y), all_paused: false })),
        };
        let m = mixer.clone();
        let err = |e| eprintln!("звук: {e}");
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => device.build_output_stream(&config.into(), move |out: &mut [f32], _| m.lock().unwrap().render(out, channels), err, None),
            cpal::SampleFormat::I16 => {
                let mut tmp = Vec::new();
                device.build_output_stream(
                    &config.into(),
                    move |out: &mut [i16], _| {
                        tmp.resize(out.len(), 0.0);
                        m.lock().unwrap().render(&mut tmp, channels);
                        for (o, s) in out.iter_mut().zip(&tmp) {
                            *o = (s * 32767.0) as i16;
                        }
                    },
                    err,
                    None,
                )
            }
            f => {
                eprintln!("звук: формат вывода {f:?} не поддержан");
                return;
            }
        };
        match stream {
            Ok(st) => {
                if st.play().is_ok() {
                    println!("звук: {}, {rate} Гц, каналов {channels}", device.name().unwrap_or_default());
                    self.mixer = Some(mixer);
                    self._stream = Some(st);
                }
            }
            Err(e) => eprintln!("звук: {e}"),
        }
        // Выбранное не открылось — системное; имя остаётся просьбой, чтобы `set_device` с ним не рвал поток снова.
        if self._stream.is_none() && !name.is_empty() {
            self.open_device("");
            self.device = name.to_string();
        }
    }

    /// Имена устройств вывода для списка настроек (`cpal`, хост системы).
    pub fn output_devices() -> Vec<String> {
        use cpal::traits::{DeviceTrait, HostTrait};
        let mut names: Vec<String> = cpal::default_host().output_devices().map(|all| all.filter_map(|d| d.name().ok()).collect()).unwrap_or_default();
        names.dedup();
        names
    }

    pub fn enabled(&self) -> bool {
        self.mixer.is_some()
    }

    /// Номер группы по имени.
    pub fn group(&self, name: &str) -> Option<usize> {
        self.group_ids.get(&name.to_ascii_uppercase()).copied()
    }

    /// `SetGroupVolume`: группа и все её потомки — `volume × множитель` (0…255).
    pub fn set_group_volume(&mut self, group: usize, volume: i32) {
        for i in 0..self.groups.len() {
            if self.kind_of(i, group) {
                let v = (volume as f32 * self.groups[i].mult) as i32;
                self.groups[i].volume = v.clamp(0, 255) as u8;
            }
        }
        if let Some(m) = &self.mixer {
            m.lock().unwrap().groups = self.groups.clone();
        }
    }

    /// Громкость музыки из настроек (`mus_Volume`: `SetGroupVolume(MUSIC)` и `SetMaxVolume`).
    pub fn set_music_volume(&mut self, volume: i32) {
        self.max_music = volume;
        self.set_group_volume(GROUP_MUSIC, volume);
    }

    fn kind_of(&self, mut g: usize, ancestor: usize) -> bool {
        loop {
            if g == ancestor {
                return true;
            }
            match self.groups[g].parent {
                Some(p) => g = p,
                None => return false,
            }
        }
    }

    /// Образец файла: из кэша или в очередь фонового чтения (голос зазвучит, когда он готов).
    fn pcm(&mut self, path: &Path) -> Option<Arc<Slot>> {
        if let Some(p) = self.cache.get(path) {
            return (!matches!(p.get(), Some(None))).then(|| p.clone());
        }
        let slot = Arc::new(Slot::new());
        let loader = self.loader.get_or_insert_with(|| {
            let (tx, rx) = std::sync::mpsc::channel::<(PathBuf, Arc<Slot>)>();
            let _ = std::thread::Builder::new().name("звук: чтение".into()).spawn(move || {
                crate::perf::quiet_thread();
                for (path, slot) in rx {
                    let p = crate::perf::disk(crate::perf::Disk::Sound, || load_pcm(&path));
                    if p.is_none() {
                        eprintln!("звук: не прочитать {}", path.display());
                    }
                    let _ = slot.set(p);
                }
            });
            tx
        });
        let _ = loader.send((path.to_path_buf(), slot.clone()));
        self.cache.insert(path.to_path_buf(), slot.clone());
        Some(slot)
    }

    /// Сыграть файл (`PlaySound2D` / `PlaySound3D`): канал или `None`.
    pub fn play_file(&mut self, path: &Path, group: usize, at: Option<Vec3>, looped: bool) -> Option<u64> {
        // Звук на общей паузе (окно в фоне, ролик) стоит: разовый, начатый сейчас, никто не услышит, а копился бы в
        // списке голосов, пока игра идёт в фоне, — и кадр дорожал бы без предела.
        if !looped && self.mixer.as_ref()?.lock().unwrap().all_paused {
            return None;
        }
        let pcm = self.pcm(path)?;
        let id = self.next_id;
        self.next_id += 1;
        let v = Voice { id, source: Source::Sample(pcm), pos: 0.0, looped, group, volume: 1.0, freq: 1.0, at, paused: false, raw: false, pair: None };
        self.mixer.as_ref()?.lock().unwrap().voices.push(v);
        Some(id)
    }

    /// Сыграть звук `sounds.xml` по имени: `part` — номер файла (у `DOUBLE`/`TRIPLE`).
    pub fn play(&mut self, id: &str, part: usize, at: Option<Vec3>, looped: bool) -> Option<u64> {
        let item = self.items.get(&id.to_ascii_lowercase())?.clone();
        let file = item.files.get(part)?.clone();
        self.play_file(&file, item.group, at, looped)
    }

    /// Разовый звук `sounds.xml` в чужой группе и с усилением (может быть больше 1) — для своих звуков движка, которых
    /// оригинал не играет и громкость которых в данных не подобрана (щелчок передач, №135).
    pub fn play_gained(&mut self, id: &str, group: usize, at: Option<Vec3>, gain: f32) -> Option<u64> {
        let item = self.items.get(&id.to_ascii_lowercase())?.clone();
        let ch = self.play_file(item.files.first()?, group, at, false)?;
        self.with(ch, |v| v.volume = gain.max(0.0));
        Some(ch)
    }

    /// Место не из чисел (тело в NaN, №281) не ставится — голос остаётся, где был.
    pub fn set_position(&self, ch: u64, at: Vec3) {
        if at.is_finite() {
            self.with(ch, |v| v.at = Some(at));
        }
    }

    /// Частота канала множителем от базовой (`SetChannelFrequency`).
    pub fn set_frequency(&self, ch: u64, freq: f32) {
        if freq.is_finite() {
            self.with(ch, |v| v.freq = freq.max(0.01));
        }
    }

    pub fn set_volume(&self, ch: u64, volume: f32) {
        if volume.is_finite() {
            self.with(ch, |v| v.volume = volume.clamp(0.0, 1.0));
        }
    }

    /// `SetChannelLoopMode`.
    pub fn set_looped(&self, ch: u64, looped: bool) {
        self.with(ch, |v| v.looped = looped);
    }

    /// Дальше этого звук не слышен: `maxDist` его группы, но не дальше `HEARING_END` её `minDist` (кроме грома).
    pub fn max_dist(&self, id: &str) -> Option<f32> {
        let item = self.items.get(&id.to_ascii_lowercase())?;
        (!item.files.is_empty()).then(|| self.groups.get(item.group).map_or(1500.0, |g| if g.unlimited { g.max_dist } else { g.max_dist.min(g.min_dist * HEARING_END) }))
    }

    /// Частей у звука `sounds.xml` (у `DOUBLE` — 2, у `TRIPLE` — 3).
    pub fn parts(&self, id: &str) -> usize {
        self.items.get(&id.to_ascii_lowercase()).map_or(0, |i| i.files.len())
    }

    pub fn stop(&self, ch: u64) {
        if let Some(m) = &self.mixer {
            let mut m = m.lock().unwrap();
            if let Some(i) = m.voice_index(ch) {
                m.voices.remove(i);
            }
        }
    }

    pub fn is_playing(&self, ch: u64) -> bool {
        self.mixer.as_ref().is_some_and(|m| m.lock().unwrap().voice_index(ch).is_some())
    }

    /// `PauseAllSounds` (кроме музыки — `PauseGroup`): пауза игры.
    pub fn pause_group(&self, group: usize, pause: bool) {
        if let Some(m) = &self.mixer {
            let mut m = m.lock().unwrap();
            let kinds: Vec<bool> = (0..self.groups.len()).map(|g| self.kind_of(g, group)).collect();
            for v in m.voices.iter_mut().filter(|v| kinds.get(v.group).copied().unwrap_or(false)) {
                v.paused = pause;
            }
        }
    }

    /// Поток отсчётов ролика: канал и очередь, куда их класть.
    pub fn play_feed(&mut self, rate: u32, channels: u16) -> Option<(u64, Arc<Mutex<Feed>>)> {
        let mixer = self.mixer.clone()?;
        let feed = Arc::new(Mutex::new(Feed { rate, channels, ..Default::default() }));
        let id = self.next_id;
        self.next_id += 1;
        mixer.lock().unwrap().voices.push(Voice { id, source: Source::Queue(feed.clone()), pos: 0.0, looped: false, group: 0, volume: 1.0, freq: 1.0, at: None, paused: false, raw: true, pair: None });
        Some((id, feed))
    }

    /// `PauseAllSounds`.
    pub fn pause_all(&self, pause: bool) {
        if let Some(m) = &self.mixer {
            m.lock().unwrap().all_paused = pause;
        }
    }

    /// `StopGroup`.
    pub fn stop_group(&self, group: usize) {
        if let Some(m) = &self.mixer {
            let kinds: Vec<bool> = (0..self.groups.len()).map(|g| self.kind_of(g, group)).collect();
            m.lock().unwrap().voices.retain(|v| !kinds.get(v.group).copied().unwrap_or(false));
        }
    }

    fn with(&self, ch: u64, f: impl FnOnce(&mut Voice)) {
        if let Some(m) = &self.mixer {
            let mut m = m.lock().unwrap();
            if let Some(i) = m.voice_index(ch) {
                f(&mut m.voices[i]);
            }
        }
    }

    /// `SetListenerPosition`: камера — место, взгляд, верх.
    pub fn set_listener(&self, pos: Vec3, forward: Vec3, up: Vec3) {
        // Камера в NaN оглушила бы все звуки в мире (№281): слушатель остаётся на прежнем месте.
        if !(pos.is_finite() && forward.is_finite() && up.is_finite()) {
            return;
        }
        if let Some(m) = &self.mixer {
            m.lock().unwrap().listener = (pos, forward.normalize_or(Vec3::Z), up.normalize_or(Vec3::Y));
        }
    }

    /// `PlayMusic`: `immediate` — сразу, иначе музыка затихает за время смены и следующая начинается с начала.
    pub fn play_music(&mut self, path: &Path, looped: bool, immediate: bool) {
        if !immediate && self.music.is_some_and(|m| self.is_playing(m)) {
            self.next_music = Some((path.to_path_buf(), looped));
            self.fade = Some(self.max_music as f32);
            return;
        }
        self.next_music = None;
        self.fade = None;
        self.stop_group(GROUP_MUSIC);
        self.music = None;
        self.music_src = None;
        let Some(mixer) = self.mixer.clone() else { return };
        let Some((stream, feed)) = MusicStream::start(path, looped) else {
            eprintln!("музыка: не открыть {}", path.display());
            return;
        };
        let id = self.next_id;
        self.next_id += 1;
        mixer.lock().unwrap().voices.push(Voice { id, source: Source::Queue(feed.clone()), pos: 0.0, looped, group: GROUP_MUSIC, volume: 1.0, freq: 1.0, at: None, paused: false, raw: false, pair: None });
        self.music_src = Some(stream);
        self.music = Some(id);
        let max = self.max_music;
        self.set_group_volume(GROUP_MUSIC, max);
    }

    /// Музыка играет.
    pub fn music_playing(&self) -> bool {
        self.music.is_some_and(|m| self.is_playing(m))
    }

    /// Файл играющей музыки (для проверок).
    #[cfg(test)]
    pub fn music_file(&self) -> Option<PathBuf> {
        self.music_src.as_ref().map(|m| m.path.clone())
    }

    /// Сколько голосов в микшере (проверки и `exm_perf.log`).
    pub fn voice_count(&self) -> usize {
        self.mixer.as_ref().map_or(0, |m| m.lock().unwrap().voices.len())
    }

    pub fn dump_info(&self) {
        println!("********** DUMPING SOUND INFO ********************");
        if let Some(mixer) = self.mixer.as_ref().and_then(|m| m.lock().ok()) {
            for v in &mixer.voices {
                println!("channel={} group={} paused={} looped={} volume={} frequency={} position={:?} frame={}", v.id, v.group, v.paused, v.looped, v.volume, v.freq, v.at, v.pos);
            }
        }
        println!("********** END DUMPING SOUND INFO ****************");
    }

    /// Микшер без устройства: каналы живут, пока их не выведут (для проверок).
    #[cfg(test)]
    pub fn with_test_mixer(game: &Game) -> Sound {
        let mut s = Sound::new(game, None);
        s.mixer = Some(Arc::new(Mutex::new(Mixer { rate: 48000, voices: Vec::new(), groups: s.groups.clone(), listener: (Vec3::ZERO, Vec3::Z, Vec3::Y), all_paused: false })));
        s.set_music_volume(100);
        s
    }

    /// Отладка музыки: громкость группы, пауза микшера, голос музыки (на паузе ли).
    pub fn debug_state(&self) -> String {
        let Some(m) = &self.mixer else { return "без устройства".into() };
        let m = m.lock().unwrap();
        let voice = self.music.and_then(|id| m.voices.iter().find(|v| v.id == id)).map(|v| v.paused);
        format!("громкость {}/{}, всё на паузе {}, голос музыки {:?}", m.groups[GROUP_MUSIC].volume, self.max_music, m.all_paused, voice)
    }

    /// Следующая музыка ждёт, пока затихнет нынешняя.
    pub fn music_pending(&self) -> bool {
        self.next_music.is_some()
    }

    pub fn stop_music(&mut self) {
        self.stop_group(GROUP_MUSIC);
        self.music_src = None;
        self.music = None;
        self.next_music = None;
        self.fade = None;
    }

    /// `CM3DSoundManager::Update`: затухание смены музыки.
    pub fn update(&mut self, dt: f32) {
        let Some(cur) = self.fade else { return };
        let v = cur - self.max_music as f32 / self.fade_time * dt;
        if v <= 0.0 {
            if let Some((p, l)) = self.next_music.take() {
                self.play_music(&p, l, true);
            }
            self.fade = None;
        } else {
            self.fade = Some(v);
            self.set_group_volume(GROUP_MUSIC, v as i32);
        }
    }
}

/// `CM3DSoundManager::_LoadSoundGroupFromXml`.
fn load_group(e: &crate::formats::xml::Element, parent: Option<usize>, out: &mut Vec<Group>) {
    let p = parent.map(|p| out[p].clone());
    let mut g = Group { name: e.attr("id").unwrap_or("").to_string(), parent, mult: p.as_ref().map_or(1.0, |p| p.mult), min_dist: p.as_ref().map_or(10.0, |p| p.min_dist), max_dist: p.as_ref().map_or(1500.0, |p| p.max_dist), unlimited: p.as_ref().is_some_and(|p| p.unlimited), volume: 0 };
    g.unlimited |= g.name.eq_ignore_ascii_case("WEATHER");
    if let Some(v) = e.attr_f32("volume") {
        g.mult = v * 0.01;
    }
    if let Some(v) = e.attr_f32("minDist") {
        g.min_dist = v;
    }
    if let Some(v) = e.attr_f32("maxDist") {
        g.max_dist = v;
    }
    if g.min_dist * 2.0 > g.max_dist {
        g.max_dist = g.min_dist * 2.0;
    }
    if out.iter().any(|x| x.name.eq_ignore_ascii_case(&g.name)) {
        eprintln!("звук: повтор группы {}", g.name);
        return;
    }
    let id = out.len();
    out.push(g);
    for c in e.children_named("group") {
        load_group(c, Some(id), out);
    }
}

/// Образец целиком: `wav` (PCM16) или `ogg`.
fn load_pcm(path: &Path) -> Option<Pcm> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.starts_with(b"RIFF") {
        return parse_wav(&bytes);
    }
    let mut r = lewton::inside_ogg::OggStreamReader::new(std::io::Cursor::new(bytes)).ok()?;
    let (rate, channels) = (r.ident_hdr.audio_sample_rate, r.ident_hdr.audio_channels as u16);
    let mut data = Vec::new();
    while let Ok(Some(p)) = r.read_dec_packet_itl() {
        data.extend(p);
    }
    Some(Pcm { rate, channels, data })
}

fn parse_wav(b: &[u8]) -> Option<Pcm> {
    let u16le = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let u32le = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let (mut channels, mut rate, mut bits) = (1, 22050, 16);
    let mut i = 12;
    while i + 8 <= b.len() {
        let (id, size) = (&b[i..i + 4], u32le(i + 4) as usize);
        let body = i + 8;
        if id == b"fmt " && body + 16 <= b.len() {
            channels = u16le(body + 2);
            rate = u32le(body + 4);
            bits = u16le(body + 14);
        } else if id == b"data" {
            let end = (body + size).min(b.len());
            let data: Vec<i16> = if bits == 8 {
                b[body..end].iter().map(|&x| ((x as i16) - 128) << 8).collect()
            } else {
                b[body..end].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect()
            };
            return Some(Pcm { rate, channels: channels.max(1), data });
        }
        i = body + size + (size & 1);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn background_music_keeps_pcm_and_releases_its_queue() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let file = game.resolve("data/music/driving.ogg");
        let clock = std::time::Instant::now();
        let mut decoder = OggStream::open(&file).unwrap();
        let (rate, channels) = (decoder.rate, decoder.channels);
        let expected = Mutex::new(Feed { rate, channels, ..Default::default() });
        decoder.fill(&expected, true, music_ahead(rate, channels), None);
        let old_ms = clock.elapsed().as_secs_f64()*1000.0;
        let expected = expected.into_inner().unwrap().data;
        assert!(!expected.is_empty());
        let clock = std::time::Instant::now();
        let (stream, feed) = MusicStream::start(&file, true).unwrap();
        let launch_ms = clock.elapsed().as_secs_f64()*1000.0;
        let deadline = std::time::Instant::now()+std::time::Duration::from_secs(5);
        loop {
            let actual = feed.lock().unwrap();
            if actual.data.len()>=expected.len() {
                assert_eq!((actual.rate,actual.channels),(rate,channels));
                assert_eq!(actual.data,expected, "фон не должен менять отсчёты и их порядок");
                break;
            }
            assert!(!actual.ended, "поток завершился до первой секунды");
            assert!(std::time::Instant::now()<deadline, "декодер не подготовил музыку");
            drop(actual);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let queue = Arc::downgrade(&feed);
        drop(stream);
        drop(feed);
        while queue.strong_count()>0 && std::time::Instant::now()<deadline {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(queue.strong_count(),0, "отмена должна освободить очередь фонового потока");
        println!("первая секунда музыки: прежняя синхронная подготовка {old_ms:.3} мс; фоновый запуск {launch_ms:.3} мс");
    }

    /// Поток 44,1 кГц на вывод 48 кГц — с интерполяцией: синус 1 кГц выходит гладким (у «ступенчатого» пересчёта
    /// часть шагов нулевые, часть — двойные; это слышно как звон).
    #[test]
    fn stream_resamples_smoothly() {
        let feed = Arc::new(Mutex::new(Feed { rate: 44100, channels: 2, ..Default::default() }));
        {
            let mut f = feed.lock().unwrap();
            for i in 0..44100 {
                let x = (i as f32 * std::f32::consts::TAU * 1000.0 / 44100.0).sin() * 0.5;
                f.data.push_back(x);
                f.data.push_back(x);
            }
            f.ended = true;
        }
        let voice = Voice { id: 1, source: Source::Queue(feed), pos: 0.0, looped: false, group: 0, volume: 1.0, freq: 1.0, at: None, paused: false, raw: true, pair: None };
        let mut m = Mixer { rate: 48000, voices: vec![voice], groups: vec![], listener: (Vec3::ZERO, Vec3::Z, Vec3::Y), all_paused: false };
        let mut out = vec![0.0f32; 2 * 4800];
        m.render(&mut out, 2);
        let ideal = std::f32::consts::TAU * 1000.0 / 48000.0 * 0.5;
        let steps: Vec<f32> = out.chunks(2).map(|c| c[0]).collect::<Vec<_>>().windows(2).map(|w| (w[1] - w[0]).abs()).collect();
        let max = steps.iter().cloned().fold(0.0, f32::max);
        assert!(max < ideal * 1.15, "шаг {max} при идеале {ideal}");
    }

    /// Голос в NaN (мотор машины, чьё тело ушло в NaN, №281) не глушит остальные: без защиты сумма вывода — NaN, и
    /// весь звук мира молчал, пока игра не вставала на паузу (меню, город).
    #[test]
    fn nan_voice_does_not_silence_the_mix() {
        let feed = |x: f32| {
            let f = Arc::new(Mutex::new(Feed { rate: 48000, channels: 1, ..Default::default() }));
            f.lock().unwrap().data.extend(std::iter::repeat(x).take(4800));
            Source::Queue(f)
        };
        let voice = |id, x, at| Voice { id, source: feed(x), pos: 0.0, looped: false, group: 0, volume: 1.0, freq: 1.0, at: Some(at), paused: false, raw: false, pair: None };
        let group = Group { name: "3D".into(), parent: None, mult: 1.0, min_dist: 10.0, max_dist: 100.0, unlimited: false, volume: 255 };
        let mut m = Mixer { rate: 48000, voices: vec![voice(1, 0.5, Vec3::new(0.0, 0.0, 5.0)), voice(2, 0.5, Vec3::NAN)], groups: vec![group], listener: (Vec3::ZERO, Vec3::Z, Vec3::Y), all_paused: false };
        let mut out = vec![0.0f32; 2 * 480];
        m.render(&mut out, 2);
        assert!(out.iter().all(|s| s.is_finite()), "в выводе NaN");
        assert!(out[200] > 0.1 && out[201] > 0.1, "живой голос не слышен: {} {}", out[200], out[201]);
    }

    /// Группы и звуки игры читаются; громкость группы — настройка × множитель; WAV читается.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn groups_and_items() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut s = Sound::new(&game, None);
        assert_eq!(s.groups[GROUP_MUSIC].name, "MUSIC");
        let gun = s.group("GUNFIRE").expect("GUNFIRE");
        s.set_group_volume(GROUP_3D, 100);
        // 160 × 0,01 во float — 1,5999999: усечение даёт 159, как у оригинала.
        assert_eq!(s.groups[gun].volume, 159);
        assert_eq!(s.groups[gun].min_dist, 30.0);
        let item = s.items.get("s_crash_metal01").expect("звук").clone();
        let pcm = load_pcm(&item.files[0]).expect("wav");
        assert!(pcm.rate > 0 && !pcm.data.is_empty());
    }

    /// №322: смена устройства вывода — новый поток на том же микшере (голоса и громкости живут дальше); устройства
    /// нет — системное, и повтор той же просьбы поток не трогает. Без устройств вывода (песочница) проверять нечего.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn output_device_switches_on_same_mixer() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let names = Sound::output_devices();
        let mut s = Sound::new(&game, Some(""));
        let (Some(mixer), Some(last)) = (s.mixer.clone(), names.last().cloned()) else { return };
        s.set_device(&last);
        assert!(Arc::ptr_eq(&mixer, s.mixer.as_ref().unwrap()) && s._stream.is_some(), "{last}");
        s.set_device("нет такого устройства");
        assert!(s._stream.is_some() && s.device == "нет такого устройства");
        let before = s._stream.as_ref().map(|st| st as *const cpal::Stream);
        s.set_device("нет такого устройства");
        assert_eq!(before, s._stream.as_ref().map(|st| st as *const cpal::Stream));
        // Звук выключен (`snd_Enable`, прогон без окна) — смена ничего не открывает.
        let mut off = Sound::new(&game, None);
        off.set_device(&last);
        assert!(!off.enabled());
    }
}
