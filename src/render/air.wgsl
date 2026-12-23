// L'air éclairé : rayons de soleil, faisceaux des fenêtres, halos des lampes. Voir `air.rs`.
// Précédé de l'uniforme d'image, du prélude plein écran et de `panes.wgsl`.
@group(1) @binding(0) var t_depth: texture_depth_2d;
@group(2) @binding(0) var t_shadow: texture_depth_2d_array;
@group(2) @binding(1) var s_shadow: sampler_comparison;

const STEPS: i32 = 20;
const BEAM_STEPS: i32 = 8;
/// Poussière du désert et d'une pièce, par unité de longueur.
const DUST: f32 = 0.000011;
const ROOM_DUST: f32 = 0.0009;
/// La lueur d'une lampe se voit bien au-delà de ce qu'elle éclaire.
const HALO: f32 = 0.0011;

/// Un point du ciel ou d'une rue : le soleil y arrive-t-il ? Un seul prélèvement, le bruit et
/// l'accumulation des images font le reste.
fn sun_reaches(world: vec3<f32>, along: f32) -> f32 {
    if (frame.shadow_light.w <= 0.0) { return 1.0; }
    for (var i = 0; i < CASCADES; i++) {
        if (along < frame.shadow_splits[i]) {
            let at = (frame.shadow_matrix[i] * vec4<f32>(world, 1.0)).xyz;
            if (any(at.xy < vec2<f32>(0.0)) || any(at.xy > vec2<f32>(1.0)) || at.z > 1.0) { return 1.0; }
            return textureSampleCompareLevel(t_shadow, s_shadow, at.xy, i, at.z);
        }
    }
    return 1.0;
}

/// La poussière renvoie surtout la lumière vers l'avant : face au soleil les rayons brûlent, dos à
/// lui ils ont disparu.
fn forward(mu: f32, g: f32) -> f32 {
    let d = 1.0 + g * g - 2.0 * g * mu;
    return (1.0 - g * g) / (d * sqrt(d));
}

fn speck(cell: vec3<f32>) -> f32 {
    let p = fract(cell * vec3<f32>(0.1031, 0.1030, 0.0973));
    let q = p + dot(p, p.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

/// La poussière d'une pièce n'est jamais uniforme : des volutes d'un demi-mètre y dérivent.
fn wisps(world: vec3<f32>) -> f32 {
    let p = world * 0.028 + vec3<f32>(0.11, 0.07, -0.05) * frame.camera_pos.w;
    let cell = floor(p);
    let f = fract(p);
    let s = f * f * (3.0 - 2.0 * f);
    var sum = 0.0;
    for (var k = 0; k < 8; k++) {
        let step = vec3<f32>(f32(k & 1), f32((k >> 1u) & 1), f32(k >> 2u));
        let w = mix(1.0 - s, s, step);
        sum += w.x * w.y * w.z * speck(cell + step);
    }
    return 0.6 + 0.8 * sum;
}

/// La lumière que les faisceaux d'une pièce mettent sur le trajet du regard. On sait exactement où il
/// entre dans chacun et où il en sort : les pas ne servent qu'aux ombres des meubles.
fn beams(ray: vec3<f32>, end: f32, grain: f32) -> f32 {
    var sum = 0.0;
    for (var i = 0u; i < u32(frame.phase.z); i++) {
        let start = on_pane(i, vec4<f32>(frame.camera_pos.xyz, 1.0));
        let slope = on_pane(i, vec4<f32>(ray, 0.0));
        let steep = select(slope, vec3<f32>(1e-7), abs(slope) < vec3<f32>(1e-7));
        // Entre les quatre bords, et du côté de la pièce.
        let a = (vec3<f32>(-1.0, -1.0, 0.0) - start) / steep;
        let b = (vec3<f32>(1.0, 1.0, 1e5) - start) / steep;
        let near = min(a, b);
        let past = max(a, b);
        let enter = max(max(near.x, near.y), max(near.z, 0.0));
        let leave = min(min(past.x, past.y), min(past.z, end));
        if (leave <= enter) { continue; }
        var lit = 0.0;
        for (var k = 0; k < BEAM_STEPS; k++) {
            let along = mix(enter, leave, (f32(k) + grain) / f32(BEAM_STEPS));
            let at = start + slope * along;
            lit += pane_open(i, at.xy, at.z) * wisps(frame.camera_pos.xyz + ray * along);
        }
        sum += lit * (leave - enter) / f32(BEAM_STEPS);
    }
    return sum;
}

fn halos(way: vec3<f32>, reach: f32) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    for (var i = 0u; i < u32(frame.light_count.x); i++) {
        let lamp = frame.light_position[i];
        let to = lamp.xyz - frame.camera_pos.xyz;
        let near = dot(to, way);
        let gap2 = max(dot(to, to) - near * near, 0.0);
        let r2 = lamp.w * lamp.w;
        if (gap2 >= r2) { continue; }
        // La portion du regard qui traverse la portée de la lampe, puis l'intégrale exacte de la
        // lumière reçue en chemin, qui décroît comme le carré de la distance.
        let half = sqrt(r2 - gap2);
        let from_ = max(near - half, 0.0);
        let to_ = min(near + half, reach);
        if (to_ <= from_) { continue; }
        let h = sqrt(gap2 + 400.0);
        let edge = 1.0 - gap2 / r2;
        let size = min(0.12 * lamp.w, 60.0);
        sum += frame.light_color[i].rgb
             * ((atan((to_ - near) / h) - atan((from_ - near) / h)) / h * size * size * edge * edge);
    }
    return sum;
}

@fragment
fn fs_air(in: VertexOutput) -> @location(0) vec4<f32> {
    let full = vec2<i32>(textureDimensions(t_depth));
    let at = min(vec2<i32>(in.clip_position.xy) * 2 + 1, full - 1);
    let ray = view_ray((vec2<f32>(at) + 0.5) / vec2<f32>(full) - frame.temporal.xy * vec2<f32>(0.5, -0.5));
    let depth = min(linear_depth(textureLoad(t_depth, at, 0)), 60000.0);
    let stretch = length(ray);
    let way = ray / stretch;
    let open = frame.haze.w > 0.5;
    let strength = frame.phase.y;

    // Dedans, le jeu pose des lampes d'appoint au milieu du vide pour éclairer une salle : un halo les
    // montrerait, en boule de lumière sans ampoule.
    var light = vec3<f32>(0.0);
    if (open) { light = halos(way, depth * stretch) * HALO; }

    // Un bruit réparti régulièrement, glissé à chaque image : l'anticrénelage temporel le moyenne.
    let grain = fract(52.9829189 * fract(dot(floor(in.clip_position.xy) + 5.588238 * frame.phase.x,
                                             vec2<f32>(0.06711056, 0.00583715))));
    let end = min(depth, frame.phase.w);
    var sun = 0.0;
    if (open) {
        for (var i = 0; i < STEPS; i++) {
            // Des pas plus serrés près de l'œil, où un rayon est net.
            let u = (f32(i) + grain) / f32(STEPS);
            let along = end * u * sqrt(u);
            sun += end * 1.5 * sqrt(u) / f32(STEPS) * sun_reaches(frame.camera_pos.xyz + ray * along, along);
        }
    } else {
        sun = beams(ray, end, grain);
    }
    sun *= stretch;
    if (open) {
        let by_day = frame.sun_direction.w >= frame.sunlight.w;
        let star = select(frame.moon.xyz, frame.sun_direction.xyz, by_day);
        let power = max(frame.sun_direction.w, frame.sunlight.w) * SUN_GAIN;
        // Rasant, le soleil traverse plus de poussière : c'est l'heure des rayons.
        // La lune, elle, ne doit pas voiler les étoiles.
        let low = select(0.3, mix(2.2, 0.55, smoothstep(0.05, 0.6, star.z)), by_day);
        light += frame.sunlight.rgb * (sun * DUST * low * power * (0.12 + 0.30 * forward(dot(way, star), 0.62)));
    } else if (frame.phase.z > 0.0) {
        let mu = dot(way, frame.panes[1].xyz);
        light += frame.panes[0].rgb * (sun * ROOM_DUST * (0.60 + 0.40 * forward(mu, 0.3)));
    }
    return vec4<f32>(light * strength, depth);
}
