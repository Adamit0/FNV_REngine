// Le soleil qui entre par les fenêtres d'une pièce. Voir `bounce.rs`, qui mesure jusqu'où il va.
@group(0) @binding(5) var t_panes: texture_2d<f32>;

// Ce qu'une fenêtre laisse passer vers un point : où le rayon coupe la vitre, de -1 à 1, et la
// distance parcourue depuis elle.
fn pane_open(i: u32, at: vec2<f32>, far: f32) -> f32 {
    // Le soleil a une largeur : le bord de la tache s'adoucit en s'éloignant de la fenêtre.
    let size = vec2<f32>(frame.panes[3u + 3u * i].w, frame.panes[2u + 3u * i].w);
    let edge = clamp((1.0 - abs(at)) * size / (1.0 + 0.006 * far), vec2<f32>(0.0), vec2<f32>(1.0));
    if (edge.x * edge.y <= 0.0) { return 0.0; }
    let p = clamp((at * 0.5 + 0.5) * PANE_SIDE - 0.5, vec2<f32>(0.0), vec2<f32>(PANE_SIDE - 1.001));
    let base = vec2<i32>(p);
    let f = p - vec2<f32>(base);
    var open = 0.0;
    for (var k = 0; k < 4; k++) {
        let step = vec2<i32>(k & 1, k >> 1u);
        let reach = textureLoad(t_panes, base + step + vec2<i32>(i32(i) * i32(PANE_SIDE), 0), 0).r;
        let weight = mix(1.0 - f, f, vec2<f32>(step));
        open += weight.x * weight.y * (1.0 - smoothstep(reach + 4.0, reach + 14.0, far));
    }
    return edge.x * edge.y * open;
}

// Du point (w = 1) ou de la direction (w = 0) aux coordonnées de la vitre : on remonte vers le soleil
// jusqu'à son plan. Tout y est affine, donc un regard droit y reste une droite.
fn on_pane(i: u32, v: vec4<f32>) -> vec3<f32> {
    let centre = frame.panes[2u + 3u * i];
    let side = frame.panes[3u + 3u * i];
    let normal = frame.panes[4u + 3u * i].xyz;
    let star = frame.panes[1].xyz;
    let gap = v.xyz - centre.xyz * v.w;
    let far = dot(gap, normal) / max(-dot(star, normal), 0.02);
    let hit = gap + star * far;
    return vec3<f32>(dot(hit, side.xyz) / side.w, hit.z / centre.w, far);
}

// La part de soleil qui arrive en un point de la pièce, toutes fenêtres réunies.
fn window_sun(world: vec3<f32>) -> f32 {
    var most = 0.0;
    for (var i = 0u; i < u32(frame.phase.z); i++) {
        let at = on_pane(i, vec4<f32>(world, 1.0));
        if (at.z > 0.0) { most = max(most, pane_open(i, at.xy, at.z)); }
    }
    return most;
}
