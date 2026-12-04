//! Перевод игрового DX9-байткода в обычный модуль Naga.

use anyhow::{bail, Context, Result};
use spirv::{Decoration, Op, StorageClass};
use std::ffi::{c_void, CStr};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::HRESULT;
use windows::Win32::Graphics::Direct3D::{Fxc::{D3DCOMPILE_ENABLE_BACKWARDS_COMPATIBILITY, D3DCOMPILE_NO_PRESHADER}, ID3DBlob};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};

fn compiler_proc(name: &CStr) -> windows_sys::Win32::Foundation::FARPROC {
    static COMPILER: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let dll = *COMPILER.get_or_init(|| unsafe { LoadLibraryA(c"d3dcompiler_47.dll".as_ptr().cast()) as usize });
    (dll != 0).then(|| unsafe { GetProcAddress(dll as _, name.as_ptr().cast()) }).flatten()
}

fn blob(blob: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

pub fn assemble(path: &Path) -> Result<(naga::Module, Vec<usize>)> {
    type Assemble = unsafe extern "system" fn(
        *const u8, usize, *const u8, *const c_void, *const c_void, u32,
        *mut Option<ID3DBlob>, *mut Option<ID3DBlob>,
    ) -> HRESULT;
    static ASSEMBLE: std::sync::OnceLock<Option<Assemble>> = std::sync::OnceLock::new();
    let assemble = ASSEMBLE.get_or_init(|| compiler_proc(c"D3DAssemble")
        .map(|entry| unsafe { std::mem::transmute::<_, Assemble>(entry) })).context("D3DAssemble недоступен")?;
    let source = std::fs::read(path)?;
    let (mut code, mut errors) = (None, None);
    let hr = unsafe {
        assemble(source.as_ptr(), source.len(), std::ptr::null(), std::ptr::null(), std::ptr::null(),
            0, &mut code, &mut errors)
    };
    if let Err(error) = hr.ok() {
        bail!("{error}: {}", errors.as_ref().map_or_else(String::new, |e| String::from_utf8_lossy(blob(e)).trim_end_matches('\0').to_owned()));
    }
    translate(blob(&code.context("D3DAssemble не вернул байткод")?))
}

fn translate(bytecode: &[u8]) -> Result<(naga::Module, Vec<usize>)> {
    let translation = mojoshader::translate(bytecode).context("MojoShader не смог перевести DX9-шейдер")?;
    let mut module = parse_spirv(translation.code())?;
    // У ps_1_x выход — регистр r0, в профиле SPIR-V он приходит без номера цветовой цели.
    if bytecode.get(1) == Some(&1) {
        for entry in &mut module.entry_points {
            if entry.stage == naga::ShaderStage::Fragment {
                if let Some(result) = &mut entry.function.result {
                    result.binding.get_or_insert(naga::Binding::Location {
                        location: 0, second_blend_source: false, interpolation: None, sampling: None,
                    });
                }
            }
        }
    }
    Ok((module, translation.float_registers().collect()))
}

pub fn parse_spirv(bytes: &[u8]) -> Result<naga::Module> {
    let words = split_samplers(bytes)?;
    // MojoShader без FLIP_VIEWPORT оставляет координаты D3D, которые уже совпадают с координатами wgpu.
    let options = naga::front::spv::Options { adjust_coordinate_space: false, ..Default::default() };
    Ok(naga::front::spv::parse_u8_slice(bytemuck::cast_slice(&words), &options)?)
}

pub fn compile_effect(path: &Path) -> Result<mojoshader::Effect> {
    type Compile = unsafe extern "system" fn(
        *const u16, *const c_void, *const c_void, *const u8, *const u8, u32, u32,
        *mut Option<ID3DBlob>, *mut Option<ID3DBlob>,
    ) -> HRESULT;
    static COMPILE: std::sync::OnceLock<Option<Compile>> = std::sync::OnceLock::new();
    let compile = COMPILE.get_or_init(|| compiler_proc(c"D3DCompileFromFile")
        .map(|entry| unsafe { std::mem::transmute::<_, Compile>(entry) })).context("D3DCompileFromFile недоступен")?;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let (mut code, mut errors) = (None, None);
    // Системный обработчик #include относительно файла. /Op оставляет вычисления в GPU-шейдере.
    let hr = unsafe {
        compile(path.as_ptr(), std::ptr::null(), std::ptr::without_provenance(1), std::ptr::null(),
            c"fx_2_0".as_ptr().cast(), D3DCOMPILE_NO_PRESHADER | D3DCOMPILE_ENABLE_BACKWARDS_COMPATIBILITY, 0, &mut code, &mut errors)
    };
    if let Err(error) = hr.ok() {
        bail!("{error}: {}", errors.as_ref().map_or_else(String::new, |e| String::from_utf8_lossy(blob(e)).trim_end_matches('\0').to_owned()));
    }
    mojoshader::Effect::parse(blob(&code.context("D3DCompile не вернул байткод")?)).context("некорректный FX")
}

/// MojoShader выдаёт совмещённые текстуры и сэмплеры, а wgpu привязывает их отдельно.
/// В незалинкованном экранном шейдере входы назначаем последовательно.
fn split_samplers(bytes: &[u8]) -> Result<Vec<u32>> {
    use std::collections::HashMap;
    let words: Vec<u32> = bytes.chunks_exact(4).map(|w| u32::from_le_bytes(w.try_into().unwrap())).collect();
    let mut out = words.get(..5).context("нет заголовка SPIR-V")?.to_vec();
    let mut next_id = out[3];
    let mut id = || { let allocated = next_id; next_id += 1; allocated };
    let mut input = &words[5..];
    let mut ops = Vec::new();
    while let Some(&head) = input.first() {
        let len = (head >> 16) as usize;
        if len == 0 || len > input.len() { bail!("повреждённая инструкция SPIR-V"); }
        ops.push((head & 0xffff, &input[1..len]));
        input = &input[len..];
    }
    let images: HashMap<_, _> = ops.iter().filter(|(op, _)| *op == Op::TypeSampledImage as u32)
        .map(|(_, args)| (args[0], args[1])).collect();
    let pointers: HashMap<_, _> = ops.iter().filter(|(op, _)| *op == Op::TypePointer as u32)
        .filter_map(|(_, args)| Some((args[0], *images.get(&args[2])?))).collect();
    let samplers: HashMap<_, _> = ops.iter().filter(|(op, args)| *op == Op::Variable as u32 && pointers.contains_key(&args[0]))
        .map(|(_, args)| (args[1], id())).collect();
    let mut sampler_type = Some((id(), id()));
    let (ty, ptr) = sampler_type.unwrap();
    let mut location = 0;
    let emit = |out: &mut Vec<u32>, op, args: &[u32]| {
        out.push(((args.len() as u32 + 1) << 16) | op);
        out.extend_from_slice(args);
    };
    for (op, args) in ops {
        match Op::from_u32(op) {
            Some(Op::Decorate) if args.get(1) == Some(&(Decoration::Location as u32)) && args.get(2) == Some(&0xdeadbeef) => {
                emit(&mut out, op, &[args[0], args[1], location]);
                location += 1;
            }
            Some(Op::Decorate) if args[1] == Decoration::Binding as u32 || args[1] == Decoration::DescriptorSet as u32 => {
                if let Some(&sampler) = samplers.get(&args[0]) {
                    let offset = if args[1] == Decoration::Binding as u32 { 16 } else { 0 };
                    emit(&mut out, op, &[sampler, args[1], args[2] + offset]);
                }
                emit(&mut out, op, args);
            }
            Some(Op::TypePointer) if pointers.contains_key(&args[0]) => {
                if sampler_type.take().is_some() {
                    emit(&mut out, Op::TypeSampler as u32, &[ty]);
                    emit(&mut out, op, &[ptr, StorageClass::UniformConstant as u32, ty]);
                }
                emit(&mut out, op, &[args[0], args[1], pointers[&args[0]]]);
            }
            Some(Op::Variable) if samplers.contains_key(&args[1]) => {
                emit(&mut out, op, &[ptr, samplers[&args[1]], args[2]]);
                emit(&mut out, op, args);
            }
            Some(Op::Load) if samplers.contains_key(&args[2]) => {
                let (image, sampler) = (id(), id());
                emit(&mut out, op, &[images[&args[0]], image, args[2]]);
                emit(&mut out, op, &[ty, sampler, samplers[&args[2]]]);
                emit(&mut out, Op::SampledImage as u32, &[args[0], args[1], image, sampler]);
            }
            _ => emit(&mut out, op, args),
        }
    }
    out[3] = next_id;
    Ok(out)
}
