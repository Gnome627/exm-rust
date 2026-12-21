//! Материалы из игровых DX9-эффектов. Семантика ресурсов берётся из FX, имя — из GAM.

use super::{gam, dx9, Globals, MaterialFactory, MeshGpu, ModelGpu, Stats};
use anyhow::{bail, Context, Result};
use glam::{Mat4, Vec3, Vec4};
use std::{ops::Range, sync::{Arc, Mutex}};
use wgpu::{util::DeviceExt, *};

pub(super) struct Program {
    vertex: ShaderModule,
    pixel: ShaderModule,
    vertices: Vec<VertexAttribute>,
    tangent: Option<VertexAttribute>,
    uniforms: [Vec<Constant>; 2],
    inputs: Vec<(u32, TextureInput)>,
    pipelines: Mutex<Vec<((TextureFormat, u32), Option<RenderPipeline>)>>,
}

struct Constant {
    semantic: String,
    row: usize,
    default: [f32; 4],
}

enum TextureInput {
    Image(u32),
    Sampler(bool),
}

impl Program {
    fn load(device: &Device, path: &std::path::Path) -> Result<Self> {
        let mut effect = dx9::compile_effect(path)?;
        let (vs, ps) = effect.opaque_pass().context("не найден поддерживаемый непрозрачный проход FX")?;
        let make_shader = |stage: &mojoshader::Stage<'_>| -> Result<_> {
            let module = dx9::parse_spirv(stage.code)?;
            let info = naga::valid::Validator::new(Default::default(), Default::default()).validate(&module)?;
            let wgsl = naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty())?;
            Ok((device.create_shader_module(ShaderModuleDescriptor { label: Some("game FX"), source: ShaderSource::Wgsl(wgsl.into()) }), module))
        };
        let (vertex, vertex_module) = make_shader(&vs)?;
        let (pixel, fragment) = make_shader(&ps)?;
        for (_, binding) in vertex_module.global_variables.iter().filter_map(|(h, g)| g.binding.as_ref().map(|b| (h, b))) {
            if (binding.group, binding.binding) != (1, 0) {
                bail!("неподдерживаемая привязка вершинного шейдера {binding:?}");
            }
        }
        if fragment.global_variables.iter().any(|(_, g)| g.binding.as_ref()
            .is_some_and(|b| b.group != 2 && (b.group, b.binding) != (3, 0))) {
            bail!("неподдерживаемая привязка пиксельного шейдера");
        }
        if ps.uniforms.is_empty() || vs.uniforms.is_empty() {
            bail!("эффект без регистров стадии не поддерживается");
        }
        let mut vertices = Vec::new();
        let mut tangent = None;
        for (location, &attribute) in vs.attributes.iter().enumerate() {
            use VertexFormat::*;
            let (format, offset) = match attribute {
                (0, 0) => (Float32x3, 0),
                (3, 0) => (Float32x3, 12),
                (5, 0) => (Float32x2, 24),
                (5, 1) => (Float32x2, 36),
                (5, 2) => (Float32x2, 44),
                (10, 0) => (Unorm8x4, 32),
                (6, 0) => {
                    tangent = Some(VertexAttribute { format: Float32x4, offset: 0, shader_location: location as u32 });
                    continue;
                }
                _ => bail!("неподдерживаемая семантика вершины {attribute:?}"),
            };
            vertices.push(VertexAttribute { format, offset, shader_location: location as u32 });
        }
        let mut inputs = Vec::new();
        for binding in fragment.global_variables.iter().filter_map(|(_, g)| g.binding.as_ref()).filter(|b| b.group == 2) {
            let index = binding.binding;
            let (semantic, clamp) = ps.textures[(index % 16) as usize].context("нет семантики текстуры FX")?;
            let input = if index >= 16 {
                TextureInput::Sampler(clamp)
            } else {
                TextureInput::Image(match semantic.to_ascii_uppercase().as_str() {
                    "DIFFUSE_MAP_0" => gam::TEX_DIFFUSE,
                    "DETAIL_MAP_0" => gam::TEX_DETAIL,
                    "BUMP_MAP_0" => gam::TEX_BUMP,
                    "LIGHT_MAP_0" => gam::TEX_PARAMS,
                    "CUBE_MAP_0" => gam::TEX_CUBE,
                    "MASK_MAP_0" => gam::TEX_MASK,
                    _ => bail!("неподдерживаемая семантика текстуры {semantic}"),
                })
            };
            inputs.push((index, input));
        }
        let uniforms = [vs.uniforms, ps.uniforms].map(|stage| stage.into_iter().map(|uniform| Constant {
            semantic: uniform.semantic.to_ascii_uppercase(), row: uniform.row, default: uniform.defaults,
        }).collect());
        Ok(Self { vertex, pixel, vertices, tangent, uniforms, inputs, pipelines: Mutex::default() })
    }

    fn pipeline(&self, device: &Device, format: TextureFormat, samples: u32) -> Option<RenderPipeline> {
        let mut pipelines = self.pipelines.lock().unwrap();
        if let Some((_, value)) = pipelines.iter().find(|(key, _)| *key == (format, samples)) {
            return value.clone();
        }
        let mut buffers = vec![VertexBufferLayout {
            array_stride: std::mem::size_of::<gam::Vertex>() as u64, step_mode: VertexStepMode::Vertex, attributes: &self.vertices,
        }];
        if let Some(tangent) = &self.tangent {
            buffers.push(VertexBufferLayout { array_stride: 16, step_mode: VertexStepMode::Vertex, attributes: std::slice::from_ref(tangent) });
        }
        device.push_error_scope(ErrorFilter::Validation);
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("game FX"), layout: None,
            vertex: VertexState { module: &self.vertex, entry_point: None, buffers: &buffers, compilation_options: Default::default() },
            fragment: Some(FragmentState { module: &self.pixel, entry_point: None, compilation_options: Default::default(),
                targets: &[Some(ColorTargetState { format, blend: None, write_mask: ColorWrites::ALL })] }),
            primitive: PrimitiveState {
                // Тот же обход граней GAM, что и в основном проходе моделей.
                front_face: FrontFace::Cw,
                cull_mode: Some(Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(DepthStencilState { format: super::DEPTH_FORMAT, depth_write_enabled: true,
                depth_compare: CompareFunction::LessEqual, stencil: Default::default(), bias: Default::default() }),
            multisample: MultisampleState { count: samples, ..Default::default() }, multiview: None, cache: None,
        });
        let result = match pollster::block_on(device.pop_error_scope()) {
            Some(error) => { eprintln!("игровой материал: {error}"); None }
            None => Some(pipeline),
        };
        pipelines.push(((format, samples), result.clone()));
        result
    }
}

#[derive(Clone)]
pub(super) struct Material {
    program: Arc<Program>,
    textures: Vec<(u32, TextureView)>,
    repeat: Sampler,
    clamp: Sampler,
    diffuse: [f32; 4],
}

impl Material {
    pub(super) fn load(factory: &mut MaterialFactory<'_>, model: &gam::Model, material: &gam::Material, stats: &mut Stats) -> Option<Self> {
        let shader = material.shader.to_ascii_lowercase();
        // `rope.fx` отдаёт FOG через состояние D3D9. Встроенный проход моделей
        // рассчитывает туман сцены сам, включая объёмный туман «Ультра».
        if shader == "rope" {
            return None;
        }
        // Штатный проход сохраняет альфа-тест, качание листвы и пакетную отрисовку при обоих
        // уровнях качества. Уровень качества меняет освещение внутри встроенного шейдера.
        if shader.starts_with("tree") || matches!(shader.as_str(), "diffuse" | "diffuse_vc" | "diffuse_detail" |
            "diffuse_detail_vc" | "diffuseao" | "skinned" | "lightmap_detail" | "bump" | "bump_vc" |
            "bumpdiffuse_envalphagloss_spec" | "bumpdiffuse_envalphagloss_nospec" | "specular" | "specular_vc" | "specularao")
        {
            return None;
        }
        if shader.is_empty() || shader.contains(['/', '\\', ':']) || shader == ".." { return None; }
        let program = factory.textures.game_fx.entry(shader).or_insert_with(|| {
            let path = factory.game.resolve(&format!("data/shaders/{}.fx", material.shader));
            if !path.is_file() { return None; }
            match Program::load(factory.device, &path) {
                Ok(program) => { println!("материал: {}", path.display()); Some(Arc::new(program)) }
                Err(error) => { eprintln!("{}: {error:#}", path.display()); None }
            }
        }).clone()?;
        let textures = program.inputs.iter().filter_map(|&(binding, ref input)| {
            let TextureInput::Image(kind) = *input else { return None };
            let view = if kind == gam::TEX_CUBE {
                let path = factory.textures.level_cube.clone();
                factory.textures.get_cube(factory.device, factory.queue, &path, stats)
            } else {
                let path = material.texture(kind).map(|f| factory.game.texture_path(&model.dir, f));
                if path.is_none() && kind == gam::TEX_BUMP {
                    factory.textures.flat.clone()
                } else {
                    factory.texture(path.as_deref(), stats).0
                }
            };
            Some((binding, view))
        }).collect();
        Some(Self { program, textures, repeat: factory.repeat.clone(), clamp: factory.clamp.clone(), diffuse: material.diffuse })
    }

    pub(super) fn wants_tangents(&self) -> bool { self.program.tangent.is_some() }

    pub(super) fn ready(&self, mesh: &MeshGpu) -> bool {
        !self.wants_tangents() || mesh.tangents.is_some()
    }

    pub(super) fn available(&self, mesh: &MeshGpu, (device, format, samples): (&Device, TextureFormat, u32)) -> bool {
        self.ready(mesh) && self.program.pipeline(device, format, samples).is_some()
    }
}

pub(super) fn tangents(vertices: &[gam::Vertex], indices: &[u16]) -> Vec<[f32; 4]> {
    let mut basis = vec![(Vec3::ZERO, Vec3::ZERO); vertices.len()];
    for tri in indices.chunks_exact(3) {
        let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| vertices[i as usize]);
        let e1 = Vec3::from_array(b.pos) - Vec3::from_array(a.pos);
        let e2 = Vec3::from_array(c.pos) - Vec3::from_array(a.pos);
        let uv = |v: gam::Vertex| glam::Vec2::from_array(v.uv) - glam::Vec2::from_array(a.uv);
        let (d1, d2) = (uv(b), uv(c));
        let det = d1.perp_dot(d2);
        if det.abs() <= 1e-8 { continue; }
        for &i in tri {
            let (t, b) = &mut basis[i as usize];
            *t += (e1 * d2.y - e2 * d1.y) / det;
            *b += (e2 * d1.x - e1 * d2.x) / det;
        }
    }
    vertices.iter().zip(basis).map(|(v, (t, b))| {
        let n = Vec3::from_array(v.normal).try_normalize().unwrap_or(Vec3::Y);
        let tangent = (t - n * n.dot(t)).try_normalize().unwrap_or_else(|| n.any_orthonormal_vector());
        tangent.extend(if n.cross(tangent).dot(b) < 0.0 { -1.0 } else { 1.0 }).to_array()
    }).collect()
}

fn constants(stage: &[Constant], world: Mat4, globals: &Globals, diffuse: [f32; 4]) -> Vec<[f32; 4]> {
    let inverse = world.inverse();
    let camera = Vec4::from_array(globals.camera);
    let pos = inverse.transform_point3(camera.truncate());
    let light = inverse.transform_vector3(-Vec4::from_array(globals.sun).truncate());
    // Тот же вид относительно камеры, что и project_position во встроенных шейдерах.
    let mut projection = Mat4::from_cols_array_2d(&globals.view_proj);
    projection.w_axis = Vec4::from_array(globals.clip_origin);
    let mut relative_world = world;
    relative_world.w_axis = (world.w_axis.truncate() - camera.truncate()).extend(world.w_axis.w);
    let total = projection * relative_world;
    stage.iter().map(|u| match u.semantic.as_str() {
        "TOTAL_MATRIX" => total.col(u.row.min(3)).to_array(),
        "WORLD_MATRIX" => world.col(u.row.min(3)).to_array(),
        "VIEW_POS" => pos.extend(1.0).to_array(),
        "TMP_LIGHT0_DIR" => light.extend(0.0).to_array(),
        "LIGHT_AMBIENT" => globals.ambient,
        "LIGHT_DIFFUSE" => std::array::from_fn(|i| globals.diffuse[i] * diffuse[i]),
        "LIGHT_SPECULAR" => globals.specular,
        "LIGHT_PLANT" => globals.plant,
        "TRANSPARENCY" => [diffuse[3]; 4],
        "FOG_TERM" => [globals.fog[3], 0.0, 0.0, 0.0],
        _ => u.default,
    }).collect()
}

pub(super) fn draw(pass: &mut RenderPass<'_>, device: &Device, format: TextureFormat, samples: u32,
    models: &[ModelGpu], visible: &[Vec<Range<u32>>], dynamic: Option<&[Mat4]>, globals: &Globals) {
    for (i, (model, ranges)) in models.iter().zip(visible).enumerate().filter(|(_, (_, r))| !r.is_empty()) {
        for mesh in &model.meshes {
            let Some(material) = model.materials[mesh.material].game.as_ref().filter(|m| m.ready(mesh)) else { continue };
            let worlds = ranges.iter().flat_map(|r| r.clone()).filter_map(|index|
                dynamic.and_then(|w| w.get(i).copied()).or_else(|| model.cpu.get(index as usize).map(Mat4::from_cols_array)));
            material.draw(pass, device, format, samples, mesh, worlds, globals);
        }
    }
}

impl Material {
    pub(super) fn draw(&self, pass: &mut RenderPass<'_>, device: &Device, format: TextureFormat, samples: u32,
        mesh: &MeshGpu, worlds: impl Iterator<Item = Mat4>, globals: &Globals) -> bool {
        let Some(pipeline) = self.program.pipeline(device, format, samples) else { return false };
        let bind = |group, entries: &[BindGroupEntry]| device.create_bind_group(&BindGroupDescriptor {
            label: Some("game FX"), layout: &pipeline.get_bind_group_layout(group), entries,
        });
        let empty = bind(0, &[]);
        let textures: Vec<_> = self.textures.iter().map(|(binding, texture)| BindGroupEntry { binding: *binding, resource: BindingResource::TextureView(texture) })
            .chain(self.program.inputs.iter().filter_map(|&(binding, ref input)| {
                let TextureInput::Sampler(clamp) = *input else { return None };
                Some(BindGroupEntry { binding, resource: BindingResource::Sampler(if clamp { &self.clamp } else { &self.repeat }) })
            })).collect();
        let textures = bind(2, &textures);
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &empty, &[]);
        pass.set_bind_group(2, &textures, &[]);
        pass.set_vertex_buffer(0, mesh.vertices.slice(..));
        if let Some(tangents) = &mesh.tangents { pass.set_vertex_buffer(1, tangents.slice(..)); }
        pass.set_index_buffer(mesh.indices.slice(..), IndexFormat::Uint16);
        for world in worlds {
            for (stage, group) in [(0, 1), (1, 3)] {
                let values = constants(&self.program.uniforms[stage], world, globals, self.diffuse);
                let uniforms = if values.is_empty() { bind(group, &[]) } else {
                    let buffer = device.create_buffer_init(&util::BufferInitDescriptor { label: Some("game FX constants"),
                        contents: bytemuck::cast_slice(&values), usage: BufferUsages::UNIFORM });
                    bind(group, &[BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }])
                };
                pass.set_bind_group(group, &uniforms, &[]);
            }
            pass.draw_indexed(0..mesh.index_count, 0, 0..1);
        }
        true
    }
}
