// Le sommet reçoit les deux demi-axes du rectangle en unités monde.
// Une trace épouse le mur, une volute reste face à l'œil.
struct Varyings {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint: vec4<f32>,
    @location(2) @interpolate(flat) shape: u32,
    @location(3) @interpolate(flat) seed: f32,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @location(0) centre: vec3<f32>,
        @location(1) u: vec3<f32>, @location(2) v: vec3<f32>,
        @location(3) tint: vec4<f32>, @location(4) shape: f32, @location(5) seed: f32) -> Varyings {
    var corners = array<vec2<f32>,6>(vec2(-1.,-1.), vec2(1.,-1.), vec2(-1.,1.),
                                      vec2(-1.,1.), vec2(1.,-1.), vec2(1.,1.));
    let q = corners[vertex];
    let p = centre + u*q.x + v*q.y;
    let fog = frame.fog_params;
    let fade = clamp((distance(p, frame.camera_pos.xyz) - fog.x) / max(1.,fog.y - fog.x), 0., 1.);
    return Varyings(frame.view_proj * vec4(p,1.), q, vec4(tint.rgb, tint.a*clamp(1.-fade*fog.z,0.,1.)), u32(shape), seed);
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
@fragment
fn fs_main(i: Varyings) -> @location(0) vec4<f32> {
    let p = i.uv;
    let r = length(p);
    let q = p * 3. + i.seed * 73.;
    let a = i.tint.a;
    var rgb = i.tint.rgb;
    var coverage = 0.;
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
        default: { // goutte
            coverage = 1.-smoothstep(0.46,0.93,r);
            rgb += 0.40 * (1.-smoothstep(0.,0.31,length(p-vec2(-0.1,0.32))));
        }
    }
    let light = clamp(frame.ambient.rgb + 0.50*frame.sunlight.rgb,vec3(0.19),vec3(1.3));
    return vec4(rgb*light,1.) * (coverage*a);
}
