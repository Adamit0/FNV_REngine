//! Arrondir au chargement les courbes que les normales dessinent déjà.
//!
//! Deux sommets séparés pour le placage d'une texture peuvent occuper le
//! même point. Décider la coupe sur l'arête géométrique, puis créer chaque
//! copie avec ses propres UV. Les plis et les plans restent tels quels.
//! Les triangles voisins se partagent toutes les coupes.

use super::{NifSubMesh, SkinBinding};
use std::collections::HashMap;

type Point = [f32; 3];
type Pair = [u32; 2];

/// Le lissage peut-il toucher ce modèle ? Ses dossiers suffisent à écarter ceux qu'il ignore.
pub fn reaches(path: &str) -> bool {
    !path.split(['/', '\\']).any(|dir| {
        ["trees", "landscape", "grass", "effects", "particles", "lod", "sky"]
            .iter()
            .any(|skip| dir.eq_ignore_ascii_case(skip))
    })
}

/// Les formes de peau suivent le squelette. Pour le décor, réserver la
/// seconde passe aux formes peu détaillées. Les particules et les plans de
/// végétation ont leur propre géométrie, tout comme les lointains.
pub fn model(model: &mut super::NifModel, path: &str, level: u8) {
    if level == 0 || !model.particle_systems.is_empty() || !reaches(path) {
        return;
    }
    let single = model.submeshes.len() == 1;
    for s in &mut model.submeshes {
        let count = s.triangle_count();
        if !s.animation.is_empty() || s.material.unlit {
            continue;
        }
        // Certains réservoirs sont marqués Alpha même avec des sommets
        // opaques. Écarter les halos et les fondus, pas ces cylindres.
        let attached = s.skin.is_some() || s.material.hair;
        let passes = if attached {
            level
        } else if count > 3072
            || s.material.blend == super::BlendMode::Additive
            || (s.material.blend == super::BlendMode::Alpha
                && (s.material.alpha < 1.0 || s.colors.iter().any(|c| c[3] < 255)))
        {
            continue;
        } else if count <= 768 {
            level
        } else {
            level.saturating_sub(1)
        };
        subdivide(s, passes, single && !attached && count <= 768);
    }
}

fn dot(a: Point, b: Point) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}

fn cross([a, b, c]: Point, [x, y, z]: Point) -> Point {
    [b * z - c * y, c * x - a * z, a * y - b * x]
}

fn unit(v: Point) -> Point {
    let len = dot(v, v).sqrt();
    if len > 0.0 { v.map(|x| x / len) } else { [0.0; 3] }
}

fn midpoint<const N: usize>(a: [f32; N], b: [f32; N]) -> [f32; N] {
    std::array::from_fn(|i| 0.5 * (a[i] + b[i]))
}

fn ordered(a: u32, b: u32) -> Pair {
    [a.min(b), a.max(b)]
}

/// À chaque point, une normale commune, ou zéro si ses copies forment
/// un angle vif (plus de 60°). Ne jamais ressouder les UV eux-mêmes.
fn weld(s: &NifSubMesh) -> (Vec<u32>, Vec<Point>) {
    let mut ids = HashMap::with_capacity(s.positions.len());
    let mut normals = vec![[0.0; 3]; s.positions.len()];
    let mut points = Vec::with_capacity(s.positions.len());
    for (i, (&p, &n)) in s.positions.iter().zip(&s.normals).enumerate() {
        let key = p.map(|v| if v == 0.0 { 0 } else { v.to_bits() });
        let id = *ids.entry(key).or_insert(i);
        points.push(id as u32);
        for (sum, part) in normals[id].iter_mut().zip(unit(n)) {
            *sum += part;
        }
    }
    for n in &mut normals {
        *n = unit(*n);
    }
    // Toutes les copies doivent rester dans le cône de 30° autour
    // de la moyenne, quel que soit l'ordre dans lequel elles arrivent.
    for (&id, &n) in points.iter().zip(&s.normals) {
        let axis = &mut normals[id as usize];
        if dot(*axis, unit(n)) < 0.866_025_4 {
            *axis = [0.; 3];
        }
    }
    (points, normals)
}

/// Milieu de la courbe cubique d'un triangle PN (Vlachos et al., 2001).
/// Les deux plans tangents doivent suggérer une même courbure, sans pli.
fn bend(a: Point, b: Point, na: Point, nb: Point) -> Option<Point> {
    if dot(na, nb) < 0.5 {
        return None;
    }
    let d = sub(b, a);
    let (u, v) = (dot(d, na), dot(d, nb));
    if u * v >= 0.0 || (u + v).abs() > (u - v).abs() * 0.75 {
        return None;
    }
    let shift: Point = std::array::from_fn(|i| (v * nb[i] - u * na[i]) * 0.125);
    // Une correction inférieure à 1 % de la longueur laisse le segment intact.
    (dot(shift, shift) > 0.0001 * dot(d, d)).then_some(shift)
}

struct Edge {
    side: Point,
    shift: Point,
    uses: u32,
    forward: bool,
    rim: bool,
}

/// Un cerclage en relief est parfois une bande sans épaisseur. Si seul le
/// bois s'arrondit, il traverse le métal. Sur un objet rigide d'une seule
/// pièce, suivre aussi les bords qui forment un anneau entièrement courbe.
/// Laisser fixes les bords libres, les fourches et les coins.
fn rims(edges: &mut HashMap<Pair, Edge>, positions: &[Point]) {
    let mut next = vec![None; positions.len()];
    let mut entered = vec![false; positions.len()];
    for (&[a, b], e) in edges.iter() {
        if e.uses != 1 || e.shift == [0.; 3] {
            continue;
        }
        let (a, b) = if e.forward { (a, b) } else { (b, a) };
        if std::mem::replace(&mut entered[b as usize], true) || next[a as usize].replace(b).is_some() {
            return;
        }
    }
    let mut ring = Vec::new();
    for start in 0..next.len() as u32 {
        let mut a = start;
        ring.clear();
        while let Some(b) = next[a as usize].take() {
            ring.push(a);
            a = b;
        }
        let n = ring.len();
        if a != start || n < 8 {
            continue;
        }
        let point = |i: usize| positions[ring[i % n] as usize];
        let dir = |i: usize| unit(sub(point(i + 1), point(i)));
        let axis = unit((0..n).fold([0.; 3], |sum, i| {
            let area = cross(sub(point(i), point(0)), sub(point(i + 1), point(0)));
            std::array::from_fn(|k| sum[k] + area[k])
        }));
        if axis != [0.; 3] && (0..n).all(|i| dot(dir(i), dir(i + 1)) >= 0.5 && dot(dir(i), axis).abs() < 0.02)
        {
            for i in 0..n {
                let edge = edges.get_mut(&ordered(ring[i], ring[(i + 1) % n])).unwrap();
                edge.rim = true;
                // Garder toute la courbe dans le plan de l'anneau.
                let vertical = dot(edge.shift, axis);
                edge.shift = std::array::from_fn(|k| edge.shift[k] - vertical * axis[k]);
            }
        }
    }
}

fn cuts(s: &NifSubMesh, ids: &[u32], normals: &[Point], bands: bool) -> HashMap<Pair, Edge> {
    let mut edges = HashMap::new();
    for face in s.indices.as_chunks::<3>().0 {
        let [i, j, k] = [0, 1, 2].map(|t| ids[face[t] as usize]);
        let [p, q, r] = [i, j, k].map(|t| s.positions[t as usize]);
        let area = cross(sub(q, p), sub(r, p));
        let side = unit(area);
        // Borner le déplacement par la plus petite hauteur du triangle,
        // y compris sur la seconde passe et sur les faces très étroites.
        let longest = [sub(q, p), sub(r, p), sub(r, q)].map(|d| dot(d, d)).into_iter().fold(0.0, f32::max);
        for (x, y) in [(i, j), (j, k), (k, i)] {
            let key = ordered(x, y);
            let [a, b] = key.map(|t| t as usize);
            let (p, q) = (s.positions[a], s.positions[b]);
            let Some(shift) = bend(p, q, normals[a], normals[b]) else {
                continue;
            };
            let edge = edges.entry(key).or_insert(Edge { side, shift, uses: 0, forward: x < y, rim: false });
            edge.uses += 1;
            let lateral = cross(side, shift);
            if (edge.uses > 1 && edge.forward == (x < y))
                || dot(edge.side, side) < 0.5
                || dot(lateral, lateral) * longest >= 0.0225 * dot(area, area)
                || dot(shift, shift) * longest >= 0.49 * dot(area, area)
            {
                edge.shift = [0.0; 3];
            }
        }
    }
    if bands {
        rims(&mut edges, &s.positions);
        // Ces surfaces superposées se touchent presque. Garder une marge
        // sur l'ensemble de la forme, bandes et support compris.
        if edges.values().any(|e| e.rim) {
            for e in edges.values_mut() {
                e.shift = e.shift.map(|v| v * 0.75);
            }
        }
    }
    edges.retain(|_, e| (e.uses == 2 || e.rim) && e.shift != [0.0; 3]);
    edges
}

/// Un os commun s'additionne avant de retenir les quatre poids les plus
/// forts. À poids égal, l'ordre des deux extrémités ne doit rien changer.
fn skin(binding: &mut SkinBinding, a: usize, b: usize) {
    let mut weights = [(0u8, 0.0f32); 8];
    let mut count = 0;
    for i in [a, b] {
        for (bone, w) in binding.bone_of[i].into_iter().zip(binding.weight_of[i]) {
            if w <= 0.0 || !w.is_finite() {
                continue;
            }
            if let Some(entry) = weights[..count].iter_mut().find(|e| e.0 == bone) {
                entry.1 += w;
            } else {
                weights[count] = (bone, w);
                count += 1;
            }
        }
    }
    weights[..count].sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let sum: f32 = weights[..4].iter().map(|e| e.1).sum();
    binding.bone_of.push(std::array::from_fn(|i| weights[i].0));
    binding.weight_of.push(if sum > 0.0 {
        std::array::from_fn(|i| weights[i].1 / sum)
    } else {
        [1.0, 0.0, 0.0, 0.0]
    });
}

fn insert(s: &mut NifSubMesh, pair: Pair, shift: Point) -> u32 {
    let [a, b] = pair.map(|i| i as usize);
    let id = s.positions.len() as u32;
    let point = midpoint(s.positions[a], s.positions[b]);
    s.positions.push(std::array::from_fn(|i| point[i] + shift[i]));
    s.normals.push(unit(midpoint(s.normals[a], s.normals[b])));
    if !s.uvs.is_empty() {
        s.uvs.push(midpoint(s.uvs[a], s.uvs[b]));
    }
    if !s.colors.is_empty() {
        s.colors.push(std::array::from_fn(|i| {
            (u16::from(s.colors[a][i]) + u16::from(s.colors[b][i])).div_ceil(2) as u8
        }));
    }
    if let Some(binding) = &mut s.skin {
        skin(binding, a, b);
    }
    id
}

fn divide(s: &mut NifSubMesh, parents: &mut Vec<Pair>, bands: bool) {
    let (ids, normals) = weld(s);
    let cuts = cuts(s, &ids, &normals, bands);
    if cuts.is_empty() {
        return;
    }
    let original = std::mem::take(&mut s.indices);
    s.indices.reserve(original.len() + 6 * cuts.len());
    let mut indices = HashMap::with_capacity(cuts.len());
    for tri in original.as_chunks::<3>().0 {
        let mut p = [tri[0], tri[1], tri[2]];
        let mut mid = [(0, 1), (1, 2), (2, 0)].map(|(a, b)| {
            let pair = ordered(p[a], p[b]);
            let [x, y] = pair.map(|i| ids[i as usize]);
            let edge = cuts.get(&ordered(x, y))?;
            Some(*indices.entry(pair).or_insert_with(|| {
                parents.push(pair);
                insert(s, pair, edge.shift)
            }))
        });
        // Tourner les trois indices pour que les côtés coupés viennent en
        // premier. Le sens de la face et la diagonale du voisin sont préservés.
        for _ in 0..2 {
            if mid[0].is_some() && (mid[1].is_some() || mid[2].is_none()) {
                break;
            }
            p.rotate_left(1);
            mid.rotate_left(1);
        }
        let [a, b, c] = p;
        match mid {
            [Some(u), Some(v), Some(w)] => s.indices.extend([a, u, w, b, v, u, c, w, v, u, v, w]),
            [Some(u), Some(v), None] => {
                let length = |x: u32, y: u32| {
                    let d = sub(s.positions[x as usize], s.positions[y as usize]);
                    dot(d, d)
                };
                s.indices.extend([u, b, v]);
                if length(a, v) <= length(u, c) {
                    s.indices.extend([a, u, v, a, v, c]);
                } else {
                    s.indices.extend([a, u, c, u, v, c]);
                }
            }
            [Some(u), None, None] => s.indices.extend([a, u, c, u, b, c]),
            _ => s.indices.extend_from_slice(tri),
        }
    }
}

/// Les indices du NIF restent valides. Pour chaque point ajouté, donner
/// ses deux parents dans l'ordre de création, y compris à la seconde passe.
pub fn refine(s: &mut NifSubMesh, level: u8) -> Vec<Pair> {
    subdivide(s, level, false)
}

fn subdivide(s: &mut NifSubMesh, level: u8, bands: bool) -> Vec<Pair> {
    let mut parents = Vec::new();
    let n = s.positions.len();
    if level == 0
        || n == 0
        || s.triangle_count() > 8192
        || s.dismember_cap
        || s.material.grass
        || s.normals.len() != n
        || (!s.uvs.is_empty() && s.uvs.len() != n)
        || (!s.colors.is_empty() && s.colors.len() != n)
        || s.skin.as_ref().is_some_and(|b| b.bone_of.len() != n || b.weight_of.len() != n)
        || !s.indices.len().is_multiple_of(3)
        || s.indices.iter().any(|&i| i as usize >= n)
        || s.positions.iter().chain(&s.normals).flatten().any(|v| !v.is_finite())
    {
        return parents;
    }
    for _ in 0..level.min(2) {
        let old = parents.len();
        divide(s, &mut parents, bands);
        if old == parents.len() {
            break;
        }
    }
    parents
}

#[cfg(test)]
mod tests {
    use super::*;

    // Deux faces tournées vers +Z, séparées par une couture de texture.
    fn arc() -> NifSubMesh {
        let a = [-0.4, 0., 1.];
        let b = [0.4, 0., 1.];
        NifSubMesh {
            positions: vec![
                [0., 0., 0.],
                [1., 0., 0.],
                [0., 1., 0.],
                [1., 0., 0.],
                [0., -0., 0.],
                [1., -1., 0.],
            ],
            normals: vec![a, b, a, b, a, b],
            indices: vec![0, 1, 2, 3, 4, 5],
            uvs: vec![[0., 0.], [1., 0.], [0., 0.], [1., 1.], [0., 1.], [1., 1.]],
            colors: vec![[0; 4], [255; 4], [0; 4], [255; 4], [0; 4], [0; 4]],
            ..Default::default()
        }
    }

    #[test]
    fn both_sides_of_a_seam_follow_the_same_arc_with_their_own_uvs() {
        let mut s = arc();
        let original = s.positions.clone();
        assert_eq!(refine(&mut s, 1), [[0, 1], [3, 4]]);
        assert_eq!(s.triangle_count(), 4);
        assert_eq!(&s.positions[..6], original);
        assert_eq!(s.positions[6], s.positions[7]);
        assert!(s.positions[6][2] > 0.);
        assert_eq!(&s.uvs[6..], [[0.5, 0.], [0.5, 1.]]);
        assert_eq!(s.colors[6], [128; 4]);
        assert_eq!(s.normals[6], [0., 0., 1.]);
        let mut high = arc();
        assert!(refine(&mut high, 2).len() > 2);
        for (p, uv) in high.positions.iter().zip(&high.uvs).skip(6) {
            if p[1] == 0. {
                assert!(high.positions.iter().zip(&high.uvs).any(|(q, v)| p == q && v[1] != uv[1]));
            }
        }
        for t in high.indices.as_chunks::<3>().0 {
            let [a, b, c] = [0, 1, 2].map(|i| high.positions[t[i] as usize]);
            assert!(cross(sub(b, a), sub(c, a))[2] > 0.);
        }
    }

    #[test]
    fn flat_faces_creases_thin_triangles_and_bad_indices_stay_untouched() {
        let mut s = arc();
        assert!(refine(&mut s, 0).is_empty());
        s.normals.fill([0., 0., 1.]);
        assert!(refine(&mut s, 2).is_empty());
        let mut crease = arc();
        crease.normals[3] = [0., 1., 0.];
        let mut flat = arc();
        flat.positions[5][1] = -0.0001;
        let mut bad = arc();
        bad.indices[0] = 99;
        let mut open = arc();
        open.indices.truncate(3);
        let mut triple = arc();
        triple.indices.extend([0, 1, 2]);
        for mut s in [crease, flat, bad, open, triple] {
            let before = s.indices.clone();
            assert!(refine(&mut s, 2).is_empty());
            assert_eq!(s.indices, before);
        }
    }

    #[test]
    fn a_round_band_follows_the_surface_but_an_open_strip_keeps_its_ends() {
        let mut band = NifSubMesh::default();
        for z in [0., 0.5] {
            for i in 0..12 {
                let (y, x) = (i as f32 * std::f32::consts::TAU / 12.).sin_cos();
                band.positions.push([x, y, z]);
                band.normals.push([x, y, 0.]);
            }
        }
        for i in 0..12 {
            let j = (i + 1) % 12;
            band.indices.extend([i, j, i + 12, j, j + 12, i + 12]);
        }
        let mut object = super::super::NifModel { submeshes: vec![band], ..Default::default() };
        model(&mut object, "Trees/pin.nif", 2);
        assert_eq!(object.submeshes[0].positions.len(), 24);
        let mut open = object.clone();
        open.submeshes[0].indices.truncate(11 * 6);
        for (mesh, expected) in [(&mut object, 48), (&mut open, 12)] {
            model(mesh, "clutter/objet.nif", 2);
            let bottom: Vec<_> = mesh.submeshes[0].positions.iter().filter(|p| p[2] == 0.).collect();
            assert_eq!(bottom.len(), expected);
            assert!(bottom.iter().all(|p| p[0].hypot(p[1]) > 0.98));
        }
    }

    #[test]
    fn common_bones_add_before_truncation_and_weights_sum_to_one() {
        let mut binding = SkinBinding {
            bone_of: vec![[0, 1, 2, 3], [6, 5, 4, 3]],
            weight_of: vec![[0.3, 0.3, 0.2, 0.2]; 2],
            ..Default::default()
        };
        for (i, j) in [(0, 1), (1, 0)] {
            skin(&mut binding, i, j);
            assert_eq!(binding.bone_of.last(), Some(&[3, 0, 1, 5]));
            assert!((binding.weight_of.last().unwrap().iter().sum::<f32>() - 1.).abs() < 1e-6);
        }
        assert_eq!(binding.weight_of[2], binding.weight_of[3]);
    }
}
