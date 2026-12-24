// Le bit 9 n'est un marqueur d'œil qu'en l'absence du bit peau.
// frame.ambient.w vaut -1 pour la référence, 0 en auto, sinon le diamètre imposé.
fn eye_enabled(flags: u32) -> bool {
    return (flags & 640u) == 512u && frame.ambient.w >= 0.0;
}

// UV communs aux deux yeux humains. Le centre de l'iris n'est pas le
// milieu de la texture : mesure sur EyeBlue et EyeDarkBrown (128 × 128).
const IRIS_CENTER = vec2<f32>(0.505, 0.457);
const IRIS_RADIUS = 0.196;

struct Cornea {
    color: vec3<f32>,
    normal: vec3<f32>,
    wet: f32,
}

fn human_eye(uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>,
             n: vec3<f32>, view: vec3<f32>, texel: vec3<f32>, pupil: f32) -> Cornea {
    let iris = (uv - IRIS_CENTER) / IRIS_RADIUS;
    let r = length(iris);
    let coverage = max(length(dx), length(dy)) / IRIS_RADIUS;
    let detail = 1.0 - smoothstep(0.35, 1.0, coverage);
    let edge = clamp(0.55 * coverage, 0.012, 0.25);

    // Les UV de l'œil droit sont en miroir. Leur gradient à l'écran
    // suit le regard sans soustraire de grandes coordonnées du monde,
    // ce qui évite le scintillement de la cornée dans les gros plans.
    let u = frame.camera_right.xyz * dx.x - frame.camera_up.xyz * dy.x;
    let v = frame.camera_right.xyz * dx.y - frame.camera_up.xyz * dy.y;
    let tx = (u - n * dot(u,n)) / max(length(u), 1e-6);
    let ty = (v - n * dot(v,n)) / max(length(v), 1e-6);
    let slope = iris * (0.25 * (1.0 - smoothstep(0.65, 1.42, r)));
    let curved = normalize(n + tx * slope.x + ty * slope.y);

    // Décalage apparent de l'iris sous la calotte humide, nul au limbe.
    let tangent_view = view - n * dot(view,n);
    let direction = vec2<f32>(dot(tangent_view, tx), dot(tangent_view,ty));
    let offset = iris + direction * (0.12 * max(1.0 - r*r, 0.0));
    let radius = length(offset);
    let aperture = clamp(select(pupil, frame.ambient.w, frame.ambient.w > 0.0), 0.20, 0.70);
    // Étirer uniquement la couronne entre pupille et limbe. Le bord externe
    // et la sclère restent fixes. La texture originale fournit les fibres.
    let band = clamp((radius - aperture) / (1.0 - aperture), 0.0, 1.0);
    let mapped = mix(0.38, 1.0, band);
    let sample_uv = IRIS_CENTER + offset * (mapped * IRIS_RADIUS / max(radius, 0.001));
    let pigment = textureSampleGrad(t_diffuse, s_diffuse, sample_uv, dx, dy).rgb;
    let limbus = 1.0 - 0.45 * smoothstep(0.80, 1.0, radius);
    let pupil_mask = smoothstep(aperture - edge, aperture + edge, radius);
    let ring = mix(vec3<f32>(0.0014), pigment * (2.65 * limbus), pupil_mask);
    let iris_mask = 1.0 - smoothstep(1.0 - edge, 1.0 + edge, radius);
    // La paupière et ses cils ombrent le haut du globe, et les coins s'enfoncent dans l'orbite. Le modèle n'a
    // ni l'un ni les autres : le blanc de l'œil luisait d'un bord à l'autre, comme une bille.
    let lid = 1.0 - 0.52 * (1.0 - smoothstep(-1.15, -0.35, iris.y));
    let corner = 1.0 - 0.45 * smoothstep(1.25, 2.3, abs(iris.x));
    let layer = mix(texel * vec3<f32>(1.04, 0.99, 0.95) * corner, ring, iris_mask) * lid;
    return Cornea(mix(texel, layer, detail), curved, detail * (0.32 + 0.68 * iris_mask) * lid);
}

// Deux lobes, un reflet net et son halo. Ne pas ajouter de point blanc
// constant : chaque reflet prend sa direction et sa couleur de la scène.
fn wet_glint(ray: vec3<f32>, light: vec3<f32>, pixel: f32) -> f32 {
    let d = max(0.0, 1.0 - dot(ray,light));
    let width = 0.004 + pixel * pixel * 0.25;
    return exp(-d / width) * (0.004 / width) + 0.09 * exp(-d * 22.0);
}

fn tear_film(cornea: Cornea, world: vec3<f32>, geometric: vec3<f32>, view: vec3<f32>,
             shade: f32, pixel: f32) -> vec3<f32> {
    let ray = reflect(-view, cornea.normal);
    let grazing = 1.0 - clamp(dot(view, cornea.normal), 0.0, 1.0);
    let fresnel = 0.024 + 0.20 * pow(grazing, 5.0);
    let sky = mix(frame.horizon.rgb, frame.sky_upper.rgb, smoothstep(0.0, 0.6, ray.z));
    let open = smoothstep(0.02, 0.16, ray.z);
    // Dans une cellule fermée, le moteur pose la couleur du brouillard
    // partout sur la voûte. Seules les lumières de la pièce s'y reflètent.
    let sky_present = any(frame.sky_upper.rgb != frame.horizon.rgb);
    let outdoor = select(0.0, frame.sun_direction.w + frame.sunlight.w, sky_present);
    var reflected = (frame.ambient.rgb * 0.22 + sky * outdoor * open * shade) * fresnel;
    // Une éclaircie dans la voûte, plus large que le disque solaire. Sa
    // direction suit l'azimut et sa couleur suit le ciel, même à l'ombre.
    let opening = normalize(vec3<f32>(0.32 + 0.35 * frame.sun_direction.x, 0.89, 0.42));
    let dome = wet_glint(ray, opening, pixel);
    let diffuse_sky = mix(frame.horizon.rgb, frame.sky_upper.rgb, 0.25);
    reflected += diffuse_sky * (dome * 0.86 * outdoor);
    let sun = wet_glint(ray,frame.sun_direction.xyz,pixel) * frame.sun_direction.w;
    let moon = wet_glint(ray,frame.moon.xyz,pixel) * frame.sunlight.w;
    reflected += frame.sunlight.rgb * ((sun + moon) * shade * 1.45);
    for (var i = 0u; i < u32(frame.light_count.x); i++) {
        let lamp = frame.light_position[i];
        let to_light = lamp.xyz - world;
        let dist = length(to_light);
        if (dist >= lamp.w) { continue; }
        let attenuation = 1.0 - (dist * dist) / (lamp.w * lamp.w);
        let source = frame.light_color[i];
        // Une orbite à l'ombre n'a pas d'éclat.
        reflected += source.rgb * (pow(attenuation, source.w) * lamp_shadow(i, world, geometric).x
            * wet_glint(ray,to_light/max(dist,0.001),pixel) * 0.52);
    }
    return reflected * cornea.wet;
}
