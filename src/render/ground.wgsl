// Pavage triangulaire en UV monde. Une variante est attachée à chaque
// sommet du réseau, partagée par les triangles qui s'y rejoignent.
struct GroundSample {
    color: vec4<f32>,
    slope: vec3<f32>,
};

fn ground_random(cell: vec2<f32>) -> vec3<f32> {
    var p = fract(cell.xyx * vec3<f32>(0.1031, 0.1030, 0.0973));
    p += dot(p, p.yzx + 33.33);
    return fract((p.xxy + p.yzz) * p.zyx);
}

fn ground_tap(uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, cell: vec2<f32>, detail: bool) -> GroundSample {
    let seed = ground_random(cell);
    let angle = seed.z * 6.2831853;
    let axis = vec2<f32>(cos(angle), sin(angle));
    let rot = mat2x2<f32>(axis, vec2<f32>(-axis.y, axis.x));
    let basis = rot * (0.85 + 0.30 * seed.x);
    let p = basis * uv + seed.xy;
    let gx = basis * dx;
    let gy = basis * dy;
    let albedo = textureSampleGrad(t_diffuse, s_diffuse, p, gx, gy);
    var slope = vec3<f32>(0.0, 0.0, 1.0);
    if (detail) {
        let local = textureSampleGrad(t_normal, s_normal, p, gx, gy).xyz * 2.0 - 1.0;
        // Ramener chaque pente dans le même repère avant le mélange.
        slope = vec3<f32>(transpose(rot) * local.xy, local.z);
    }
    return GroundSample(albedo, slope);
}

fn sample_ground(uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, detail: bool) -> GroundSample {
    let grid = vec2<f32>(uv.x - 0.57735027 * uv.y, 1.15470054 * uv.y) * 1.11;
    let f = fract(grid);
    let upper = f.x + f.y > 1.0;
    let origin = floor(grid) + select(vec2<f32>(0.0), vec2<f32>(1.0), upper);
    let dir = select(1.0, -1.0, upper);
    let pair = select(f, 1.0 - f, upper);
    let bary = vec3<f32>(max(0.0, 1.0 - pair.x - pair.y), pair);
    let a = ground_tap(uv, dx, dy, origin, detail);
    let b = ground_tap(uv, dx, dy, origin + vec2<f32>(dir, 0.0), detail);
    let c = ground_tap(uv, dx, dy, origin + vec2<f32>(0.0, dir), detail);

    // Les poids s'annulent avec une pente nulle aux arêtes. Un peu de
    // contraste local conserve les grains quand deux textures se croisent.
    let luma = vec3<f32>(luminance(a.color.rgb), luminance(b.color.rgb), luminance(c.color.rgb));
    let contrast = abs(luma - vec3<f32>(dot(luma, bary)));
    let weights = bary * bary * (1.0 + 1.6 * contrast);
    let w = weights / dot(weights, vec3<f32>(1.0));
    let diffuse = a.color * w.x + b.color * w.y + c.color * w.z;
    let slope = a.slope * w.x + b.slope * w.y + c.slope * w.z;
    let broad = value_noise(uv * 0.089) - 0.5;
    let fine = value_noise(vec2<f32>(uv.x + uv.y, uv.y - uv.x) * 0.184 + 17.0) - 0.5;
    let tint = vec3<f32>(1.0 + 0.16 * fine) + vec3<f32>(0.28, 0.23, 0.16) * broad;
    return GroundSample(vec4<f32>(diffuse.rgb * tint, diffuse.a), slope);
}

fn ground_sum(mask: u32, parts: vec4<f32>) -> f32 {
    let bits = vec4<u32>(mask) & vec4<u32>(1u, 2u, 4u, 8u);
    return dot(parts, select(vec4<f32>(0.0), vec4<f32>(1.0), bits != vec4<u32>(0u)));
}

fn ground_weight(xy: vec2<f32>, masks: vec2<f32>) -> f32 {
    // Une bande de 2 x 128 unités par côté. Le déplacement reste borné
    // pour que le poids s'annule avant le bord extérieur du maillage.
    let d = xy - round(xy / 2048.0) * 2048.0;
    let p = xy / 190.0;
    let warp = vec2<f32>(value_noise(p), value_noise(p + 71.0)) - 0.5;
    let grain = value_noise(xy / 39.0) - 0.5;
    let t = smoothstep(vec2<f32>(-158.0), vec2<f32>(158.0), d + warp * 146.0 + grain * 46.0);
    let weights = vec4<f32>(1.0 - t.x, t.x, 1.0 - t.x, t.x)
                * vec4<f32>(1.0 - t.y, 1.0 - t.y, t.y, t.y);
    let ids = vec2<u32>(round(masks * 255.0));
    let part = ground_sum(ids.x, weights);
    return part / max(part + ground_sum(ids.y, weights), 1e-6);
}
