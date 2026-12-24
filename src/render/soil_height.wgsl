// Par carreau : part de sable, part de terre, niveau de l'eau, et si elle est ouverte au vent
@group(0) @binding(10) var t_soil: texture_2d<f32>;
// Bosses, rides, mottes, grains : hauteur, pentes, ton
@group(0) @binding(11) var t_grains: texture_2d_array<f32>;
@group(0) @binding(12) var s_grains: sampler;

fn soil_at(xy: vec2<f32>) -> vec4<f32> {
    let dry = vec4<f32>(0.0, 0.0, -1.0e6, 0.0);
    if (frame.relief.w < 0.0) { return dry; }
    let grid = xy / SOIL_TILE - frame.relief.yz + f32(SOIL_SIDE / 2);
    if (any(grid < vec2<f32>(0.0)) || any(grid >= vec2<f32>(f32(SOIL_SIDE - 1)))) { return dry; }
    let at = vec2<i32>(grid);
    let f = grid - vec2<f32>(at);
    let here = textureLoad(t_soil, at, 0);
    let low = mix(here.xy, textureLoad(t_soil, at + vec2<i32>(1, 0), 0).xy, f.x);
    let high = mix(textureLoad(t_soil, at + vec2<i32>(0, 1), 0).xy, textureLoad(t_soil, at + vec2<i32>(1, 1), 0).xy, f.x);
    // La fenêtre avance avec l'œil : ses bords s'éteignent avant de se voir.
    let seen = 1.0 - smoothstep(2300.0, 3400.0, distance(xy, frame.camera_pos.xy));
    return vec4<f32>(mix(low, high, f.y) * seen, here.zw);
}

/// De combien le sol fin s'écarte de celui du jeu.
fn soil_lift(xy: vec2<f32>, soil: vec2<f32>) -> f32 {
    let near = 1.0 - smoothstep(SOIL_FADE.x, SOIL_FADE.y, distance(xy, frame.camera_pos.xy));
    let bump = textureSampleLevel(t_grains, s_grains, xy / SOIL_SPANS.x, 0, 3.0).x;
    return near * (bump - 0.35) * dot(soil, SOIL_SWELL);
}
