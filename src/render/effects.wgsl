// Le sommet reçoit les deux demi-axes du rectangle en unités monde.
// Une trace épouse le mur, une volute reste face à l'œil.
struct Varyings {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint: vec4<f32>,
    @location(2) @interpolate(flat) shape: u32,
    @location(3) @interpolate(flat) seed: f32,
    @location(4) @interpolate(flat) normal: vec3<f32>,
    @location(5) world: vec3<f32>,
};

// La trace tombe entre les sommets du sol fin. Reprendre le triangle de soil::patch,
// avec sa diagonale du sud-est au nord-ouest, même pour des coordonnées négatives.
fn print_lift(xy: vec2<f32>) -> f32 {
    let grid = xy / SOIL_STEP;
    let f = fract(grid);
    let upper = f.x + f.y > 1.0;
    let w = select(f, 1.0 - f, upper);
    let a = (floor(grid) + select(vec2(0.0), vec2(1.0), upper)) * SOIL_STEP;
    let step = select(SOIL_STEP, -SOIL_STEP, upper);
    let b = a + vec2(step, 0.0);
    let c = a + vec2(0.0, step);
    return soil_lift(a, soil_at(a).xy) * (1.0 - w.x - w.y)
         + soil_lift(b, soil_at(b).xy) * w.x + soil_lift(c, soil_at(c).xy) * w.y;
}

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @location(0) centre: vec3<f32>,
        @location(1) u: vec3<f32>, @location(2) v: vec3<f32>,
        @location(3) tint: vec4<f32>, @location(4) shape: f32, @location(5) seed: f32) -> Varyings {
    var corners = array<vec2<f32>,6>(vec2(-1.,-1.), vec2(1.,-1.), vec2(-1.,1.),
                                      vec2(-1.,1.), vec2(1.,-1.), vec2(1.,1.));
    let q = corners[vertex];
    var p = centre + u*q.x + v*q.y;
    if ((shape == 9. || shape == 10.) && frame.relief.w > 0.) {
        p.z += print_lift(p.xy);
    }
    let fog = frame.fog_params;
    let fade = clamp((distance(p, frame.camera_pos.xyz) - fog.x) / max(1.,fog.y - fog.x), 0., 1.);
    return Varyings(frame.view_proj * vec4(p,1.), q, vec4(tint.rgb, tint.a*clamp(1.-fade*fog.z,0.,1.)), u32(shape), seed,
                    normalize(cross(u, v)), p);
}

fn hash(p: vec2<f32>) -> f32 {
    let a = fract(p.xyx * vec3(0.1031,0.1030,0.0973));
    let b = a + dot(a, a.yzx + 33.33);
    return fract((b.x+b.y)*b.z);
}

fn noise(p: vec2<f32>) -> f32 {
    let q = floor(p);
    let f = fract(p);
    let w = f*f*(3.-2.*f);
    return mix(mix(hash(q),hash(q+vec2(1.,0.)),w.x),
               mix(hash(q+vec2(0.,1.)),hash(q+vec2(1.,1.)),w.x), w.y);
}

// Couleur prémultipliée. Les étincelles et le feu s'ajoutent au fond HDR.
// La fumée, les débris et les traces le voilent sans écrire la profondeur.

/// Le sang luit : sa couleur sous le jour, et le reflet du soleil sur sa surface mouillée.
fn wet(rgb: vec3<f32>, normal: vec3<f32>, world: vec3<f32>, gloss: f32) -> vec3<f32> {
    let eye = normalize(frame.camera_pos.xyz - world);
    let n = normalize(select(-normal, normal, dot(normal, eye) > 0.));
    let sun = frame.sun_direction.xyz;
    let up = clamp(sun.z*5.+0.5, 0., 1.);
    let direct = frame.sunlight.rgb * max(dot(n, sun), 0.) * up;
    let light = clamp(frame.ambient.rgb*(0.75+0.25*n.z) + 0.75*direct, vec3(0.02), vec3(1.6));
    let glint = pow(max(dot(n, normalize(eye + sun)), 0.), 90.) * up;
    let rim = 0.03 + 0.30*pow(1.-max(dot(n, eye), 0.), 4.);
    return rgb*light + (frame.sunlight.rgb*glint*0.9 + frame.ambient.rgb*rim)*gloss;
}

@fragment
fn fs_main(i: Varyings) -> @location(0) vec4<f32> {
    let p = i.uv;
    let r = length(p);
    let q = p * 3. + i.seed * 73.;
    let a = i.tint.a;
    var rgb = i.tint.rgb;
    var coverage = 0.;
    let ddx = dpdx(i.world);
    let ddy = dpdy(i.world);
    switch i.shape {
        case 0u, 5u: { // fumée ou noyau incandescent
            let f = 0.56*noise(q) + 0.29*noise(q*2.17) + 0.15*noise(q*5.8);
            let density = (1.-smoothstep(0.63,1.,r)) * max(0.,0.82-r+1.2*(f-0.5));
            if i.shape == 5u {
                // Un cœur incandescent dans la vapeur. Éviter d'additionner
                // neuf disques uniformément blancs au centre de l'explosion.
                let core = smoothstep(0.48,1.08,density) * a;
                let flame = rgb * density * density + vec3(1.8,1.4,0.45)*core*core;
                return vec4(flame*a, 0.);
            }
            rgb *= 0.24 + 1.15*f + 0.22*p.y;
            coverage = smoothstep(0.,0.71,density);
        }
        case 1u: { // étincelle
            let k = max(0., 1.-r);
            return vec4((rgb + k*k) * (a*k), 0.);
        }
        case 2u: { // éclat
            let edge = abs(p.y + p.x*(i.seed-0.5)*0.45) + abs(p.x)*(0.75+0.25*p.x);
            coverage = 1. - smoothstep(0.72,0.92,edge);
            rgb *= select(0.57,1.28,p.y>p.x*0.18);
        }
        case 3u: { // bord ébréché, cœur sombre
            let edge = r + 0.34*noise(q*2.8) - 0.17;
            coverage = 1.-smoothstep(0.54,0.82,edge);
            rgb *= 0.2 + 3.8*smoothstep(0.23,0.44,edge);
        }
        case 4u: { // onde et second front plus faible
            coverage = 1.-smoothstep(0.01,0.08,abs(r-0.89));
            coverage += 0.38*(1.-smoothstep(0.,0.055,abs(r-0.62)));
        }
        case 7u: { // goutte de sang : un galet liquide, effilé derrière lui
            let tail = mix(1.0, 0.45, clamp(-p.x, 0., 1.));
            let e = vec2(p.x, p.y/tail);
            let d = dot(e, e);
            if d >= 1. { discard; }
            let eye = normalize(frame.camera_pos.xyz - i.world);
            let side = normalize(cross(eye, vec3(0.,0.,1.)) + vec3(1e-4,0.,0.));
            let n = eye*sqrt(1.-d) + side*e.y*0.7 + cross(side, eye)*e.x*0.7;
            let cover = (1.-smoothstep(0.7,1.,d)) * a;
            return vec4(wet(rgb*1.5, n, i.world, 0.45)*cover, cover);
        }
        case 8u: { // tache : un cœur, des bras, et des gouttelettes autour
            let grain = fract(i.seed);
            let angle = atan2(p.y, p.x);
            let ring = vec2(cos(angle), sin(angle));
            let arms = noise(ring*2.3 + grain*91.) * 0.55 + noise(ring*5.7 + grain*37.) * 0.45;
            let edge = 0.34 + 0.52*arms*arms + 0.10*(noise(p*9. + grain*53.) - 0.5);
            var depth = smoothstep(0., 0.16, edge - r);
            let cell = p*5.5 + grain*29.;
            let id = floor(cell);
            let spot = fract(cell) - 0.5 - 0.5*(vec2(hash(id), hash(id+7.7)) - 0.5);
            let size = 0.34*hash(id+3.1)*(1.-smoothstep(0.45,1.,r));
            depth = max(depth, smoothstep(0., 0.10, size - length(spot)) * step(0.62, hash(id+11.3)));
            if depth <= 0.003 { discard; }
            // Épais, il est presque noir ; au bord il laisse voir la couleur du sol.
            let thick = depth * (0.55 + 0.45*noise(p*3.1 + grain*17.));
            let relief = vec2(noise(p*7.+grain*13.), noise(p.yx*7.+grain*19.)) - 0.5;
            let n = i.normal + 0.22*(normalize(ddx)*relief.x + normalize(ddy)*relief.y);
            let cover = clamp(0.45*depth + 0.55*thick, 0., 0.94) * a;
            return vec4(wet(rgb*mix(1.5, 0.55, thick), n, i.world, floor(i.seed)/8.)*cover, cover);
        }
        case 9u: { // semelle : avant arrondi, voûte creuse et talon séparé
            let x = p.x * sign(i.seed);
            let toe = vec2((x + 0.08*p.y) / 0.83, (p.y-0.34) / 0.60);
            let heel = abs(vec2((x-0.04)/0.67, (p.y+0.63)/0.31));
            let grain = noise(q*5.7) - 0.5;
            let edge = min(length(toe), length(max(heel-0.60, vec2(0.)))+0.60) + grain*0.13;
            // Les chevrons se fondent au loin avant que le pas ne disparaisse.
            let width = clamp(0.035 * (length(ddx)+length(ddy)), 0.025, 0.35);
            let ridges = abs(fract(p.y*4.1 - abs(x)*0.52 + grain*0.12) - 0.5);
            let tread = smoothstep(0.12-width, 0.22+width, ridges);
            coverage = (1.-smoothstep(0.90-width, 0.96+width, edge)) * (0.45 + 0.46*tread + 0.18*grain);
        }
        case 10u: { // pied nu : talon, voûte et cinq orteils, le gros côté intérieur
            let x = p.x * sign(i.seed);
            let ball = length(vec2((x+0.06)/0.69, (p.y-0.26+0.10*x)/0.28));
            let arch = length(vec2((x-0.30)/0.24, (p.y+0.06)/0.49));
            let heel = length(vec2((x-0.05)/0.46, (p.y+0.49)/0.28));
            var edge = min(ball, min(arch, heel));
            for (var n=0; n<5; n++) {
                let t = f32(n);
                let delta = vec2(x+0.54-0.34*t+0.014*t*t, p.y-0.68+0.018*t*t);
                edge = min(edge, length(delta * vec2(1.,1.76)) / (0.172-0.020*t));
            }
            let grain = noise(q*5.7) - 0.5;
            let width = clamp(0.06 * (length(ddx)+length(ddy)), 0.065, 0.46);
            coverage = (1.-smoothstep(0.91-width, 0.98+width, edge+grain*0.16)) * (0.76+0.27*grain);
        }
        default: { // goutte
            coverage = 1.-smoothstep(0.46,0.93,r);
            rgb += 0.40 * (1.-smoothstep(0.,0.31,length(p-vec2(-0.1,0.32))));
        }
    }
    let light = clamp(frame.ambient.rgb + 0.50*frame.sunlight.rgb,vec3(0.19),vec3(1.3));
    return vec4(rgb*light,1.) * (coverage*a);
}
