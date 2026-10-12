//! Контейнер `ecbnt` («tagged file» движка m3d): модели `.gam`, `level.tile`, `grass.xml`,
//! прибой, нормали. Сигнатура, число чанков, каталог по 16 байт (тег, размер, смещение u64),
//! дальше данные чанков подряд. Чанк `0xf001` — имя типа, `0xf002` — версия.

use anyhow::{bail, ensure, Result};

pub const TAG_TITLE: u32 = 0xf001;
pub const TAG_VERSION: u32 = 0xf002;

pub struct Tagged<'a> {
    data: &'a [u8],
    chunks: Vec<(u32, usize, usize)>,
}

impl<'a> Tagged<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        ensure!(data.len() >= 12 && &data[..7] == b"ecbnt,t", "нет сигнатуры ecbnt");
        let count = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
        ensure!(12 + count * 16 <= data.len(), "каталог чанков выходит за файл");
        let mut chunks = Vec::with_capacity(count);
        for i in 0..count {
            let e = &data[12 + i * 16..28 + i * 16];
            let tag = u32::from_le_bytes(e[0..4].try_into().unwrap());
            let size = u32::from_le_bytes(e[4..8].try_into().unwrap()) as usize;
            let off = u64::from_le_bytes(e[8..16].try_into().unwrap()) as usize;
            ensure!(off.checked_add(size).is_some_and(|end| end <= data.len()), "чанк {tag:#x} выходит за файл");
            chunks.push((tag, off, size));
        }
        Ok(Self { data, chunks })
    }

    pub fn chunk(&self, tag: u32) -> Option<Reader<'a>> {
        self.chunks
            .iter()
            .find(|c| c.0 == tag)
            .map(|&(_, off, size)| Reader::new(&self.data[off..off + size]))
    }

    pub fn require(&self, tag: u32) -> Result<Reader<'a>> {
        match self.chunk(tag) {
            Some(r) => Ok(r),
            None => bail!("нет чанка {tag:#x}"),
        }
    }

    /// Имя типа контейнера: `IVR` у моделей, `TILEMAP`, `Grass`, `SFF`.
    pub fn title(&self) -> String {
        self.chunk(TAG_TITLE).map(|r| cstr(r.rest())).unwrap_or_default()
    }

    pub fn version(&self) -> u32 {
        self.chunk(TAG_VERSION).and_then(|mut r| r.u32().ok()).unwrap_or(0)
    }
}

/// Строка до первого нуля, cp1251.
pub fn cstr(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    encoding_rs::WINDOWS_1251.decode(&bytes[..end]).0.into_owned()
}

/// Курсор по данным чанка, little-endian.
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

macro_rules! read_num {
    ($name:ident, $t:ty) => {
        pub fn $name(&mut self) -> Result<$t> {
            let b = self.bytes(std::mem::size_of::<$t>())?;
            Ok(<$t>::from_le_bytes(b.try_into().unwrap()))
        }
    };
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        ensure!(n <= self.data.len() - self.pos, "чтение {n} байт за концом чанка (позиция {})", self.pos);
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    read_num!(u16, u16);
    read_num!(i16, i16);
    read_num!(u32, u32);
    read_num!(i32, i32);
    read_num!(f32, f32);

    pub fn vec3(&mut self) -> Result<[f32; 3]> {
        Ok([self.f32()?, self.f32()?, self.f32()?])
    }

    /// Строка в поле фиксированной ширины.
    pub fn fixed_str(&mut self, n: usize) -> Result<String> {
        Ok(cstr(self.bytes(n)?))
    }

    /// Строка «длина u32, байты, завершающий ноль» — так пишет `level.tile`.
    pub fn len_str(&mut self) -> Result<String> {
        let n = self.u32()? as usize;
        let s = cstr(self.bytes(n)?);
        self.bytes(1)?;
        Ok(s)
    }

    pub fn rest(&self) -> &'a [u8] {
        &self.data[self.pos..]
    }

    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }
}
