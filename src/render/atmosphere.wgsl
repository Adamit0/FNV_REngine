// Une étoile au plus dans chaque case, le centre suffisamment loin des
// bords pour éviter de sonder les 26 voisines. La grille est fixe dans le
// ciel et le filtre couvre un pixel même sur une petite fenêtre.
fn stars_filtered(ray: vec3<f32>, pixel: f32) -> vec3<f32> {
    let p = ray * 113.0;
    let cell = floor(p);
    var h = fract(cell * vec3<f32>(0.1031, 0.1030, 0.0973));
    h += dot(h, h.yxz + vec3<f32>(33.33));
    let seed = fract((h.xxy + h.yxx) * h.zyx);
    let power = fract(dot(seed, vec3<f32>(11.5, 48.7, 7.3)));
    let d = fract(p) - (0.20 + 0.60 * seed);
    let r = clamp(pixel * 102.0, 0.080, 0.212);
    let falloff = max(1.0 - dot(d, d) / (r * r), 0.0);
    let peak = smoothstep(0.88, 1.0, power);
    let tint = mix(vec3<f32>(0.61, 0.78, 1.0), vec3<f32>(1.0, 0.88, 0.68), seed.y);
    return tint * (peak * peak * falloff * falloff * 0.012 / (r * r));
}

// Le climat fixe les heures, les couleurs et les quatre couches. À soleil
// rasant, l'air absorbe davantage de bleu. La colonne d'air reste finie
// au ras de l'horizon grâce à la courbure de l'atmosphère.
fn air_mass(height: f32) -> f32 {
    return 1.0 / sqrt(0.003 + height * height);
}

// Une même couverture lue en deux points voisins donne le relief des
// nuages. Le décalage suit la lumière et la dérive reste celle de WTHR.
fn lit_cloud(base: vec3<f32>, texel: vec4<f32>, toward: f32,
             tint: vec3<f32>, sun: vec3<f32>, fade: f32) -> vec3<f32> {
    let opacity = mix(texel.a, smoothstep(0.06, 0.83, texel.a), 0.7);
    let light = exp(-2.7 * toward);
    let edge = smoothstep(0.0, 0.72, texel.a - toward);
    let cloud = texel.rgb * (tint + vec3<f32>(0.005, 0.010, 0.022) * frame.sky_upper.w) * (0.59 + 0.52 * light)
              + sun * (0.34 * light + 1.6 * edge);
    return mix(base, cloud, fade * opacity);
}

@fragment
fn fs_atmosphere(in: VertexOutput) -> SceneOutput {
    let ray = normalize(frame.camera_forward.xyz
        + frame.camera_right.xyz * in.ndc.x * frame.camera_right.w * frame.camera_up.w
        + frame.camera_up.xyz * in.ndc.y * frame.camera_right.w);
    let sun = frame.sun_direction.xyz;
    let mu = clamp(dot(ray, sun), -1.0, 1.0);
    let altitude = max(ray.z, 0.0);
    let width = max(length(dpdx(ray)), length(dpdy(ray)));
    let day = smoothstep(-0.08, 0.17, sun.z);
    let dusk = smoothstep(-0.20, -0.01, sun.z) * (1.0 - smoothstep(0.04, 0.38, sun.z));
    let horizon = exp(-altitude * 6.0);
    let glare = clamp(frame.sky_lower.w, 0.0, 1.0);

    // Diffusion de Rayleigh, presque symétrique autour du soleil. La teinte
    // du zénith et la brume du lointain restent celles de la météo active.
    let rayleigh = 0.75 * (1.0 + mu * mu);
    let depth = air_mass(altitude) - 1.0;
    let clarity = exp(-vec3<f32>(0.23, 0.30, 0.11) * depth);
    let low = lower_sky(ray.z, frame.sky_lower.rgb * vec3<f32>(0.95, 1.09, 1.15));
    var color = mix(low, frame.sky_upper.rgb * (0.72 + 0.28 * rayleigh), clarity);
    color += vec3<f32>(0.010, 0.033, 0.093) * dusk * (1.0 - horizon);

    // Diffusion vers l'avant par les poussières. La masse d'air traversée
    // par le soleil rougit le halo et les bords des nuages en même temps.
    let path = max(air_mass(max(sun.z, 0.0)) - 1.0, 0.0);
    let transmitted = exp(-vec3<f32>(0.008, 0.080, 0.196) * path);
    let daylight = frame.sun_disc.rgb * transmitted;
    let twilight = vec3<f32>(1.0, 0.286, 0.068) * dusk;
    let facing = max(mu, 0.0);
    let haze = (0.05 + glare) * (0.07 + 0.93 * pow(facing, 2.5));
    color += twilight * (0.19 + 1.15 * haze) * exp(-altitude * 7.8);
    let g = 0.76;
    let mie = (1.0 - g*g) / pow(1.0 + g*g - 2.0*g*mu, 1.5);
    color += daylight * day * glare * (0.024 * mie + 1.5 * pow(facing, 680.0));
    let disk = 1.0 - smoothstep(0.009 - width, 0.009 + width, length(ray - sun));
    color += daylight * 32.0 * disk * smoothstep(-0.012, 0.012, sun.z);

    // La lune conserve la texture de sa phase. Un axe de repli au zénith
    // évite une division par zéro quand on regarde à la verticale.
    let moon = frame.moon.xyz;
    var moonlight = 0.0;
    if (frame.sky_upper.w > 0.01) {
        let night = frame.sky_upper.w * smoothstep(0.0, 0.15, altitude);
        let airglow = mix(vec3<f32>(0.012, 0.030, 0.065), vec3<f32>(0.002, 0.006, 0.018), 1.0 - horizon);
        color += (stars_filtered(ray, width) + airglow) * night;
    }
    if (frame.moon.w > 0.0 && dot(moon, ray) > 0.98) {
        let side = vec3<f32>(-moon.y, moon.x, 0.0);
        let axis = normalize(select(vec3<f32>(1.0, 0.0, 0.0), side, dot(side, side) > 1e-6));
        let p = vec2<f32>(dot(ray, axis), -dot(ray, cross(moon, axis))) / (0.24 * dot(moon, ray)) + 0.5;
        if (all(p > vec2<f32>(0.0)) && all(p < vec2<f32>(1.0))) {
            let footprint = width * f32(textureDimensions(t_moon).x) / 0.24;
            let texel = textureSampleLevel(t_moon, s_clamp, p, log2(max(footprint, 1.0)));
            let light = texel.rgb * texel.a * frame.moon.w;
            // La nouvelle lune est une texture noire. Elle ne doit pas
            // éclairer les nuages comme une pleine lune.
            moonlight = 2.4 * max(light.r, max(light.g, light.b));
            color += light * (1.0 + 2.6 * texel.a);
        }
    }

    let time = frame.camera_pos.w;
    let sunward = mix(sun.xy, moon.xy, frame.moon.w) * (0.013 + 0.014 * horizon);
    let backlight = vec3<f32>(0.12, 0.17, 0.24) * moonlight + daylight * day * (0.5 + glare * pow(facing, 6.0))
                  + twilight * (0.15 + 0.92 * haze);
    let fade = smoothstep(0.0, 0.19, altitude);
    // Les nuages en volume prennent la place des cumulus peints ; les voiles d'altitude restent.
    let volume = frame.clouds[1].w;
    let veils = 1.0 - 0.35 * volume;
    let upper = frame.cloud_layers[0];
    let u = cloud_plane(ray, 0.58, 0.68, vec2<f32>(time * upper.w * 0.005, 0.0));
    let high = textureSample(t_cloud_upper, s_wrap, u);
    color = lit_cloud(color, high, textureSample(t_cloud_upper, s_wrap, u + sunward).a,
                      upper.rgb, backlight, fade * veils);

    let near = frame.cloud_layers[1];
    let far = frame.cloud_layers[2];
    let band = smoothstep(0.0, 0.04, altitude) * (1.0 - volume);
    color = cloud_over(color, textureSample(t_cloud_horizon_near, s_wrap,
        cloud_band(ray, 0.52, time * near.w * 0.004)), near.rgb, band);
    color = cloud_over(color, textureSample(t_cloud_horizon_far, s_wrap,
        cloud_band(ray, 0.40, time * far.w * 0.004)), far.rgb, band);

    let lower = frame.cloud_layers[3];
    let v = cloud_plane(ray, 0.31, 0.47, vec2<f32>(time * lower.w * 0.007, 0.0));
    let low_cloud = textureSample(t_cloud_lower, s_wrap, v);
    color = lit_cloud(color, low_cloud, textureSample(t_cloud_lower, s_wrap, v + sunward).a,
                      lower.rgb, backlight, fade * veils);
    // Les cumulus passent sous ces voiles. L'astre leur donne sa couleur, le ciel et la poussière du
    // désert la leur ; au ras de l'horizon, l'air les efface.
    let star = daylight * day * 1.05 + twilight * 0.55
             + frame.sunlight.rgb * (0.10 * frame.sunlight.w * (1.0 - day));
    let dome = mix(frame.sky_upper.rgb, frame.horizon.rgb, 0.45) * 0.80 + twilight * 0.10;
    color = clouds_over(color, ray, star, dome);
    // Sous le relief, éteindre les halos sans ramener la couche basse
    // vers une couleur uniforme à la hauteur de l'horizon.
    color = mix(low, color, smoothstep(-0.35, 0.0, ray.z));
    return SceneOutput(vec4<f32>(color, 1.0), vec4<f32>(0.0));
}
