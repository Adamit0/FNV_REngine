// Le sol et les rochers lisent la même fenêtre. Un pas de caméra vaut
// exactement 128 texels d'empreinte et 4 intervalles du relief LAND.
@group(0) @binding(2) var t_rock_height: texture_2d<f32>;
@group(0) @binding(3) var t_rock_contact: texture_2d<f32>;

fn rock_patch(xy: vec2<f32>) -> vec2<f32> {
    return xy - floor(frame.camera_pos.xy / 512.0) * 512.0 + 768.0;
}

fn stone_height(xy: vec2<f32>) -> f32 {
    let grid_pos = rock_patch(xy) / 128.0;
    let base = vec2<i32>(floor(grid_pos));
    let f = fract(grid_pos);
    let upper = f.x + f.y > 1.0;
    let origin = base + select(vec2<i32>(0), vec2<i32>(1), upper);
    let step = select(1, -1, upper);
    let weights = select(f, 1.0 - f, upper);
    let a = textureLoad(t_rock_height, origin, 0).r;
    let b = textureLoad(t_rock_height, origin + vec2<i32>(step, 0), 0).r;
    let c = textureLoad(t_rock_height, origin + vec2<i32>(0, step), 0).r;
    if (min(a, min(b, c)) < -900000.0) { return -1000000.0; }
    return a + dot(weights, vec2<f32>(b - a, c - a));
}

struct Stone {
    color: vec3<f32>,
    normal: vec3<f32>,
    ambient: f32,
};

// Le premier niveau garde les veines d'origine. On y mêle le détail
// triplanaire en unités monde, avec les dérivées du triangle avant rejet.
fn stone_surface(p: vec3<f32>, g: vec3<f32>, n: vec3<f32>, albedo: vec3<f32>,
                 dx: vec3<f32>, dy: vec3<f32>, seed: f32, normals: bool, dist: f32) -> Stone {
    let medium = 1.0 - smoothstep(2100.0, 3500.0, dist);
    let close = 1.0 - smoothstep(430.0, 700.0, dist);
    var result = Stone(albedo, n, 1.0);
    if (medium <= 0.0) { return result; }
    let warm = vec3<f32>(1.10, 1.01, 0.91);
    let cool = vec3<f32>(0.92, 0.97, 1.03);
    let hue = mix(cool, warm, seed);
    let layers = value_noise(vec2<f32>(p.x + 0.7 * p.y, 3.8 * p.z + 0.38 * p.x) / 97.0);
    result.color *= mix(vec3<f32>(1.0), hue * (0.92 + layers * 0.18), medium);
    if (close <= 0.0) { return result; }

    let uvw = p / 82.0 + vec3<f32>(seed);
    let u = dx / 82.0;
    let v = dy / 82.0;
    let a = g * g;
    let w = a * a / dot(a, a);
    let detail = textureSampleGrad(t_diffuse, s_diffuse, uvw.yz, u.yz, v.yz).rgb * w.x
               + textureSampleGrad(t_diffuse, s_diffuse, uvw.xz, u.xz, v.xz).rgb * w.y
               + textureSampleGrad(t_diffuse, s_diffuse, uvw.xy, u.xy, v.xy).rgb * w.z;
    let grain = value_noise(vec2<f32>(p.x + 0.55 * p.z, p.y - 0.85 * p.z) * 0.73);
    let relief = clamp(luminance(detail) * 6.0, 0.0, 1.0);
    let cavity = 1.0 - smoothstep(0.01, 0.11, luminance(albedo));
    let gap = max(p.z - stone_height(p.xy), 0.0);
    // Une vingtaine d'unités au plus : une pierre de la taille d'un seau en fait quarante, et
    // disparaissait sous un voile plus haut.
    let band = 3.0 + 12.0 * layers + 4.0 * grain;
    let foot = 1.0 - smoothstep(0.0, band, gap);
    let ledge = smoothstep(0.62, 0.98, n.z);
    let dust = clamp(0.62 * foot + ledge * (0.05 + 0.24 * cavity) * (0.5 + layers), 0.0, 0.7);
    let sand = vec3<f32>(0.32, 0.255, 0.167) * (0.48 + 0.39 * grain + 0.45 * relief);
    let rock = mix(result.color, detail * hue, 0.10 + 0.10 * (1.0 - abs(g.z)));
    result.color = mix(result.color, mix(rock * (0.81 + 0.35 * grain), sand, dust), close);
    result.ambient = 1.0 - close * (0.49 * (1.0 - smoothstep(0.0, 9.0, gap)) + 0.13 * cavity);
    if (normals) {
        let x = textureSampleGrad(t_normal, s_normal, uvw.yz, u.yz, v.yz).xy * 2.0 - 1.0;
        let y = textureSampleGrad(t_normal, s_normal, uvw.xz, u.xz, v.xz).xy * 2.0 - 1.0;
        let z = textureSampleGrad(t_normal, s_normal, uvw.xy, u.xy, v.xy).xy * 2.0 - 1.0;
        let slope = vec3<f32>(0.0, x) * w.x + vec3<f32>(y.x, 0.0, y.y) * w.y + vec3<f32>(z, 0.0) * w.z;
        let tangent = slope - g * dot(g, slope);
        result.normal = normalize(mix(n, g, dust * close * 0.53) + tangent * (0.30 * close));
    }
    return result;
}

// Une bande de gravats : une image découpée, étirée par le jeu. Voir `rocks::is_rubble`.
const FLAG_RUBBLE: u32 = 1040u;
// Le plus grand carré de pierraille de cette image, sans aucun trou.
const GRIT_FROM: vec2<f32> = vec2<f32>(0.332, 0.044);
const GRIT_SIDE: vec2<f32> = vec2<f32>(0.110, 0.090);
// De l'étirement des bandes à la finesse du bitume, et un peu au-delà.
const GRIT_FINER: f32 = 3.7;

struct Grit {
    shade: vec3<f32>,
    slope: vec3<f32>,
};

// Le grain se répète en miroir, donc sans couture. Il ne vient que quand un point de l'image couvre
// plusieurs pixels : au-delà, l'image d'origine suffit.
fn rubble_grit(uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, normals: bool) -> Grit {
    let side = vec2<f32>(textureDimensions(t_diffuse));
    let spread = max(length(dx * side), length(dy * side));
    let near = 1.0 - smoothstep(0.45, 1.1, spread);
    if (near <= 0.0) { return Grit(vec3<f32>(1.0), vec3<f32>(0.0)); }
    let turn = mat2x2<f32>(0.819, 0.574, -0.574, 0.819);
    let wave = fract(turn * uv * GRIT_FINER / GRIT_SIDE * 0.5) * 2.0 - 1.0;
    let at = GRIT_FROM + abs(wave) * GRIT_SIDE;
    let gx = turn * dx * GRIT_FINER;
    let gy = turn * dy * GRIT_FINER;
    let detail = textureSampleGrad(t_diffuse, s_diffuse, at, gx, gy).rgb;
    let mean = textureSampleLevel(t_diffuse, s_diffuse, GRIT_FROM + GRIT_SIDE * 0.5, log2(side.x * GRIT_SIDE.x) - 1.0).rgb;
    let shade = clamp(luminance(detail) / max(luminance(mean), 0.002), 0.25, 2.4);
    var slope = vec3<f32>(0.0);
    if (normals) {
        let bump = textureSampleGrad(t_normal, s_normal, at, gx, gy).xy - 0.5;
        slope = vec3<f32>(transpose(turn) * (bump * sign(wave)), 0.0) * near;
    }
    return Grit(vec3<f32>(mix(1.0, shade, 0.8 * near)), slope);
}
