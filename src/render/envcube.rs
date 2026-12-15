//! Динамические отражения (№208, решение пользователя 10.11.2026): значение «Динамические» опции «Отражения». У оригинала
//! нет — его отражения берут неподвижную кубическую карту уровня (`CUBEMAP` в `.ssl`). Здесь куб снимается из точки у
//! машины игрока (`Renderer::set_env_probe`) самой сценой — небо, земля, статика, чужие машины (своя — нет: она
//! закрыла бы всё) — по `FACES_PER_FRAME` граней за кадр, и SSR на промахах берёт его вместо карты уровня
//! (`env_probe` в `globals.wgsl`, с поправкой параллакса на шар `PARALLAX_RADIUS`).
//! Ресурсы мира общие с основным кадром, как у зеркала воды (`planar.rs`); вода, трава и частицы в куб не идут.
use super::*;

/// Сторона грани куба, точек.
const SIZE: u32 = 256;
/// Граней за кадр: весь куб — за три кадра (при 144 Гц — 48 раз в секунду).
const FACES_PER_FRAME: usize = 2;
/// Дальше этого куб не рисует (туман погоды ближе — по нему): далёкое в отражении машины — пятна в тумане.
const FAR: f32 = 600.0;
/// Шар поправки параллакса, м: постройки и машины рядом — на своих местах в отражении.
pub const PARALLAX_RADIUS: f32 = 40.0;
/// Грани: +X, −X, +Y, −Y, +Z, −Z — с верхом, при котором выборка `texture_cube` по направлению мира попадает в них
/// (как у кубических карт теней фонарей, `lights.rs`).
const AXES: [(Vec3, Vec3); 6] = [(Vec3::X, Vec3::Y), (Vec3::NEG_X, Vec3::Y), (Vec3::Y, Vec3::NEG_Z), (Vec3::NEG_Y, Vec3::Z), (Vec3::Z, Vec3::Y), (Vec3::NEG_Z, Vec3::Y)];

/// Кадров на круг съёмки.
const CYCLE: usize = 6 / FACES_PER_FRAME;

pub struct EnvCube {
    /// Два последних куба, снятых целиком, — привязки 14 и 22 группы 0 кадра (№250).
    pub views: [wgpu::TextureView; 2],
    /// Пустой куб 1×1: в группе 0 самих граней (куб не читает себя) и без динамических отражений.
    pub dummy: wgpu::TextureView,
    /// Рабочий куб, в который снимаются грани круга, и два показываемых: по концу круга рабочий копируется на место
    /// старшего, и шейдер за следующий круг переводит отражение со старого на новый (`Globals::probe_b`, решение
    /// пользователя 12.11.2026). Показывать грани по мере съёмки нельзя (№250): за круг машина уезжает, грани сняты из
    /// разных точек, а поправка параллакса — от одной; а сразу сменить куб целиком — близкое в отражении скачет на
    /// путь машины за круг.
    work: wgpu::Texture,
    shown: [wgpu::Texture; 2],
    /// Точки съёмки показываемых кубов (нет — куб ещё не снят целиком), какой из них новый, кадров с его прихода и
    /// куда скопировать рабочий в этом кадре (`begin` решает, `draw` копирует; 2 — в оба: первый куб).
    centers: std::cell::Cell<[Option<Vec3>; 2]>,
    newest: std::cell::Cell<usize>,
    age: std::cell::Cell<usize>,
    copy_to: std::cell::Cell<Option<usize>>,
    faces: Vec<wgpu::TextureView>,
    depth: wgpu::TextureView,
    format: wgpu::TextureFormat,
    globals: Vec<wgpu::Buffer>,
    terrain: wgpu::RenderPipeline,
    model: wgpu::RenderPipeline,
    road: wgpu::RenderPipeline,
    sky: wgpu::RenderPipeline,
    stars: wgpu::RenderPipeline,
    /// Группы 0 граней и основная группа кадра, по которой они собраны (как у `planar.rs`).
    binds: std::cell::RefCell<Option<(wgpu::BindGroup, Vec<wgpu::BindGroup>)>>,
    commands: std::cell::RefCell<Vec<bundle::Cache>>,
    /// Следующая грань круга (0 — круг начинается).
    next: std::cell::Cell<usize>,
    /// Точка съёмки нынешнего круга: одна на все шесть граней (№250).
    cycle: std::cell::Cell<Option<Vec3>>,
}

/// Пустой куб 1×1 — привязка 14, пока куба окружения нет.
pub fn empty_cube(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("пустой куб окружения"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 6 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::Cube), ..Default::default() })
}

impl EnvCube {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, layouts: &SceneLayouts) -> Self {
        let cube = |size, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("куб окружения"),
                size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 6 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let work = cube(SIZE, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
        let shown = [0, 1].map(|_| cube(SIZE, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST));
        let cube_view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::Cube), ..Default::default() });
        let faces = (0..6)
            .map(|layer| {
                work.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let globals = (0..6)
            .map(|_| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("камера грани куба окружения"),
                    size: std::mem::size_of::<Globals>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();
        let make = |label, source: &str, groups: &[&wgpu::BindGroupLayout], buffers: &[wgpu::VertexBufferLayout], blend, coverage| {
            pipeline(device, format, 1, PipelineSpec { label, source, layouts: groups, buffers, cull: false, blend, bias: false, underlay: false, coverage, model_shader: ModelShader::General })
        };
        let model_source = format!("{}\n{}", crate::render::wgsl::GRASSPRESS, crate::render::wgsl::MODEL);
        let stars_source = crate::render::wgsl::SKY
            .replace("fn vs(", "fn vs_clouds(")
            .replace("fn fs(", "fn fs_clouds(")
            .replace("fn vs_stars(", "fn vs(")
            .replace("fn fs_stars(", "fn fs(");
        EnvCube {
            views: [cube_view(&shown[0]), cube_view(&shown[1])],
            dummy: empty_cube(device, format),
            work,
            shown,
            faces,
            depth: attachment(device, DEPTH_FORMAT, SIZE, SIZE, 1),
            format,
            globals,
            terrain: make("земля в кубе окружения", crate::render::wgsl::TERRAIN, &[layouts.globals, layouts.terrain], &[POSITION_LAYOUT], false, None),
            model: make("модели в кубе окружения", &model_source, &[layouts.globals, layouts.material], &MODEL_BUFFERS, false, Some(false)),
            road: make("дороги в кубе окружения", &model_source, &[layouts.globals, layouts.material], &MODEL_BUFFERS, true, Some(false)),
            sky: make("небо в кубе окружения", crate::render::wgsl::SKY, &[layouts.globals, layouts.sky], &[SKY_LAYOUT], true, None),
            stars: make("звёзды в кубе окружения", &stars_source, &[layouts.globals, layouts.sky], &[SKY_LAYOUT], true, None),
            binds: Default::default(),
            commands: std::cell::RefCell::new((0..6).map(|_| bundle::Cache::default()).collect()),
            next: Default::default(),
            cycle: Default::default(),
            centers: Default::default(),
            newest: Default::default(),
            age: Default::default(),
            copy_to: Default::default(),
        }
    }

    /// Куб ещё не снят целиком с тех пор, как начат (снимок `--shot` дорисовывает кадры).
    pub fn building(&self) -> bool {
        self.centers.get()[0].is_none()
    }

    /// Кадр с кубом: в начале круга запоминает его точку съёмки `at`; кончается круг в этом кадре — решает, на чьё место
    /// встанет новый куб. Отдаёт `Globals::probe` и `probe_b` кадра: точки кубов привязок 14 и 22, радиус параллакса и
    /// доля второго (нового — от ⅓ в кадре прихода до 1 к концу круга). Зовётся до записи `Globals`, `draw` — после.
    pub fn begin(&self, at: Vec3) -> Option<([f32; 4], [f32; 4])> {
        if self.next.get() == 0 || self.cycle.get().is_none() {
            self.next.set(0);
            self.cycle.set(Some(at));
        }
        let mut centers = self.centers.get();
        if self.next.get() + FACES_PER_FRAME >= 6 {
            let slot = if centers[0].is_none() { 2 } else { 1 - self.newest.get() };
            self.copy_to.set(Some(slot));
            match slot {
                2 => centers = [self.cycle.get(); 2],
                s => centers[s] = self.cycle.get(),
            }
            self.centers.set(centers);
            self.newest.set(slot % 2);
            self.age.set(0);
        } else {
            self.age.set(self.age.get() + 1);
        }
        let (Some(a), Some(b)) = (centers[0], centers[1]) else { return None };
        let fresh = ((self.age.get() + 1) as f32 / CYCLE as f32).min(1.0);
        let weight_b = if self.newest.get() == 1 { fresh } else { 1.0 - fresh };
        Some(([a.x, a.y, a.z, PARALLAX_RADIUS], [b.x, b.y, b.z, weight_b]))
    }

    /// Куб не нужен (другая опция): следующий раз — заново, пока не снят целиком — без него.
    pub fn reset(&self) {
        self.next.set(0);
        self.cycle.set(None);
        self.centers.set([None; 2]);
        self.copy_to.set(None);
    }

    /// Очередные грани круга из его точки (`begin`); своя машина (`skip` — её группа подвижных) не рисуется. Снята
    /// последняя грань — рабочий куб копируется в показываемый.
    pub fn draw(&self, scene: &Renderer, encoder: &mut wgpu::CommandEncoder, skip: Option<u32>) {
        let Some(center) = self.cycle.get() else { return };
        // Группы 0 граней — заново при новой основной (смена лайтмапа, истории SSR и т. п.).
        let mut cached = self.binds.borrow_mut();
        if cached.as_ref().is_none_or(|(main, _)| *main != scene.globals_bind) {
            let binds = self.globals.iter().map(|buffer| scene.globals_group(buffer, false)).collect();
            *cached = Some((scene.globals_bind.clone(), binds));
        }
        let binds = cached.as_ref().map(|(_, b)| b.clone()).unwrap();
        drop(cached);
        let mut commands = self.commands.borrow_mut();
        let far = scene.globals.params[3].min(FAR);
        let proj = Mat4::perspective_lh(std::f32::consts::FRAC_PI_2, 1.0, 0.3, far);
        for _ in 0..FACES_PER_FRAME {
            let face = self.next.get();
            self.next.set(face + 1);
            let (fwd, up) = AXES[face];
            let vp = proj * Mat4::look_to_lh(center, fwd, up);
            let mut globals = scene.globals;
            // Кадр объёмных облаков (№226) — тоже с камеры кадра: здесь облака плоские на куполе по их карте.
            if globals.vclouds[0] > 0.0 {
                globals.vclouds[0] = 2.0;
            }
            globals.view_proj = vp.to_cols_array_2d();
            globals.clip_origin = proj.w_axis.into();
            globals.camera = center.extend(1.0).into();
            globals.forward = fwd.extend(0.0).into();
            // Модели в кубе отражают небо погоды: ни SSR (истории этой камеры нет), ни самого куба, ни лучей.
            globals.options[2] = 1.0;
            globals.options[3] = 0.0;
            globals.prev_camera[3] = 0.0;
            globals.ao[0] = 0.0; // Карта затенения (№307) снята с камеры кадра.
            globals.ao[2] = 0.0;
            globals.probe = [0.0; 4];
            globals.probe_b = [0.0; 4];
            globals.fog[3] = far;
            if globals.fog_opts[0] < 0.5 {
                globals.params[3] = far;
                globals.params[2] = globals.params[2].min(far * 0.5);
            }
            globals.update_fog_layers();
            // Плотность сохраняет качество кадра. Куб считает туман по формуле со своей камеры.
            globals.fog_opts[0] = globals.fog_opts[0].min(1.0);
            let planes = side_planes(vp);
            scene.town_fog.fill(&mut globals, &planes);
            scene.queue.write_buffer(&self.globals[face], 0, bytemuck::bytes_of(&globals));
            let bind = binds[face].clone();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("куб окружения"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.faces[face],
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(scene.background), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &bind, &[]);
            if let Some((sky_bind, vertices, indices, count)) = &scene.sky {
                pass.set_pipeline(&self.sky);
                pass.set_bind_group(1, sky_bind, &[]);
                pass.set_vertex_buffer(0, vertices.slice(..));
                pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint16);
                pass.draw_indexed(0..*count, 0, 0..1);
                if let (true, Some(stars)) = (scene.show_stars, &scene.stars) {
                    pass.set_pipeline(&self.stars);
                    pass.set_bind_group(1, stars, &[]);
                    pass.draw_indexed(0..*count, 0, 0..1);
                }
            }
            // Отбор — по пирамиде грани и до `far` вдоль её взгляда.
            let depth_far = Some((center, fwd, far));
            let shown: Vec<(&ModelGpu, Vec<std::ops::Range<u32>>)> = scene
                .models
                .iter()
                .map(|m| (m, visible_ranges(m, &planes, depth_far)))
                .chain(scene.dynamic.iter().enumerate().filter(|(h, _)| skip.is_none() || scene.dynamic_group.get(h).copied() != skip).map(|(_, m)| (m, visible_ranges(m, &planes, depth_far))))
                .filter(|(_, r)| !r.is_empty())
                .collect();
            let terrain = chunk_ranges(&scene.terrain_chunks, &planes, depth_far);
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
            let bundle = commands[face].prepare(&scene.device, "куб окружения", (Some(self.format), DEPTH_FORMAT, 1), &bind, models.chain(ground).chain(batches));
            pass.execute_bundles(std::iter::once(bundle));
            drop(pass);
            if face == 5 {
                break;
            }
        }
        if self.next.get() >= 6 {
            let size = wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 6 };
            let slots: &[usize] = match self.copy_to.take() {
                Some(2) => &[0, 1],
                Some(0) => &[0],
                Some(_) => &[1],
                None => &[],
            };
            for &s in slots {
                encoder.copy_texture_to_texture(self.work.as_image_copy(), self.shown[s].as_image_copy(), size);
            }
            self.next.set(0);
        }
    }
}
