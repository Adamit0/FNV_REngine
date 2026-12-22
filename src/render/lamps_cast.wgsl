// Remplissage des cartes d'ombre des lampes : le décor face par face, les personnages tuile par
// tuile. L'instance porte le numéro de sa vue dans `view`, le champ du fondu de détail, qui n'a
// pas de sens ici.
struct Views {
    matrix: array<mat4x4<f32>, VIEWS>,
};
@group(0) @binding(0) var<uniform> views: Views;
@group(1) @binding(0) var t_diffuse: texture_2d<f32>;
@group(1) @binding(1) var s_diffuse: sampler;

struct Vertex {
    @location(0) position: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(4) model_0: vec4<f32>,
    @location(5) model_1: vec4<f32>,
    @location(6) model_2: vec4<f32>,
    @location(7) model_3: vec4<f32>,
    @location(8) alpha_threshold: f32,
    @location(11) uv_matrix: vec4<f32>,
    @location(12) uv_offset: vec2<f32>,
    @location(14) view: f32,
};

struct Caster {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) alpha_threshold: f32,
    @location(2) @interpolate(flat) view: u32,
};

@vertex
fn vs_main(in: Vertex) -> Caster {
    let model = mat4x4<f32>(in.model_0, in.model_1, in.model_2, in.model_3);
    var out: Caster;
    out.view = u32(in.view);
    out.clip = views.matrix[out.view] * (model * vec4<f32>(in.position, 1.0));
    out.uv = mat2x2<f32>(in.uv_matrix.xy, in.uv_matrix.zw) * in.uv + in.uv_offset;
    out.alpha_threshold = in.alpha_threshold;
    return out;
}

@fragment
fn fs_cutout(in: Caster) {
    if (textureSample(t_diffuse, s_diffuse, in.uv).a < in.alpha_threshold) { discard; }
}

// Une lampe posée contre quelqu'un le voit sous un angle trop large pour sa tuile : ce qui en
// déborde irait s'inscrire chez la voisine.
@fragment
fn fs_person(in: Caster) {
    let alpha = textureSample(t_diffuse, s_diffuse, in.uv).a;
    let cell = vec2<u32>(in.clip.xy) / TILE;
    if (alpha < in.alpha_threshold || cell.x + cell.y * COLUMNS != in.view) { discard; }
}
