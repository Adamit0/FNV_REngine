// Seconde partie de la scène, entre opaques et transparences.
// Seule la couleur a été copiée. La profondeur reste attachée en lecture seule.
@group(3) @binding(0) var water_depth: texture_depth_2d;
@group(3) @binding(1) var water_scene: texture_2d<f32>;
// Les ronds que font les corps et les balles, autour du joueur. Voir `render::ripples`.
@group(3) @binding(2) var water_rings: texture_2d<f32>;

struct WaterVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) pos: vec3<f32>,
    @location(1) @interpolate(flat) shallow: vec4<f32>,
    @location(2) @interpolate(flat) deep: vec4<f32>,
    @location(3) @interpolate(flat) reflection: vec4<f32>,
    @location(4) @interpolate(flat) optics: vec4<f32>,
    @location(5) @interpolate(flat) ripple: vec4<f32>,
    // Une nappe de cellule prend le vent ; un bassin posé, beaucoup moins.
    @location(6) @interpolate(flat) open: f32,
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
    out.open = select(0.12, 1.0, length(i.model_matrix_0.xyz) > 2000.0 && frame.haze.w > 0.5);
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
    let at = water_uv(direction);
    let framed = direction.w > 0.001 && all(at > vec2<f32>(0.0)) && all(at < vec2<f32>(1.0));
    // Les nuages ne se cherchent dans leur carte que là où l'image ne les montre pas.
    if (!below && (!framed || any(abs(at - 0.5) > vec2<f32>(0.38)))) { sky = clouds_mirrored(haze, ray); }
    if (direction.w <= 0.001) { return sky; }
    if (framed) {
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

// Hauteur et pente laissées par ce qui a remué l'eau. Zéro hors de la fenêtre simulée.
fn rings(at: vec2<f32>) -> vec3<f32> {
    let grid = frame.water[2];
    if (grid.w <= 0.0) { return vec3<f32>(0.0); }
    let uv = (at - grid.xy) * grid.z;
    if (any(uv <= vec2<f32>(0.01)) || any(uv >= vec2<f32>(0.99))) { return vec3<f32>(0.0); }
    let texel = 1.0 / f32(textureDimensions(water_rings).x);
    let x = vec2<f32>(texel, 0.0);
    let here = textureSampleLevel(water_rings, s_diffuse, uv, 0.0).r;
    let dx = textureSampleLevel(water_rings, s_diffuse, uv + x, 0.0).r - textureSampleLevel(water_rings, s_diffuse, uv - x, 0.0).r;
    let dy = textureSampleLevel(water_rings, s_diffuse, uv + x.yx, 0.0).r - textureSampleLevel(water_rings, s_diffuse, uv - x.yx, 0.0).r;
    return vec3<f32>(here, vec2<f32>(dx, dy) * (0.5 * grid.z / texel));
}

@fragment
fn fs_water(v: WaterVertex) -> SceneOutput {
    seed_rays(v.clip.xy);
    // Largeur du pixel au sol, avant toute branche : dehors, elle atteint des centaines d'unités.
    let across = max(length(dpdx(v.pos.xy)), length(dpdy(v.pos.xy)));
    let along = min(length(dpdx(v.pos.xy)), length(dpdy(v.pos.xy)));
    let pixel = mix(along, across, 0.45);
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
    // Pente du fond. L'écume meurt sur une plage, pas contre un pieu.
    let shoal = path * abs(view.z);
    let bed = v.pos - view * path;
    let facing = cross(dpdx(bed), dpdy(bed));
    let bank = smoothstep(0.45, 0.85, abs(facing.z) / max(length(facing), 1e-6));

    // Le clapot fin vient du bruit que le plugin donne à chaque eau. Chaque couche se tait quand son
    // motif devient plus petit que quelques pixels : c'est lui qui rayait l'horizon en éventail.
    let p = v.pos.xy / v.ripple.z;
    let drift = time * v.ripple.xy;
    let a = textureSample(t_diffuse, s_diffuse, p * 1.63 + drift).rg;
    let b = textureSample(t_diffuse, s_diffuse, vec2<f32>(-p.y, p.x) * 5.61 - drift.yx * 0.74).gb;
    let c = textureSample(t_diffuse, s_diffuse, turned(p, 0.7) * 11.3 + drift * 1.2).br;
    let d = textureSample(t_diffuse, s_diffuse, turned(p, 1.9) * 29.0 - drift * 2.3).rg;
    let gust = textureSample(t_diffuse, s_diffuse, turned(p, 2.1) * 0.137 + drift * 0.11).rg;
    let grain = 1.0 - smoothstep(vec4<f32>(0.03), vec4<f32>(0.16), vec4<f32>(1.63, 5.61, 11.3, 29.0) * pixel / v.ripple.z);
    let amount = min(abs(v.ripple.w), 2.0);
    let painted = v.ripple.w > 0.0;
    let noise = select(vec2<f32>(0.0), (a - 0.5) * grain.x - (b - 0.5) * grain.y + (c - 0.5) * 0.61 * grain.z + (d - 0.5) * 0.4 * grain.w, painted);
    // Des risées : le vent ne ride pas tout le lac pareil.
    let breeze = select(1.0, clamp(0.5 + 2.2 * (gust.x + gust.y - 0.7), 0.45, 1.35), painted);

    let heading = normalize(v.ripple.xy + vec2<f32>(0.0001, 0.0));
    let sea = swell(v.pos.xy, heading, time, pixel);
    let force = v.open * amount * breeze;
    let ring = rings(v.pos.xy);
    let slope = noise * 0.21 * amount * mix(0.6, 1.0, breeze) + sea.slope * force + ring.yz;
    // Ce que le pixel ne montre plus de relief devient de la rugosité.
    let fine = amount * amount * dot(1.0 - grain * grain, vec4<f32>(0.0011, 0.0011, 0.0005, 0.0002));
    let spread = sqrt(sea.lost * force * force + fine);
    let lift = sea.height * force + ring.x;
    // Au loin, on ne voit que les versants tournés vers soi.
    let lean = view.xy * min(spread * spread / max(abs(view.z), 0.01), 0.9 * spread);
    let n = normalize(vec3<f32>(lean - slope, 1.0));
    var reflected = reflect(-view, n);
    // Une pente trop forte enverrait le reflet sous l'eau.
    if (eye.z >= 0.0) { reflected = normalize(vec3<f32>(reflected.xy, max(abs(reflected.z), 0.012))); }
    let trace = frame.light_count.z > 0.5 && v.deep.a > 0.0 && dist < 14000.0;
    let grazing = 1.0 - clamp(abs(dot(n, view)), 0.0, 1.0);
    let sharpness = mix(6.0, 3.5, v.reflection.w);
    let fresnel = 0.02 + 0.98 * pow(grazing, sharpness * exp(-2.69 * spread)) / (1.0 + 22.7 * pow(spread, 1.5));

    // Réfraction bornée à la colonne visible. Un texel décalé ne doit pas
    // entraîner le bord d'un ponton ou une rive sèche sous le plan.
    let bend = vec2<f32>(dot(n.xy, frame.camera_right.xy), -dot(n.xy, frame.camera_up.xy));
    let offset = bend * size.y * 0.23 * v.optics.w * smoothstep(0.0, 130.0, path);
    let candidate = vec2<i32>(clamp(v.clip.xy + offset, vec2<f32>(0.0), size - 1.0));
    let behind = (water_z(candidate) - z) * length_scale;
    let ok = behind > 0.0 && abs(behind - path) < max(45.0, path * 0.8);
    var ground = textureLoad(water_scene, select(coord, candidate, ok), 0).rgb;
    let thickness = select(path, behind, ok);
    var out: SceneOutput;
    out.surface = vec4<f32>(0.0);
    if (eye.z < 0.0) {
        // Fenêtre de Snell approchée. La composition ajoute la brume jusqu'à l'interface.
        let window = smoothstep(0.62, 0.70, abs(dot(view, n)));
        let floor_light = reflection(v.pos, reflected, size, z, trace);
        let under = floor_light * vec3<f32>(0.45, 0.66, 0.69) + v.shallow.rgb * frame.ambient.rgb * 0.4;
        // Le soleil, vu d'en dessous, éclate dans le creux des vagues.
        let through = normalize(vec3<f32>(view.xy * 1.33 - n.xy * 0.6, -max(abs(view.z), 0.05)));
        let burst = pow(max(dot(-through, frame.sun_direction.xyz), 0.0), 90.0) * window;
        out.color = vec4<f32>(mix(under, ground, window) + frame.sun_disc.rgb * frame.sun_direction.w * burst * 2.0, 1.0);
        return out;
    }

    let shade = sun_shadow(v.pos, vec3<f32>(0.0, 0.0, 1.0));
    let sun_height = max(frame.sun_direction.z, 0.0) * frame.sun_direction.w;
    let light = frame.ambient.rgb + frame.sunlight.rgb * shade * sun_height * 0.24;
    let direct = frame.sunlight.rgb * (sun_height * SUN_GAIN * shade);
    let sunny = direct.g / max(direct.g + frame.ambient.g, 0.001);
    ground *= caustic_gain(v.pos - view * thickness, v.pos.z, sunny, along);

    let density = max(thickness - v.optics.x, 0.0) * v.optics.y * (1.3 + 6.0 * v.shallow.a);
    let transmission = exp(-density * vec3<f32>(1.5, 0.96, 0.86));
    var medium = mix(v.shallow.rgb, v.deep.rgb, smoothstep(0.0, 2.2, density)) * light;
    // À contre-jour, une crête laisse passer la lumière.
    let behind_sun = pow(max(-dot(view, frame.sun_direction.xyz), 0.0), 3.0);
    medium += v.shallow.rgb * direct * (0.10 * behind_sun * clamp(lift * 0.25, 0.0, 1.0));
    let body = mix(medium, ground, transmission);
    let reflected_color = reflection(v.pos, reflected, size, z, trace);
    let tint = vec3<f32>(0.76) + v.reflection.rgb;
    let weight = clamp(fresnel * (0.17 + 1.06 * v.deep.a), 0.0, 0.98);

    // Le soleil sur l'eau : un éclat par facette de près, une traînée large au loin. La largeur part
    // de l'exposant du plugin et s'étale avec le relief que le pixel ne montre plus.
    let half_way = normalize(view + frame.sun_direction.xyz);
    let alpha = 2.0 / (v.optics.z + 2.0) + 2.0 * spread * spread;
    let nh = max(dot(n, half_way), 0.0);
    let lobe = nh * nh * (alpha - 1.0) + 1.0;
    let facet = 0.02 + 0.98 * pow(1.0 - max(dot(view, half_way), 0.0), 5.0);
    let glint = alpha * facet / (12.566 * lobe * lobe * max(max(n.z, view.z), 0.1));
    let spec = frame.sun_disc.rgb * (frame.sun_direction.w * shade * min(glint * smoothstep(-0.02, 0.06, frame.sun_direction.z), 5.0));
    var color = mix(body, reflected_color * tint, weight) + spec;

    // La rive. L'eau y monte et y descend avec la houle : quand elle se retire, le sable reste mouillé.
    let near_shore = 1.0 - smoothstep(60.0, 2500.0, dist);
    let slosh = v.open * amount * (1.6 * sin(time * 0.72 + dot(v.pos.xy, heading) * 0.004) + 0.5) + lift * 0.45;
    let deep_enough = shoal + slosh * near_shore;
    let speck = select(0.5, clamp(0.5 + 1.3 * (d.x + c.y - 1.0) + 0.9 * (d.y - 0.5) + 0.6 * (b.y - 0.5), 0.0, 1.0), painted);
    // Le liseré, puis des rouleaux qui viennent mourir dessus, troués par le bruit.
    let rim = exp(-max(deep_enough, 0.0) * 0.28);
    let roll = fract(deep_enough / 9.0 + time * 0.13 + gust.x * 1.6);
    let rollers = smoothstep(0.35, 0.92, roll) * (1.0 - smoothstep(0.92, 1.0, roll)) * (1.0 - smoothstep(3.0, 18.0, deep_enough));
    let churn = clamp(length(ring.yz) * 1.5 - 0.75, 0.0, 0.6);
    // Autour d'un nageur, pas de liseré : il lui ferait un col blanc.
    let calm = 1.0 - smoothstep(0.2, 1.2, abs(ring.x) + 6.0 * length(ring.yz));
    // Près de soi, la lame qui lèche le sable remplace ce liseré : voir `shore`.
    let near_soil = select(0.0, 1.0 - smoothstep(2300.0, 3400.0, dist), abs(soil_at(v.pos.xy).z - v.pos.z) < 1.0);
    let tide = shore(v.pos.xy, shoal, v.open, time);
    let foamy = max(max(rim * 0.72 * (1.0 - near_soil), rollers * mix(0.6, 0.42, near_soil)) * bank * calm * mix(0.35, 1.0, v.open), churn);
    let foam = max(smoothstep(1.0 - foamy, 1.75 - foamy, speck) * (1.0 - smoothstep(2.0, 14.0, along)), tide.foam * near_soil * bank * calm);
    // Hors de l'eau : le fond, assombri tant qu'il est mouillé.
    let bare = textureLoad(water_scene, coord, 0).rgb;
    let wet = mix(1.0, 0.62, smoothstep(0.0, 1.2, shoal) * v.open * (1.0 - near_soil));
    // L'eau s'épaissit peu à peu au lieu de commencer d'un trait. Contre un mur, elle le touche.
    let cover = mix(smoothstep(0.0, 1.6, deep_enough), smoothstep(-0.4, 7.0, shoal), near_soil * bank);
    color = mix(bare * wet, color, cover * smoothstep(0.0, 1.0, path));
    color = mix(color, vec3<f32>(0.80, 0.83, 0.82) * (frame.ambient.rgb + direct * 0.32), foam * 0.85);
    let fog = clamp((dist - frame.fog_params.x) / max(frame.fog_params.y - frame.fog_params.x, 1.0), 0.0, 1.0);
    out.color = vec4<f32>(mix(color, frame.fog_color.rgb, clamp(pow(fog, frame.fog_color.w) * frame.fog_params.z, 0.0, 1.0)), 1.0);
    return out;
}
