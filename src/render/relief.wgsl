
@group(1) @binding(7) var t_depth: texture_2d<f32>;

/// Ce que le creux change à un point de la surface.
struct Relief {
    // La texture vue à travers le creux
    uv: vec2<f32>,
    // Part de l'astre qu'un bord voisin laisse passer, et ouverture vers le ciel
    sun: f32,
    open: f32,
};

/// Les trois variantes que `sample_ground` mélange à cet endroit, et leur poids.
struct GroundMix {
    basis: array<mat2x2<f32>, 3>,
    shift: array<vec2<f32>, 3>,
    weight: vec3<f32>,
};

fn ground_mix(uv: vec2<f32>) -> GroundMix {
    let grid = vec2<f32>(uv.x - 0.57735027 * uv.y, 1.15470054 * uv.y) * 1.11;
    let f = fract(grid);
    let upper = f.x + f.y > 1.0;
    let origin = floor(grid) + select(vec2<f32>(0.0), vec2<f32>(1.0), upper);
    let dir = select(1.0, -1.0, upper);
    let pair = select(f, 1.0 - f, upper);
    let bary = vec3<f32>(max(0.0, 1.0 - pair.x - pair.y), pair);
    var cells = array<vec2<f32>, 3>(origin, origin + vec2<f32>(dir, 0.0), origin + vec2<f32>(0.0, dir));
    var out: GroundMix;
    for (var i = 0; i < 3; i++) {
        let seed = ground_random(cells[i]);
        let angle = seed.z * 6.2831853;
        let axis = vec2<f32>(cos(angle), sin(angle));
        out.basis[i] = mat2x2<f32>(axis, vec2<f32>(-axis.y, axis.x)) * (0.85 + 0.30 * seed.x);
        out.shift[i] = seed.xy;
    }
    out.weight = bary * bary / dot(bary, bary);
    return out;
}

fn depth_at(uv: vec2<f32>, lod: f32, ground: bool, blend: ptr<function, GroundMix>) -> f32 {
    if (!ground) { return textureSampleLevel(t_depth, s_normal, uv, lod).r; }
    var depth = 0.0;
    for (var i = 0; i < 3; i++) {
        let w = (*blend).weight[i];
        if (w > 0.02) { depth += w * textureSampleLevel(t_depth, s_normal, (*blend).basis[i] * uv + (*blend).shift[i], lod).r; }
    }
    return depth;
}

/// Suit le regard dans le creux de la texture, jusqu'au fond qu'il rencontre.
fn relief_at(uv: vec2<f32>, ux: vec2<f32>, uy: vec2<f32>, world: vec3<f32>, px: vec3<f32>, py: vec3<f32>,
             normal: vec3<f32>, ground: bool) -> Relief {
    var out = Relief(uv, 1.0, 1.0);
    let way = world - frame.camera_pos.xyz;
    let dist = length(way);
    let fade = frame.relief.x * (1.0 - smoothstep(RELIEF_RANGE * 0.45, RELIEF_RANGE, dist));
    let size = textureDimensions(t_depth, 0);
    if (fade <= 0.0 || size.x <= 1u) { return out; }
    let ray = way / max(dist, 1.0);
    let n = select(normal, -normal, dot(normal, ray) > 0.0);
    let a = cross(py, n);
    let b = cross(n, px);
    let det = dot(px, a);
    if (abs(det) < 1e-12) { return out; }
    let gu = (a * ux.x + b * uy.x) / det;
    let gv = (a * ux.y + b * uy.y) / det;
    let tight = sqrt(min(dot(gu, gu), dot(gv, gv)));
    if (tight <= 1e-7) { return out; }
    // La profondeur que dit la texture, sans dépasser ce qu'une surface plate peut faire croire.
    let deep = min(RELIEF_DEEP / tight, RELIEF_MOST) * fade;
    let facing = max(-dot(ray, n), 0.36);
    let across = (ray - n * dot(ray, n)) * (deep / facing);
    let slide = vec2<f32>(dot(gu, across), dot(gv, across));
    let lod = max(log2(max(length(ux), length(uy)) * f32(max(size.x, size.y))), 0.0);
    var blend: GroundMix;
    if (ground) { blend = ground_mix(uv); }

    let steps = i32(mix(20.0, 9.0, facing));
    let part = 1.0 / f32(steps);
    var above = 0.0;
    var under = depth_at(uv, lod, ground, &blend);
    var at = 0.0;
    var before = under;
    for (var i = 0; i < steps && under > at; i++) {
        above = at;
        before = under;
        at += part;
        under = depth_at(uv + slide * at, lod, ground, &blend);
    }
    if (at > 0.0) {
        // Entre le dernier point au-dessus du fond et le premier dessous, la corde suffit.
        let gap = before - above;
        at = above + part * clamp(gap / max(gap + at - under, 1e-4), 0.0, 1.0);
    }
    out.uv = uv + slide * at;
    // Ce qui est au fond d'un creux voit moins de ciel.
    out.open = 1.0 - 0.42 * fade * smoothstep(0.08, 0.9, at) * min(deep / 3.0, 1.0);

    let star = frame.shadow_light.xyz;
    let rise = dot(star, n);
    if (rise > 0.02 && at > 0.04 && dist < 0.6 * RELIEF_RANGE) {
        let climb = (star - n * rise) * (deep * at / max(rise, 0.2));
        let toward = vec2<f32>(dot(gu, climb), dot(gv, climb));
        var hidden = 0.0;
        for (var i = 1; i <= 6; i++) {
            let t = (f32(i) - 0.4) / 6.0;
            hidden = max(hidden, at * (1.0 - t) - depth_at(out.uv + toward * t, lod, ground, &blend));
        }
        out.sun = 1.0 - 0.85 * fade * smoothstep(0.02, 0.16, hidden);
    }
    return out;
}
