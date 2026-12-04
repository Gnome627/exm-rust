use std::ffi::{c_char, c_void, CStr};
use std::ptr::NonNull;

unsafe extern "C" {
    fn exm_dx9_translate(bytes: *const u8, len: u32) -> *mut c_void;
    fn exm_dx9_code(shader: *const c_void, len: *mut i32) -> *const u8;
    fn exm_dx9_float_register(shader: *const c_void, slot: i32) -> i32;
    fn MOJOSHADER_freeParseData(shader: *const c_void);
    fn exm_dx9_effect(bytes: *const u8, len: u32) -> *mut c_void;
    fn MOJOSHADER_deleteEffect(effect: *const c_void);
    fn exm_dx9_technique(effect: *const c_void) -> i32;
    fn exm_dx9_effect_stage(effect: *const c_void, technique: u32, pass: u32, pixel: i32) -> *const c_void;
    fn exm_dx9_stage_code(stage: *const c_void) -> *const c_void;
    fn exm_dx9_link(vs: *const c_void, ps: *const c_void) -> i32;
    fn exm_dx9_attribute(stage: *const c_void, slot: i32, index: *mut i32) -> i32;
    fn exm_dx9_uniform(effect: *const c_void, stage: *const c_void, slot: i32, row: *mut i32, defaults: *mut f32) -> *const c_char;
    fn exm_dx9_texture(effect: *const c_void, stage: *const c_void, slot: u32, clamp: *mut i32) -> *const c_char;
}

pub struct Translation {
    shader: NonNull<c_void>,
    code: *const u8,
    len: usize,
}

impl Translation {
    pub fn code(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.code, self.len) }
    }

    pub fn float_registers(&self) -> impl Iterator<Item = usize> + '_ {
        (0..).map_while(|slot| usize::try_from(unsafe { exm_dx9_float_register(self.shader.as_ptr(), slot) }).ok())
    }
}

impl Drop for Translation {
    fn drop(&mut self) {
        unsafe { MOJOSHADER_freeParseData(self.shader.as_ptr()) };
    }
}

pub fn translate(bytecode: &[u8]) -> Option<Translation> {
    let shader = NonNull::new(unsafe { exm_dx9_translate(bytecode.as_ptr(), bytecode.len().try_into().ok()?) })?;
    let mut len = 0;
    let code = unsafe { exm_dx9_code(shader.as_ptr(), &mut len) };
    let translation = Translation { shader, code, len: len as usize };
    (!code.is_null()).then_some(translation)
}

pub struct Effect(NonNull<c_void>);

pub struct Stage<'a> {
    pub code: &'a [u8],
    pub uniforms: Vec<Uniform<'a>>,
    pub textures: [Option<(&'a str, bool)>; 16],
    pub attributes: Vec<(i32, i32)>,
}

pub struct Uniform<'a> {
    pub semantic: &'a str,
    pub row: usize,
    pub defaults: [f32; 4],
}

impl Effect {
    pub fn parse(bytecode: &[u8]) -> Option<Self> {
        NonNull::new(unsafe { exm_dx9_effect(bytecode.as_ptr(), bytecode.len().try_into().ok()?) }).map(Self)
    }

    pub fn opaque_pass(&mut self) -> Option<(Stage<'_>, Stage<'_>)> {
        unsafe {
            let technique = u32::try_from(exm_dx9_technique(self.0.as_ptr())).ok()?;
            let vs = exm_dx9_effect_stage(self.0.as_ptr(), technique, 0, 0);
            let ps = exm_dx9_effect_stage(self.0.as_ptr(), technique, 0, 1);
            if vs.is_null() || ps.is_null() || exm_dx9_link(vs, ps) == 0 {
                return None;
            }
            let stage = |ptr| {
                let mut len = 0;
                let code = exm_dx9_code(exm_dx9_stage_code(ptr), &mut len);
                if code.is_null() {
                    return None;
                }
                let uniforms = (0..).map_while(|slot| {
                    let mut defaults = [0.0; 4];
                    let mut row = 0;
                    let name = exm_dx9_uniform(self.0.as_ptr(), ptr, slot, &mut row, defaults.as_mut_ptr());
                    (!name.is_null()).then(|| Uniform { semantic: CStr::from_ptr(name).to_str().unwrap_or_default(), row: row as usize, defaults })
                }).collect();
                let textures = std::array::from_fn(|slot| {
                    let mut clamp = 0;
                    let name = exm_dx9_texture(self.0.as_ptr(), ptr, slot as u32, &mut clamp);
                    (!name.is_null()).then(|| (CStr::from_ptr(name).to_str().unwrap_or_default(), clamp != 0))
                });
                let attributes = (0..).map_while(|slot| {
                    let mut index = 0;
                    let usage = exm_dx9_attribute(ptr, slot, &mut index);
                    (usage >= 0).then_some((usage, index))
                }).collect();
                Some(Stage { code: std::slice::from_raw_parts(code, len as usize), uniforms, textures, attributes })
            };
            Some((stage(vs)?, stage(ps)?))
        }
    }
}

impl Drop for Effect {
    fn drop(&mut self) {
        unsafe { MOJOSHADER_deleteEffect(self.0.as_ptr()) };
    }
}
