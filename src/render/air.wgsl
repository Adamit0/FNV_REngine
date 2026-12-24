// L'air éclairé : rayons de soleil, faisceaux des fenêtres. Voir `air.rs`.
// Précédé de l'uniforme d'image, du prélude plein écran et de `panes.wgsl`.
@group(1) @binding(0) var t_depth: texture_depth_2d;
@group(2) @binding(0) var t_shadow: texture_depth_2d_array;
@group(2) @binding(1) var s_shadow: sampler_comparison;

const STEPS: i32 = 20;
const BEAM_STEPS: i32 = 8;
/// Poussière du désert et d'une pièce, par unité de longueur.
const DUST: f32 = 0.000011;
const ROOM_DUST: f32 = 0.00055;
/// Ce que les rayons ajoutent au plus, en part de la clarté de l'horizon.
const RAYS_OVER_SKY: f32 = 0.6;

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

    var light = vec3<f32>(0.0);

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
            let at = frame.camera_pos.xyz + ray * along;
            sun += end * 1.5 * sqrt(u) / f32(STEPS) * sun_reaches(at, along) * cloud_shade(at);
        }
    } else {
        sun = beams(ray, end, grain);
    }
    sun *= stretch;
    if (open) {
        let day = frame.sun_direction.w;
        let night = frame.sunlight.w;
        let by_day = day >= night;
        let star = select(frame.moon.xyz, frame.sun_direction.xyz, by_day);
        let dust = sun * DUST * SUN_GAIN * (0.12 + 0.30 * forward(dot(way, star), 0.62));
        if (by_day) {
            // Rasant, le soleil traverse plus de poussière : c'est l'heure des rayons. Couché, il n'en
            // a plus.
            let low = mix(2.2, 0.55, smoothstep(0.05, 0.6, star.z)) * smoothstep(-0.02, 0.10, star.z);
            // De 19 h à 20 h, l'horizon du jeu perd neuf dixièmes de sa clarté, et son soleil passe de
            // l'orange au blanc de la nuit. Les rayons suivent l'horizon, et ne le dépassent jamais :
            // ajoutés tels quels, ils tendaient un voile blanc sur tout le couchant.
            let rays = frame.sunlight.rgb * frame.horizon.rgb * (1.25 * dust * low * day);
            let most = RAYS_OVER_SKY * dot(frame.horizon.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
            light += rays * most / (most + max(rays.r, max(rays.g, rays.b)) + 1e-5);
        } else {
            // La lune ne doit pas voiler les étoiles. Elle prend le relais une fois le soleil éteint.
            light += frame.sunlight.rgb * (dust * 0.3 * night * saturate(1.0 - day / max(night, 1e-4)));
        }
    } else if (frame.phase.z > 0.0) {
        let mu = dot(way, frame.panes[1].xyz);
        light += frame.panes[0].rgb * (sun * ROOM_DUST * (0.60 + 0.40 * forward(mu, 0.3)));
    }
    return vec4<f32>(light * strength, depth);
}
