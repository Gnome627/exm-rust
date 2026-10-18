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
use std::sync::{Arc, Mutex};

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
    /// `m_currentVolume`, 0…255.
    volume: u8,
}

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

enum Source {
    Sample(Arc<Pcm>),
    Stream(Box<OggStream>),
    /// Звук ролика: отсчёты подкладывает проигрыватель; играет и при `PauseAllSounds`, громкостью без групп игры
    /// (у оригинала звук ролика выводит DirectShow, мимо FMOD).
    Queue(Arc<Mutex<Feed>>),
}

/// Очередь отсчётов ролика: частота, каналы, отсчёты вперемешку, кончился ли поток.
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

    /// Следующий кадр (по отсчёту на канал); конец — `None`.
    fn frame(&mut self, looped: bool) -> Option<[f32; 2]> {
        while self.at + self.channels as usize > self.buf.len() {
            match self.reader.read_dec_packet_itl() {
                Ok(Some(p)) => {
                    self.buf = p;
                    self.at = 0;
                }
                _ => {
                    if !looped {
                        return None;
                    }
                    *self = OggStream::open(&self.path)?;
                }
            }
        }
        let l = self.buf[self.at] as f32 / 32768.0;
        let r = if self.channels > 1 { self.buf[self.at + 1] as f32 / 32768.0 } else { l };
        self.at += self.channels as usize;
        Some([l, r])
    }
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
}

struct Mixer {
    rate: u32,
    voices: Vec<Voice>,
    groups: Vec<Group>,
    listener: (Vec3, Vec3, Vec3),
    /// `PauseAllSounds`: окно неактивно или идёт ролик — всё стоит.
    all_paused: bool,
}

impl Mixer {
    /// Громкость и панорама канала: группа (0…255 → 0…1), своя, 3D — затухание FMOD 3 и сторона.
    fn gains(&self, v: &Voice) -> (f32, f32) {
        if matches!(v.source, Source::Queue(_)) {
            return (v.volume, v.volume);
        }
        let g = &self.groups[v.group];
        let base = g.volume as f32 / 255.0 * v.volume;
        let Some(at) = v.at else { return (base, base) };
        let (pos, fwd, up) = self.listener;
        let d = at - pos;
        let dist = d.length();
        let att = if dist <= g.min_dist { 1.0 } else { g.min_dist / dist.min(g.max_dist) };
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
            if v.paused || (all_paused && !matches!(v.source, Source::Queue(_))) {
                continue;
            }
            for f in 0..frames {
                let s = match &mut v.source {
                    Source::Sample(p) => {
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
                        let c = p.channels as usize;
                        let l = p.data[idx * c] as f32 / 32768.0;
                        let r = if c > 1 { p.data[idx * c + 1] as f32 / 32768.0 } else { l };
                        v.pos += p.rate as f64 / rate * v.freq as f64;
                        [l, r]
                    }
                    Source::Stream(s) => {
                        // Поток — без смены частоты: кадры источника по частоте вывода.
                        v.pos += s.rate as f64 / rate;
                        let mut last = [0.0; 2];
                        let mut ended = false;
                        while v.pos >= 1.0 {
                            v.pos -= 1.0;
                            match s.frame(v.looped) {
                                Some(x) => last = x,
                                None => {
                                    ended = true;
                                    break;
                                }
                            }
                        }
                        if ended {
                            done.push(v.id);
                            break;
                        }
                        last
                    }
                    Source::Queue(q) => {
                        let mut q = q.lock().unwrap();
                        let c = q.channels.max(1) as usize;
                        if q.data.len() < c {
                            if q.ended {
                                done.push(v.id);
                                break;
                            }
                            // Проигрыватель не успел — тишина.
                            [0.0; 2]
                        } else {
                            v.pos += q.rate as f64 / rate;
                            let mut last = [0.0; 2];
                            while v.pos >= 1.0 && q.data.len() >= c {
                                v.pos -= 1.0;
                                let l = q.data.pop_front().unwrap_or(0.0);
                                let r = if c > 1 { q.data.pop_front().unwrap_or(l) } else { l };
                                for _ in 2..c {
                                    q.data.pop_front();
                                }
                                last = [l, r];
                            }
                            last
                        }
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
            self.voices.retain(|v| !done.contains(&v.id));
        }
        for s in out.iter_mut() {
            *s = s.clamp(-1.0, 1.0);
        }
    }
}

/// Звуковая система.
pub struct Sound {
    mixer: Option<Arc<Mutex<Mixer>>>,
    _stream: Option<cpal::Stream>,
    pub groups: Vec<Group>,
    group_ids: HashMap<String, usize>,
    pub items: HashMap<String, Item>,
    cache: HashMap<PathBuf, Option<Arc<Pcm>>>,
    next_id: u64,
    /// Музыка (`PlayMusic`): играющий канал, следующая и её петля, затухание (`m_CurValue`, `m_MaxValue`).
    music: Option<u64>,
    next_music: Option<(PathBuf, bool)>,
    fade: Option<f32>,
    max_music: i32,
    fade_time: f32,
}

impl Sound {
    /// `CM3DSoundManager::Init` и `Sound3DServer`: группы из `SoundGroups.xml`, звуки из `sounds.xml`; `enabled` —
    /// открывать ли устройство.
    pub fn new(game: &Game, enabled: bool) -> Sound {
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
        let mut s = Sound { mixer: None, _stream: None, groups, group_ids, items, cache: HashMap::new(), next_id: 1, music: None, next_music: None, fade: None, max_music: 255, fade_time: 2.0 };
        if enabled && game.config_str("snd_Enable").is_none_or(|v| v.trim().eq_ignore_ascii_case("true") || v.trim() == "1") {
            s.open_device();
        }
        s
    }

    fn open_device(&mut self) {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        let host = cpal::default_host();
        let Some(device) = host.default_output_device() else {
            eprintln!("звук: нет устройства вывода");
            return;
        };
        let Ok(config) = device.default_output_config() else { return };
        let channels = config.channels() as usize;
        let rate = config.sample_rate().0;
        let mixer = Arc::new(Mutex::new(Mixer { rate, voices: Vec::new(), groups: self.groups.clone(), listener: (Vec3::ZERO, Vec3::Z, Vec3::Y), all_paused: false }));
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
                    println!("звук: {rate} Гц, каналов {channels}");
                    self.mixer = Some(mixer);
                    self._stream = Some(st);
                }
            }
            Err(e) => eprintln!("звук: {e}"),
        }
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

    fn pcm(&mut self, path: &Path) -> Option<Arc<Pcm>> {
        if let Some(p) = self.cache.get(path) {
            return p.clone();
        }
        let p = load_pcm(path).map(Arc::new);
        if p.is_none() {
            eprintln!("звук: не прочитать {}", path.display());
        }
        self.cache.insert(path.to_path_buf(), p.clone());
        p
    }

    /// Сыграть файл (`PlaySound2D` / `PlaySound3D`): канал или `None`.
    pub fn play_file(&mut self, path: &Path, group: usize, at: Option<Vec3>, looped: bool) -> Option<u64> {
        self.mixer.as_ref()?;
        let pcm = self.pcm(path)?;
        let id = self.next_id;
        self.next_id += 1;
        let v = Voice { id, source: Source::Sample(pcm), pos: 0.0, looped, group, volume: 1.0, freq: 1.0, at, paused: false };
        self.mixer.as_ref()?.lock().unwrap().voices.push(v);
        Some(id)
    }

    /// Сыграть звук `sounds.xml` по имени: `part` — номер файла (у `DOUBLE`/`TRIPLE`).
    pub fn play(&mut self, id: &str, part: usize, at: Option<Vec3>, looped: bool) -> Option<u64> {
        let item = self.items.get(&id.to_ascii_lowercase())?.clone();
        let file = item.files.get(part)?.clone();
        self.play_file(&file, item.group, at, looped)
    }

    pub fn set_position(&self, ch: u64, at: Vec3) {
        self.with(ch, |v| v.at = Some(at));
    }

    /// Частота канала множителем от базовой (`SetChannelFrequency`).
    pub fn set_frequency(&self, ch: u64, freq: f32) {
        self.with(ch, |v| v.freq = freq.max(0.01));
    }

    pub fn set_volume(&self, ch: u64, volume: f32) {
        self.with(ch, |v| v.volume = volume.clamp(0.0, 1.0));
    }

    /// `SetChannelLoopMode`.
    pub fn set_looped(&self, ch: u64, looped: bool) {
        self.with(ch, |v| v.looped = looped);
    }

    /// Дальше этого звук не слышен (`maxDist` его группы).
    pub fn max_dist(&self, id: &str) -> Option<f32> {
        let item = self.items.get(&id.to_ascii_lowercase())?;
        (!item.files.is_empty()).then(|| self.groups.get(item.group).map_or(1500.0, |g| g.max_dist))
    }

    /// Частей у звука `sounds.xml` (у `DOUBLE` — 2, у `TRIPLE` — 3).
    pub fn parts(&self, id: &str) -> usize {
        self.items.get(&id.to_ascii_lowercase()).map_or(0, |i| i.files.len())
    }

    pub fn stop(&self, ch: u64) {
        if let Some(m) = &self.mixer {
            m.lock().unwrap().voices.retain(|v| v.id != ch);
        }
    }

    pub fn is_playing(&self, ch: u64) -> bool {
        self.mixer.as_ref().is_some_and(|m| m.lock().unwrap().voices.iter().any(|v| v.id == ch))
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
        mixer.lock().unwrap().voices.push(Voice { id, source: Source::Queue(feed.clone()), pos: 0.0, looped: false, group: 0, volume: 1.0, freq: 1.0, at: None, paused: false });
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
            if let Some(v) = m.lock().unwrap().voices.iter_mut().find(|v| v.id == ch) {
                f(v);
            }
        }
    }

    /// `SetListenerPosition`: камера — место, взгляд, верх.
    pub fn set_listener(&self, pos: Vec3, forward: Vec3, up: Vec3) {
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
        let Some(mixer) = self.mixer.clone() else { return };
        let Some(stream) = OggStream::open(path) else {
            eprintln!("музыка: не открыть {}", path.display());
            return;
        };
        let id = self.next_id;
        self.next_id += 1;
        mixer.lock().unwrap().voices.push(Voice { id, source: Source::Stream(Box::new(stream)), pos: 0.0, looped, group: GROUP_MUSIC, volume: 1.0, freq: 1.0, at: None, paused: false });
        self.music = Some(id);
        let max = self.max_music;
        self.set_group_volume(GROUP_MUSIC, max);
    }

    /// Музыка играет.
    pub fn music_playing(&self) -> bool {
        self.music.is_some_and(|m| self.is_playing(m))
    }

    /// Следующая музыка ждёт, пока затихнет нынешняя.
    pub fn music_pending(&self) -> bool {
        self.next_music.is_some()
    }

    pub fn stop_music(&mut self) {
        self.stop_group(GROUP_MUSIC);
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
    let mut g = Group { name: e.attr("id").unwrap_or("").to_string(), parent, mult: p.as_ref().map_or(1.0, |p| p.mult), min_dist: p.as_ref().map_or(10.0, |p| p.min_dist), max_dist: p.as_ref().map_or(1500.0, |p| p.max_dist), volume: 0 };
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

    /// Группы и звуки игры читаются; громкость группы — настройка × множитель; WAV читается.
    #[test]
    fn groups_and_items() {
        let game = Game::open(Game::locate(None).expect("папка игры")).expect("игра");
        let mut s = Sound::new(&game, false);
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
}
