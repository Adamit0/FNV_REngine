// La pyramide de profondeur, puis le tri des instances. Le bloc `Frame` est collé devant.

@group(1) @binding(0) var t_depth: texture_depth_2d;
@group(1) @binding(1) var t_finer: texture_2d<f32>;
@group(1) @binding(2) var t_level: texture_storage_2d<r32float, write>;

// Le premier étage est à demi-taille. Au bord d'une image impaire, le pixel manquant reprend son
// voisin : la profondeur gardée ne peut qu'être trop lointaine, jamais trop proche.
@compute @workgroup_size(8, 8)
fn cs_first(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id.xy >= textureDimensions(t_level))) { return; }
    let last = vec2<i32>(textureDimensions(t_depth)) - 1;
    let at = vec2<i32>(id.xy) * 2;
    let a = textureLoad(t_depth, min(at, last), 0);
    let b = textureLoad(t_depth, min(at + vec2<i32>(1, 0), last), 0);
    let c = textureLoad(t_depth, min(at + vec2<i32>(0, 1), last), 0);
    let d = textureLoad(t_depth, min(at + vec2<i32>(1, 1), last), 0);
    textureStore(t_level, vec2<i32>(id.xy), vec4<f32>(max(max(a, b), max(c, d)), 0.0, 0.0, 0.0));
}

@compute @workgroup_size(8, 8)
fn cs_next(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id.xy >= textureDimensions(t_level))) { return; }
    let last = vec2<i32>(textureDimensions(t_finer)) - 1;
    let at = vec2<i32>(id.xy) * 2;
    let a = textureLoad(t_finer, min(at, last), 0).r;
    let b = textureLoad(t_finer, min(at + vec2<i32>(1, 0), last), 0).r;
    let c = textureLoad(t_finer, min(at + vec2<i32>(0, 1), last), 0).r;
    let d = textureLoad(t_finer, min(at + vec2<i32>(1, 1), last), 0).r;
    textureStore(t_level, vec2<i32>(id.xy), vec4<f32>(max(max(a, b), max(c, d)), 0.0, 0.0, 0.0));
}

// Un paquet d'au plus soixante-quatre instances du même lot, et la commande qui les dessine.
struct Job {
    center: vec3<f32>,
    first: u32,
    half: vec3<f32>,
    count: u32,
    command: u32,
    // 1 : la boîte ne vaut rien (un tissu, une matière qui se déforme), tout passe.
    always: u32,
    // 1 : les instances se rangent de la dernière à la première.
    backwards: u32,
    hold: f32,
};

struct Image {
    size: vec2<f32>,
    levels: u32,
    pad: u32,
};

@group(1) @binding(3) var<storage, read> jobs: array<Job>;
@group(1) @binding(4) var<storage, read> instances: array<u32>;
@group(1) @binding(5) var<storage, read_write> kept: array<u32>;
@group(1) @binding(6) var<storage, read_write> commands: array<u32>;
@group(1) @binding(7) var t_pyramid: texture_2d<f32>;
@group(1) @binding(8) var<uniform> image: Image;

fn number(at: u32) -> f32 { return bitcast<f32>(instances[at]); }

fn column(at: u32) -> vec4<f32> {
    return vec4<f32>(number(at), number(at + 1u), number(at + 2u), number(at + 3u));
}

// wind_sway incline une tige de 80 unités. Une poussée f la décale au
// plus de f sur le côté et de f² / (2 * 80) vers le bas. Le frémissement
// de leaf_stir ajoute au plus 10 unités en largeur et 5 en hauteur.
fn wind_margin(hold: f32, wind: f32) -> vec3<f32> {
    let force = max(wind, 0.0);
    if (hold >= 1.0) { return vec3<f32>(force + 10.0); }
    let push = min(vec2<f32>(force, force * force / 160.0), vec2<f32>(80.0));
    let stir = hold * (1.5 - 0.5 * hold);
    return (hold * push + stir * vec2<f32>(10.0, 5.0)).xxy;
}

// Au doute, l'instance est montrée. Ne renvoyer vrai que si aucun de ses pixels ne peut passer.
fn hidden(at: u32, center: vec3<f32>, half: vec3<f32>, hold: f32) -> bool {
    let model = mat4x4<f32>(column(at), column(at + 4u), column(at + 8u), column(at + 12u));
    // Une unité et un cinq-centième de marge, et ce que le vent déplace.
    var margin = vec3<f32>(1.0);
    let swaying = (instances[at + FLAGS_WORD] & FLAG_SWAY) != 0u;
    if (swaying) {
        margin += wind_margin(hold, frame.wind.z);
    }
    let extent = abs(model[0].xyz) * half.x + abs(model[1].xyz) * half.y + abs(model[2].xyz) * half.z;
    let reach = extent * 1.002 + margin;
    let middle = (model * vec4<f32>(center, 1.0)).xyz;
    let tight = swaying && hold < 1.0;
    // Sur une carte immense, une unité ne suffit plus aux arrondis en monde.
    if (tight && any(abs(middle) + reach >= vec3<f32>(1048576.0))) { return false; }
    var closest = 1e9;
    var low = vec2<f32>(1e9);
    var high = vec2<f32>(-1e9);
    var near = 1e9;
    for (var k = 0u; k < 8u; k++) {
        let side = vec3<f32>(f32(k & 1u), f32((k >> 1u) & 1u), f32((k >> 2u) & 1u)) * 2.0 - 1.0;
        let clip = frame.view_proj * vec4<f32>(middle + side * reach, 1.0);
        // Un coin derrière l'œil ou devant le plan proche : la projection ne borne plus rien.
        if (clip.w <= 0.0 || clip.z <= 0.0) { return false; }
        closest = min(closest, clip.w);
        let point = clip.xyz / clip.w;
        low = min(low, point.xy);
        high = max(high, point.xy);
        near = min(near, point.z);
    }
    // Y monte à l'écran et descend dans la texture.
    let start = (vec2<f32>(low.x, -high.y) * 0.5 + 0.5) * image.size - 1.0;
    let stop = (vec2<f32>(high.x, -low.y) * 0.5 + 0.5) * image.size + 1.0;
    if (any(stop < vec2<f32>(0.0)) || any(start >= image.size)) { return true; }
    let first = vec2<u32>(clamp(start, vec2<f32>(0.0), image.size - 1.0));
    let last = vec2<u32>(clamp(stop, vec2<f32>(0.0), image.size - 1.0));
    // Le premier étage dont quatre cases sur quatre couvrent le rectangle.
    var level = 0u;
    for (var k = 0u; k < 16u; k++) {
        if (all((last >> vec2<u32>(level + 1u)) - (first >> vec2<u32>(level + 1u)) < vec2<u32>(4u))) { break; }
        level += 1u;
    }
    if (level >= image.levels) { return false; }
    let a = first >> vec2<u32>(level + 1u);
    let b = last >> vec2<u32>(level + 1u);
    var far = 0.0;
    for (var k = 0u; k < 16u; k++) {
        let place = min(a + vec2<u32>(k & 3u, k >> 2u), b);
        far = max(far, textureLoad(t_pyramid, vec2<i32>(place), i32(level)).r);
    }
    return depth_test(frame.view_proj, abs(middle) + reach, closest, near, far, tight);
}

fn depth_test(m: mat4x4<f32>, top: vec3<f32>, closest: f32, near: f32, far: f32, tight: bool) -> bool {
    let threshold = far + 1e-6;
    if (!(near > threshold)) { return false; }
    if (tight) {
        // La translation de la caméra peut presque annuler les autres termes.
        // Borner les produits scalaires Z et W au sommet et au coin de boîte
        // (deux fois gamma(4), arrondi vers le haut). Pas de division de plus.
        let bound = abs(m[0].zw) * top.x + abs(m[1].zw) * top.y + abs(m[2].zw) * top.z + abs(m[3].zw);
        if ((near - threshold) * closest <= 4.8e-7 * (bound.x + bound.y)) { return false; }
    }
    return true;
}

var<workgroup> seen: array<u32, 64>;

// L'ordre des instances est gardé : à profondeur égale, la première dessinée l'emporte, et une
// liste mélangée ferait clignoter deux surfaces confondues.
@compute @workgroup_size(64)
fn cs_sieve(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let job = jobs[group.x];
    let source = (job.first + lane) * STRIDE;
    let mine = lane < min(job.count, 64u) && (job.always != 0u || !hidden(source, job.center, job.half, job.hold));
    seen[lane] = u32(mine);
    workgroupBarrier();
    var rank = 0u;
    var total = 0u;
    for (var k = 0u; k < 64u; k++) {
        if (k < lane) { rank += seen[k]; }
        total += seen[k];
    }
    if (mine) {
        let place = (job.first + select(rank, total - 1u - rank, job.backwards != 0u)) * STRIDE;
        for (var word = 0u; word < STRIDE; word++) {
            kept[place + word] = instances[source + word];
        }
    }
    if (lane == 0u) {
        commands[job.command * 5u + 1u] = total;
    }
}
