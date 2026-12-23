// La poussière en volume. Voir `dust.rs`.
// Précédé de l'uniforme d'image et du prélude plein écran.
struct Cloud {
    /// Du monde à la boîte du nuage, de 0 à 1 sur chaque axe.
    to_box: mat4x4<f32>,
    /// rgb = couleur de la matière, w = rang de sa grille.
    color: vec4<f32>,
    /// x = matière par unité de longueur, y = taille des volutes, z = part montrée, w = vitesse.
    matter: vec4<f32>,
    /// x = écrasement des volutes, y = largeur de leurs bords, z = plus petit pas,
    /// w = clarté propre : le jeu n'éclaire pas ses brumes de cave, elles se voient sans lampe.
    shape: vec4<f32>,
}
struct Dust {
    /// x = nombre de nuages, du plus proche au plus lointain.
    count: vec4<f32>,
    clouds: array<Cloud, CLOUDS>,
}
@group(1) @binding(0) var t_depth: texture_depth_2d;
@group(1) @binding(1) var<uniform> dust: Dust;
@group(1) @binding(2) var t_grid: texture_3d<f32>;
@group(1) @binding(3) var t_noise: texture_3d<f32>;
@group(1) @binding(4) var s_grid: sampler;
@group(1) @binding(5) var s_noise: sampler;
@group(2) @binding(0) var t_shadow: texture_depth_2d_array;
@group(2) @binding(1) var s_shadow: sampler_comparison;

const STEPS: i32 = 72;
/// Le pas s'allonge avec la distance : une volute lointaine tient dans quelques pixels.
const STRIDE_GROWTH: f32 = 0.034;
/// Au-delà, les petites volutes sont plus fines qu'un pas.
const FINE_REACH: f32 = 9000.0;
/// De là à là, les volutes se fondent : de Helios One, celles de la carrière mouchetaient la colline.
const MERGE: vec2<f32> = vec2<f32>(9000.0, 26000.0);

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

/// Ce que les nappes du jeu mettent de matière ici, de 0 à 1.
fn amount(i: i32, world: vec3<f32>) -> f32 {
    let at = (dust.clouds[i].to_box * vec4<f32>(world, 1.0)).xyz;
    if (any(at < vec3<f32>(0.0)) || any(at > vec3<f32>(1.0))) { return 0.0; }
    // Les grilles sont empilées : on reste à un demi-voxel de la voisine.
    let z = (dust.clouds[i].color.w + clamp(at.z, 0.5 / GRID_HEIGHT, 1.0 - 0.5 / GRID_HEIGHT)) / GRIDS;
    return textureSampleLevel(t_grid, s_grid, vec3<f32>(at.xy, z), 0.0).r;
}

/// La même matière, déchirée en volutes que le vent emporte. Les petites avancent plus vite que les
/// grandes et montent : elles roulent dessus au lieu de glisser avec.
fn thickness(i: i32, world: vec3<f32>, there: f32, fine: bool) -> f32 {
    let size = dust.clouds[i].matter.y;
    let time = frame.camera_pos.w * dust.clouds[i].matter.w;
    let wind = vec3<f32>(frame.wind.xy, 0.0);
    let p = (world - wind * (60.0 * time)) / (4.0 * size);
    let large = textureSampleLevel(t_noise, s_noise, p * vec3<f32>(1.0, 1.0, dust.clouds[i].shape.x), 0.0).r;
    var shape = large;
    if (fine) {
        let q = (world - wind * (105.0 * time) - vec3<f32>(0.0, 0.0, 22.0 * time)) / (1.45 * size);
        let small = textureSampleLevel(t_noise, s_noise, q + large * vec3<f32>(0.22, 0.17, 0.30), 0.0).g;
        shape = large * 0.68 + small * 0.32;
    }
    return smoothstep(0.0, dust.clouds[i].shape.y, shape - 1.0 + 0.80 * there) * there;
}

/// Les lampes qui baignent ce point : dans une cave, ce sont elles qui font voir la brume.
fn lamps_at(world: vec3<f32>) -> vec3<f32> {
    var light = vec3<f32>(0.0);
    for (var i = 0; i < i32(frame.light_count.x); i++) {
        let lamp = frame.light_position[i];
        let away = distance(lamp.xyz, world) / lamp.w;
        if (away < 1.0) { light += frame.light_color[i].rgb * pow(1.0 - away * away, frame.light_color[i].w); }
    }
    return light;
}

fn forward(mu: f32, g: f32) -> f32 {
    let d = 1.0 + g * g - 2.0 * g * mu;
    return (1.0 - g * g) / (d * sqrt(d));
}

/// La brume du jeu à cette distance, sans ses nappes de bruit : voir le shader du décor.
fn haze_share(world: vec3<f32>, far: f32) -> f32 {
    let travelled = clamp((far - frame.fog_params.x) / max(frame.fog_params.y - frame.fog_params.x, 1.0), 0.0, 1.0);
    let height = max((world.z + frame.camera_pos.z) * 0.5 - 4000.0, 0.0);
    let density = pow(travelled, frame.fog_color.w) * frame.fog_params.z
        * clamp(exp(-height / max(frame.fog_params.w, 1.0)), 0.15, 1.0);
    return density + (1.0 - density) * frame.horizon.w * smoothstep(2100.0, 27000.0, far) * 0.68;
}

/// rgb = lumière renvoyée vers l'œil, a = ce qui reste du décor derrière.
@fragment
fn fs_dust(in: VertexOutput) -> @location(0) vec4<f32> {
    let full = vec2<i32>(textureDimensions(t_depth));
    let pixel = min(vec2<i32>(in.clip_position.xy) * 2 + 1, full - 1);
    // Un pas par unité de profondeur : les cascades d'ombre se choisissent sur elle.
    let ray = view_ray((vec2<f32>(pixel) + 0.5) / vec2<f32>(full) - frame.temporal.xy * vec2<f32>(0.5, -0.5));
    let depth = min(linear_depth(textureLoad(t_depth, pixel, 0)), 60000.0);
    let stretch = length(ray);
    let way = ray / stretch;
    let eye = frame.camera_pos.xyz;
    let grain = fract(52.9829189 * fract(dot(floor(in.clip_position.xy) + 5.588238 * frame.phase.x,
                                             vec2<f32>(0.06711056, 0.00583715))));

    let by_day = frame.sun_direction.w >= frame.sunlight.w;
    let star = select(frame.moon.xyz, frame.sun_direction.xyz, by_day);
    let sun_seen = clamp(frame.sun_direction.z * 5.0 + 0.5, 0.0, 1.0);
    let moon_seen = clamp(frame.moon.z * 5.0 + 0.5, 0.0, 1.0);
    let power = frame.sun_direction.w * sun_seen + 0.6 * frame.sunlight.w * moon_seen;
    // Autour de 0,8 de côté, plus du double face au soleil.
    let phase = 0.55 + 0.42 * forward(dot(way, star), 0.55);

    var light = vec3<f32>(0.0);
    var through = 1.0;
    for (var i = 0; i < i32(dust.count.x); i++) {
        if (through < 0.02) { break; }
        let cloud = dust.clouds[i];
        let start = (cloud.to_box * vec4<f32>(eye, 1.0)).xyz;
        let slope = (cloud.to_box * vec4<f32>(ray, 0.0)).xyz;
        let steep = select(slope, vec3<f32>(1e-9), abs(slope) < vec3<f32>(1e-9));
        let a = -start / steep;
        let b = (1.0 - start) / steep;
        let near = min(a, b);
        let past = max(a, b);
        let enter = max(max(near.x, near.y), max(near.z, 12.0));
        let leave = min(min(past.x, past.y), min(past.z, depth));
        if (leave <= enter) { continue; }

        var along = enter;
        var direct = 0.0;
        var ambient = 0.0;
        var weight = 0.0;
        var reach = 0.0;
        var lamps = vec3<f32>(0.0);
        var next_lamp = 0.0;
        var near_lamps = vec3<f32>(0.0);
        let before = through;
        for (var k = 0; k < STEPS; k++) {
            let stride = cloud.shape.z + along * STRIDE_GROWTH;
            let here = along + stride * grain;
            if (here >= leave) { break; }
            let world = eye + ray * here;
            let there = amount(i, world);
            if (there < 0.02) {
                // Le vide se franchit à grands pas : la grille n'a pas de détail plus fin.
                along += stride * 1.6;
                continue;
            }
            along += stride;
            let thick = mix(thickness(i, world, there, here < FINE_REACH), 0.30 * there * there,
                0.85 * smoothstep(MERGE.x, MERGE.y, here));
            if (thick < 0.004) { continue; }
            let taken = 1.0 - exp(-cloud.matter.x * cloud.matter.z * thick * stride * stretch);
            // L'ombre du décor, puis celle que le nuage se fait à lui-même.
            let above = world + star * (0.40 * cloud.matter.y);
            let higher = world + star * (1.05 * cloud.matter.y);
            let cover = thickness(i, above, amount(i, above), false) + 0.8 * thickness(i, higher, amount(i, higher), false);
            let share = through * taken;
            direct += share * sun_reaches(world, here) * (0.12 + 0.88 * exp(-3.0 * cover));
            ambient += share * (1.0 - 0.45 * thick);
            weight += share;
            // Une lampe éclaire large : la relire toutes les deux volutes suffit.
            next_lamp -= 1.0;
            if (next_lamp < 0.0 && here < 6000.0) {
                near_lamps = lamps_at(world);
                next_lamp = 3.0;
            }
            lamps += share * near_lamps;
            reach += share * here;
            through *= 1.0 - taken;
            if (through < 0.02) { break; }
        }
        if (weight <= 0.0) { continue; }
        let far = reach / weight * stretch;
        let lit = cloud.color.rgb * frame.dusk.w
            * (frame.ambient.rgb * (ambient * (1.0 - 0.35 * frame.horizon.w)) + frame.sunlight.rgb * (direct * phase * power * SUN_GAIN))
            + cloud.color.rgb * (lamps * 0.35 + weight * cloud.shape.w);
        let beyond = frame.haze.w * smoothstep(4096.0, 16384.0, far);
        light += mix(lit, mix(frame.fog_color.rgb, distant_air(), beyond) * weight, haze_share(eye + way * far, far));
    }
    return vec4<f32>(light, through);
}
