// Предпросмотр высот и границы кисти поверх текстуры грунта.
fn editor_ground_color(world: vec3<f32>, tile: vec3<f32>) -> vec3<f32> {
    let normal = terrain_normal(world.xz);
    let rock = smoothstep(0.11, 0.36, 1.0 - normal.y);
    let tint = mix(vec3<f32>(0.40, 0.43, 0.27), vec3<f32>(0.53, 0.46, 0.36), rock);
    let light = 0.58 + 0.57 * max(dot(normal, normalize(vec3<f32>(-0.62, 0.63, -0.48))), 0.0);
    let color = tint * light * (0.72 + 0.56 * dot(tile, vec3<f32>(0.3333)));
    let dist = length(world.xz - g.editor_brush.xy);
    let pixel = max(fwidth(dist), 0.25);
    let ring = (1.0 - smoothstep(pixel * 0.45, pixel * 1.5, abs(dist - g.editor_brush.z)))
        * step(0.1, g.editor_brush.z);
    return mix(apply_fog(color, world), vec3<f32>(1.0, 0.82, 0.38), ring);
}
