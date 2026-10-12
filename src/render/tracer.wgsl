// Трассеры выстрелов: узкие светящиеся полосы, повёрнутые к камере.
@vertex
fn vs(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> {
    return g.view_proj * vec4<f32>(pos, 1.0);
}

@fragment
fn fs() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0, 0.9, 0.55, 0.85);
}
