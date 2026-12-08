//! Панель инструментов в пространстве интерфейса игры.

use super::{Brush, Editor, Preset};
use crate::ui::{layout, text, Rect, Sprite};
use glam::{Vec2, Vec3};

pub(super) const PANEL_WIDTH: f32 = 240.0;
pub(super) const PANEL_HEIGHT: f32 = 337.0;
pub(super) const FOOTER_HEIGHT: f32 = 30.0;
const BACK: u32 = 0xf01b211d;
const EDGE: u32 = 0xff515d4e;
const TEXT: u32 = 0xffecece2;
const MUTED: u32 = 0xffb9c5b4;
const ACCENT: u32 = 0xfff7d38d;

#[derive(Clone, Copy)]
pub(super) enum Action {
    Brush(Brush),
    Generate(Preset),
    Radius(f32),
    Power(f32),
    Undo,
    Redo,
    Save,
}

struct Button {
    x: f32,
    y: f32,
    width: f32,
    text: &'static str,
    action: Action,
}

const BUTTONS: &[Button] = &[
    Button {
        x: 12.0,
        y: 75.0,
        width: 105.0,
        text: "1  Поднять",
        action: Action::Brush(Brush::Raise),
    },
    Button {
        x: 122.0,
        y: 75.0,
        width: 105.0,
        text: "2  Опустить",
        action: Action::Brush(Brush::Lower),
    },
    Button {
        x: 12.0,
        y: 105.0,
        width: 105.0,
        text: "3  Сгладить",
        action: Action::Brush(Brush::Smooth),
    },
    Button {
        x: 122.0,
        y: 105.0,
        width: 105.0,
        text: "4  Ровнять",
        action: Action::Brush(Brush::Flatten),
    },
    Button {
        x: 167.0,
        y: 140.0,
        width: 27.0,
        text: "–",
        action: Action::Radius(-1.0),
    },
    Button {
        x: 200.0,
        y: 140.0,
        width: 27.0,
        text: "+",
        action: Action::Radius(1.0),
    },
    Button {
        x: 167.0,
        y: 171.0,
        width: 27.0,
        text: "–",
        action: Action::Power(-5.0),
    },
    Button {
        x: 200.0,
        y: 171.0,
        width: 27.0,
        text: "+",
        action: Action::Power(5.0),
    },
    Button {
        x: 12.0,
        y: 230.0,
        width: 66.0,
        text: "Долины",
        action: Action::Generate(Preset::Plains),
    },
    Button {
        x: 84.0,
        y: 230.0,
        width: 68.0,
        text: "Холмы",
        action: Action::Generate(Preset::Hills),
    },
    Button {
        x: 158.0,
        y: 230.0,
        width: 69.0,
        text: "Гряды",
        action: Action::Generate(Preset::Ridges),
    },
    Button {
        x: 12.0,
        y: 267.0,
        width: 105.0,
        text: "Отменить",
        action: Action::Undo,
    },
    Button {
        x: 122.0,
        y: 267.0,
        width: 105.0,
        text: "Повторить",
        action: Action::Redo,
    },
    Button {
        x: 12.0,
        y: 298.0,
        width: 215.0,
        text: "Сохранить   Ctrl+S",
        action: Action::Save,
    },
];

impl Button {
    fn contains(&self, point: Vec2) -> bool {
        (self.x..self.x + self.width).contains(&point.x)
            && (self.y..self.y + 25.0).contains(&point.y)
    }
}

pub(super) fn ui_scale() -> f32 {
    layout::space().0 / 1024.0
}

fn rect(sprites: &mut Vec<Sprite>, x: f32, y: f32, width: f32, height: f32, color: u32) {
    let scale = ui_scale();
    sprites.push(Sprite {
        texture: None,
        rect: Rect::new(x * scale, y * scale, width * scale, height * scale),
        uv: [0.0, 0.0, 1.0, 1.0],
        color,
        quad: None,
    });
}

impl Editor {
    pub(super) fn ui_cursor(&self, size: (u32, u32)) -> Option<Vec2> {
        let (w, h) = layout::space();
        self.cursor
            .map(|p| p * Vec2::new(w / size.0 as f32, h / size.1 as f32) / ui_scale())
    }

    pub(super) fn pick_action(&self, size: (u32, u32)) -> Option<Action> {
        let point = self.ui_cursor(size)?;
        BUTTONS.iter().find(|b| b.contains(point)).map(|b| b.action)
    }

    pub(super) fn act(&mut self, action: Action) {
        self.end_stroke();
        match action {
            Action::Brush(brush) => self.brush = brush,
            Action::Generate(preset) => self.generate(preset),
            Action::Radius(steps) => {
                self.radius = (self.radius * 1.15_f32.powf(steps)).clamp(8.0, 480.0)
            }
            Action::Power(amount) => self.power = (self.power + amount).clamp(5.0, 100.0),
            Action::Undo => self.restore(false),
            Action::Redo => self.restore(true),
            Action::Save => {
                if let Err(e) = self.save() {
                    self.status = format!("Ошибка записи. {e:#}");
                }
            }
        }
    }

    pub(super) fn panel(&self, sprites: &mut Vec<Sprite>, hit: Option<Vec3>, size: (u32, u32)) {
        let (w, h) = layout::space();
        let footer = h / ui_scale() - FOOTER_HEIGHT;
        rect(sprites, 0.0, 0.0, PANEL_WIDTH, PANEL_HEIGHT, BACK);
        rect(sprites, PANEL_WIDTH - 1.0, 0.0, 1.0, PANEL_HEIGHT, EDGE);
        rect(sprites, 0.0, PANEL_HEIGHT - 1.0, PANEL_WIDTH, 1.0, EDGE);
        rect(sprites, 0.0, footer, w / ui_scale(), FOOTER_HEIGHT, BACK);
        let Some(font) = &self.font else { return };
        let draw = |sprites: &mut Vec<Sprite>, x: f32, y: f32, s: &str, color| {
            let scale = ui_scale();
            let mut x = x * scale;
            for ch in s.chars() {
                text::draw_char(font, ch, x, y * scale, color, sprites);
                x += text::char_width(font, ch);
            }
        };
        draw(
            sprites,
            12.0,
            12.0,
            &format!(
                "Рельеф  /  {}{}",
                self.level.name,
                if self.revision != self.saved {
                    "  *"
                } else {
                    ""
                }
            ),
            ACCENT,
        );
        draw(
            sprites,
            12.0,
            35.0,
            &format!(
                "{:.0} м  /  перепад {:.0} м",
                self.level.terrain.world_size(),
                self.range.1 - self.range.0
            ),
            MUTED,
        );
        draw(sprites, 12.0, 57.0, "Кисть высот", MUTED);
        draw(
            sprites,
            12.0,
            146.0,
            &format!("Радиус  {:.0} м", self.radius),
            TEXT,
        );
        draw(
            sprites,
            12.0,
            177.0,
            &format!("Сила  {:.0}%", self.power),
            TEXT,
        );
        draw(
            sprites,
            12.0,
            210.0,
            &format!("Создать рельеф  /  №{}", self.seed),
            MUTED,
        );
        for b in BUTTONS {
            let active = matches!(b.action, Action::Brush(brush) if brush == self.brush);
            let disabled = matches!(b.action, Action::Undo) && self.undo.is_empty()
                || matches!(b.action, Action::Redo) && self.redo.is_empty();
            let hover = self.ui_cursor(size).is_some_and(|p| b.contains(p));
            let color = if active {
                0xff695630
            } else if hover && !disabled {
                0xff4c584b
            } else {
                0xff303a31
            };
            rect(sprites, b.x, b.y, b.width, 25.0, color);
            draw(
                sprites,
                b.x + 7.0,
                b.y + 6.0,
                b.text,
                if active {
                    ACCENT
                } else if disabled {
                    0xff828d82
                } else {
                    TEXT
                },
            );
        }
        let hint = if self.status.is_empty() {
            "ЛКМ — кисть   ·   ПКМ — обзор   ·   WASD / Q E — полёт   ·   Колесо — радиус   ·   ~ — консоль"
        } else {
            &self.status
        };
        draw(sprites, 12.0, footer + 8.0, hint, TEXT);
        if let Some(p) = hit {
            let coords = format!("X {:.0}   Z {:.0}   Высота {:.1} м", p.x, p.z, p.y);
            let width = coords
                .chars()
                .map(|ch| text::char_width(font, ch))
                .sum::<f32>();
            draw(
                sprites,
                (w - width) / ui_scale() - 12.0,
                footer + 8.0,
                &coords,
                ACCENT,
            );
        }
    }
}
