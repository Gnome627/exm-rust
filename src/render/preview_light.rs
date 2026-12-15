//! Освещение моделей интерфейса в координатах камеры окна.

use std::sync::OnceLock;

pub(crate) struct PreviewLight {
    pub key_dir: [f32; 3],
    pub ambient: [f32; 3],
    pub diffuse: [f32; 3],
    pub specular: [f32; 3],
    pub rim: [f32; 3],
    backdrop: [u32; 3],
}

const ORIGINAL: PreviewLight = PreviewLight {
    key_dir: [0.75, 0.55, -1.0],
    ambient: [0.43, 0.46, 0.52],
    diffuse: [0.78, 0.67, 0.54],
    specular: [0.71, 0.64, 0.55],
    rim: [0.0; 3],
    backdrop: [255; 3],
};

const SOFT: PreviewLight = PreviewLight {
    key_dir: [-0.60, 0.65, -1.0],
    ambient: [0.33, 0.37, 0.44],
    diffuse: [0.82, 0.73, 0.61],
    specular: [0.58, 0.54, 0.49],
    rim: [0.28, 0.16, 0.10],
    backdrop: [198, 210, 224],
};

const DRAMATIC: PreviewLight = PreviewLight {
    key_dir: [-0.95, 0.73, -0.82],
    ambient: [0.22, 0.28, 0.37],
    diffuse: [0.94, 0.81, 0.66],
    specular: [0.50, 0.45, 0.42],
    rim: [0.47, 0.22, 0.14],
    backdrop: [141, 162, 188],
};

const AMBER: PreviewLight = PreviewLight {
    key_dir: [-0.49, 0.81, -0.92],
    ambient: [0.31, 0.35, 0.44],
    diffuse: [0.94, 0.71, 0.50],
    specular: [0.63, 0.53, 0.44],
    rim: [0.18, 0.25, 0.39],
    backdrop: [174, 195, 223],
};

const BALANCED: PreviewLight = PreviewLight {
    key_dir: [-0.72, 0.77, -0.87],
    ambient: [0.265, 0.315, 0.405],
    diffuse: [0.94, 0.76, 0.58],
    specular: [0.565, 0.49, 0.43],
    rim: [0.325, 0.235, 0.265],
    backdrop: [158, 179, 206],
};

impl PreviewLight {
    /// Тонируем только текстуру за моделью, сохраняя исходную прозрачность.
    pub fn backdrop(&self, color: u32) -> u32 {
        let mut tinted = color & 0xFF00_0000;
        for (shift, factor) in [16, 8, 0].into_iter().zip(self.backdrop) {
            let channel = (color >> shift) & 0xFF;
            tinted |= ((channel * factor + 127) / 255) << shift;
        }
        tinted
    }
}

/// Переключатель для парных снимков одной сборкой.
pub(crate) fn current() -> &'static PreviewLight {
    static LIGHT: OnceLock<&PreviewLight> = OnceLock::new();
    LIGHT.get_or_init(|| match std::env::var("EXM_VIEWPORT_LIGHT").as_deref() {
        Ok("before") => &ORIGINAL,
        Ok("soft") => &SOFT,
        Ok("dramatic") => &DRAMATIC,
        Ok("amber") => &AMBER,
        _ => &BALANCED,
    })
}
