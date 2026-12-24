// Le sol près de soi : bosses, rides du vent, mottes et grains, et la rive mouillée. Voir `soil.rs`.
// Tout y dépend de la place dans le monde seule : chaque couche peinte trouve le même relief que le fond.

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

/// D'où chercher la lumière : au creux d'une bosse, le sol du jeu passe au-dessus et porterait son ombre.
fn soil_open(at: vec3<f32>, soil: vec2<f32>, flags: u32) -> vec3<f32> {
    if ((flags & (FLAG_FINE | FLAG_GROUND | FLAG_SKIN)) != (FLAG_FINE | FLAG_GROUND)) { return at; }
    return at + vec3<f32>(0.0, 0.0, max(0.0, 0.4 - soil_lift(at.xy, soil)));
}

/// Un carreau redécoupé : ses quatre coins arrivent à la place de la matrice.
fn fine_ground(at: vec2<f32>, i: InstanceInput) -> VertexOutput {
    // Les poids du triangle du jeu où tombe ce point, dont la diagonale va du sud-est au nord-ouest.
    let upper = at.x + at.y > 1.0;
    let w = select(vec4<f32>(1.0 - at.x - at.y, at.x, at.y, 0.0), vec4<f32>(0.0, 1.0 - at.y, 1.0 - at.x, at.x + at.y - 1.0), upper);
    let xy = i.model_matrix_3.xy + at * SOIL_TILE;
    let slope = i.model_matrix_1.xy * w.x + i.model_matrix_1.zw * w.y + i.model_matrix_2.xy * w.z + i.model_matrix_2.zw * w.w;
    let lift = soil_lift(xy, soil_at(xy).xy);
    var out: VertexOutput;
    out.world_position = vec3<f32>(xy, dot(w, i.model_matrix_0) + lift);
    out.clip_position = frame.view_proj * vec4<f32>(out.world_position, 1.0);
    out.world_normal = normalize(vec3<f32>(-slope, 1.0));
    out.uv = xy * i.uv_matrix.x;
    out.color = select(vec4<f32>(1.0, 1.0, 1.0, dot(w, i.tint)), i.tint, (i.flags & FLAG_BORDER) != 0u);
    out.alpha_threshold = 0.0;
    out.flags = i.flags;
    out.lod_fade = 1.0;
    out.emissive = 0.0;
    return out;
}

/// Ce carreau du jeu est-il redessiné en plus fin ?
fn refined(xy: vec2<f32>) -> bool {
    if (frame.relief.w <= 0.0) { return false; }
    let tile = floor(xy / SOIL_TILE) - frame.relief.yz + 0.5;
    return dot(tile, tile) < frame.relief.w * frame.relief.w;
}

/// Quatre bruits larges : le vent, deux qui dévient ses rides, et les plaques de sable ou de cailloux.
fn soil_patches(xy: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(t_grains, s_grains, xy / SOIL_PATCHES, 4, 0.0);
}

/// La part de sable fin qui recouvre l'image du sol, plus large au bord de l'eau et par plaques ailleurs.
fn fine_sand(xy: vec2<f32>, sand: f32, depth: f32, patches: vec4<f32>) -> f32 {
    if (sand <= 0.004) { return 0.0; }
    let shore = smoothstep(-110.0, -25.0, depth);
    let drift = smoothstep(0.30, 0.72, patches.w + 0.25 * (value_noise(xy / 46.0) - 0.5));
    return clamp(sand * 1.6, 0.0, 1.0) * mix(0.35 * drift, 0.72 + 0.28 * drift, shore);
}

/// L'image du sol, ensablée : sa propre teinte moyenne, un peu dorée, d'où ses cailloux les plus marqués dépassent.
fn sanded(image: vec3<f32>, mean: vec3<f32>, cover: f32) -> vec3<f32> {
    let bright = luminance(mean);
    let stands_out = smoothstep(0.35, 0.9, abs(luminance(image) - bright) / max(bright, 0.02));
    let sand = mix(mean, bright * vec3<f32>(1.20, 1.0, 0.74), 0.6) * 1.08;
    return mix(image, sand, cover * (1.0 - 0.55 * stands_out));
}

struct SoilLook {
    shade: vec3<f32>,
    // Pente du relief ajouté, en X et en Y
    slope: vec2<f32>,
    open: f32,
    sun: f32,
};

struct Bumps { height: f32, slope: vec2<f32>, ripple: f32, stone: f32 };

/// La hauteur seule, au niveau de détail déjà connu : ce qu'il faut pour savoir ce qui fait de l'ombre.
fn soil_height(xy: vec2<f32>, wave: f32, clod: f32, warp: vec2<f32>, wide: f32) -> f32 {
    let r = textureSampleLevel(t_grains, s_grains, ripple_turn() * (xy + warp) / SOIL_SPANS.y, 1, log2(wide / SOIL_SPANS.y)).x;
    let c = textureSampleLevel(t_grains, s_grains, xy / SOIL_SPANS.z, 2, log2(wide / SOIL_SPANS.z)).x;
    return r * wave + c * clod;
}

fn ripple_turn() -> mat2x2<f32> { return mat2x2<f32>(0.891, 0.454, -0.454, 0.891); }

// Les rides suivent le vent, avec des plages lisses entre elles : un sable strié partout ferait tôle.
fn soil_bumps(xy: vec2<f32>, clod: f32, wave: f32, warp: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> Bumps {
    let turn = ripple_turn();
    let r = textureSampleGrad(t_grains, s_grains, turn * (xy + warp) / SOIL_SPANS.y, 1, turn * dx / SOIL_SPANS.y, turn * dy / SOIL_SPANS.y);
    let c = textureSampleGrad(t_grains, s_grains, xy / SOIL_SPANS.z, 2, dx / SOIL_SPANS.z, dy / SOIL_SPANS.z);
    return Bumps(r.x * wave + c.x * clod, transpose(turn) * r.yz * wave + c.yz * clod, r.x, c.a);
}

fn soil_look(xy: vec2<f32>, soil: vec2<f32>, cover: f32, patches: vec4<f32>, dx: vec2<f32>, dy: vec2<f32>, dist: f32) -> SoilLook {
    var out = SoilLook(vec3<f32>(1.0), vec2<f32>(0.0), 1.0, 1.0);
    let amount = soil.x + soil.y;
    if (amount <= 0.004) { return out; }
    // Largeur d'un pixel au sol, en points d'une image d'une unité.
    let wide = max(length(dx), length(dy)) * f32(textureDimensions(t_grains).x);
    let swell = textureSampleLevel(t_grains, s_grains, xy / SOIL_SPANS.x, 0, log2(wide / SOIL_SPANS.x));
    let rise = dot(soil, SOIL_SWELL);
    // Seul le sable fin se ride : le vent n'emporte pas le gravier.
    let windy = cover * (0.15 + 0.85 * smoothstep(0.36, 0.66, patches.x));
    let wave = 2.0 * windy;
    // Des plaques tassées, d'autres caillouteuses : partout pareilles, les mottes feraient écailles.
    let clod = soil.y * mix(0.35, 1.45, smoothstep(0.28, 0.74, patches.w)) + 0.12 * soil.x;
    let warp = 34.0 * (patches.yz - 0.5);
    let bumps = soil_bumps(xy, clod, wave, warp, dx, dy);
    out.slope = swell.yz * rise + bumps.slope;
    // Le vent trie : les grains clairs restent sur les crêtes, les plus lourds et sombres roulent au creux.
    out.shade *= 1.0 + 0.20 * windy * (bumps.ripple - 0.5) + 0.12 * amount * (swell.x - 0.5);
    out.open = 1.0 - amount * (0.20 * (1.0 - swell.x)) - 0.16 * windy * (1.0 - bumps.ripple);
    // Chaque caillou a sa teinte.
    let stone = smoothstep(0.03, 0.14, bumps.stone) * (soil.y + 0.10 * soil.x);
    out.shade *= mix(vec3<f32>(1.0), mix(vec3<f32>(0.66, 0.64, 0.63), vec3<f32>(1.34, 1.30, 1.24), bumps.stone), 0.8 * stone);

    if (dist < 420.0) {
        // À ses pieds, le grain lui-même.
        let close = 1.0 - smoothstep(180.0, 420.0, dist);
        let g = textureSampleGrad(t_grains, s_grains, xy / SOIL_SPANS.w, 3, dx / SOIL_SPANS.w, dy / SOIL_SPANS.w);
        let grain = close * (soil.x + 0.45 * soil.y) * (1.0 - stone);
        out.slope += g.yz * grain;
        out.shade *= 1.0 + grain * (0.46 * (g.a - 0.5) + 0.22 * smoothstep(0.93, 0.99, g.a) - 0.20 * smoothstep(0.93, 0.99, 1.0 - g.a));
    }
    if (dist < 700.0) {
        // L'ombre qu'une ride ou un caillou jette derrière lui : deux points vers l'astre.
        let star = frame.shadow_light.xyz;
        let flat = max(length(star.xy), 0.001);
        let climb = min(star.z / flat, 8.0);
        var hidden = 0.0;
        for (var i = 0; i < 2; i++) {
            let far = select(1.6, 4.5, i == 1);
            hidden = max(hidden, soil_height(xy + star.xy / flat * far, wave, clod, warp, wide) - bumps.height - far * climb);
        }
        out.sun = 1.0 - 0.8 * smoothstep(0.0, 0.7, hidden) * (1.0 - smoothstep(420.0, 700.0, dist));
    }
    return out;
}

/// La rive en un point : `depth` est la hauteur d'eau au-dessus du sol, négative au sec.
struct Shore {
    // Une lame d'eau couvre le sol
    film: f32,
    // Il est mouillé
    wet: f32,
    foam: f32,
};

/// L'écume, en dentelle : le même réseau de filets que la lumière sous l'eau.
fn lace(xy: vec2<f32>, time: f32) -> f32 {
    return clamp((caustics(xy * 2.3, 0.10, time * 0.22) - 0.45) / 1.25, 0.0, 1.0);
}

// L'eau monte vite et redescend lentement, chaque bout de rive à son heure. Le sol et la surface appellent
// tous deux cette fonction : ils se raccordent donc à la ligne d'eau, où l'un passe la main à l'autre.
fn shore(xy: vec2<f32>, depth: f32, open: f32, time: f32) -> Shore {
    let broad = value_noise(xy / 310.0);
    let local = value_noise(xy / 74.0 + 31.0);
    let beat = fract(time * 0.115 + broad * 2.6);
    let up = select(1.0 - smoothstep(0.30, 1.0, beat), smoothstep(0.0, 0.30, beat), beat < 0.30);
    let rough = value_noise(xy / 17.0 + 5.0) - 0.5;
    let reach = 0.25 + open * up * (1.8 + 3.4 * local);
    let edge = depth + reach + 0.55 * rough;
    var out: Shore;
    out.film = smoothstep(0.0, 0.55, edge);
    // Le plus haut que l'eau soit venue, et l'humidité qui remonte encore un peu entre les grains.
    let highest = 0.25 + open * (1.8 + 3.4 * local);
    out.wet = smoothstep(-highest - 3.0 - 9.0 * open, -highest + 0.4, depth + 5.0 * rough + 5.0 * open * (broad - 0.5));
    // Une frange au front de la lame, surtout quand elle monte, et ce qu'elle abandonne derrière.
    let net = lace(xy, time);
    // Elle se rompt par endroits : continue, elle redessinerait la coupure.
    let broken = smoothstep(0.34, 0.62, value_noise(xy / 52.0 + vec2<f32>(0.0, time * 0.05)));
    let front = exp(-2.2 * abs(edge - 0.25)) * mix(0.15, 0.9, up) * broken;
    let trail = 0.55 * out.film * (1.0 - smoothstep(0.4, 4.0, edge)) * (1.0 - 0.6 * up);
    // De près, des bulles : sans elles la frange fait des éclats de plastique.
    let bubbles = smoothstep(0.22, 0.70, 0.55 * value_noise(xy / 1.7) + 0.45 * value_noise(xy / 5.3 + vec2<f32>(time * 0.1, 0.0)));
    out.foam = open * mix(0.25, 1.0, bubbles) * clamp(front * (0.15 + 0.95 * net) + trail * smoothstep(0.42, 0.95, net), 0.0, 1.0);
    return out;
}

/// Le sable mouillé : sous la lame d'eau il reflète le ciel, et garde après elle un lustre qui sèche.
fn wet_light(lit: vec3<f32>, tide: Shore, depth: f32, n: vec3<f32>, eye: vec3<f32>, shade: f32) -> vec3<f32> {
    let sheet = tide.film * (1.0 - smoothstep(0.5, 4.0, depth));
    let gleam = max(sheet, 0.30 * tide.wet * (1.0 - smoothstep(0.0, 3.0, depth)));
    if (gleam <= 0.002) { return lit; }
    let smooth_n = normalize(mix(n, vec3<f32>(0.0, 0.0, 1.0), 0.88 * sheet));
    let ray = reflect(-eye, smooth_n);
    let up = vec3<f32>(ray.xy, max(abs(ray.z), 0.02));
    let sky = clouds_mirrored(mix(frame.horizon.rgb * 0.42, frame.sky_upper.rgb, smoothstep(0.0, 0.8, up.z)), up);
    let fresnel = 0.02 + 0.98 * pow(1.0 - clamp(dot(smooth_n, eye), 0.0, 1.0), 5.0);
    let half_way = normalize(eye + frame.sun_direction.xyz);
    let alpha = mix(0.16, 0.012, sheet);
    let nh = max(dot(smooth_n, half_way), 0.0);
    let lobe = nh * nh * (alpha - 1.0) + 1.0;
    let spark = min(alpha * 0.03 / (12.566 * lobe * lobe * max(smooth_n.z, 0.1)), 3.0);
    let sun = frame.sun_disc.rgb * (frame.sun_direction.w * shade * spark * smoothstep(-0.02, 0.06, frame.sun_direction.z));
    return mix(lit, sky, fresnel * gleam) + sun * gleam;
}
