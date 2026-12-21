//! Ролики (`m3d::mVideoPlayer`): WMV через Windows Media Foundation вместо DirectShow оригинала. Кадры — RGB32 от
//! видеопроцессора MF (переводятся в RGBA), звук — float PCM в поток микшера. Время ролика идёт по настоящему
//! времени кадра; кадр показывается, когда его метка подошла.

use anyhow::{anyhow, Result};
use std::collections::VecDeque;
use std::path::Path;
use windows::core::HSTRING;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

pub struct Video {
    reader: IMFSourceReader,
    pub width: u32,
    pub height: u32,
    /// Шаг строки RGB32 (`MF_MT_DEFAULT_STRIDE`): меньше нуля — строки снизу вверх.
    stride: i32,
    /// Частота и каналы звука, если он есть.
    pub audio: Option<(u32, u16)>,
    /// Время ролика, с; следующий кадр (метка, RGBA) и последний показанный.
    clock: f64,
    next: Option<(f64, Vec<u8>)>,
    pub frame: Option<Vec<u8>>,
    video_done: bool,
    audio_done: bool,
    /// Звук, ещё не отданный микшеру.
    pub samples: VecDeque<f32>,
}

impl Video {
    pub fn open(path: &Path) -> Result<Video> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.ok_or_else(|| anyhow!("MFCreateAttributes"))?;
            // Видеопроцессор MF переводит кадры в RGB32.
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &attrs)?;
            let video = MFCreateMediaType()?;
            video.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            video.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(VIDEO, None, &video)?;
            let cur = reader.GetCurrentMediaType(VIDEO)?;
            let size = cur.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (width, height) = ((size >> 32) as u32, size as u32);
            let stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(width as i32 * 4);
            let audio = (|| -> windows::core::Result<(u32, u16)> {
                let a = MFCreateMediaType()?;
                a.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                a.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
                reader.SetCurrentMediaType(AUDIO, None, &a)?;
                let cur = reader.GetCurrentMediaType(AUDIO)?;
                Ok((cur.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?, cur.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? as u16))
            })()
            .ok();
            if audio.is_none() {
                let _ = reader.SetStreamSelection(AUDIO, false);
            }
            Ok(Video { reader, width, height, stride, audio_done: audio.is_none(), audio, clock: 0.0, next: None, frame: None, video_done: false, samples: VecDeque::new() })
        }
    }

    /// Следующий образец потока: метка, с, и байты; конец потока — `None`.
    fn read(&mut self, stream: u32) -> Option<(f64, Vec<u8>)> {
        unsafe {
            loop {
                let mut flags = 0u32;
                let mut ts = 0i64;
                let mut sample: Option<IMFSample> = None;
                if self.reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample)).is_err() {
                    return None;
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return None;
                }
                let Some(sample) = sample else { continue };
                let buf = sample.ConvertToContiguousBuffer().ok()?;
                let mut ptr = std::ptr::null_mut();
                let mut len = 0u32;
                buf.Lock(&mut ptr, None, Some(&mut len)).ok()?;
                let bytes = std::slice::from_raw_parts(ptr, len as usize).to_vec();
                let _ = buf.Unlock();
                return Some((ts as f64 / 1e7, bytes));
            }
        }
    }

    /// RGB32 (BGRX) кадра → RGBA сверху вниз.
    fn rgba(&self, bgrx: &[u8]) -> Vec<u8> {
        let (w, h) = (self.width as usize, self.height as usize);
        let pitch = self.stride.unsigned_abs() as usize;
        let mut out = vec![255u8; w * h * 4];
        for y in 0..h {
            let src_row = if self.stride < 0 { h - 1 - y } else { y };
            let Some(row) = bgrx.get(src_row * pitch..src_row * pitch + w * 4) else { break };
            for x in 0..w {
                let (s, d) = (&row[x * 4..x * 4 + 4], &mut out[(y * w + x) * 4..(y * w + x) * 4 + 4]);
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
            }
        }
        out
    }

    /// Ход ролика на `dt` с: звук — вперёд на полсекунды, кадр — последний, чья метка подошла. `false` — ролик кончился.
    pub fn advance(&mut self, dt: f32) -> bool {
        self.clock += dt as f64;
        if let Some((rate, ch)) = self.audio {
            let ahead = (rate as f64 * ch as f64 * 0.5) as usize;
            while !self.audio_done && self.samples.len() < ahead {
                match self.read(AUDIO) {
                    Some((_, b)) => self.samples.extend(b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))),
                    None => self.audio_done = true,
                }
            }
        }
        loop {
            if self.next.is_none() && !self.video_done {
                match self.read(VIDEO) {
                    Some((t, b)) => self.next = Some((t, self.rgba(&b))),
                    None => self.video_done = true,
                }
            }
            match self.next.take() {
                Some((t, f)) if t <= self.clock => self.frame = Some(f),
                other => {
                    self.next = other;
                    break;
                }
            }
        }
        !(self.video_done && self.next.is_none() && self.audio_done && self.samples.is_empty())
    }

    pub fn audio_done(&self) -> bool {
        self.audio_done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Game;

    /// Логотип Таргема открывается, у него есть размер, кадры и звук.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn logo_decodes() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut v = Video::open(&game.resolve("data\\video\\logotargem.wmv")).expect("ролик");
        assert!(v.width > 0 && v.height > 0);
        assert!(v.advance(0.5));
        let f = v.frame.as_ref().expect("кадр");
        assert_eq!(f.len(), (v.width * v.height * 4) as usize);
        if v.audio.is_some() {
            assert!(!v.samples.is_empty());
        }
    }

    /// `EXM_VIDEO_DUMP=файл.png`: кадр вступления на 30-й секунде — проверка цветов и порядка строк глазами.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn intro_frame_dump() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut v = Video::open(&game.resolve("data/video/intro_rus_field.wmv")).expect("ролик");
        for _ in 0..300 {
            v.advance(0.1);
            v.samples.clear();
        }
        let f = v.frame.clone().expect("кадр");
        assert_eq!(f.len(), v.width as usize * v.height as usize * 4);
        if let Ok(out) = std::env::var("EXM_VIDEO_DUMP") {
            image::save_buffer(&out, &f, v.width, v.height, image::ExtendedColorType::Rgba8).expect("png");
        }
        println!("{}x{}, звук {:?}", v.width, v.height, v.audio);
    }
}
