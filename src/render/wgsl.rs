//! Тексты шейдеров — по одной копии в exe. Литерал `include_str!` аргументом `format!` компилятор встраивает
//! в шаблон форматирования, и каждый такой `format!` нёс бы свою копию (`globals.wgsl` — 56 КБ, было 4 раза).
//! `static` встраивать нельзя — шаблон ссылается на него. Новый шейдер, склеиваемый `format!`, — сюда.
/// С лужами (№319, `puddles.wgsl`): их зовут земля и полотно дорог, а данные — из `Globals`.
pub static GLOBALS: &str = concat!(include_str!("globals.wgsl"), "\n", include_str!("puddles.wgsl"));
pub static GRASSPRESS: &str = include_str!("grasspress.wgsl");
pub static MODEL: &str = include_str!("model.wgsl");
pub static SKY: &str = include_str!("sky.wgsl");
pub static TERRAIN: &str = concat!(include_str!("terrain.wgsl"), "\n", include_str!("../editor/terrain.wgsl"));
pub static PARTICLES: &str = include_str!("particles.wgsl");
pub static SURF: &str = include_str!("surf.wgsl");
pub static OCEAN: &str = include_str!("ocean.wgsl");
pub static RAYTRACE: &str = include_str!("raytrace.wgsl");
pub static RAYTRACE_ATTRS: &str = include_str!("raytrace_attrs.wgsl");
pub static SHADOW: &str = include_str!("shadow.wgsl");
pub static TRACER: &str = include_str!("tracer.wgsl");
