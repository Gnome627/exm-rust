//! Встроенный режим редактора карт. Первый слой — сетка высот и её предпросмотр.

mod panel;
mod terrain;
mod window;

use panel::{ui_scale, FOOTER_HEIGHT, PANEL_HEIGHT, PANEL_WIDTH};
use window::App;

use crate::camera::Camera;
use crate::console::Console;
use crate::game::Game;
use crate::graphics::Graphics;
use crate::level::{Level, Terrain};
use crate::render::{self, Renderer};
use crate::ui::{self, text};
use crate::{Args, ConsoleAct};
use anyhow::{ensure, Context, Result};
use glam::{Vec2, Vec3, Vec3Swizzles};
use std::collections::{HashSet, VecDeque};
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Instant;
use terrain::{Brush, Preset};
use winit::event_loop::EventLoop;
use winit::keyboard::KeyCode;

pub(super) fn run(args: Args, game: Game, mut graphics: Graphics) -> Result<()> {
    ensure!(
        args.host.is_none() && args.join.is_none() && args.load.is_none() && args.drive.is_none(),
        "редактор принимает имя карты, режимы сети, сейва и прогона доступны при обычном запуске"
    );
    ensure!(
        args.size.0 > 0 && args.size.1 > 0,
        "укажите ненулевой размер редактора"
    );
    if let Some(g) = &args.gfx {
        graphics.apply_str(g);
    }
    graphics.sun_override = false;
    graphics.god_rays = false;
    graphics.motion_blur = false;
    graphics.ray_tracing = false;
    graphics.fog = crate::graphics::Fog::Original;
    graphics.bloom = 0;
    graphics.chromatic_aberration = false;
    graphics.halo = false;
    text::set_screen_height(args.size.1);
    let mut console = crate::new_console(&game, args.console);
    console
        .commands
        .extend(["terrain", "terrainSave"].map(String::from));
    console.print("Редактор рельефа. /terrain hills 7 — генерация, /terrainSave — сохранить, /map имя — открыть карту.\n");
    let mut editor = Editor::open(&game, &args.map, &args)?;
    let instance = crate::graphics_instance();

    if let Some(path) = &args.shot {
        let (_, device, queue) = pollster::block_on(render::create_device(&instance, None))?;
        let (width, height) = args.size;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = Renderer::new(
            device,
            queue,
            format,
            args.size,
            &game,
            &editor.level,
            args.fog,
            graphics,
        )?;
        for (_, line) in &args.con {
            editor.command(line, &mut console, &args, &game, &mut renderer)?;
        }
        editor.cursor = Some(Vec2::new(width as f32 * 0.56, height as f32 * 0.57));
        let (ui_w, ui_h) = ui::layout::space();
        let mut last = 0.0;
        for (at, x, y, action) in &args.mouse {
            editor.cursor = Some(Vec2::new(x * width as f32 / ui_w, y * height as f32 / ui_h));
            match action.as_str() {
                "down" => editor.primary_down(args.size),
                "up" => editor.primary_up(args.size),
                "move" => editor.paint(editor.hit(args.size), (at - last).clamp(0.0, 0.05)),
                _ => anyhow::bail!("мышь редактора: down, move или up"),
            }
            last = *at;
        }
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("editor shot"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        editor.render(
            &mut renderer,
            &mut console,
            &target.create_view(&Default::default()),
            args.size,
            0,
        );
        crate::save_target(&renderer, &target, width, height, path)?;
        println!("{}", console.dump());
        println!("снимок редактора: {}", path.display());
        return Ok(());
    }

    let mut app = App::new(instance, game, args, graphics, editor, console);
    EventLoop::new()?.run_app(&mut app)?;
    app.result()
}

struct Snapshot {
    heights: Vec<f32>,
    revision: u64,
}

#[derive(Clone, Copy)]
struct Stroke {
    previous: Option<Vec2>,
    height: f32,
    changed: bool,
}

struct Editor {
    level: Level,
    camera: Camera,
    path: PathBuf,
    font: Option<text::Font>,
    cursor: Option<Vec2>,
    keys: HashSet<KeyCode>,
    looking: bool,
    stroke: Option<Stroke>,
    brush: Brush,
    radius: f32,
    power: f32,
    seed: u32,
    range: (f32, f32),
    revision: u64,
    saved: u64,
    next_revision: u64,
    changed: Option<Range<usize>>,
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
    status: String,
    close_requested: Option<Instant>,
}

impl Editor {
    fn open(game: &Game, name: &str, args: &Args) -> Result<Self> {
        ensure!(
            Path::new(name).file_name().is_some_and(|v| v == name)
                && !name.contains([':', '\\', '/']),
            "укажите имя карты без пути"
        );
        let mut level =
            Level::load_for_editor(game, name).with_context(|| format!("карта {name}"))?;
        let path = game
            .root
            .join("data/exm_editor")
            .join(name)
            .join("displace.bin");
        let status = if let Some(saved) = read_draft(&path, level.terrain.n)? {
            level.terrain = saved;
            "Открыта сохранённая копия".into()
        } else {
            String::new()
        };
        ensure!(
            level.terrain.heights.iter().all(|h| h.is_finite()),
            "сетка содержит неверные высоты"
        );
        let range = terrain::extent(&level.terrain.heights);
        let mut camera = crate::start_camera(args, &level);
        if args.cam.is_none() {
            let size = level.terrain.world_size();
            let c = size * 0.5;
            camera.pos = Vec3::new(c, range.1 + size * 0.45, c - size * 0.32);
            camera.look_at(Vec3::new(c, level.terrain.height(c, c), c));
        }
        camera.far = camera.far.max(level.terrain.world_size() * 2.5);
        let font = text::system_font("Arial", 12.0 * ui_scale(), 0)
            .or_else(|| text::load_fonts(game).into_iter().next());
        Ok(Self {
            level,
            camera,
            path,
            font,
            cursor: None,
            keys: HashSet::new(),
            looking: false,
            stroke: None,
            brush: Brush::Raise,
            radius: 80.0,
            power: 20.0,
            seed: 1,
            range,
            revision: 0,
            saved: 0,
            next_revision: 1,
            changed: None,
            undo: VecDeque::new(),
            redo: Vec::new(),
            status,
            close_requested: None,
        })
    }

    fn remember(&mut self, before: Vec<f32>) {
        let bytes = before.len() * size_of::<f32>();
        let limit = (64 * 1024 * 1024 / bytes).clamp(1, 24);
        if self.undo.len() == limit {
            self.undo.pop_front();
        }
        self.undo.push_back(Snapshot {
            heights: before,
            revision: self.revision,
        });
        self.revision = self.next_revision;
        self.next_revision += 1;
        self.redo.clear();
        self.status.clear();
        self.close_requested = None;
    }

    fn restore(&mut self, redo: bool) {
        self.end_stroke();
        let snapshot = if redo {
            self.redo.pop()
        } else {
            self.undo.pop_back()
        };
        let Some(snapshot) = snapshot else { return };
        let was = Snapshot {
            heights: std::mem::replace(&mut self.level.terrain.heights, snapshot.heights),
            revision: std::mem::replace(&mut self.revision, snapshot.revision),
        };
        if redo {
            self.undo.push_back(was);
        } else {
            self.redo.push(was);
        }
        self.changed = Some(0..self.level.terrain.n);
        self.status.clear();
    }

    fn generate(&mut self, preset: Preset) {
        self.end_stroke();
        let n = self.level.terrain.n;
        let before = std::mem::replace(
            &mut self.level.terrain.heights,
            preset.generate(n, self.seed),
        );
        self.remember(before);
        self.changed = Some(0..n);
        self.status = format!("Вариант {}", self.seed);
        self.seed = self.seed.wrapping_add(1);
    }

    fn save(&mut self) -> Result<()> {
        self.end_stroke();
        write_draft(&self.path, &self.level.terrain)?;
        self.saved = self.revision;
        self.status = String::from("Копия рельефа сохранена");
        Ok(())
    }

    fn command(
        &mut self,
        line: &str,
        console: &mut Console,
        args: &Args,
        game: &Game,
        renderer: &mut Renderer,
    ) -> Result<bool> {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("/terrain") => {
                let preset = match words.next() {
                    Some("plains") => Preset::Plains,
                    Some("hills") => Preset::Hills,
                    Some("ridges") => Preset::Ridges,
                    _ => anyhow::bail!("Использование: /terrain plains|hills|ridges [число]"),
                };
                let seed = words
                    .next()
                    .map(str::parse)
                    .transpose()
                    .context("вариант должен быть целым числом от 0 до 4294967295")?;
                ensure!(
                    words.next().is_none(),
                    "Использование: /terrain plains|hills|ridges [число]"
                );
                if let Some(seed) = seed {
                    self.seed = seed;
                }
                self.generate(preset);
                console.print(&format!("{}\n", self.status));
            }
            Some("/terrainSave") => {
                self.save()?;
                console.print(&format!("{}\n", self.path.display()));
            }
            _ => match crate::console_run(console, line, None, None) {
                Some(ConsoleAct::Map(name)) => {
                    ensure!(
                        self.revision == self.saved,
                        "сохраните текущий рельеф перед сменой карты"
                    );
                    let next = Self::open(game, &name, args)?;
                    *renderer = renderer.for_level(game, &next.level, args.fog)?;
                    *self = next;
                    console.set_open(false);
                }
                Some(ConsoleAct::Quit) => {
                    ensure!(
                        self.revision == self.saved,
                        "сохраните текущий рельеф перед выходом"
                    );
                    return Ok(true);
                }
                Some(_) => console.print("Команда доступна в игровом режиме.\n"),
                None => {}
            },
        }
        Ok(false)
    }

    fn end_stroke(&mut self) {
        self.stroke = None;
    }

    fn primary_down(&mut self, size: (u32, u32)) {
        if let Some(action) = self.pick_action(size) {
            self.act(action);
        } else if let Some(hit) = self.hit(size) {
            self.stroke = Some(Stroke {
                previous: None,
                height: hit.y,
                changed: false,
            });
            self.paint(Some(hit), 1.0 / 60.0);
        }
    }

    fn primary_up(&mut self, size: (u32, u32)) {
        if let Some(previous) = self.stroke.and_then(|s| s.previous) {
            let hit = self
                .hit(size)
                .filter(|p| p.xz().distance_squared(previous) > 1.0);
            self.paint(hit, 1.0 / 60.0);
        }
        self.end_stroke();
    }

    fn hit(&self, size: (u32, u32)) -> Option<Vec3> {
        let cursor = self.cursor?;
        let uv = cursor / Vec2::new(size.0 as f32, size.1 as f32);
        let ui = ui::layout::space();
        let p = Vec2::new(uv.x * ui.0, uv.y * ui.1) / ui_scale();
        if !(0.0..1.0).contains(&uv.x)
            || !(0.0..1.0).contains(&uv.y)
            || (p.x < PANEL_WIDTH && p.y < PANEL_HEIGHT)
            || p.y >= ui.1 / ui_scale() - FOOTER_HEIGHT
        {
            return None;
        }
        let forward = self.camera.forward();
        let right = self.camera.right();
        let up = forward.cross(right);
        let tan = (0.5 * self.camera.fov_y().to_radians()).tan();
        let x = (2.0 * uv.x - 1.0) * size.0 as f32 / size.1 as f32;
        let y = 1.0 - 2.0 * uv.y;
        let dir = (forward + tan * (x * right + y * up)).normalize();
        terrain::pick(&self.level.terrain, self.camera.pos, dir, self.camera.far)
    }

    fn glide(&mut self, dt: f32) {
        let axis = |a, b| {
            i32::from(self.keys.contains(&a)) as f32 - i32::from(self.keys.contains(&b)) as f32
        };
        let movement = self.camera.forward() * axis(KeyCode::KeyW, KeyCode::KeyS)
            + self.camera.right() * axis(KeyCode::KeyD, KeyCode::KeyA)
            + Vec3::Y * axis(KeyCode::KeyE, KeyCode::KeyQ);
        let speed = if self.keys.contains(&KeyCode::ShiftLeft)
            || self.keys.contains(&KeyCode::ShiftRight)
        {
            620.0
        } else {
            180.0
        };
        self.camera.pos += movement.normalize_or_zero() * speed * dt;
        let floor = self
            .level
            .terrain
            .surface(self.camera.pos.x, self.camera.pos.z);
        self.camera.pos.y = self.camera.pos.y.max(floor + 3.0);
    }

    fn paint(&mut self, hit: Option<Vec3>, dt: f32) {
        let Some(mut stroke) = self.stroke else {
            return;
        };
        let Some(hit) = hit else {
            stroke.previous = None;
            self.stroke = Some(stroke);
            return;
        };
        let pos = hit.xz();
        let before = (!stroke.changed).then(|| self.level.terrain.heights.clone());
        if let Some(rows) = self.brush.apply(
            &mut self.level.terrain,
            stroke.previous.unwrap_or(pos),
            pos,
            self.radius,
            self.power * dt,
            stroke.height,
        ) {
            if let Some(before) = before {
                self.remember(before);
            }
            stroke.changed = true;
            self.changed = Some(self.changed.take().map_or(rows.clone(), |old| {
                old.start.min(rows.start)..old.end.max(rows.end)
            }));
        }
        stroke.previous = Some(pos);
        self.stroke = Some(stroke);
    }

    fn render(
        &mut self,
        renderer: &mut Renderer,
        console: &mut Console,
        target: &wgpu::TextureView,
        size: (u32, u32),
        ms: u64,
    ) {
        if let Some(rows) = self.changed.take() {
            renderer.update_editor_terrain(&self.level.terrain, rows);
            self.range = terrain::extent(&self.level.terrain.heights);
        }
        let hit = (!self.looking && !console.is_open())
            .then(|| self.hit(size))
            .flatten();
        renderer.editor_brush(hit.map(|p| (p.xz(), self.radius)));
        let sprites = &mut renderer.ui.sprites;
        sprites.clear();
        self.panel(sprites, hit, size);
        let (w, h) = ui::layout::space();
        console.sprites(w, h, ms, sprites);
        renderer.render(target, &self.camera);
    }
}

fn read_draft(path: &Path, size: usize) -> Result<Option<Terrain>> {
    if !path
        .try_exists()
        .with_context(|| format!("проверка {}", path.display()))?
    {
        return Ok(None);
    }
    let terrain = crate::level::load_terrain(path)?;
    ensure!(
        terrain.n == size,
        "размер сохранённой сетки {} отличается от карты {}",
        terrain.n,
        size
    );
    Ok(Some(terrain))
}

fn write_draft(path: &Path, terrain: &Terrain) -> Result<()> {
    let parent = path.parent().context("папка копии рельефа")?;
    std::fs::create_dir_all(parent).with_context(|| format!("создать {}", parent.display()))?;
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&temp)?;
        let bytes: Vec<_> = terrain
            .heights
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result.with_context(|| format!("сохранение {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_replaces_heights_and_validates_grid_size() -> Result<()> {
        let root = std::env::temp_dir().join(format!("exm-editor-draft-{}", std::process::id()));
        let path = root.join("displace.bin");
        let mut terrain = Terrain {
            n: 2,
            heights: vec![10.0, 30.0, -20.0, 42.0],
        };
        assert!(read_draft(&path, 2)?.is_none());
        write_draft(&path, &terrain)?;
        assert_eq!(read_draft(&path, 2)?.unwrap().heights, terrain.heights);
        terrain.heights[1] = 12.0;
        write_draft(&path, &terrain)?;
        assert_eq!(read_draft(&path, 2)?.unwrap().heights, terrain.heights);
        assert!(read_draft(&path, 3).is_err());
        std::fs::remove_file(path)?;
        std::fs::remove_dir(root)?;
        Ok(())
    }
}
