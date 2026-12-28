//! Проход интерфейса: спрайты `ui::Sprite` поверх кадра. Пространство интерфейса растягивается
//! на весь кадр (`ui_stretch` = `STRETCH`), смешивание по альфе, без глубины. Текстуры
//! читаются по пути один раз; не найденная не рисуется.

use crate::formats::dds;
use crate::ui::{Sprite, Ui};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [f32; 4],
}

struct Batch {
    bind: wgpu::BindGroup,
    vertices: std::ops::Range<u32>,
}

/// Текстуры, собранные в памяти (страницы шрифтов Windows): путь-имя `mem:…` и картинка.
static MEMORY: std::sync::Mutex<Option<HashMap<PathBuf, std::sync::Arc<dds::Texture>>>> = std::sync::Mutex::new(None);

/// Отдать проходу интерфейса текстуру из памяти под именем `path`.
pub fn register_memory_texture(path: PathBuf, texture: dds::Texture) {
    if let Ok(mut m) = MEMORY.lock() {
        m.get_or_insert_with(HashMap::new).insert(path, std::sync::Arc::new(texture));
    }
}

/// Снятые текстуры из памяти: проход забудет их и на видеокарте (туман карты перерисовывается под
/// новым именем, старый не нужен).
static REMOVED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Забыть текстуру из памяти `path`.
pub fn unregister_memory_texture(path: &std::path::Path) {
    if let Ok(mut m) = MEMORY.lock() {
        if m.as_mut().and_then(|m| m.remove(path)).is_some() {
            if let Ok(mut r) = REMOVED.lock() {
                r.push(path.to_path_buf());
            }
        }
    }
}

/// Файл текстуры `path` переписан (снимок сейва): проход забудет прочитанное и прочтёт заново. Иначе окна сейвов меню
/// паузы показывали прежний снимок перезаписанного сейва — до новой карты (новый проход), №148.
pub fn forget_file_texture(path: &std::path::Path) {
    if let Ok(mut r) = REMOVED.lock() {
        r.push(path.to_path_buf());
    }
}

/// Один и тот же файл: пути списка сейвов и записи собираются по-разному (регистр, разделители).
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    let norm = |p: &std::path::Path| p.to_string_lossy().replace('\\', "/").to_lowercase();
    a == b || norm(a) == norm(b)
}

fn memory_texture(path: &std::path::Path) -> Option<std::sync::Arc<dds::Texture>> {
    MEMORY.lock().ok()?.as_ref()?.get(path).cloned()
}

pub struct UiPass {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    white: wgpu::BindGroup,
    /// Текстуры по пути: привязка со сэмплером «до края» и с повтором.
    textures: HashMap<PathBuf, Option<Texture>>,
    repeat_sampler: wgpu::Sampler,
    font_sampler: wgpu::Sampler,
    /// Текстуры, нарисованные на видеокарте (окна с моделями): ключ спрайта и привязка.
    pub gpu: HashMap<PathBuf, wgpu::BindGroup>,
    /// Спрайты на ближайший кадр и размер пространства интерфейса.
    pub sprites: Vec<Sprite>,
    pub space: (f32, f32),
    vertices: Vec<Vertex>,
    uploaded_vertices: Vec<Vertex>,
    batches: Vec<Batch>,
    vertex_buffer: Option<wgpu::Buffer>,
    /// Текстура кадра ролика (`CTextureRenderer`): спрайт `VIDEO_SPRITE`. Здесь, а не в рендере карты: ролики
    /// запуска идут до загрузки меню (№314), когда рендера ещё нет.
    video: Option<wgpu::Texture>,
}

struct Texture {
    view: wgpu::TextureView,
    clamp: wgpu::BindGroup,
    repeat: wgpu::BindGroup,
    size: (f32, f32),
}

const VIDEO_SPRITE: &str = "video:frame";

const SHADER: &str = r#"
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var tex_sampler: sampler;

@vertex
fn vs(@location(0) pos: vec2<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32>) -> VsOut {
    var out: VsOut;
    out.clip = vec4<f32>(pos, 0.0, 1.0);
    out.uv = uv;
    out.color = color;
    return out;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(tex, tex_sampler, in.uv) * in.color;
}
"#;

impl UiPass {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("ui"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("ui"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ui"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4],
                }],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        // Текстуры интерфейса растягиваются линейно. Повтор (`TM_WRAP` 3) нужен только спрайтам, чьи координаты текстуры
        // выходят за 0…1 (полосы с повтором): у остальных линейная выборка на краю подмешивала бы противоположный край
        // текстуры — тонкие тёмные линии по краям окон. Им — сэмплер «до края».
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let repeat_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let font_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ui font atlas"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            lod_max_clamp: 2.0,
            ..Default::default()
        });
        let white_view = super::upload_texture(device, queue, &dds::Texture::from_rgba(1, 1, vec![255; 4]));
        let white = Self::bind(device, &layout, &sampler, &white_view);
        UiPass { pipeline, layout, sampler, repeat_sampler, font_sampler, white, textures: HashMap::new(), gpu: HashMap::new(), sprites: Vec::new(), space: crate::ui::layout::space(),
            vertices: Vec::new(), uploaded_vertices: Vec::new(), batches: Vec::new(), vertex_buffer: None, video: None }
    }

    /// Кадр ролика `w`×`h` RGBA — в текстуру `VIDEO_SPRITE` (`mVideoPlayer::Update`: спрайт во всё пространство интерфейса).
    pub fn video_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, w: u32, h: u32, rgba: &[u8]) {
        let extent = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        if self.video.as_ref().is_none_or(|t| t.size() != extent) {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("video"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let bind = self.bind_view(device, &tex.create_view(&Default::default()));
            self.gpu.insert(PathBuf::from(VIDEO_SPRITE), bind);
            self.video = Some(tex);
        }
        let Some(tex) = self.video.as_ref() else { return };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            rgba,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
            extent,
        );
    }

    /// Спрайты кадра ролика: чёрный фон и кадр во всё пространство интерфейса.
    pub fn video_sprites(&mut self) {
        let (w, h) = self.space;
        self.sprites = vec![
            Sprite { texture: None, rect: crate::ui::Rect::new(0.0, 0.0, w, h), uv: [0.0, 0.0, 1.0, 1.0], color: 0xFF00_0000, quad: None },
            Sprite { texture: Some(PathBuf::from(VIDEO_SPRITE)), rect: crate::ui::Rect::new(0.0, 0.0, w, h), uv: [0.0, 0.0, 1.0, 1.0], color: 0xFFFF_FFFF, quad: None },
        ];
    }

    /// Привязка текстуры с видеокарты для спрайтов (`gpu`).
    pub fn bind_view(&self, device: &wgpu::Device, view: &wgpu::TextureView) -> wgpu::BindGroup {
        Self::bind(device, &self.layout, &self.sampler, view)
    }

    fn bind(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, view: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui"),
            layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) }],
        })
    }

    /// Подготовить текстуры скрытых окон в том же кэше, который используется при отрисовке.
    pub fn preload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, ui: &Ui, paths: impl IntoIterator<Item = PathBuf>) {
        let mut sizes = ui.texture_sizes.borrow_mut();
        for path in paths {
            if !self.textures.contains_key(&path) {
                let loaded = self.load_texture(device, queue, &path, true);
                if let std::task::Poll::Ready(texture) = loaded {
                    self.textures.insert(path.clone(), texture);
                }
            }
            if let Some(texture) = self.textures.get(&path) {
                sizes.insert(path, texture.as_ref().map_or((1.0, 1.0), |t| t.size));
            }
        }
    }

    pub(super) fn background_view(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, path: &Path) -> Option<&wgpu::TextureView> {
        if !self.textures.contains_key(path) {
            let std::task::Poll::Ready(texture) = self.load_texture(device, queue, path, false) else { return None };
            self.textures.insert(path.to_owned(), texture);
        }
        Some(&self.textures.get(path)?.as_ref()?.view)
    }

    fn load_texture(&self, device: &wgpu::Device, queue: &wgpu::Queue, path: &Path, preload: bool) -> std::task::Poll<Option<Texture>> {
        use std::task::Poll;

        let name = path.to_str().unwrap_or_default();
        let bitmap_font = name.strip_prefix("font:").map(Path::new);
        let is_font = bitmap_font.is_some() || name.starts_with("mem:font/");
        let bind = |tex: &dds::Texture| {
            let view = super::upload_texture(device, queue, tex);
            let (clamp, repeat) = if is_font {
                (&self.font_sampler, &self.font_sampler)
            } else {
                (&self.sampler, &self.repeat_sampler)
            };
            Texture {
                clamp: Self::bind(device, &self.layout, clamp, &view),
                repeat: Self::bind(device, &self.layout, repeat, &view),
                view,
                size: (tex.width as f32, tex.height as f32),
            }
        };
        if let Some(tex) = memory_texture(path) {
            return Poll::Ready(Some(bind(&tex)));
        }
        let file = bitmap_font.unwrap_or(path);
        // Динамические картинки по-прежнему читаются фоном при первом запросе в кадре.
        let loaded = crate::perf::disk(crate::perf::Disk::Ui, || {
            if preload { Poll::Ready(super::loader::texture_sync(file)) } else { super::loader::texture(file) }
        });
        loaded.map(|result| match result {
            Ok(tex) if bitmap_font.is_some() => {
                // В игровых атласах между знаками меньше места, чем в атласе Windows.
                // Один уменьшенный уровень фильтрует мелкий текст и не усредняет целые соседние знаки.
                let mut atlas = dds::Texture::from_rgba(tex.width, tex.height, tex.decode_rgba());
                atlas.mips.truncate(2);
                Some(bind(&atlas))
            }
            Ok(tex) => Some(bind(&tex)),
            Err(e) => {
                eprintln!("интерфейс: {}: {e:#}", path.display());
                None
            }
        })
    }

    /// Подготовить текстуры спрайтов (загрузка — один раз на путь).
    fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if let Ok(mut r) = REMOVED.lock() {
            for p in r.drain(..) {
                self.textures.retain(|k, _| !same_file(k, &p));
            }
        }
        for s in &self.sprites {
            let Some(path) = &s.texture else { continue };
            if self.textures.contains_key(path) || self.gpu.contains_key(path) {
                continue;
            }
            if let std::task::Poll::Ready(texture) = self.load_texture(device, queue, path, false) {
                self.textures.insert(path.clone(), texture);
            }
        }
    }

    /// Нарисовать спрайты поверх `target`.
    pub fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        self.prepare_draw(device, queue);
        if self.batches.is_empty() {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ui"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: target, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        self.draw_prepared(&mut pass);
    }

    pub(super) fn prepare_draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.vertices.clear();
        self.batches.clear();
        if self.sprites.is_empty() {
            return;
        }
        self.prepare(device, queue);
        let (sw, sh) = self.space;
        self.vertices.reserve(self.sprites.len() * 6);
        for s in &self.sprites {
            let [u0, v0, u1, v1] = s.uv;
            let bind = match &s.texture {
                Some(path) => {
                    let bind = self.gpu.get(path).or_else(|| {
                        let texture = self.textures.get(path)?.as_ref()?;
                        let repeat = s.uv.iter().any(|t| !(-0.001..=1.001).contains(t));
                        Some(if repeat { &texture.repeat } else { &texture.clamp })
                    });
                    let Some(bind) = bind else { continue };
                    bind
                }
                None => &self.white,
            };
            let c = s.color;
            let color = [((c >> 16) & 0xFF) as f32 / 255.0, ((c >> 8) & 0xFF) as f32 / 255.0, (c & 0xFF) as f32 / 255.0, ((c >> 24) & 0xFF) as f32 / 255.0];
            let to_clip = |x: f32, y: f32| [x / sw * 2.0 - 1.0, 1.0 - y / sh * 2.0];
            let corners = s.quad.unwrap_or([[s.rect.x, s.rect.y], [s.rect.x + s.rect.w, s.rect.y], [s.rect.x + s.rect.w, s.rect.y + s.rect.h], [s.rect.x, s.rect.y + s.rect.h]]);
            let [a, b, c2, d] = corners.map(|p| to_clip(p[0], p[1]));
            let start = self.vertices.len() as u32;
            let quad = [(a, [u0, v0]), (b, [u1, v0]), (c2, [u1, v1]), (a, [u0, v0]), (c2, [u1, v1]), (d, [u0, v1])];
            self.vertices.extend(quad.iter().map(|&(pos, uv)| Vertex { pos, uv, color }));
            let end = self.vertices.len() as u32;
            match self.batches.last_mut() {
                Some(batch) if &batch.bind == bind => batch.vertices.end = end,
                _ => self.batches.push(Batch { bind: bind.clone(), vertices: start..end }),
            }
        }
        if self.vertices.is_empty() {
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(&self.vertices);
        if bytes == bytemuck::cast_slice::<_, u8>(&self.uploaded_vertices) {
            return;
        }
        let size = bytes.len() as u64;
        if self.vertex_buffer.as_ref().is_none_or(|b| b.size() < size) {
            self.vertex_buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ui"),
                size: size.next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        queue.write_buffer(self.vertex_buffer.as_ref().unwrap(), 0, bytes);
        std::mem::swap(&mut self.vertices, &mut self.uploaded_vertices);
    }

    pub(super) fn draw_prepared(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.batches.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        let size = (self.uploaded_vertices.len() * std::mem::size_of::<Vertex>()) as u64;
        pass.set_vertex_buffer(0, self.vertex_buffer.as_ref().unwrap().slice(..size));
        for batch in &self.batches {
            pass.set_bind_group(0, &batch.bind, &[]);
            pass.draw(batch.vertices.clone(), 0..1);
        }
    }
}
