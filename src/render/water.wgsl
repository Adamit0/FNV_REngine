// Seconde partie de la scène, entre opaques et transparences.
// Seule la couleur a été copiée. La profondeur reste attachée en lecture seule.
@group(3) @binding(0) var water_depth: texture_depth_2d;
@group(3) @binding(1) var water_scene: texture_2d<f32>;

struct WaterVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) pos: vec3<f32>,
    @location(1) @interpolate(flat) shallow: vec4<f32>,
    @location(2) @interpolate(flat) deep: vec4<f32>,
    @location(3) @interpolate(flat) reflection: vec4<f32>,
    @location(4) @interpolate(flat) optics: vec4<f32>,
    @location(5) @interpolate(flat) ripple: vec4<f32>,
};

@vertex
fn vs_water(v: VertexInput, i: InstanceInput) -> WaterVertex {
    let model = mat4x4<f32>(i.model_matrix_0, i.model_matrix_1, i.model_matrix_2, i.model_matrix_3);
    let pos = model * vec4<f32>(v.position, 1.0);
    var out: WaterVertex;
    out.pos = pos.xyz;
    out.clip = frame.view_proj * pos;
    out.shallow = v.color;
    out.deep = i.tint;
    out.reflection = vec4<f32>(v.normal, v.uv.x);
    out.optics = i.uv_matrix; // début, absorption, exposant solaire, distorsion
    out.ripple = vec4<f32>(i.uv_offset, i.emissive, i.alpha_threshold * (2.0 * v.uv.y - 1.0));
    return out;
}

fn water_z(pixel: vec2<i32>) -> f32 {
    let nf = frame.view_params.xy;
    return nf.x * nf.y / (nf.y - textureLoad(water_depth, pixel, 0) * (nf.y - nf.x));
}

fn water_uv(clip: vec4<f32>) -> vec2<f32> {
    return clip.xy / max(clip.w, 0.001) * vec2<f32>(0.5, -0.5) + 0.5;
}

// En dehors du champ, le dégradé météo prend le relais du ciel réellement dessiné.
fn mirror(pos: vec3<f32>, ray: vec3<f32>, size: vec2<f32>, z: f32, trace: bool) -> vec3<f32> {
    let direction = frame.view_proj * vec4<f32>(ray, 0.0);
    let altitude = smoothstep(0.0, 0.8, ray.z);
    let below = pos.z > frame.camera_pos.z;
    let haze = mix(frame.horizon.rgb * 0.42, frame.sky_upper.rgb, altitude);
    var sky = select(haze, frame.ambient.rgb * vec3<f32>(0.18, 0.36, 0.32), below);
    if (direction.w <= 0.001) { return sky; }
    let at = water_uv(direction);
    if (all(at > vec2<f32>(0.0)) && all(at < vec2<f32>(1.0))) {
        let pixel = vec2<i32>(at * size);
        let backdrop = min(textureLoad(water_scene, pixel, 0).rgb, vec3<f32>(2.0));
        let margin = min(at, vec2<f32>(1.0) - at);
        let fade = smoothstep(0.0, 0.12, min(margin.x, margin.y));
        let visible_sky = textureLoad(water_depth, pixel, 0) >= 1.0;
        if (visible_sky && !below) {
            sky = mix(sky, backdrop, fade);
        } else if (trace && !below) {
            sky = mix(sky, backdrop, 0.52 * fade);
        }
    }
    if (!trace || (ray.z < 0.002 && !below)) { return sky; }

    // Pas croissant dans le monde, puis trois dichotomies au premier croisement.
    // Les coordonnées homogènes varient linéairement le long du rayon.
    let origin = frame.view_proj * vec4<f32>(pos, 1.0);
    var lo = 0.0;
    var hi = max(4.0, z * 0.024);
    for (var k = 0; k < 15; k++) {
        let sample_pos = origin + hi * direction;
        let uv = water_uv(sample_pos);
        if (any(uv <= vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0))) { break; }
        if (water_z(vec2<i32>(uv * size)) < sample_pos.w) {
            for (var j = 0; j < 3; j++) {
                let t = (lo + hi) * 0.5;
                let mid = origin + t * direction;
                if (water_z(vec2<i32>(water_uv(mid) * size)) < mid.w) { hi = t; }
                else { lo = t; }
            }
            let hit = origin + hi * direction;
            let xy = water_uv(hit);
            let pixel = vec2<i32>(xy * size);
            let depth = water_z(pixel);
            // Rejeter les silhouettes du premier plan, trop loin devant le rayon.
            let error = max(hit.w - depth, 0.0) / max(16.0, hi * 0.21);
            let border = min(xy, vec2<f32>(1.0) - xy);
            let weight = (1.0 - smoothstep(0.4, 1.0, error)) * smoothstep(0.0, 0.105, min(border.x, border.y));
            return mix(sky, textureLoad(water_scene, pixel, 0).rgb, weight);
        }
        lo = hi;
        hi *= 1.6;
    }
    return sky;
}

// Sous les rayons, l'eau montre aussi ce qui sort de l'écran ; le ciel garde ses nuages quand on le voit.
fn reflection(pos: vec3<f32>, ray: vec3<f32>, size: vec2<f32>, z: f32, trace: bool) -> vec3<f32> {
    if (!RAYS || frame.materials.z < 2.0 || !trace) { return mirror(pos, ray, size, z, trace); }
    return seen_along(pos + vec3<f32>(0.0, 0.0, select(1.0, -1.0, ray.z < 0.0)), ray, 0.004, mirror(pos, ray, size, z, false)).rgb;
}

@fragment
fn fs_water(v: WaterVertex) -> SceneOutput {
    seed_rays(v.clip.xy);
    beyond_opening(v.clip, 0u);
    let size = vec2<f32>(textureDimensions(water_scene));
    let coord = vec2<i32>(v.clip.xy);
    let eye = frame.camera_pos.xyz - v.pos;
    let dist = max(length(eye), 0.001);
    let view = eye / dist;
    let z = 1.0 / v.clip.w;
    let length_scale = dist / z;
    let path = max(0.0, water_z(coord) - z) * length_scale;
    let time = frame.camera_pos.w;

    // Coordonnées monde continues d'une cellule à sa voisine. Deux échelles
    // de bruit filtré, avec de longues ondulations même en l'absence du DDS.
    let p = v.pos.xy / v.ripple.z;
    let drift = time * v.ripple.xy;
    let a = textureSample(t_diffuse, s_diffuse, p * 1.63 + drift).rg;
    let b = textureSample(t_diffuse, s_diffuse, vec2<f32>(-p.y, p.x) * 5.61 - drift.yx * 0.74).gb;
    let c = textureSample(t_diffuse, s_diffuse, p * vec2<f32>(9.0, 15.0) + drift * 1.2).br;
    let noise = select(vec2<f32>(0.0), (a - b) + (c - b.yx) * 0.61, v.ripple.w > 0.0);
    let long_wave = vec2<f32>(sin(dot(p, vec2<f32>(16.0, 8.0)) + time * 1.18),
                             cos(dot(p, vec2<f32>(-10.0, 23.0)) - time * 1.57));
    let amplitude = min(abs(v.ripple.w), 2.0) * (2200.0 / (2200.0 + dist));
    let slope = (noise * 0.254 + long_wave * 0.011) * amplitude;
    let n = normalize(vec3<f32>(slope, 1.0));
    let reflected = reflect(-view, n);
    let trace = frame.light_count.z > 0.5 && v.deep.a > 0.0 && dist < 14000.0;
    let grazing = 1.0 - clamp(abs(dot(n, view)), 0.0, 1.0);
    let fresnel = 0.02 + 0.98 * pow(grazing, mix(6.0, 3.5, v.reflection.w));

    // Réfraction bornée à la colonne visible. Un texel décalé ne doit pas
    // entraîner le bord d'un ponton ou une rive sèche sous le plan.
    let bend = vec2<f32>(dot(n.xy, frame.camera_right.xy), -dot(n.xy, frame.camera_up.xy));
    let offset = bend * size.y * 0.23 * v.optics.w * smoothstep(0.0, 130.0, path);
    let candidate = vec2<i32>(clamp(v.clip.xy + offset, vec2<f32>(0.0), size - 1.0));
    let behind = (water_z(candidate) - z) * length_scale;
    let ok = behind > 0.0 && abs(behind - path) < max(45.0, path * 0.8);
    let ground = textureLoad(water_scene, select(coord, candidate, ok), 0).rgb;
    let thickness = select(path, behind, ok);
    var out: SceneOutput;
    out.surface = vec4<f32>(0.0);
    if (eye.z < 0.0) {
        // Fenêtre de Snell approchée. La composition ajoute la brume jusqu'à l'interface.
        let window = smoothstep(0.62, 0.70, abs(dot(view, n)));
        let floor_light = reflection(v.pos, reflected, size, z, trace);
        let under = floor_light * vec3<f32>(0.45, 0.66, 0.69) + v.shallow.rgb * frame.ambient.rgb * 0.4;
        out.color = vec4<f32>(mix(under, ground, window), 1.0);
        return out;
    }

    let shade = sun_shadow(v.pos, vec3<f32>(0.0, 0.0, 1.0));
    let sun_height = max(frame.sun_direction.z, 0.0) * frame.sun_direction.w;
    let light = frame.ambient.rgb + frame.sunlight.rgb * shade * sun_height * 0.24;
    let density = max(thickness - v.optics.x, 0.0) * v.optics.y * (1.3 + 6.0 * v.shallow.a);
    let transmission = exp(-density * vec3<f32>(1.5, 0.96, 0.86));
    let medium = mix(v.shallow.rgb, v.deep.rgb, smoothstep(0.0, 2.2, density)) * light;
    let body = mix(medium, ground, transmission);
    let reflected_color = reflection(v.pos, reflected, size, z, trace);
    let tint = vec3<f32>(0.76) + v.reflection.rgb;
    let weight = clamp(fresnel * (0.17 + 1.06 * v.deep.a), 0.0, 0.98);
    let sun = pow(max(dot(reflected, frame.sun_direction.xyz), 0.0), v.optics.z);
    let spec = frame.sun_disc.rgb * frame.sun_direction.w * shade * sun * (1.3 + 9.0 * weight);
    var color = mix(body, reflected_color * tint, weight) + spec;
    let edge = path * max(view.z, 0.04);
    let lace = smoothstep(0.0, 0.22, noise.x + noise.y + 0.08 * long_wave.y);
    color += light * (0.23 * lace * (1.0 - smoothstep(0.0, 9.0, edge)));
    color = mix(textureLoad(water_scene, coord, 0).rgb, color, smoothstep(0.0, 3.0, path));
    let fog = clamp((dist - frame.fog_params.x) / max(frame.fog_params.y - frame.fog_params.x, 1.0), 0.0, 1.0);
    out.color = vec4<f32>(mix(color, frame.fog_color.rgb, clamp(pow(fog, frame.fog_color.w) * frame.fog_params.z, 0.0, 1.0)), 1.0);
    return out;
}
