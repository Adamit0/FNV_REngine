// Le drapeau 7 identifie la peau opaque. Le 8 indique les UV de HeadHuman.
// Le reste de l'entier est propre à l'instance, voir skin::Complexion.
@group(0) @binding(1) var skin_profile: texture_2d<f32>;

struct Skin {
    albedo: vec3<f32>,
    // Zéro désactive entièrement la réponse cutanée pour les autres matériaux.
    quality: f32,
    curve: f32,
    moisture: f32,
    transmission: f32,
    scatter: f32,
}

fn zone(uv: vec2<f32>, center: vec2<f32>, radius: vec2<f32>) -> f32 {
    let v = (uv - center) / radius;
    return exp(-dot(v, v));
}

fn skin_material(flags: u32, uv: vec2<f32>, base: vec3<f32>, distance: f32,
                 curvature: f32, gloss: f32) -> Skin {
    var s = Skin(base, 0.0, 0.0, 0.0, 0.0, 0.0);
    if ((flags & 128u) == 0u || frame.light_count.w < 1.0) {
        return s;
    }
    let close = 1.0 - smoothstep(160.0, 640.0, distance);
    s.quality = select(1.0, frame.light_count.w, close > 0.0);
    let loss = f32((flags >> 9u) & 255u) / 255.0;
    let blood = select(1.0 - loss, frame.camera_forward.w, frame.camera_forward.w >= 0.0);
    let effort = f32((flags >> 17u) & 127u) / 127.0;
    let dry = f32((flags >> 24u) & 15u) / 15.0;
    let rads = f32(flags >> 28u) / 15.0;

    // Même base sur le cou et les mains. Les accents suivent les UV de la tête
    // déformée, indépendamment de la pose, des expressions et de la caméra.
    var flush = 0.0;
    var thin = 0.0;
    var oil = 0.0;
    if ((flags & 256u) != 0u && close > 0.0) {
        let q = vec2<f32>(abs(uv.x - 0.5), uv.y);
        let cheek = zone(q, vec2<f32>(0.14, 0.47), vec2<f32>(0.084, 0.070));
        let nose = zone(q, vec2<f32>(0.0, 0.455), vec2<f32>(0.052, 0.051));
        let lips = zone(q, vec2<f32>(0.0, 0.57), vec2<f32>(0.088, 0.028));
        let ears = zone(q, vec2<f32>(0.37, 0.485), vec2<f32>(0.061, 0.105));
        flush = close * min(1.0, cheek + lips + ears + 0.58 * nose);
        thin = close * min(1.0, ears + 0.24 * nose);
        oil = close * (nose + 0.5 * zone(q, vec2<f32>(0.0, 0.26), vec2<f32>(0.14, 0.08)));
    }

    // FaceGen contient déjà la pigmentation au repos. Appliquer seulement
    // l'écart d'absorption, en lumière linéaire. Les tons foncés diffusent moins.
    let tone = smoothstep(0.018, 0.42, luminance(base));
    let perfusion = blood * (1.0 + 0.19 * flush + effort * (0.18 + 0.29 * flush));
    let delta = (perfusion - 1.0) * (0.54 + 0.46 * tone);
    let absorption = exp(vec3<f32>(0.14, -0.29, -0.37) * delta);
    let pale = mix(base, vec3<f32>(luminance(base)), (1.0 - blood) * 0.32);
    let stress = smoothstep(0.35, 1.0, rads);
    s.albedo = pale * absorption * (vec3<f32>(1.0) - stress * vec3<f32>(0.09, 0.03, 0.12));
    s.curve = clamp(0.32 + curvature * 0.75 + thin * 0.28, 0.0, 1.0);
    s.moisture = clamp(0.23 + 0.24 * oil + 0.29 * effort + 4.0 * gloss - 0.18 * dry, 0.04, 0.96);
    s.scatter = close * (0.54 + 0.39 * tone) * (1.0 - dry * 0.23);
    s.transmission = thin * (0.12 + 0.88 * blood) * s.scatter;
    return s;
}

fn skin_diffuse(s: Skin, cosine: f32, lambert: f32, back: f32) -> vec3<f32> {
    if (s.quality == 0.0) { return vec3<f32>(lambert); }
    // Approximation à faible coût et à distance. Le rouge franchit plus
    // largement le passage à l'ombre. La lumière reçue reste celle de la source.
    let wrap = vec3<f32>(0.36, 0.22, 0.17);
    var profile = max(vec3<f32>(cosine) + wrap, vec3<f32>(0.0)) / (1.0 + wrap);
    if (s.quality >= 2.0) {
        let size = vec2<f32>(textureDimensions(skin_profile, 0));
        let p = vec2<f32>(cosine * 0.5 + 0.5, s.curve);
        let uv = (clamp(p, vec2<f32>(0.0), vec2<f32>(1.0)) * (size - 1.0) + 0.5) / size;
        let table = textureSampleLevel(skin_profile, s_diffuse, uv, 0.0).rgb;
        profile = mix(profile, table, 0.84 * s.scatter);
    }
    let through = s.transmission * max(-cosine, 0.0) * (0.3 + 0.7 * back * back);
    return mix(vec3<f32>(lambert), profile, s.scatter)
         + vec3<f32>(0.64, 0.105, 0.049) * through;
}

// Deux lobes de surface, indépendants du pigment. La normale détaillée
// conserve les petits reliefs sur les zones brillantes.
fn skin_highlight(s: Skin, n: vec3<f32>, eye: vec3<f32>, light: vec3<f32>) -> f32 {
    let h = eye + light;
    let nh = clamp(dot(n, h) * inverseSqrt(max(dot(h, h), 1e-10)), 0.0, 1.0);
    let rim = pow(1.0 - clamp(dot(eye, n), 0.0, 1.0), 5.0);
    let peaks = 0.024 * pow(nh, 15.0) + (0.018 + 0.10 * s.moisture) * pow(nh, 96.0);
    return (0.45 + s.moisture) * peaks * (1.0 + 1.4 * rim) * max(dot(n, light), 0.0);
}
