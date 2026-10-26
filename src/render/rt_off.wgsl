// Трассировки нет (устройство не умеет ray query, `rt.rs`): тени — только каскады, затенения окружением нет.
fn rt_sun(world: vec3<f32>, n: vec3<f32>) -> f32 {
    return 1.0;
}

fn rt_ao(world: vec3<f32>, n: vec3<f32>, pix: vec2<f32>, statics: bool) -> f32 {
    return 1.0;
}
