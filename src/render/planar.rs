//! Отражение сцены в воде: зеркальная камера и отсечение подводной геометрии.
//! Улучшенный режим (решение пользователя 29.10.2026): заполняет промахи и края SSR настоящей сценой.
//! Ресурсы мира общие с основным кадром; вода, интерфейс и частицы повторно не рисуются.
use super::*;

pub struct Planar {
    pub view: wgpu::TextureView,
    depth: wgpu::TextureView,
    format: wgpu::TextureFormat,
    size: (u32, u32),
    globals: wgpu::Buffer,
    terrain: wgpu::RenderPipeline,
    model: wgpu::RenderPipeline,
    road: wgpu::RenderPipeline,
    sky: wgpu::RenderPipeline,
    stars: wgpu::RenderPipeline,
}

impl Planar {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, layouts: &SceneLayouts) -> Self {
        let size = (768, 432);
        let (view, depth) = targets(device, format, size);
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("зеркальная камера воды"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let make = |label,
                    source,
                    groups: &[&wgpu::BindGroupLayout],
                    buffers: &[wgpu::VertexBufferLayout],
                    blend,
                    coverage| {
            pipeline(
                device,
                format,
                1,
                PipelineSpec {
                    label,
                    source,
                    layouts: groups,
                    buffers,
                    cull: false,
                    blend,
                    bias: false,
                    underlay: false,
                    coverage,
                },
            )
        };
        // Отражению — свои точки входа с отсечением подводного (`fs_mirror`, №197): основной кадр без `discard`.
        let mirror = |s: &str| s.replace("fn fs(", "fn fs_main(").replace("fn fs_mirror(", "fn fs(");
        let terrain_source = mirror(include_str!("terrain.wgsl"));
        let terrain = make(
            "земля в отражении",
            &terrain_source,
            &[layouts.globals, layouts.terrain],
            &[POSITION_LAYOUT],
            false,
            None,
        );
        let model_source = mirror(&format!("{}\n{}", include_str!("grasspress.wgsl"), include_str!("model.wgsl")));
        let model = make(
            "модели в отражении",
            &model_source,
            &[layouts.globals, layouts.material],
            &MODEL_BUFFERS,
            false,
            Some(false),
        );
        let road = make(
            "дороги в отражении",
            &model_source,
            &[layouts.globals, layouts.material],
            &MODEL_BUFFERS,
            true,
            Some(false),
        );
        let sky = make(
            "небо в отражении",
            include_str!("sky.wgsl"),
            &[layouts.globals, layouts.sky],
            &[SKY_LAYOUT],
            true,
            None,
        );
        let source = include_str!("sky.wgsl")
            .replace("fn vs(", "fn vs_clouds(")
            .replace("fn fs(", "fn fs_clouds(")
            .replace("fn vs_stars(", "fn vs(")
            .replace("fn fs_stars(", "fn fs(");
        let stars = make(
            "звёзды в отражении",
            &source,
            &[layouts.globals, layouts.sky],
            &[SKY_LAYOUT],
            true,
            None,
        );
        Self {
            view,
            depth,
            format,
            size,
            globals,
            terrain,
            model,
            road,
            sky,
            stars,
        }
    }

    /// Отражение в половину кадра `frame` (решение пользователя 02.11.2026: было 768×432 на любом экране — на 2K
    /// мыло). `true` — текстура новая: привязки воды пересобрать.
    pub fn ensure(&mut self, device: &wgpu::Device, frame: (u32, u32)) -> bool {
        let size = ((frame.0 / 2).max(1), (frame.1 / 2).max(1));
        if size == self.size {
            return false;
        }
        self.size = size;
        (self.view, self.depth) = targets(device, self.format, size);
        true
    }

    pub fn draw(
        &self,
        scene: &Renderer,
        encoder: &mut wgpu::CommandEncoder,
        camera: &Camera,
        height: f32,
        rect: Option<[u32; 4]>,
    ) {
        let mirror = Mat4::from_translation(Vec3::new(0.0, height * 2.0, 0.0))
            * Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
        let vp = camera.view_proj(scene.size.0 as f32 / scene.size.1 as f32) * mirror;
        let eye = mirror.transform_point3(camera.pos);
        let forward = mirror.transform_vector3(camera.forward());
        let mut globals = scene.globals;
        globals.view_proj = vp.to_cols_array_2d();
        globals.camera = eye.extend(1.0).into();
        globals.forward = forward.extend(0.0).into();
        globals.options[2] = 1.0; // Отражаемые модели не читают SSR и не создают обратную связь.
        globals.options[3] = height + 0.025;
        scene
            .queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        let bind = globals_bind_group(
            &scene.device,
            &scene.globals_layout,
            &self.globals,
            (&scene.lightmap_view, &scene.lightmap_prev),
            (&scene.cloud_maps.0, &scene.cloud_maps.1),
            &scene.shadow_array,
            &scene.shadow_sampler,
            &scene.ssr.history,
            &scene.lights,
        );
        let planes = side_planes(vp);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("зеркальная сцена воды"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(scene.background),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        // Вода читает отражение по своей точке кадра (`water.wgsl`, сдвиг волнами — доли процента): вне экранного
        // прямоугольника воды (`WaterPass::screen_rect`, с запасом) его никто не прочтёт (№196). Цель — в полкадра.
        if let Some([x, y, w, h]) = rect {
            let (sw, sh) = (scene.size.0.max(1) as f32, scene.size.1.max(1) as f32);
            let (tw, th) = (self.size.0 as f32, self.size.1 as f32);
            let x0 = ((x as f32 / sw * tw).floor() as u32).min(self.size.0);
            let y0 = ((y as f32 / sh * th).floor() as u32).min(self.size.1);
            let x1 = (((x + w) as f32 / sw * tw).ceil() as u32).clamp(x0, self.size.0);
            let y1 = (((y + h) as f32 / sh * th).ceil() as u32).clamp(y0, self.size.1);
            if x1 > x0 && y1 > y0 { pass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0); }
        }
        pass.set_bind_group(0, &bind, &[]);
        if let Some((bind, vertices, indices, count)) = &scene.sky {
            pass.set_pipeline(&self.sky);
            pass.set_bind_group(1, bind, &[]);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint16);
            pass.draw_indexed(0..*count, 0, 0..1);
            if let (true, Some(stars)) = (scene.show_stars, &scene.stars) {
                pass.set_pipeline(&self.stars);
                pass.set_bind_group(1, stars, &[]);
                pass.draw_indexed(0..*count, 0, 0..1);
            }
        }
        pass.set_pipeline(&self.model);
        // Отбор своей зеркальной камерой: объекты за краями основного кадра тоже отражаются.
        for model in scene.models.iter().chain(&scene.dynamic) {
            let ranges = visible_ranges(model, &planes, Some((eye, forward, globals.params[3])));
            if ranges.is_empty() {
                continue;
            }
            pass.set_vertex_buffer(1, model.instances.slice(model.instance_offset..));
            for mesh in &model.meshes {
                pass.set_bind_group(1, &model.materials[mesh.material].bind_group.group, &[]);
                pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint16);
                for r in &ranges {
                    pass.draw_indexed(0..mesh.index_count, 0, r.clone());
                }
            }
        }
        pass.set_pipeline(&self.terrain);
        pass.set_bind_group(1, &scene.terrain_bind, &[]);
        pass.set_vertex_buffer(0, scene.terrain_vertices.slice(..));
        pass.set_index_buffer(scene.terrain_indices.slice(..), wgpu::IndexFormat::Uint32);
        for r in chunk_ranges(&scene.terrain_chunks, &planes, Some((eye, forward, globals.params[3]))) {
            pass.draw_indexed(r, 0, 0..1);
        }
        pass.set_vertex_buffer(1, scene.identity.slice(..));
        for (pipeline, batches) in [(&self.model, &scene.cliffs), (&self.road, &scene.roads)] {
            pass.set_pipeline(pipeline);
            for batch in batches {
                pass.set_bind_group(1, &batch.bind_group.group, &[]);
                pass.set_vertex_buffer(0, batch.vertices.slice(..));
                pass.set_index_buffer(batch.indices.slice(..), wgpu::IndexFormat::Uint16);
                pass.draw_indexed(0..batch.index_count, 0, 0..1);
            }
        }
    }
}

fn targets(device: &wgpu::Device, format: wgpu::TextureFormat, (width, height): (u32, u32)) -> (wgpu::TextureView, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("отражение воды"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    (texture.create_view(&Default::default()), attachment(device, DEPTH_FORMAT, width, height, 1))
}
