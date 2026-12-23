// Lecture des sondes de lumière indirecte. Voir `bounce.rs`.
@group(0) @binding(4) var t_probes: texture_3d<f32>;

// Ce qui arrive en un point, de tous côtés : la moyenne, et ses penchants vers x, y et z.
struct Around {
    // w = part du ciel visible
    mean: vec4<f32>,
    x: vec3<f32>,
    y: vec3<f32>,
    z: vec3<f32>,
};

// L'ambiance du jeu, sous la même forme : un ciel au-dessus, un rebond de brume au-dessous.
fn plain_around() -> Around {
    let sky = frame.ambient.rgb;
    let fog = frame.fog_color.rgb;
    // L'intégrale de `Light::beyond` pour la lueur du couchant : voir GLOW dans `night.rs`.
    let glow = frame.dusk.rgb * (GLOW * dot(sky, vec3<f32>(0.2126, 0.7152, 0.0722)));
    let west = normalize(frame.sun_direction.xy + vec2<f32>(1e-5, 0.0)) * 0.0227;
    return Around(vec4<f32>(sky * 0.775 + fog * 0.125 + glow * 0.0278, 1.0), glow * west.x, glow * west.y,
                  sky * 0.1125 - fog * 0.0625 + glow * 0.0054);
}

fn blend_around(a: Around, b: Around, t: f32) -> Around {
    return Around(mix(a.mean, b.mean, t), mix(a.x, b.x, t), mix(a.y, b.y, t), mix(a.z, b.z, t));
}

fn read_probes(cell: vec3<f32>, level: f32) -> Around {
    // On reste entre les centres des sondes du bord : les composantes voisines ne bavent pas.
    let p = clamp(cell, vec3<f32>(0.0), PROBE_GRID - 1.0) + 0.5;
    let at = vec3<f32>(p.x / PROBE_GRID.x * 0.25, p.y / PROBE_GRID.y, (p.z / PROBE_GRID.z + level) * 0.5);
    return Around(
        textureSampleLevel(t_probes, s_diffuse, at, 0.0),
        textureSampleLevel(t_probes, s_diffuse, at + vec3<f32>(0.25, 0.0, 0.0), 0.0).rgb,
        textureSampleLevel(t_probes, s_diffuse, at + vec3<f32>(0.50, 0.0, 0.0), 0.0).rgb,
        textureSampleLevel(t_probes, s_diffuse, at + vec3<f32>(0.75, 0.0, 0.0), 0.0).rgb,
    );
}

// Le poids d'une grille : entier au cœur, nul au bord, en deux sondes.
fn probe_hold(cell: vec3<f32>) -> f32 {
    let edge = min(cell, PROBE_GRID - 1.0 - cell);
    return clamp(min(edge.x, min(edge.y, edge.z)) * 0.5, 0.0, 1.0);
}

fn around_at(world: vec3<f32>, geometric: vec3<f32>) -> Around {
    if (frame.probes[2].x == 0.0) { return plain_around(); }
    // Décalée vers l'extérieur, la lecture ne prend pas la sonde de l'autre côté du mur.
    let fine = (world - frame.probes[0].xyz) / frame.probes[0].w + geometric * 0.4;
    let hold = probe_hold(fine);
    if (hold >= 1.0) { return read_probes(fine, 0.0); }
    let wide = (world - frame.probes[1].xyz) / frame.probes[1].w + geometric * 0.4;
    var out = plain_around();
    let far = probe_hold(wide);
    if (far > 0.0) { out = blend_around(out, read_probes(wide, 1.0), far); }
    if (hold > 0.0) { out = blend_around(out, read_probes(fine, 0.0), hold); }
    return out;
}

// L'éclairement d'une surface tournée vers `n`.
fn received(a: Around, n: vec3<f32>) -> vec3<f32> {
    return max(a.mean.rgb + 2.0 * (a.x * n.x + a.y * n.y + a.z * n.z), a.mean.rgb * 0.15);
}
