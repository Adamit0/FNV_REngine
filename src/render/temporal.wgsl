// Anticrénelage temporel. Précédé de l'uniforme d'image, de `wind_sway` et du prélude plein écran.
// Voir `temporal.rs` pour le principe et les mesures.

@group(1) @binding(0) var t_depth: texture_depth_2d;
@group(1) @binding(1) var t_surface: texture_2d<f32>;
@group(1) @binding(2) var t_motion: texture_2d<f32>;
@group(1) @binding(3) var t_fresh: texture_2d<f32>;
@group(1) @binding(4) var t_scene: texture_2d<f32>;
@group(1) @binding(5) var t_ground: texture_2d<f32>;
@group(1) @binding(6) var t_history: texture_2d<f32>;
@group(1) @binding(7) var s_history: sampler;

/// Ce que vaut un pixel que rien d'animé n'a couvert, dans la carte des mouvements.
const NOTHING: f32 = 8.0;
/// Images au-delà desquelles l'historique cesse de peser davantage.
const MEMORY: f32 = 20.0;
/// Largeur de la boîte de tolérance, en écarts types du voisinage.
const TOLERANCE: f32 = 1.25;

/// Ramène une couleur sans plafond dans [0, 1[ en gardant sa teinte. Moyenner des couleurs
/// brutes laisserait un seul échantillon de soleil dans une vitre décider du pixel entier.
fn squeeze(c: vec3<f32>) -> vec3<f32> {
    let x = max(c, vec3<f32>(0.0)) * frame.tonemap.x;
    return x / (1.0 + max(x.r, max(x.g, x.b)));
}

fn release(c: vec3<f32>) -> vec3<f32> {
    let x = max(c, vec3<f32>(0.0));
    return x / max(1.0 - max(x.r, max(x.g, x.b)), 0.0005) / max(frame.tonemap.x, 0.0001);
}

fn to_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(c, vec3<f32>(0.25, 0.5, 0.25)), 0.5 * (c.r - c.b), dot(c, vec3<f32>(-0.25, 0.5, -0.25)));
}

fn from_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(c.x + c.y - c.z, c.x + c.z, c.x - c.y - c.z);
}

/// De combien le point vu dans ce pixel s'est déplacé à l'écran depuis l'image d'avant.
fn travel(at: vec2<i32>, size: vec2<f32>) -> vec2<f32> {
    let drawn = textureLoad(t_motion, at, 0).xy;
    if (drawn.x < NOTHING) { return drawn; }
    // La projection de cette image est décalée d'une fraction de pixel : on l'annule.
    let here = (vec2<f32>(at) + 0.5) / size - frame.temporal.xy * vec2<f32>(0.5, -0.5);
    let raw = textureLoad(t_depth, at, 0);
    let ray = view_ray(here);
    var point = vec4<f32>(ray, 0.0); // le ciel, à l'infini, ne connaît que la rotation
    if (raw < 1.0) {
        point = vec4<f32>(ray * linear_depth(raw), 1.0);
        let hold = textureLoad(t_surface, at, 0).z;
        if (hold > 0.0) {
            let world = point.xyz + frame.camera_pos.xyz;
            let bent = wind_sway(world, hold, frame.wind, frame.camera_pos.w)
                     - wind_sway(world, hold, frame.wind, frame.temporal.z);
            point = vec4<f32>(point.xyz - bent, 1.0);
        }
    }
    let before = frame.past * point;
    if (before.w <= 0.0) { return vec2<f32>(NOTHING); }
    return here - (before.xy / before.w * vec2<f32>(0.5, -0.5) + 0.5);
}

struct Moves {
    @location(0) travel: vec2<f32>,
    @location(1) unknown: f32,
};

/// Le mouvement de chaque pixel et la part d'image que le passé ignore, pour FSR 3.
@fragment
fn fs_travel(in: VertexOutput) -> Moves {
    let coord = vec2<i32>(in.clip_position.xy);
    let moved = travel(coord, vec2<f32>(textureDimensions(t_depth)));
    if (moved.x >= NOTHING) { return Moves(vec2<f32>(0.0), 1.0); }
    return Moves(moved, 0.6 * veil_at(coord));
}

/// Fumée, étincelles, vitres : ce qu'elles ajoutent au décor plein, de 0 à 1.
fn veil_at(coord: vec2<i32>) -> f32 {
    let whole = luma(squeeze(textureLoad(t_scene, coord, 0).rgb));
    let solid = luma(squeeze(textureLoad(t_ground, coord, 0).rgb));
    return clamp(abs(whole - solid) * 4.0, 0.0, 1.0);
}

/// L'historique, lu par un filtre de Catmull-Rom en cinq prises. Une lecture bilinéaire flouterait
/// un peu l'image à chaque tour, et l'image entière au bout de vingt.
fn remembered(uv: vec2<f32>, size: vec2<f32>) -> vec3<f32> {
    let p = uv * size;
    let base = floor(p - 0.5) + 0.5;
    let f = p - base;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let near = (base - 1.0) / size;
    let far = (base + 2.0) / size;
    let mid = (base + w2 / w12) / size;
    let taps = array<vec3<f32>, 5>(
        vec3<f32>(mid.x, near.y, w12.x * w0.y), vec3<f32>(near.x, mid.y, w0.x * w12.y),
        vec3<f32>(mid.x, mid.y, w12.x * w12.y), vec3<f32>(far.x, mid.y, w3.x * w12.y),
        vec3<f32>(mid.x, far.y, w12.x * w3.y));
    var list = taps;
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var i = 0; i < 5; i++) {
        sum += squeeze(textureSampleLevel(t_history, s_history, list[i].xy, 0.0).rgb) * list[i].z;
        weight += list[i].z;
    }
    return max(sum / weight, vec3<f32>(0.0));
}

@fragment
fn fs_resolve(in: VertexOutput) -> @location(0) vec4<f32> {
    let extent = vec2<i32>(textureDimensions(t_fresh));
    let size = vec2<f32>(extent);
    let coord = vec2<i32>(in.clip_position.xy);
    let last = extent - vec2<i32>(1);
    let jitter = frame.temporal.xy * vec2<f32>(0.5, -0.5) * size;

    var closest = coord;
    var nearest = 1.0;
    var fresh = vec3<f32>(0.0);
    var weight = 0.0;
    var mean = vec3<f32>(0.0);
    var square = vec3<f32>(0.0);
    var low = vec3<f32>(1.0);
    var high = vec3<f32>(-1.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let at = clamp(coord + vec2<i32>(x, y), vec2<i32>(0), last);
            let raw = textureLoad(t_depth, at, 0);
            // Le mouvement se lit sur le voisin le plus proche de l'œil : le bord lissé d'un
            // personnage doit suivre le personnage, pas le mur derrière lui.
            if (raw < nearest) { nearest = raw; closest = at; }
            let c = to_ycocg(squeeze(textureLoad(t_fresh, at, 0).rgb));
            // Chaque échantillon a été pris à côté du centre de son pixel : il pèse selon sa
            // distance réelle au centre de celui-ci.
            let gap = vec2<f32>(f32(x), f32(y)) - jitter;
            let w = exp(-2.2 * dot(gap, gap));
            fresh += c * w;
            weight += w;
            mean += c;
            square += c * c;
            low = min(low, c);
            high = max(high, c);
        }
    }
    fresh /= weight;
    mean /= 9.0;
    let deviation = sqrt(max(square / 9.0 - mean * mean, vec3<f32>(0.0)));

    let moved = travel(closest, size);
    let then = in.clip_position.xy / size - moved;
    if (frame.temporal.w < 2.0 || any(then < vec2<f32>(0.0)) || any(then > vec2<f32>(1.0))) {
        return vec4<f32>(release(from_ycocg(fresh)), 1.0);
    }
    let seen = textureSampleLevel(t_history, s_history, then, 0.0).a;
    if (seen < 0.5) {
        return vec4<f32>(release(from_ycocg(fresh)), 1.0);
    }

    // L'historique ne peut pas dire autre chose que ce que montre le voisinage : c'est ce qui
    // efface la traînée d'un objet parti.
    var old = to_ycocg(remembered(then, size));
    let box_low = max(low, mean - deviation * TOLERANCE);
    let box_high = min(high, mean + deviation * TOLERANCE);
    let middle = 0.5 * (box_low + box_high);
    let half_box = 0.5 * (box_high - box_low) + vec3<f32>(0.0005);
    let away = abs((old - middle) / half_box);
    let excess = max(away.x, max(away.y, away.z));
    if (excess > 1.0) { old = middle + (old - middle) / excess; }

    // Fumée, étincelles, vitres : rien ne dit où elles étaient. On s'y fie moins au passé, à
    // proportion de ce qu'elles ajoutent au décor plein.
    let veil = veil_at(coord);

    let pace = clamp(length(moved * size) / 24.0, 0.0, 1.0);
    let share = max(1.0 / (min(seen, MEMORY) + 1.0), max(0.05 * pace + 0.045, 0.35 * veil));
    let result = release(from_ycocg(mix(old, fresh, share)));
    return vec4<f32>(result, min(seen + 1.0, 64.0));
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.25, 0.5, 0.25));
}

// --- Ce qui bouge de lui-même ---------------------------------------------------------------

struct Mover {
    @builtin(position) clip: vec4<f32>,
    @location(0) now: vec4<f32>,
    @location(1) before: vec4<f32>,
};

@vertex
fn vs_motion(
    @location(0) position: vec3<f32>,
    @location(1) previous: vec3<f32>,
    @location(2) n0: vec4<f32>, @location(3) n1: vec4<f32>, @location(4) n2: vec4<f32>, @location(5) n3: vec4<f32>,
    @location(6) b0: vec4<f32>, @location(7) b1: vec4<f32>, @location(8) b2: vec4<f32>, @location(9) b3: vec4<f32>,
) -> Mover {
    var out: Mover;
    out.now = frame.around * (mat4x4<f32>(n0, n1, n2, n3) * vec4<f32>(position, 1.0));
    out.before = frame.past * (mat4x4<f32>(b0, b1, b2, b3) * vec4<f32>(previous, 1.0));
    out.clip = vec4<f32>(out.now.xy + frame.temporal.xy * out.now.w, out.now.zw);
    return out;
}

@fragment
fn fs_motion(in: Mover) -> @location(0) vec2<f32> {
    // Seule la surface restée visible écrit : ni ce qu'un mur cache, ni les trous d'une chevelure,
    // ni un membre arraché. La comparaison remplace à la fois le test de profondeur et le test
    // alpha, donc aucune texture à lier.
    let seen = linear_depth(textureLoad(t_depth, vec2<i32>(in.clip.xy), 0));
    if (abs(linear_depth(in.clip.z) - seen) > max(0.4, seen * 0.004)) { discard; }
    if (in.before.w <= 0.0) { discard; }
    return (in.now.xy / in.now.w - in.before.xy / in.before.w) * vec2<f32>(0.5, -0.5);
}
