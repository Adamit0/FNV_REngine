// Lancer de rayons matériel : la scène que les rayons traversent, et ce qu'ils en rapportent.
// Voir `trace.rs`. Se place après l'uniforme d'image, `emitted` et la lecture des sondes.

struct Piece {
    // xyz = centre du modèle dans son repère, w = rayon
    sphere: vec4<f32>,
    vertices: u32, // rang du tampon
    indices: u32,
    first_vertex: u32,
    first_index: u32,
    diffuse: u32,
    glow: u32,
    flags: u32,
    threshold: f32,
    emissive: f32,
    tint: u32,
    pad0: u32,
    pad1: u32,
};
struct Words { words: array<u32> };

@group(4) @binding(0) var still_world: acceleration_structure;
@group(4) @binding(1) var moving_world: acceleration_structure;
@group(4) @binding(2) var<storage, read> still_pieces: array<Piece>;
@group(4) @binding(3) var<storage, read> moving_pieces: array<Piece>;
@group(4) @binding(4) var<storage, read> pages: binding_array<Words>;
@group(4) @binding(5) var paintings: binding_array<texture_2d<f32>>;
@group(4) @binding(6) var s_painting: sampler;

const RAYS: bool = true;
// Ce qu'un rayon accepte de rencontrer.
const SOLIDS: u32 = 1u;
const PLANTS: u32 = 2u;
const LIT_SIGNS: u32 = 4u;

// --- Le hasard ------------------------------------------------------------------------------

// Un motif régulier de pixel en pixel : neuf voisins couvrent presque tout l'intervalle, ce que
// l'anticrénelage temporel et les flous moyennent bien mieux qu'un vrai bruit.
var<private> grain_at: vec2<f32>;
var<private> grain_turn: f32 = 0.0;

fn seed_rays(pixel: vec2<f32>) {
    grain_at = pixel + 5.588238 * f32(u32(frame.materials.w) % 64u);
}

fn roll() -> vec2<f32> {
    grain_turn += 1.0;
    let at = grain_at + grain_turn * vec2<f32>(37.3, 17.9);
    let a = fract(52.9829189 * fract(dot(at, vec2<f32>(0.06711056, 0.00583715))));
    let b = fract(52.9829189 * fract(dot(at.yx + 113.7, vec2<f32>(0.06711056, 0.00583715))));
    return vec2<f32>(a, b);
}

fn on_disk(u: vec2<f32>) -> vec2<f32> {
    let angle = u.y * 6.2831853;
    return sqrt(u.x) * vec2<f32>(cos(angle), sin(angle));
}

// Deux axes perpendiculaires à `n` (Duff et coll.).
fn across(n: vec3<f32>) -> mat2x3<f32> {
    let s = select(-1.0, 1.0, n.z >= 0.0);
    let a = -1.0 / (s + n.z);
    let b = n.x * n.y * a;
    return mat2x3<f32>(vec3<f32>(1.0 + s * n.x * n.x * a, s * b, -s * n.x),
                       vec3<f32>(b, s + n.y * n.y * a, -n.y));
}

// --- Ce que porte un triangle ----------------------------------------------------------------

const MOVES: u32 = 0x800000u;

fn piece_of(code: u32) -> Piece {
    if ((code & MOVES) != 0u) { return moving_pieces[code & 0x7FFFFFu]; }
    return still_pieces[code];
}

struct Corner { normal: vec3<f32>, uv: vec2<f32>, color: vec4<f32>, at: vec3<f32> };

fn corners_of(p: Piece, primitive: u32) -> vec3<u32> {
    let first = p.first_index + primitive * 3u;
    return vec3<u32>(pages[p.indices].words[first], pages[p.indices].words[first + 1u],
                     pages[p.indices].words[first + 2u]) + p.first_vertex;
}

fn corner_uv(p: Piece, vertex: u32) -> vec2<f32> {
    let w = vertex * 9u + 6u;
    return vec2<f32>(bitcast<f32>(pages[p.vertices].words[w]), bitcast<f32>(pages[p.vertices].words[w + 1u]));
}

fn corner_alpha(p: Piece, vertex: u32) -> f32 {
    return f32(pages[p.vertices].words[vertex * 9u + 8u] >> 24u) / 255.0;
}

fn corner_vector(p: Piece, vertex: u32, word: u32) -> vec3<f32> {
    let w = vertex * 9u + word;
    return vec3<f32>(bitcast<f32>(pages[p.vertices].words[w]), bitcast<f32>(pages[p.vertices].words[w + 1u]),
                     bitcast<f32>(pages[p.vertices].words[w + 2u]));
}

// Le texel touché arrête-t-il le rayon ? Seules les découpes le demandent.
fn stops(code: u32, primitive: u32, where_: vec2<f32>) -> bool {
    let p = piece_of(code);
    if (p.threshold <= 0.0) { return true; }
    let v = corners_of(p, primitive);
    let w = vec3<f32>(1.0 - where_.x - where_.y, where_);
    let uv = corner_uv(p, v.x) * w.x + corner_uv(p, v.y) * w.y + corner_uv(p, v.z) * w.z;
    var alpha = textureSampleLevel(paintings[p.diffuse], s_painting, uv, 0.0).a * f32(p.tint >> 24u) / 255.0;
    // Sur une plante, l'alpha du sommet dit sa prise au vent.
    if ((p.flags & 32u) == 0u) {
        alpha *= corner_alpha(p, v.x) * w.x + corner_alpha(p, v.y) * w.y + corner_alpha(p, v.z) * w.z;
    }
    return alpha >= p.threshold;
}

// --- Les rayons ------------------------------------------------------------------------------

// Une question en cours ne se passe pas en argument : la boucle est écrite pour chaque monde.
fn seek_still(ray: RayDesc) -> RayIntersection {
    var q: ray_query;
    rayQueryInitialize(&q, still_world, ray);
    while (rayQueryProceed(&q)) {
        let found = rayQueryGetCandidateIntersection(&q);
        if (found.kind == RAY_QUERY_INTERSECTION_TRIANGLE
            && stops(found.instance_custom_data, found.primitive_index, found.barycentrics)) {
            rayQueryConfirmIntersection(&q);
        }
    }
    return rayQueryGetCommittedIntersection(&q);
}

fn seek_moving(ray: RayDesc) -> RayIntersection {
    var q: ray_query;
    rayQueryInitialize(&q, moving_world, ray);
    while (rayQueryProceed(&q)) {
        let found = rayQueryGetCandidateIntersection(&q);
        if (found.kind == RAY_QUERY_INTERSECTION_TRIANGLE
            && stops(found.instance_custom_data, found.primitive_index, found.barycentrics)) {
            rayQueryConfirmIntersection(&q);
        }
    }
    return rayQueryGetCommittedIntersection(&q);
}

fn blocked(start: vec3<f32>, way: vec3<f32>, near: f32, far: f32, mask: u32) -> bool {
    let ray = RayDesc(RAY_FLAG_TERMINATE_ON_FIRST_HIT, mask, near, far, start, way);
    return seek_still(ray).kind != RAY_QUERY_INTERSECTION_NONE || seek_moving(ray).kind != RAY_QUERY_INTERSECTION_NONE;
}

// L'abat-jour, le lustre ou le projecteur qui porte une lampe ne l'éteint pas : même règle que les
// cartes d'ombre des lampes (`lamps::is_fixture`).
fn holds_lamp(found: RayIntersection, lamp: vec3<f32>) -> bool {
    let sphere = piece_of(found.instance_custom_data).sphere;
    let m = found.object_to_world;
    let center = m * vec4<f32>(sphere.xyz, 1.0);
    let radius = sphere.w * length(m[0]);
    return radius <= LAMP_FIXTURE && distance(center, lamp) < radius + LAMP_FIXTURE_MARGIN;
}

fn cross_still_room(ray: RayDesc, lamp: vec3<f32>) -> RayIntersection {
    var q: ray_query;
    rayQueryInitialize(&q, still_world, ray);
    while (rayQueryProceed(&q)) {
        let found = rayQueryGetCandidateIntersection(&q);
        if (found.kind == RAY_QUERY_INTERSECTION_TRIANGLE && !holds_lamp(found, lamp)
            && stops(found.instance_custom_data, found.primitive_index, found.barycentrics)) {
            rayQueryConfirmIntersection(&q);
        }
    }
    return rayQueryGetCommittedIntersection(&q);
}

fn cross_moving_room(ray: RayDesc, lamp: vec3<f32>) -> RayIntersection {
    var q: ray_query;
    rayQueryInitialize(&q, moving_world, ray);
    while (rayQueryProceed(&q)) {
        let found = rayQueryGetCandidateIntersection(&q);
        if (found.kind == RAY_QUERY_INTERSECTION_TRIANGLE && !holds_lamp(found, lamp)
            && stops(found.instance_custom_data, found.primitive_index, found.barycentrics)) {
            rayQueryConfirmIntersection(&q);
        }
    }
    return rayQueryGetCommittedIntersection(&q);
}

// Le départ d'un rayon, écarté de la surface. La profondeur perd en finesse avec la distance.
fn lifted(world: vec3<f32>, n: vec3<f32>, way: vec3<f32>) -> vec3<f32> {
    let away = distance(world, frame.camera_pos.xyz);
    let slope = 1.0 - abs(dot(n, way));
    return world + n * ((0.25 + away * 0.0006) * (1.0 + 3.0 * slope));
}

// Part du soleil ou de la lune qui arrive. L'astre a une largeur, d'où la pénombre qui s'étale loin
// de ce qui la porte ; sans accumulation, un seul rayon central donne un bord net.
fn sun_ray(world: vec3<f32>, n: vec3<f32>) -> f32 {
    let star = frame.shadow_light.xyz;
    var way = star;
    if (frame.temporal.w > 0.0) {
        let u = on_disk(roll()) * SUN_WIDTH;
        way = normalize(star + across(star) * u);
    }
    return select(1.0, 0.0, blocked(lifted(world, n, way), way, 0.0, SUN_REACH, SOLIDS));
}

fn lamp_ray(lamp: vec3<f32>, world: vec3<f32>, n: vec3<f32>, lift: f32) -> f32 {
    var bulb = lamp;
    let axis = normalize(lamp - world);
    if (frame.temporal.w > 0.0) { bulb += across(axis) * on_disk(roll()) * LAMP_WIDTH; }
    let start = world + n * (0.25 + 0.75 * (1.0 - abs(dot(n, axis)))) + axis * lift;
    let gap = bulb - start;
    let far = length(gap);
    if (far <= 1.0) { return 1.0; }
    let way = gap / far;
    // Près de la lampe, chaque pièce est examinée ; avant, le premier mur suffit.
    let turn = max(far - 2.0 * LAMP_FIXTURE - LAMP_FIXTURE_MARGIN, 0.0);
    if (turn > 0.0 && blocked(start, way, 0.0, turn, SOLIDS | PLANTS)) { return 0.0; }
    let ray = RayDesc(RAY_FLAG_TERMINATE_ON_FIRST_HIT | RAY_FLAG_FORCE_NO_OPAQUE, SOLIDS | PLANTS, turn, far, start, way);
    if (cross_still_room(ray, lamp).kind != RAY_QUERY_INTERSECTION_NONE) { return 0.0; }
    return select(1.0, 0.0, cross_moving_room(ray, lamp).kind != RAY_QUERY_INTERSECTION_NONE);
}

struct Strike {
    far: f32, // négatif : rien touché
    place: vec3<f32>,
    normal: vec3<f32>,
    color: vec3<f32>,
    glow: vec3<f32>,
};

// `spread` est la largeur que prend le rayon par unité parcourue : elle choisit la finesse de texture.
fn sent(start: vec3<f32>, way: vec3<f32>, near: f32, far: f32, spread: f32) -> Strike {
    var out = Strike(-1.0, vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0));
    let mask = SOLIDS | PLANTS | LIT_SIGNS;
    var best = seek_still(RayDesc(RAY_FLAG_NONE, mask, near, far, start, way));
    let reach = select(far, best.t, best.kind != RAY_QUERY_INTERSECTION_NONE);
    let other = seek_moving(RayDesc(RAY_FLAG_NONE, mask, near, reach, start, way));
    if (other.kind != RAY_QUERY_INTERSECTION_NONE) { best = other; }
    if (best.kind == RAY_QUERY_INTERSECTION_NONE) { return out; }

    let p = piece_of(best.instance_custom_data);
    let v = corners_of(p, best.primitive_index);
    let w = vec3<f32>(1.0 - best.barycentrics.x - best.barycentrics.y, best.barycentrics);
    let m = best.object_to_world;
    let a = corner_vector(p, v.x, 0u);
    let ab = m * vec4<f32>(corner_vector(p, v.y, 0u) - a, 0.0);
    let ac = m * vec4<f32>(corner_vector(p, v.z, 0u) - a, 0.0);
    let ua = corner_uv(p, v.x);
    let ub = corner_uv(p, v.y);
    let uc = corner_uv(p, v.z);
    let facet = cross(ab, ac);
    let area = max(length(facet), 1e-6);
    let flat = facet / area;
    // La finesse d'un cône : autant de texels qu'il en couvre sur le triangle.
    let size = vec2<f32>(textureDimensions(paintings[p.diffuse], 0));
    let stretch = abs((ub.x - ua.x) * (uc.y - ua.y) - (uc.x - ua.x) * (ub.y - ua.y)) * size.x * size.y;
    let level = 0.5 * log2(max(stretch / area, 1e-12)) + log2(max(best.t * spread, 1e-4) / max(abs(dot(flat, way)), 0.1));
    let uv = ua * w.x + ub * w.y + uc * w.z;
    let texel = textureSampleLevel(paintings[p.diffuse], s_painting, uv, max(level, 0.0));

    let c0 = unpack4x8unorm(pages[p.vertices].words[v.x * 9u + 8u]);
    let c1 = unpack4x8unorm(pages[p.vertices].words[v.y * 9u + 8u]);
    let c2 = unpack4x8unorm(pages[p.vertices].words[v.z * 9u + 8u]);
    var painted = (c0 * w.x + c1 * w.y + c2 * w.z).rgb * unpack4x8unorm(p.tint).rgb;
    // Le bord d'un sol y range des poids, et non une teinte.
    if ((p.flags & 0x10u) != 0u) { painted = vec3<f32>(1.0); }
    if ((p.flags & 0x40u) != 0u) { painted *= 2.0; }
    out.color = texel.rgb * painted;

    var n = m * vec4<f32>(corner_vector(p, v.x, 3u) * w.x + corner_vector(p, v.y, 3u) * w.y + corner_vector(p, v.z, 3u) * w.z, 0.0);
    n = select(flat, normalize(n), dot(n, n) > 1e-8);
    out.normal = select(n, -n, dot(n, way) > 0.0);
    out.far = best.t;
    out.place = start + way * best.t;
    if ((p.flags & 1u) != 0u) {
        out.glow = out.color * select(vec3<f32>(1.0), max(emitted(p.emissive), vec3<f32>(0.02)), (p.flags & 8u) != 0u);
        out.color = vec3<f32>(0.0);
    } else if ((p.flags & 8u) != 0u) {
        out.glow = out.color * emitted(p.emissive)
                 * textureSampleLevel(paintings[p.glow], s_painting, uv, max(level, 0.0)).rgb;
    }
    return out;
}

// --- La lumière de ce qu'un rayon a touché ----------------------------------------------------

fn lamp_on(i: u32, at: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let light = frame.light_position[i];
    let gap = light.xyz - at;
    let far = length(gap);
    if (far >= light.w) { return vec3<f32>(0.0); }
    let falloff = 1.0 - (far / light.w) * (far / light.w);
    let lambert = clamp((dot(n, gap) / max(far, 0.001) + 0.2) / 1.2, 0.0, 1.0);
    return frame.light_color[i].rgb * (pow(falloff, frame.light_color[i].w) * lambert);
}

// Toutes les lampes éclairent, une seule paie son rayon : la plus forte d'ordinaire l'emporte. Le
// tirage la compense, si bien que la moyenne reste celle de toutes les ombres.
fn lamps_on(at: vec3<f32>, n: vec3<f32>, dice: f32) -> vec3<f32> {
    let count = u32(frame.light_count.x);
    var total = 0.0;
    for (var i = 0u; i < count; i++) { total += dot(lamp_on(i, at, n), vec3<f32>(0.3333)); }
    if (total < 0.002) { return vec3<f32>(0.0); }
    var left = dice * total;
    for (var i = 0u; i < count; i++) {
        let light = lamp_on(i, at, n);
        let weight = dot(light, vec3<f32>(0.3333));
        left -= weight;
        if (weight > 0.0 && (left <= 0.0 || i + 1u == count)) {
            return light * (total / weight * lamp_ray(frame.light_position[i].xyz, at, n, 0.0));
        }
    }
    return vec3<f32>(0.0);
}

// Pour un miroir, le tirage se verrait : chaque lampe qui compte y a son rayon.
fn all_lamps_on(at: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let count = u32(frame.light_count.x);
    var sum = vec3<f32>(0.0);
    var spent = 0u;
    for (var i = 0u; i < count; i++) {
        let light = lamp_on(i, at, n);
        let weight = dot(light, vec3<f32>(0.3333));
        if (weight < 0.004) { continue; }
        if (weight > 0.03 && spent < 4u) {
            spent += 1u;
            sum += light * lamp_ray(frame.light_position[i].xyz, at, n, 0.0);
        } else {
            sum += light;
        }
    }
    return sum;
}

fn star_on(at: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let power = max(dot(n, frame.sun_direction.xyz), 0.0) * frame.sun_direction.w
              + max(dot(n, frame.moon.xyz), 0.0) * frame.sunlight.w;
    if (power <= 0.0 || frame.haze.w < 0.5) { return vec3<f32>(0.0); }
    var seen = cloud_shade(at);
    if (frame.shadow_light.w > 0.0) {
        let start = at + n * 1.0;
        seen *= 1.0 - frame.shadow_light.w * select(0.0, 1.0, blocked(start, frame.shadow_light.xyz, 0.0, SUN_REACH, SOLIDS | PLANTS));
    }
    return frame.sunlight.rgb * (power * SUN_GAIN * seen);
}

// Le ciel sans ses voiles peints, tel que le reflètent l'eau et les vernis.
fn open_sky(way: vec3<f32>) -> vec3<f32> {
    return clouds_mirrored(mix(frame.horizon.rgb, frame.sky_upper.rgb, smoothstep(0.0, 0.6, way.z)), way);
}

// Ce que l'œil verrait dans cette direction, ou `room` si le rayon se perd.
fn seen_along(start: vec3<f32>, way: vec3<f32>, spread: f32, room: vec3<f32>) -> vec4<f32> {
    let strike = sent(start, way, 0.0, MIRROR_REACH, spread);
    if (strike.far < 0.0) { return vec4<f32>(room, MIRROR_REACH); }
    let n = strike.normal;
    let around = received(around_at(strike.place, n), n);
    var color = strike.color * (around + star_on(strike.place, n) + tempered(all_lamps_on(strike.place, n))) + strike.glow;
    // La même brume que devant l'œil, sans ses bancs.
    let away = distance(strike.place, frame.camera_pos.xyz);
    let travelled = clamp((away - frame.fog_params.x) / max(frame.fog_params.y - frame.fog_params.x, 1.0), 0.0, 1.0);
    let density = clamp(pow(travelled, frame.fog_color.w) * frame.fog_params.z, 0.0, 1.0);
    let far_air = frame.haze.w * smoothstep(4096.0, 16384.0, away);
    color = mix(color, mix(frame.fog_color.rgb, distant_air(), far_air), density);
    return vec4<f32>(color, strike.far);
}

// Le reflet d'une matière plus ou moins polie. Un seul rayon, celui du miroir : la rugosité ne le
// disperse pas, elle rend la main à la lumière moyenne des lieux à mesure que ce qu'il a touché
// s'éloigne. Un pied de table reste net dans le parquet, le plafond s'y fond.
fn polished(world: vec3<f32>, n: vec3<f32>, way: vec3<f32>, rough: f32, dull: vec3<f32>) -> vec3<f32> {
    let polish = 1.0 - smoothstep(0.34, MIRROR_ROUGHEST, rough);
    if (polish <= 0.0) { return dull; }
    let empty = select(dull, open_sky(way), frame.haze.w > 0.5);
    let seen = seen_along(lifted(world, n, way), way, 0.002 + 0.25 * rough * rough, empty);
    let blur = rough * rough * seen.w;
    return mix(dull, seen.rgb, polish / (1.0 + blur * blur * 0.0004));
}
