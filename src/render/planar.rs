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
    /// Группа 0 зеркала и группа основного кадра, по которой она собрана (№197): входы те же, кроме буфера камеры,
    /// и любую их смену `Renderer::rebuild_globals_bind` отмечает новой основной группой.
    bind: std::cell::RefCell<Option<(wgpu::BindGroup, wgpu::BindGroup)>>,
    commands: std::cell::RefCell<bundle::Cache>,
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
                    model_shader: ModelShader::General,
                },
            )
        };
        // Отражению — свои точки входа с отсечением подводного (`fs_mirror`, №197): основной кадр без `discard`.
        let mirror = |s: &str| s.replace("fn fs(", "fn fs_main(").replace("fn fs_mirror(", "fn fs(");
        let terrain_source = mirror(crate::render::wgsl::TERRAIN);
        let terrain = make(
            "земля в отражении",
            &terrain_source,
            &[layouts.globals, layouts.terrain],
            &[POSITION_LAYOUT],
            false,
            None,
        );
        let model_source = mirror(&format!("{}\n{}", crate::render::wgsl::GRASSPRESS, crate::render::wgsl::MODEL));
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
            crate::render::wgsl::SKY,
            &[layouts.globals, layouts.sky],
            &[SKY_LAYOUT],
            true,
            None,
        );
        let source = crate::render::wgsl::SKY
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
            bind: Default::default(),
            commands: Default::default(),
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

    /// Пересборки и повторные использования команд зеркала — для стенда.
    pub fn bundle_stats(&self) -> (u64, u64) {
        let c = self.commands.borrow();
        (c.builds, c.hits)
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
        // Кадр объёмных облаков (№226) — тоже с камеры кадра: здесь облака плоские на куполе по их карте.
        if globals.vclouds[0] > 0.0 {
            globals.vclouds[0] = 2.0;
        }
        globals.view_proj = vp.to_cols_array_2d();
        globals.camera = eye.extend(1.0).into();
        globals.update_fog_layers();
        // Плотность сохраняет качество кадра. Зеркало считает туман по формуле со своей камеры.
        globals.fog_opts[0] = globals.fog_opts[0].min(1.0);
        globals.forward = forward.extend(0.0).into();
        globals.options[2] = 1.0; // Отражаемые модели не читают SSR и не создают обратную связь.
        globals.options[3] = height + 0.025;
        globals.ao[0] = 0.0; // Карта затенения (№307) снята с камеры кадра.
        globals.ao[2] = 0.0;
        scene.town_fog.fill(&mut globals, &super::side_planes(vp));
        scene
            .queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        let mut cached = self.bind.borrow_mut();
        if cached.as_ref().is_none_or(|(main, _)| *main != scene.globals_bind) {
            let bind = scene.globals_group(&self.globals, false);
            *cached = Some((scene.globals_bind.clone(), bind));
        }
        let bind = cached.as_ref().map(|(_, bind)| bind.clone()).unwrap();
        drop(cached);
        // Вода читает отражение по своей точке кадра (`water.wgsl`, сдвиг волнами — доли процента): вне экранного
        // прямоугольника воды (`WaterPass::screen_rect`, с запасом) его никто не прочтёт (№196). Цель — в полкадра.
        let scissor = rect.and_then(|[x, y, w, h]| {
            let (sw, sh) = (scene.size.0.max(1) as f32, scene.size.1.max(1) as f32);
            let (tw, th) = (self.size.0 as f32, self.size.1 as f32);
            let x0 = ((x as f32 / sw * tw).floor() as u32).min(self.size.0);
            let y0 = ((y as f32 / sh * th).floor() as u32).min(self.size.1);
            let x1 = (((x + w) as f32 / sw * tw).ceil() as u32).clamp(x0, self.size.0);
            let y1 = (((y + h) as f32 / sh * th).ceil() as u32).clamp(y0, self.size.1);
            (x1 > x0 && y1 > y0).then_some([x0, y0, x1, y1])
        });
        // Отбор — пирамидой одних ножниц (№197): что вне них, не растрируется, а вызовы стоят процессору. Обрезка
        // переводит прямоугольник ножниц в весь экран NDC; ближняя и дальняя плоскости те же.
        let planes = match scissor {
            Some([x0, y0, x1, y1]) => {
                let (tw, th) = (self.size.0.max(1) as f32, self.size.1.max(1) as f32);
                let (ax, bx) = (2.0 * x0 as f32 / tw - 1.0, 2.0 * x1 as f32 / tw - 1.0);
                let (ay, by) = (1.0 - 2.0 * y1 as f32 / th, 1.0 - 2.0 * y0 as f32 / th);
                let crop = Mat4::from_cols(
                    glam::Vec4::new(2.0 / (bx - ax), 0.0, 0.0, 0.0),
                    glam::Vec4::new(0.0, 2.0 / (by - ay), 0.0, 0.0),
                    glam::Vec4::Z,
                    glam::Vec4::new(-(ax + bx) / (bx - ax), -(ay + by) / (by - ay), 0.0, 1.0),
                );
                side_planes(crop * vp)
            }
            None => side_planes(vp),
        };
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
        if let Some([x0, y0, x1, y1]) = scissor {
            pass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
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
        // Отбор своей зеркальной камерой: объекты за краями основного кадра тоже отражаются.
        let far = Some((eye, forward, globals.fog[3]));
        let shown: Vec<(&ModelGpu, Vec<std::ops::Range<u32>>)> = scene
            .models
            .iter()
            .chain(&scene.dynamic)
            .map(|m| (m, visible_ranges(m, &planes, far)))
            .filter(|(_, r)| !r.is_empty())
            .collect();
        let terrain = chunk_ranges(&scene.terrain_chunks, &planes, far);
        // Порядок прежний: модели, рельеф, обрывы, дороги. Команды — одним bundle (№197): ~340 вызовов стоили
        // процессору 0,35 мс каждый кадр, а набор видимого меняется редко.
        let models = shown.iter().flat_map(|(model, ranges)| {
            model.meshes.iter().map(move |mesh| bundle::Cmd {
                pipeline: &self.model,
                material: &model.materials[mesh.material].bind_group.group,
                vertices: &mesh.vertices,
                indices: &mesh.indices,
                format: wgpu::IndexFormat::Uint16,
                instances: Some((&model.instances, model.instance_offset)),
                draws: bundle::Draws::Instances(mesh.index_count, ranges),
            })
        });
        let ground = std::iter::once(bundle::Cmd {
            pipeline: &self.terrain,
            material: &scene.terrain_bind,
            vertices: &scene.terrain_vertices,
            indices: &scene.terrain_indices,
            format: wgpu::IndexFormat::Uint32,
            instances: None,
            draws: bundle::Draws::Indices(&terrain),
        });
        let batches = [(&self.model, &scene.cliffs), (&self.road, &scene.roads)].into_iter().flat_map(|(pipeline, batches)| {
            batches.iter().map(move |batch| bundle::Cmd {
                pipeline,
                material: &batch.bind_group.group,
                vertices: &batch.vertices,
                indices: &batch.indices,
                format: wgpu::IndexFormat::Uint16,
                instances: Some((&scene.identity, 0)),
                draws: bundle::Draws::Instances(batch.index_count, &bundle::ONE),
            })
        });
        let mut commands = self.commands.borrow_mut();
        let bundle = commands.prepare(&scene.device, "зеркальная сцена воды", (Some(self.format), DEPTH_FORMAT, 1), &bind,
            models.chain(ground).chain(batches));
        pass.execute_bundles(std::iter::once(bundle));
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
