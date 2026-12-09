//! Сведение блума игровым пиксельным шейдером из `data/shaders`.

use wgpu::*;

pub(super) struct GameBloom {
    pipeline: RenderPipeline,
    bindings: Vec<u32>,
    registers: Vec<usize>,
    pub(super) input: TextureView,
    pub(super) output: TextureView,
    binds: Option<[BindGroup; 2]>,
}

impl GameBloom {
    #[cfg(not(windows))]
    pub(super) fn load(_: &Device, _: &crate::game::Game, _: TextureFormat, _: (u32, u32)) -> Option<Self> {
        None
    }

    #[cfg(windows)]
    pub(super) fn load(device: &Device, game: &crate::game::Game, format: TextureFormat, size: (u32, u32)) -> Option<Self> {
        let path = game.resolve("data/shaders/post_composite_ps20.asm");
        if !path.is_file() { return None; }
        match Self::compile(device, &path, format, size) {
            Ok(bloom) => Some(bloom),
            Err(error) => {
                eprintln!("{}: {error:#}", path.display());
                None
            }
        }
    }

    #[cfg(windows)]
    fn compile(device: &Device, path: &std::path::Path, format: TextureFormat, (width, height): (u32, u32)) -> anyhow::Result<Self> {
        let (mut shader, registers) = super::super::dx9::assemble(path)?;
        let mut bindings = Vec::new();
        for (_, global) in shader.global_variables.iter_mut() {
            let Some(binding) = &mut global.binding else { continue };
            binding.binding = match (binding.group, binding.binding) {
                (2, binding @ 0..=1) => binding,
                (2, binding @ 16..=17) => binding - 14,
                (3, 0) => 4,
                _ => anyhow::bail!("неизвестная привязка в шейдере сведения блума: {binding:?}"),
            };
            binding.group = 0;
            bindings.push(binding.binding);
        }
        let info = naga::valid::Validator::new(Default::default(), Default::default()).validate(&shader)?;
        let shader = naga::back::wgsl::write_string(&shader, &info, naga::back::wgsl::WriterFlags::empty())?;
        device.push_error_scope(ErrorFilter::Validation);
        let fragment = device.create_shader_module(ShaderModuleDescriptor { label: Some("game bloom"), source: ShaderSource::Wgsl(shader.into()) });
        let vertex = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("game bloom quad"),
            source: ShaderSource::Wgsl(r#"
                struct Quad {
                    @builtin(position) clip: vec4f,
                    @location(0) uv0: vec4f,
                    @location(1) uv1: vec4f,
                }
                @vertex fn vs(@builtin(vertex_index) i: u32) -> Quad {
                    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
                    let uv = vec4f(p.x, 1.0 - p.y, 0.0, 1.0);
                    return Quad(vec4f(p * 2.0 - 1.0, 0.0, 1.0), uv, uv);
                }
            "#.into()),
        });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("game bloom"), layout: None,
            vertex: VertexState { module: &vertex, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(FragmentState {
                module: &fragment, entry_point: None, compilation_options: Default::default(),
                targets: &[Some(ColorTargetState { format, blend: None, write_mask: ColorWrites::ALL })],
            }),
            primitive: Default::default(), depth_stencil: None, multisample: Default::default(), multiview: None, cache: None,
        });
        if let Some(error) = pollster::block_on(device.pop_error_scope()) {
            anyhow::bail!("{error}");
        }
        println!("блум: {}", path.display());
        Ok(Self { pipeline, bindings, registers,
            input: super::texture(device, "game bloom input", format, width, height),
            output: super::texture(device, "game bloom output", format, width, height),
            binds: None,
        })
    }

    pub(super) fn constants(&self, coefficients: [f32; 4], slot: &mut [[f32; 4]]) {
        for (&register, dst) in self.registers.iter().zip(slot) {
            *dst = [coefficients.get(register).copied().unwrap_or_default(); 4];
        }
    }

    pub(super) fn resize(&mut self, device: &Device, format: TextureFormat, (width, height): (u32, u32)) {
        self.input = super::texture(device, "game bloom input", format, width, height);
        self.output = super::texture(device, "game bloom output", format, width, height);
    }

    pub(super) fn rebind(&mut self, device: &Device, scene: &TextureView, blur: &TextureView, sampler: &Sampler, params: &Buffer) {
        self.binds = Some([scene, &self.input].map(|input| {
            let entries = self.bindings.iter().map(|&binding| BindGroupEntry { binding, resource: match binding {
                0 => BindingResource::TextureView(input),
                1 => BindingResource::TextureView(blur),
                2 | 3 => BindingResource::Sampler(sampler),
                _ => BindingResource::Buffer(BufferBinding { buffer: params, offset: super::SLOT * 9, size: BufferSize::new(super::SLOT) }),
            } }).collect::<Vec<_>>();
            device.create_bind_group(&BindGroupDescriptor { label: Some("game bloom"), layout: &self.pipeline.get_bind_group_layout(0), entries: &entries })
        }));
    }

    pub(super) fn draw(&self, encoder: &mut CommandEncoder, precompose: bool, target: &TextureView) {
        super::PostPass::quad(encoder, "game bloom", target, &self.pipeline, &self.binds.as_ref().unwrap()[precompose as usize]);
    }
}
