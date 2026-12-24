// La lumière indirecte par pixel. Voir `gather.rs`. Précédé de l'uniforme, du prélude plein écran, de
// la lecture des sondes et de `trace.wgsl`.
//
// Le résultat n'est pas une couleur mais un **rapport** : ce que les rayons ont trouvé, divisé par ce
// que les sondes annonçaient au même endroit. La composition en multiplie la part d'ambiance de
// chaque pixel. La texture des surfaces n'y passe donc pas, et le flou ne peut pas l'abîmer.

@group(1) @binding(0) var t_depth: texture_depth_2d;
@group(1) @binding(1) var t_surface: texture_2d<f32>;
@group(1) @binding(2) var s_diffuse: sampler;
@group(1) @binding(3) var t_light: texture_2d<f32>;
@group(1) @binding(4) var t_past: texture_2d<f32>;
@group(1) @binding(5) var t_past_place: texture_2d<f32>;

const NEUTRAL: vec4<f32> = vec4<f32>(1.0, 1.0, 1.0, 0.0);

// Le pixel de l'image entière que représente celui-ci : l'un des quatre, à tour de rôle.
fn whole(coord: vec2<i32>) -> vec2<i32> {
    let turn = u32(frame.materials.w) & 3u;
    let step = vec2<i32>(i32((turn ^ (turn >> 1u)) & 1u), i32(turn >> 1u));
    return min(coord * 2 + step, vec2<i32>(textureDimensions(t_depth)) - 1);
}

fn place_at(pixel: vec2<i32>, raw: f32) -> vec3<f32> {
    let uv = (vec2<f32>(pixel) + 0.5) / vec2<f32>(textureDimensions(t_depth)) - frame.temporal.xy * vec2<f32>(0.5, -0.5);
    return view_ray(uv) * linear_depth(raw);
}

// La normale de la géométrie, prise sur les voisins les plus proches en profondeur : celle du relief
// enverrait des rayons à travers la surface.
fn facet(pixel: vec2<i32>, here: vec3<f32>, z: f32, wanted: vec3<f32>) -> vec3<f32> {
    let last = vec2<i32>(textureDimensions(t_depth)) - 1;
    var side: array<vec3<f32>, 2>;
    for (var axis = 0; axis < 2; axis++) {
        let step = select(vec2<i32>(0, 1), vec2<i32>(1, 0), axis == 0);
        let a = clamp(pixel + step, vec2<i32>(0), last);
        let b = clamp(pixel - step, vec2<i32>(0), last);
        let ra = textureLoad(t_depth, a, 0);
        let rb = textureLoad(t_depth, b, 0);
        if (abs(linear_depth(ra) - z) < abs(linear_depth(rb) - z)) { side[axis] = place_at(a, ra) - here; }
        else { side[axis] = here - place_at(b, rb); }
    }
    let n = cross(side[0], side[1]);
    let square = dot(n, n);
    if (square < 1e-12) { return wanted; }
    let unit = n * inverseSqrt(square);
    return select(unit, -unit, dot(unit, here) > 0.0);
}

// Ce qu'un rayon perdu rapporte : le calcul de `Light::beyond`, dans `bounce.rs`.
fn beyond(way: vec3<f32>) -> vec3<f32> {
    let sky = frame.ambient.rgb;
    if (frame.haze.w < 0.5) { return sky * INDOORS; }
    if (way.z >= 0.0) {
        let west = normalize(frame.sun_direction.xy + vec2<f32>(1e-5, 0.0));
        let toward = max(dot(way.xy, west), 0.0);
        let glow = frame.dusk.rgb * (GLOW * dot(sky, vec3<f32>(0.2126, 0.7152, 0.0722)));
        return sky * (0.8 + 0.3 * way.z) + glow * (toward * toward * exp(-4.0 * way.z));
    }
    let power = max(frame.sun_direction.z * frame.sun_direction.w, frame.moon.z * frame.sunlight.w);
    return vec3<f32>(0.20, 0.155, 0.105) * GENEROUS * (sky + frame.sunlight.rgb * (SUN_GAIN * 0.8 * max(power, 0.0)));
}

// Ce que renvoie la surface touchée : le calcul de `Light::leaving`.
fn leaving(strike: Strike) -> vec3<f32> {
    let n = strike.normal;
    var light = received(around_at(strike.place, n), n) + star_on(strike.place, n)
              + tempered(lamps_on(strike.place, n, roll().x));
    if (frame.phase.z > 0.0) {
        let facing = dot(n, frame.panes[1].xyz);
        if (facing > 0.0) { light += frame.panes[0].rgb * (facing * window_sun(strike.place + n * 2.0)); }
    }
    let open = frame.haze.w > 0.5;
    let near = select(0.65 + 0.35 * min(strike.far / 220.0, 1.0), 1.0, open);
    let kept = select(INDOORS, EVERYWHERE, open) * near;
    return frame.ambient.rgb * kept + min(strike.color * GENEROUS, vec3<f32>(0.75)) * light + min(strike.glow, vec3<f32>(4.0));
}

@fragment
fn fs_gather(in: VertexOutput) -> @location(0) vec4<f32> {
    let pixel = whole(vec2<i32>(in.clip_position.xy));
    let raw = textureLoad(t_depth, pixel, 0);
    let surface = textureLoad(t_surface, pixel, 0);
    // Le ciel, les flammes, l'eau : rien n'y attend d'ambiance.
    if (raw >= 1.0 || surface.a <= 0.0) { return NEUTRAL; }
    seed_rays(in.clip_position.xy);
    let z = linear_depth(raw);
    let here = place_at(pixel, raw);
    let world = here + frame.camera_pos.xyz;
    let n = unfold_normal(surface.xy);
    let flat = facet(pixel, here, z, n);
    let axes = across(n);
    let start = world + flat * (0.4 + z * 0.0015);
    var sum = vec3<f32>(0.0);
    let rays = select(3, 1, frame.temporal.w > 0.0);
    for (var i = 0; i < rays; i++) {
        let u = roll();
        let d = on_disk(u);
        var way = axes * d + n * sqrt(max(1.0 - u.x, 0.0));
        // Le relief penche parfois un rayon sous sa propre surface : il repart de l'autre côté.
        let under = dot(way, flat);
        if (under < 0.02) { way += flat * (0.04 - 2.0 * min(under, 0.0)); }
        way = normalize(way);
        let strike = sent(start, way, 0.0, GATHER_REACH, 0.12);
        var light: vec3<f32>;
        if (strike.far < 0.0) { light = beyond(way); } else { light = leaving(strike); }
        sum += light;
    }
    let told = max(received(around_at(world, flat), n), vec3<f32>(0.0005));
    return vec4<f32>(min(sum / f32(rays) / told, vec3<f32>(6.0)), 1.0);
}

// --- L'accumulation --------------------------------------------------------------------------

struct Kept {
    @location(0) light: vec4<f32>, // w = images accumulées
    @location(1) place: vec4<f32>, // distance à l'œil, normale repliée, distance le long de l'axe de vue
};

@fragment
fn fs_remember(in: VertexOutput) -> Kept {
    let coord = vec2<i32>(in.clip_position.xy);
    let pixel = whole(coord);
    let raw = textureLoad(t_depth, pixel, 0);
    let surface = textureLoad(t_surface, pixel, 0);
    let fresh = textureLoad(t_light, coord, 0);
    if (raw >= 1.0 || fresh.a <= 0.0) { return Kept(NEUTRAL, vec4<f32>(-1.0, 0.0, 0.0, 0.0)); }
    let here = place_at(pixel, raw);
    let n = unfold_normal(surface.xy);
    let mark = vec4<f32>(length(here), surface.xy, linear_depth(raw));
    if (frame.temporal.w < 2.0) { return Kept(vec4<f32>(fresh.rgb, 1.0), mark); }

    let before = frame.past * vec4<f32>(here, 1.0);
    if (before.w <= 0.0) { return Kept(vec4<f32>(fresh.rgb, 1.0), mark); }
    let size = vec2<f32>(textureDimensions(t_past));
    let at = (before.xy / before.w * vec2<f32>(0.5, -0.5) + 0.5) * size - 0.5;
    let base = vec2<i32>(floor(at));
    let f = at - floor(at);
    var old = vec4<f32>(0.0);
    var weight = 0.0;
    for (var k = 0; k < 4; k++) {
        let step = vec2<i32>(k & 1, k >> 1u);
        let q = base + step;
        if (any(q < vec2<i32>(0)) || any(q >= vec2<i32>(size))) { continue; }
        let there = textureLoad(t_past_place, q, 0);
        if (there.x <= 0.0 || abs(there.w - before.w) > 0.04 * before.w + 1.0) { continue; }
        if (dot(unfold_normal(there.yz), n) < 0.7) { continue; }
        let w2 = mix(1.0 - f, f, vec2<f32>(step));
        let w = w2.x * w2.y + 0.001;
        old += textureLoad(t_past, q, 0) * w;
        weight += w;
    }
    if (weight < 0.01) { return Kept(vec4<f32>(fresh.rgb, 1.0), mark); }
    old /= weight;
    let seen = min(old.a + 1.0, GATHER_MEMORY);
    // Un éclat isolé pèse d'abord peu : sans ce plafond il laisserait une tache pendant une seconde.
    let bound = max(old.rgb * 4.0, vec3<f32>(2.0));
    return Kept(vec4<f32>(mix(old.rgb, min(fresh.rgb, bound), 1.0 / seen), seen), mark);
}

// --- Le flou ---------------------------------------------------------------------------------

// Un filtre à trous : cinq prises par axe, dont l'écart double à chaque passage. Ni la profondeur ni la
// normale ne se franchissent.
fn sweep(coord: vec2<i32>, reach: i32) -> vec4<f32> {
    let center = textureLoad(t_light, coord, 0);
    let mark = textureLoad(t_past_place, coord, 0);
    if (mark.x <= 0.0) { return center; }
    let n = unfold_normal(mark.yz);
    let size = vec2<i32>(textureDimensions(t_light));
    let uv = (vec2<f32>(coord) + 0.5) / vec2<f32>(size);
    let here = normalize(view_ray(uv)) * mark.x;
    // Un pixel qui a déjà beaucoup vu n'a presque plus besoin de ses voisins.
    let wide = mix(1.0, 0.45, clamp((center.a - 4.0) / 24.0, 0.0, 1.0));
    var sum = center.rgb;
    var weight = 1.0;
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            if (x == 0 && y == 0) { continue; }
            let q = coord + vec2<i32>(x, y) * reach;
            if (any(q < vec2<i32>(0)) || any(q >= size)) { continue; }
            let there = textureLoad(t_past_place, q, 0);
            if (there.x <= 0.0) { continue; }
            let point = normalize(view_ray((vec2<f32>(q) + 0.5) / vec2<f32>(size))) * there.x;
            let off = abs(dot(point - here, n)) / (0.6 + mark.x * 0.006);
            let turn = max(dot(unfold_normal(there.yz), n), 0.0);
            let d2 = f32(x * x + y * y);
            let w = exp(-d2 * 0.28 / wide - off) * pow(turn, 24.0);
            sum += textureLoad(t_light, q, 0).rgb * w;
            weight += w;
        }
    }
    return vec4<f32>(sum / weight, center.a);
}

@fragment
fn fs_blur1(in: VertexOutput) -> @location(0) vec4<f32> { return sweep(vec2<i32>(in.clip_position.xy), 1); }
@fragment
fn fs_blur2(in: VertexOutput) -> @location(0) vec4<f32> { return sweep(vec2<i32>(in.clip_position.xy), 2); }
@fragment
fn fs_blur4(in: VertexOutput) -> @location(0) vec4<f32> { return sweep(vec2<i32>(in.clip_position.xy), 4); }
