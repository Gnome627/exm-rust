//! Тексты шейдеров — по одной копии в exe. Литерал `include_str!` аргументом `format!` компилятор встраивает
//! в шаблон форматирования, и каждый такой `format!` нёс бы свою копию (`globals.wgsl` — 56 КБ, было 4 раза).
//! `static` встраивать нельзя — шаблон ссылается на него. Новый шейдер, склеиваемый `format!`, — сюда.
//! Тексты — из `OUT_DIR`: `build.rs` срезает комментарии и отступы.
pub static GLOBALS: &str = include_str!(concat!(env!("OUT_DIR"), "/globals.wgsl"));
pub static GRASSPRESS: &str = include_str!(concat!(env!("OUT_DIR"), "/grasspress.wgsl"));
pub static MODEL: &str = include_str!(concat!(env!("OUT_DIR"), "/model.wgsl"));
pub static SKY: &str = include_str!(concat!(env!("OUT_DIR"), "/sky.wgsl"));
pub static TERRAIN: &str = include_str!(concat!(env!("OUT_DIR"), "/terrain.wgsl"));
pub static PARTICLES: &str = include_str!(concat!(env!("OUT_DIR"), "/particles.wgsl"));
pub static SURF: &str = include_str!(concat!(env!("OUT_DIR"), "/surf.wgsl"));
pub static OCEAN: &str = include_str!(concat!(env!("OUT_DIR"), "/ocean.wgsl"));
pub static RAYTRACE: &str = include_str!(concat!(env!("OUT_DIR"), "/raytrace.wgsl"));
pub static RAYTRACE_ATTRS: &str = include_str!(concat!(env!("OUT_DIR"), "/raytrace_attrs.wgsl"));
pub static SHADOW: &str = include_str!(concat!(env!("OUT_DIR"), "/shadow.wgsl"));
pub static TRACER: &str = include_str!(concat!(env!("OUT_DIR"), "/tracer.wgsl"));
