//! Покадровый CSV для сравнения CPU и GPU по одним и тем же кадрам.

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};

use crate::{drive, render, Drive, Renderer};

pub const BUDGET_MS: f64 = 1000.0 / 240.0;

pub fn requested() -> bool {
    std::env::var_os("EXM_FRAME_TRACE").is_some()
}

pub struct Trace {
    writer: BufWriter<File>,
    failed: bool,
    frame: u64,
    context: Option<Context>,
}

struct Context {
    map: String,
    size: (u32, u32),
    graphics: crate::graphics::Graphics,
}

impl Trace {
    pub fn open() -> io::Result<Option<Self>> {
        let Some(path) = std::env::var_os("EXM_FRAME_TRACE") else {
            return Ok(None);
        };
        let file = OpenOptions::new().write(true).create_new(true).open(path)?;
        let mut writer = BufWriter::with_capacity(256 * 1024, file);
        writeln!(writer, "frame,group,metric,value")?;
        Ok(Some(Self {
            writer,
            failed: false,
            frame: 0,
            context: None,
        }))
    }

    pub fn begin(
        &mut self,
        map: &str,
        size: (u32, u32),
        graphics: crate::graphics::Graphics,
    ) -> u64 {
        self.frame += 1;
        if self
            .context
            .as_ref()
            .is_none_or(|c| c.map != map || c.size != size || c.graphics != graphics)
        {
            self.meta("карта", map);
            self.meta("разрешение", &format!("{}x{}", size.0, size.1));
            self.meta("MSAA", &graphics.samples().to_string());
            self.meta(
                "трассировка активна",
                if graphics.ray_traced() {
                    "да"
                } else {
                    "нет"
                },
            );
            self.meta("графика", &format!("{graphics:?}"));
            self.context = Some(Context {
                map: map.into(),
                size,
                graphics,
            });
        }
        self.frame
    }

    pub fn meta(&mut self, name: &str, value: &str) {
        let frame = self.frame;
        self.line(format_args!(
            "{frame},meta,\"{name}\",\"{}\"",
            value.replace('"', "\"\"")
        ));
    }

    pub fn values(
        &mut self,
        frame: u64,
        group: &str,
        values: impl IntoIterator<Item = (&'static str, f64)>,
    ) {
        for (name, value) in values {
            self.line(format_args!("{frame},{group},\"{name}\",{value:.5}"));
        }
    }

    pub fn gpu(&mut self, s: &render::gputime::Sample) {
        self.values(
            s.frame,
            "gpu_ms",
            std::iter::once(("кадр", s.total)).chain(s.parts.iter().copied()),
        );
        if s.reordered != 0 {
            self.values(
                s.frame,
                "count",
                [("инверсии GPU-меток", s.reordered as f64)],
            );
        }
    }

    pub fn gpu_features(&mut self, features: wgpu::Features) {
        let required =
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        self.meta(
            "поддержка GPU-меток",
            if features.contains(required) {
                "да"
            } else {
                "нет"
            },
        );
        self.meta(
            "GPU-метки внутри проходов",
            if features.contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES) {
                "да"
            } else {
                "нет"
            },
        );
    }

    fn line(&mut self, line: std::fmt::Arguments<'_>) {
        if !self.failed {
            if let Err(e) = writeln!(self.writer, "{line}") {
                self.failed = true;
                eprintln!("EXM_FRAME_TRACE: {e}");
            }
        }
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()?;
        if self.failed {
            Err(io::Error::other("запись EXM_FRAME_TRACE прервалась"))
        } else {
            Ok(())
        }
    }
}

/// Накопительные счётчики мира и рендера живут в разных потоках. Снимаем
/// разность на границах кадра, после того как оба потока завершились.
pub struct CpuParts {
    world: Option<WorldParts>,
    render: [f64; render::RENDER_PARTS],
    animation: [f64; 2],
}

struct WorldParts {
    step: [f64; drive::PROF_PARTS],
    ai: [f64; drive::AI_PARTS],
    sync: [f64; drive::SYNC_PARTS],
    physics: [f64; 3],
}

impl CpuParts {
    pub fn snapshot(renderer: &Renderer, drive: Option<&Drive>) -> Self {
        Self {
            world: drive.map(|d| WorldParts {
                step: d.prof,
                ai: d.ai_prof,
                sync: d.sync_prof,
                physics: d.physics.prof,
            }),
            render: renderer.prof,
            animation: renderer.anim_prof,
        }
    }

    pub fn record(self, out: &mut Trace, frame: u64, renderer: &Renderer, drive: Option<&Drive>) {
        let delta = |a, b| a - b;
        out.values(
            frame,
            "cpu_render_ms",
            render::RENDER_NAMES.into_iter().zip(
                renderer
                    .prof
                    .into_iter()
                    .zip(self.render)
                    .map(|(a, b)| delta(a, b)),
            ),
        );
        out.values(
            frame,
            "cpu_animation_ms",
            ["частицы", "модели"].into_iter().zip(
                renderer
                    .anim_prof
                    .into_iter()
                    .zip(self.animation)
                    .map(|(a, b)| delta(a, b)),
            ),
        );
        if let (Some(before), Some(d)) = (self.world, drive) {
            // При установке другого мира в том же кадре накопленные счётчики обнуляются.
            if d.prof
                .into_iter()
                .zip(before.step)
                .any(|(now, was)| now < was)
                || d.sync_prof
                    .into_iter()
                    .zip(before.sync)
                    .any(|(now, was)| now < was)
            {
                return;
            }
            let ms = |(a, b): (f64, f64)| (a - b) * 1000.0;
            out.values(
                frame,
                "cpu_step_ms",
                drive::PROF_NAMES
                    .into_iter()
                    .zip(d.prof.into_iter().zip(before.step).map(ms)),
            );
            out.values(
                frame,
                "cpu_ai_ms",
                drive::AI_NAMES
                    .into_iter()
                    .zip(d.ai_prof.into_iter().zip(before.ai).map(ms)),
            );
            out.values(
                frame,
                "cpu_sync_ms",
                drive::SYNC_NAMES
                    .into_iter()
                    .zip(d.sync_prof.into_iter().zip(before.sync).map(ms)),
            );
            out.values(
                frame,
                "cpu_physics_ms",
                ["колёса", "rapier", "удары"]
                    .into_iter()
                    .zip(d.physics.prof.into_iter().zip(before.physics).map(ms)),
            );
        }
    }
}

pub fn report(name: &str, mut samples: Vec<f64>) {
    if samples.is_empty() {
        return;
    }
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    let pct = |q: f64| {
        samples[((q * n as f64).ceil() as usize)
            .saturating_sub(1)
            .min(n - 1)]
    };
    let mean = samples.iter().sum::<f64>() / n as f64;
    let over = n - samples.partition_point(|&ms| ms <= BUDGET_MS);
    println!("  {name}: {n} кадров, среднее {mean:.3}, p50 {:.3}, p95 {:.3}, p99 {:.3}, максимум {:.3} мс; >4,17 мс: {:.1}%",
        pct(0.50), pct(0.95), pct(0.99), samples[n - 1], over as f64 * 100.0 / n as f64);
}
