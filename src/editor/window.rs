//! Окно редактора, ввод и свободная камера.

use super::panel::Action;
use super::{Args, Brush, Console, Editor, Game, Graphics, Renderer};
use anyhow::Result;
use glam::Vec2;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{
    DeviceEvent, DeviceId, ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent,
};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

pub(super) struct App {
    instance: wgpu::Instance,
    game: Game,
    args: Args,
    graphics: Graphics,
    editor: Editor,
    console: Console,
    window: Option<View>,
    error: Option<anyhow::Error>,
}

struct View {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    began: Instant,
    last: Instant,
}

impl App {
    pub(super) fn new(
        instance: wgpu::Instance,
        game: Game,
        args: Args,
        graphics: Graphics,
        editor: Editor,
        console: Console,
    ) -> Self {
        Self {
            instance,
            game,
            args,
            graphics,
            editor,
            console,
            window: None,
            error: None,
        }
    }

    pub(super) fn result(self) -> Result<()> {
        self.error.map_or(Ok(()), Err)
    }

    fn open_window(&self, event_loop: &ActiveEventLoop) -> Result<View> {
        let attrs = Window::default_attributes()
            .with_title("Ex Machina — редактор карт")
            .with_inner_size(PhysicalSize::new(self.args.size.0, self.args.size.1))
            .with_min_inner_size(PhysicalSize::new(800, 500));
        let window = Arc::new(event_loop.create_window(attrs)?);
        let surface = self.instance.create_surface(window.clone())?;
        let (adapter, device, queue) =
            pollster::block_on(crate::render::create_device(&self.instance, Some(&surface)))?;
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .unwrap_or(caps.formats[0]);
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: Vec::new(),
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);
        let renderer = Renderer::new(
            device,
            queue,
            format,
            (config.width, config.height),
            &self.game,
            &self.editor.level,
            self.args.fog,
            self.graphics,
        )?;
        let now = Instant::now();
        Ok(View {
            window,
            surface,
            config,
            renderer,
            began: now,
            last: now,
        })
    }

    fn keyboard(&mut self, event: KeyEvent, window: &Window) {
        let PhysicalKey::Code(code) = event.physical_key else {
            return;
        };
        let pressed = event.state == ElementState::Pressed;
        if code == KeyCode::Backquote {
            if pressed && !event.repeat {
                self.console.set_open(!self.console.is_open());
                self.stop_input(window);
            }
            return;
        }
        if pressed {
            self.editor.keys.insert(code);
        } else {
            self.editor.keys.remove(&code);
            return;
        }
        let ctrl = self.editor.keys.contains(&KeyCode::ControlLeft)
            || self.editor.keys.contains(&KeyCode::ControlRight);
        let shift = self.editor.keys.contains(&KeyCode::ShiftLeft)
            || self.editor.keys.contains(&KeyCode::ShiftRight);
        if self.console.is_open() {
            if code == KeyCode::Escape {
                self.console.set_open(false);
                self.stop_input(window);
            } else if let Some(k) = crate::console_key(code, ctrl, shift) {
                self.console.key(k, &mut |_| None);
            } else if !ctrl {
                for ch in event.text.as_deref().unwrap_or("").chars() {
                    self.console
                        .key(crate::console::Key::Char(ch), &mut |_| None);
                }
            }
            return;
        }
        if event.repeat {
            return;
        }
        let action = match (ctrl, shift, code) {
            (true, _, KeyCode::KeyS) => Some(Action::Save),
            (true, true, KeyCode::KeyZ) | (true, _, KeyCode::KeyY) => Some(Action::Redo),
            (true, false, KeyCode::KeyZ) => Some(Action::Undo),
            (false, _, KeyCode::Digit1) => Some(Action::Brush(Brush::Raise)),
            (false, _, KeyCode::Digit2) => Some(Action::Brush(Brush::Lower)),
            (false, _, KeyCode::Digit3) => Some(Action::Brush(Brush::Smooth)),
            (false, _, KeyCode::Digit4) => Some(Action::Brush(Brush::Flatten)),
            _ => None,
        };
        if let Some(action) = action {
            self.editor.keys.remove(&code);
            self.editor.act(action);
        }
    }

    fn stop_input(&mut self, window: &Window) {
        self.editor.keys.clear();
        self.editor.end_stroke();
        self.release_mouse(window);
    }

    fn release_mouse(&mut self, window: &Window) {
        if self.editor.looking {
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            window.set_cursor_visible(true);
            self.editor.looking = false;
        }
    }

    fn redraw(&mut self, view: &mut View, event_loop: &ActiveEventLoop) {
        for line in self.console.take_lines() {
            match self.editor.command(
                &line,
                &mut self.console,
                &self.args,
                &self.game,
                &mut view.renderer,
            ) {
                Ok(true) => {
                    event_loop.exit();
                    return;
                }
                Ok(false) => {}
                Err(e) => self.console.print(&format!("{e:#}\n")),
            }
        }
        if view.window.inner_size().width == 0 || view.window.inner_size().height == 0 {
            return;
        }
        let size = (view.config.width, view.config.height);
        let now = Instant::now();
        let dt = now.duration_since(view.last).as_secs_f32().min(0.05);
        view.last = now;
        if !self.console.is_open() {
            self.editor.glide(dt);
            let hit = self.editor.hit(size);
            self.editor.paint(hit, dt);
        }
        let frame = match view.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                view.surface.configure(&view.renderer.device, &view.config);
                view.window.request_redraw();
                return;
            }
            Err(wgpu::SurfaceError::OutOfMemory) => {
                self.error = Some(anyhow::anyhow!("не хватает памяти для кадра редактора"));
                event_loop.exit();
                return;
            }
            Err(_) => {
                view.window.request_redraw();
                return;
            }
        };
        self.editor.render(
            &mut view.renderer,
            &mut self.console,
            &frame.texture.create_view(&Default::default()),
            size,
            now.duration_since(view.began).as_millis() as u64,
        );
        frame.present();
        if self.editor.stroke.is_some()
            || self.editor.looking
            || !self.editor.keys.is_empty()
            || self.console.is_open()
        {
            view.window.request_redraw();
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        match self.open_window(event_loop) {
            Ok(view) => {
                view.window.request_redraw();
                self.window = Some(view);
            }
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if self.editor.looking {
            if let DeviceEvent::MouseMotion { delta } = event {
                self.editor
                    .camera
                    .turn(delta.0 as f32 * 0.14, -delta.1 as f32 * 0.14);
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(mut view) = self.window.take() else {
            return;
        };
        if view.window.id() == id {
            let size = (view.config.width, view.config.height);
            let redraw = !matches!(event, WindowEvent::RedrawRequested);
            match event {
                WindowEvent::CloseRequested => {
                    if self.editor.revision == self.editor.saved
                        || self
                            .editor
                            .close_requested
                            .is_some_and(|t| t.elapsed() < Duration::from_secs(4))
                    {
                        event_loop.exit();
                    } else {
                        self.editor.close_requested = Some(Instant::now());
                        self.editor.status =
                            "Есть несохранённые правки. Ctrl+S или закройте окно ещё раз.".into();
                        self.console.set_open(false);
                        self.stop_input(&view.window);
                    }
                }
                WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                    (view.config.width, view.config.height) = (size.width, size.height);
                    view.surface.configure(&view.renderer.device, &view.config);
                    view.renderer.resize(size.width, size.height);
                }
                WindowEvent::CursorMoved { position, .. } => {
                    self.editor.cursor = Some(Vec2::new(position.x as f32, position.y as f32));
                }
                WindowEvent::CursorLeft { .. } => {
                    self.editor.cursor = None;
                    self.editor.end_stroke();
                }
                WindowEvent::Focused(false) => self.stop_input(&view.window),
                WindowEvent::KeyboardInput { event, .. } => self.keyboard(event, &view.window),
                WindowEvent::MouseInput {
                    button: MouseButton::Right,
                    state: ElementState::Released,
                    ..
                } => self.release_mouse(&view.window),
                WindowEvent::MouseInput {
                    button: MouseButton::Left,
                    state: ElementState::Released,
                    ..
                } => self.editor.primary_up(size),
                WindowEvent::MouseInput {
                    button: MouseButton::Right,
                    state: ElementState::Pressed,
                    ..
                } if !self.console.is_open() => {
                    self.editor.end_stroke();
                    self.editor.looking = true;
                    let _ = view.window.set_cursor_grab(CursorGrabMode::Confined);
                    view.window.set_cursor_visible(false);
                }
                WindowEvent::MouseInput {
                    button: MouseButton::Left,
                    state: ElementState::Pressed,
                    ..
                } if !self.console.is_open() && !self.editor.looking => {
                    self.editor.primary_down(size)
                }
                WindowEvent::MouseWheel { delta, .. } => {
                    let steps = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y,
                        MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                    };
                    if self.console.is_open() {
                        self.console.scroll(-(steps.round() as i64));
                    } else {
                        self.editor.act(Action::Radius(steps));
                    }
                }
                WindowEvent::RedrawRequested => self.redraw(&mut view, event_loop),
                _ => {}
            }
            if redraw {
                view.window.request_redraw();
            }
        }
        self.window = Some(view);
    }
}
