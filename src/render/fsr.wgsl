// Adaptation WGSL des passes EASU et RCAS en précision 32 bits.
// GPUOpen-Effects/FidelityFX-FSR, ffx-fsr/ffx_fsr1.h, v1.0.2 (a21ffb8).
// https://github.com/GPUOpen-Effects/FidelityFX-FSR/blob/a21ffb8f6c13233ba336352bdff293894c706575/ffx-fsr/ffx_fsr1.h
//
// FidelityFX Super Resolution Sample
//
// Copyright (c) 2021 Advanced Micro Devices, Inc. All rights reserved.
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files(the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and / or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions :
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

@group(1) @binding(0) var source: texture_2d<f32>;
@group(1) @binding(1) var<uniform> output_size: vec2<u32>;

// Les douze voisins doivent prolonger le bord de l'image. Une lecture hors
// texture dépendrait du pilote et risquerait de créer un liseré noir.
fn at(p: vec2<i32>) -> vec3<f32> {
    let last = vec2<i32>(textureDimensions(source)) - vec2<i32>(1);
    return textureLoad(source, clamp(p, vec2<i32>(0), last), 0).rgb;
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.5, 1.0, 0.5));
}

// Direction du contraste et régularité des deux pentes de part et d'autre
// du centre. Une inversion de pente limite l'allongement du filtre.
fn edge(a: f32, b: f32, c: f32, d: f32, e: f32) -> vec3<f32> {
    let lo = vec2<f32>(b, a);
    let hi = vec2<f32>(d, e);
    let gradient = hi - lo;
    let steep = max(abs(hi - c), abs(c - lo));
    let strength = min(abs(gradient) / max(steep, vec2<f32>(1e-6)), vec2<f32>(1.0));
    return vec3<f32>(gradient, dot(strength, strength));
}

struct Kernel {
    direction: vec2<f32>,
    stretch: vec2<f32>,
    lobe: f32,
};

// Approximation polynomiale de Lanczos 2. Le quatrième canal accumule
// les poids afin de normaliser la couleur une seule fois par pixel.
fn tap(k: Kernel, delta: vec2<f32>, color: vec3<f32>) -> vec4<f32> {
    let axis = k.direction;
    let v = vec2<f32>(dot(delta, axis), dot(delta, vec2<f32>(-axis.y, axis.x))) * k.stretch;
    let d2 = min(dot(v, v), 1.0 / k.lobe);
    let base = 0.4 * d2 - 1.0;
    let window = k.lobe * d2 - 1.0;
    let weight = (1.5625 * base * base - 0.5625) * window * window;
    return vec4<f32>(color, 1.0) * weight;
}

@fragment
fn fs_easu(in: VertexOutput) -> @location(0) vec4<f32> {
    // À 33 → 65 lignes, la ligne 32 tombe exactement sur la 16. Un UV
    // interpolé juste en dessous choisirait la ligne 15 et son voisinage.
    // Décaler d'un texel avant la division pour rester positif aux bords.
    let center = vec2<u32>(in.clip_position.xy) * 2u + vec2<u32>(1u);
    let numerator = center * textureDimensions(source) + output_size;
    let denominator = output_size * 2u;
    let cell = numerator / denominator;
    let base = vec2<i32>(cell) - vec2<i32>(1);
    let q = vec2<f32>(numerator - cell * denominator) / vec2<f32>(denominator);
    //       b c
    //     e f g h
    //     i j k l
    //       n o
    let b = at(base + vec2<i32>( 0, -1));
    let c = at(base + vec2<i32>( 1, -1));
    let e = at(base + vec2<i32>(-1,  0));
    let f = at(base);
    let g = at(base + vec2<i32>( 1,  0));
    let h = at(base + vec2<i32>( 2,  0));
    let i = at(base + vec2<i32>(-1,  1));
    let j = at(base + vec2<i32>( 0,  1));
    let k = at(base + vec2<i32>( 1,  1));
    let l = at(base + vec2<i32>( 2,  1));
    let n = at(base + vec2<i32>( 0,  2));
    let o = at(base + vec2<i32>( 1,  2));

    let ef = edge(luma(b), luma(e), luma(f), luma(g), luma(j));
    let eg = edge(luma(c), luma(f), luma(g), luma(h), luma(k));
    let ej = edge(luma(f), luma(i), luma(j), luma(k), luma(n));
    let ek = edge(luma(g), luma(j), luma(k), luma(l), luma(o));
    let shape = mix(mix(ef, eg, q.x), mix(ej, ek, q.x), q.y);
    var dir = vec2<f32>(1.0, 0.0);
    if (dot(shape.xy, shape.xy) >= 1.0 / 32768.0) {
        dir = normalize(shape.xy);
    }
    let strength = shape.z * shape.z * 0.25;
    let diagonal = 1.0 / max(abs(dir.x), abs(dir.y));
    let stretch = vec2<f32>(mix(1.0, diagonal, strength), 1.0 - 0.5 * strength);
    let kernel = Kernel(dir, stretch, mix(0.5, 0.21, strength));

    var sum = tap(kernel, vec2<f32>( 0.0, -1.0) - q, b);
    sum += tap(kernel, vec2<f32>( 1.0, -1.0) - q, c);
    sum += tap(kernel, vec2<f32>(-1.0,  0.0) - q, e);
    sum += tap(kernel, -q, f);
    sum += tap(kernel, vec2<f32>( 1.0,  0.0) - q, g);
    sum += tap(kernel, vec2<f32>( 2.0,  0.0) - q, h);
    sum += tap(kernel, vec2<f32>(-1.0,  1.0) - q, i);
    sum += tap(kernel, vec2<f32>( 0.0,  1.0) - q, j);
    sum += tap(kernel, vec2<f32>( 1.0,  1.0) - q, k);
    sum += tap(kernel, vec2<f32>( 2.0,  1.0) - q, l);
    sum += tap(kernel, vec2<f32>( 0.0,  2.0) - q, n);
    sum += tap(kernel, vec2<f32>( 1.0,  2.0) - q, o);
    // Les quatre texels les plus proches bornent les lobes négatifs.
    let lo = min(min(f, g), min(j, k));
    let hi = max(max(f, g), max(j, k));
    return vec4<f32>(clamp(sum.rgb / max(sum.a, 1e-6), lo, hi), 1.0);
}

@fragment
fn fs_rcas(in: VertexOutput) -> @location(0) vec4<f32> {
    let p = vec2<i32>(in.clip_position.xy);
    let b = at(p + vec2<i32>( 0, -1));
    let d = at(p + vec2<i32>(-1,  0));
    let e = at(p);
    let f = at(p + vec2<i32>( 1,  0));
    let h = at(p + vec2<i32>( 0,  1));
    let lo = min(min(b, d), min(f, h));
    let hi = max(max(b, d), max(f, h));

    // Limiter la netteté pour ne saturer aucun canal. Un voisinage tout
    // noir ou tout blanc dans un canal ne doit pas provoquer de division par zéro.
    let one = vec3<f32>(1.0);
    let eps = vec3<f32>(1e-6);
    let lower = min(lo, e) / max(4.0 * hi, eps);
    let upper = (one - max(hi, e)) / max(4.0 * (one - lo), eps);
    let bound = min(lower, upper);
    // Un demi-diaphragme sous la netteté maximale de RCAS.
    let lobe = -min(0.1875, min(bound.x, min(bound.y, bound.z))) * exp2(-0.5);
    let color = clamp((e + lobe * (b + d + f + h)) / (1.0 + 4.0 * lobe), vec3<f32>(0.0), one);
    // Retour au linéaire avant l'encodage sRGB effectué par la surface.
    return vec4<f32>(color * color, 1.0);
}
