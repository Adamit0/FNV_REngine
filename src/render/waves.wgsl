// La houle et les caustiques, partagées par la surface et par la vue sous l'eau.

// Pesanteur du jeu : 70 unités au mètre.
const GRAVITY: f32 = 686.0;

struct Waves {
    height: f32,
    slope: vec2<f32>,
    // Variance de pente des vagues trop fines pour ce pixel : elle devient de la rugosité.
    lost: f32,
};

fn turned(v: vec2<f32>, angle: f32) -> vec2<f32> {
    let c = cos(angle);
    let s = sin(angle);
    return vec2<f32>(c * v.x - s * v.y, s * v.x + c * v.y);
}

// Neuf trains de vagues, chacun à la vitesse que l'eau profonde donne à sa longueur. Les crêtes sont
// plus pointues que les creux, et chaque train dévie le suivant : rien ne se répète à l'œil.
// `pixel` est la largeur du pixel au sol. Une vague plus fine que lui se tait au lieu de moirer.
fn swell(at: vec2<f32>, heading: vec2<f32>, time: f32, pixel: f32) -> Waves {
    var angles = array<f32, 9>(0.0, 0.62, -0.81, 1.35, -1.72, 2.31, -0.37, 1.02, -2.55);
    var out = Waves(0.0, vec2<f32>(0.0), 0.0);
    var p = at;
    var span = 610.0;
    var steep = 0.030;
    for (var i = 0; i < 9; i++) {
        let k = 6.2832 / span;
        let way = turned(heading, angles[i]);
        let phase = dot(p, way) * k - time * sqrt(GRAVITY * k) + f32(i) * 2.4;
        let crest = exp(sin(phase) - 1.0);
        let climb = cos(phase) * crest;
        let seen = 1.0 - smoothstep(0.2, 0.55, pixel / span);
        out.height += (crest - 0.4658) * steep / k * seen;
        out.slope += way * (climb * steep * seen);
        out.lost += steep * steep * 0.12 * (1.0 - seen * seen);
        p -= way * (climb * 0.22 * span / 6.2832);
        span *= 0.63;
        steep *= 1.13;
    }
    return out;
}

// La lumière que la surface concentre au fond, de moyenne un : un réseau de filets clairs, noués là
// où ils se croisent. Ce sont les lignes nulles de deux sommes de vagues qui se traversent. L'inverse
// de l'étalement des faisceaux, plus juste, donnait des taches ou un nid d'abeilles.
fn caustics(at: vec2<f32>, blur: f32, time: f32) -> f32 {
    var net = vec2<f32>(0.0);
    for (var layer = 0; layer < 2; layer++) {
        var p = at;
        var span = select(92.0, 71.0, layer == 1);
        var angle = select(0.3, 1.9, layer == 1);
        let flow = select(0.35, -0.35, layer == 1) * time;
        for (var i = 0; i < 3; i++) {
            let k = 6.2832 / span;
            let way = vec2<f32>(cos(angle), sin(angle));
            let phase = dot(p, way) * k - flow * sqrt(GRAVITY * k) + f32(i) * 1.7 + f32(layer) * 2.0;
            net[layer] += sin(phase);
            p += vec2<f32>(-way.y, way.x) * (cos(phase) * 0.0955 * span);
            span *= 0.78;
            angle += 2.1;
        }
    }
    return 0.45 + 1.6 * exp(-2.2 * sqrt(net.x * net.x * net.y * net.y + blur * blur));
}

// Ce que les caustiques font à un fond éclairé : `sun` est la part du soleil dans sa lumière.
fn caustic_gain(ground: vec3<f32>, surface: f32, sun: f32, pixel: f32) -> f32 {
    let depth = surface - ground.z;
    if (depth <= 0.0 || sun <= 0.0) { return 1.0; }
    // Le rayon se redresse en entrant dans l'eau.
    let star = frame.sun_direction.xyz;
    let down = star.xy / 1.33;
    let at = ground.xy + down * (depth / sqrt(max(1.0 - dot(down, down), 0.05)));
    // Au ras de la surface les filets ne sont pas encore formés ; profond, ils se brouillent.
    let blur = 0.12 + pixel * 0.06 + depth * 0.0012;
    let seen = 0.85 * sun * smoothstep(0.0, 70.0, depth) * exp(-depth * 0.0025) * (1.0 - smoothstep(4.0, 12.0, pixel));
    return 1.0 + (caustics(at, blur, frame.camera_pos.w) - 1.0) * seen;
}
