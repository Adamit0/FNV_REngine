//! Donner du volume aux rochers, au palier « Ultra ».
//!
//! Une falaise du jeu a quelques centaines de triangles, longs comme une voiture : tout ce qui la
//! ferait passer pour de la pierre est peint. Ici elle est redécoupée jusqu'à une maille d'une
//! trentaine de centimètres, puis taillée : de grands éclats plats qui se coupent en arêtes, comme
//! casse la roche, et des strates pour ce qui est haut.
//!
//! Le relief ne dépend que de la place du point dans le modèle. Deux copies d'un point, aux coutures de
//! la texture, vont donc au même endroit. Les bords ouverts, où la pièce rejoint la suivante, ne
//! bougent pas. La collision reste celle du jeu : la taille creuse plus qu'elle n'ajoute, pour que les
//! pieds ne s'enfoncent pas.

use super::ModelVertex;
use crate::formats::nif::NifSubMesh;
use super::camera::{vec3_cross as cross, vec3_dot as dot, vec3_normalize as unit};
use std::collections::HashMap;

type Point = [f32; 3];

/// De combien une paroi peut sortir de la surface d'origine, et y rentrer.
const OUT: f32 = 6.0;
const IN: f32 = 20.0;
/// La même chose là où l'on marche : cinq centimètres sous le pied, pas trente.
const OUT_UNDERFOOT: f32 = 1.5;
const IN_UNDERFOOT: f32 = 4.0;
/// Bornes de la maille, en unités : sept et trente-cinq centimètres.
const MESH: (f32, f32) = (5.0, 24.0);
/// Triangles visés pour les plus grandes falaises.
const BUDGET: f32 = 45_000.0;
/// Au-delà, la pièce est déjà fine, et la redécouper pèserait trop.
const MOST: usize = 60_000;

fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|k| a[k] - b[k])
}

fn key(p: Point) -> [u32; 3] {
    p.map(|c| if c == 0.0 { 0 } else { c.to_bits() })
}

/// Ce que le même modèle pose sur la roche : une nappe de gravats, un ruban d'éboulis. Elle ne suit pas la
/// taille, et resterait en l'air au-dessus d'un creux.
#[derive(Default)]
pub(super) struct Laid(HashMap<[i32; 3], Vec<Point>>);

impl Laid {
    /// La roche ne bouge pas sous la nappe, et retrouve tout son relief à cette distance.
    const FREE: f32 = 90.0;
    const HELD: f32 = 30.0;

    pub(super) fn new<'a>(shapes: impl Iterator<Item = &'a NifSubMesh>) -> Self {
        let mut laid = Self::default();
        for s in shapes {
            for t in s.indices.as_chunks::<3>().0 {
                let [Some(&a), Some(&b), Some(&c)] = t.map(|i| s.positions.get(i as usize)) else { continue };
                let (e, f) = (sub(b, a), sub(c, a));
                let long = dot(e, e).max(dot(f, f)).max(dot(sub(c, b), sub(c, b))).sqrt();
                let steps = ((long / 30.0).ceil() as usize).clamp(1, 40);
                for i in 0..=steps {
                    for j in 0..=steps - i {
                        let (u, v) = (i as f32 / steps as f32, j as f32 / steps as f32);
                        let p: Point = std::array::from_fn(|k| a[k] + e[k] * u + f[k] * v);
                        let cell = laid.0.entry(Self::cell(p)).or_default();
                        // Un point tous les quinze centimètres suffit.
                        if cell.iter().all(|&q| dot(sub(p, q), sub(p, q)) > 100.0) {
                            cell.push(p);
                        }
                    }
                }
            }
        }
        laid
    }

    fn cell(p: Point) -> [i32; 3] {
        p.map(|v| (v / Self::FREE).floor() as i32)
    }

    /// La part du relief qu'un point peut prendre.
    fn freedom(&self, p: Point) -> f32 {
        if self.0.is_empty() {
            return 1.0;
        }
        let base = Self::cell(p);
        let mut near = Self::FREE * Self::FREE;
        for i in 0..27 {
            let cell = [base[0] + i % 3 - 1, base[1] + i / 3 % 3 - 1, base[2] + i / 9 - 1];
            for &q in self.0.get(&cell).into_iter().flatten() {
                near = near.min(dot(sub(p, q), sub(p, q)));
            }
        }
        ((near.sqrt() - Self::HELD) / (Self::FREE - Self::HELD)).clamp(0.0, 1.0)
    }
}

/// La version de près d'une roche. `None` si elle est déjà assez fine.
pub(super) fn carve(vertices: &[ModelVertex], indices: &[u32], laid: &Laid) -> Option<(Vec<ModelVertex>, Vec<u32>)> {
    if indices.is_empty() || indices.len() > MOST {
        return None;
    }
    let (low, high) = vertices.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(low, high), v| {
        (std::array::from_fn(|k| low[k].min(v.position[k])), std::array::from_fn(|k| high[k].max(v.position[k])))
    });
    let size = dot(sub(high, low), sub(high, low)).sqrt();
    let area: f32 = indices.as_chunks::<3>().0.iter().map(|t| {
        let [a, b, c] = t.map(|i| vertices[i as usize].position);
        let n = cross(sub(b, a), sub(c, a));
        0.5 * dot(n, n).sqrt()
    }).sum();
    let mesh = (size / 45.0).clamp(MESH.0, MESH.1).max((area / (0.35 * BUDGET)).sqrt());

    let (mut verts, mut tris) = (vertices.to_vec(), indices.to_vec());
    for _ in 0..7 {
        if !divide(&mut verts, &mut tris, laid, mesh * 1.35) {
            break;
        }
    }
    chisel(&mut verts, &tris, laid, size, mesh);
    Some((verts, tris))
}

/// Coupe en deux chaque arête plus longue que `limit`. Seules ses extrémités en décident : les deux
/// faces qui la partagent la coupent au même point.
fn divide(verts: &mut Vec<ModelVertex>, tris: &mut Vec<u32>, laid: &Laid, limit: f32) -> bool {
    let mut normals: HashMap<[u32; 3], Point> = HashMap::with_capacity(verts.len());
    for v in verts.iter() {
        let sum = normals.entry(key(v.position)).or_default();
        *sum = std::array::from_fn(|k| sum[k] + v.normal[k]);
    }
    let mut middles = HashMap::new();
    let mut next = Vec::with_capacity(tris.len() * 2);
    let mut cut = |verts: &mut Vec<ModelVertex>, a: u32, b: u32| -> Option<u32> {
        let pair = (a.min(b), a.max(b));
        let (u, v) = (verts[pair.0 as usize], verts[pair.1 as usize]);
        let edge = sub(v.position, u.position);
        let long = dot(edge, edge).sqrt();
        // Quand toutes les arêtes sont assez courtes, la table reste vide.
        if long <= limit {
            return None;
        }
        Some(*middles.entry(pair).or_insert_with(|| {
            // Flèche de l'arc que les deux normales dessinent, bornée : la silhouette s'arrondit un
            // peu avant d'être taillée.
            let (nu, nv) = (unit(normals[&key(u.position)]), unit(normals[&key(v.position)]));
            let bow = (dot(edge, sub(nv, nu)) * 0.09).clamp(-0.05 * long, 0.05 * long).clamp(-4.0, 1.5);
            let middle: Point = std::array::from_fn(|k| (u.position[k] + v.position[k]) * 0.5);
            // Un point courbé entraîne tout ce qu'on découpera ensuite autour, nappe comprise.
            let bow = if laid.0.is_empty() { bow } else { 0.0 };
            // Même somme dans les deux sens : l'ordre des extrémités change d'une copie à l'autre.
            let n = unit(std::array::from_fn(|k| nu[k] + nv[k]));
            verts.push(ModelVertex {
                position: std::array::from_fn(|k| middle[k] + n[k] * bow),
                normal: unit(std::array::from_fn(|k| u.normal[k] + v.normal[k])),
                uv: std::array::from_fn(|k| (u.uv[k] + v.uv[k]) * 0.5),
                color: std::array::from_fn(|k| u.color[k].midpoint(v.color[k])),
            });
            verts.len() as u32 - 1
        }))
    };
    for &[a, b, c] in tris.as_chunks::<3>().0 {
        let m = [cut(verts, a, b), cut(verts, b, c), cut(verts, c, a)];
        // Tourner la face pour que les cas à une et deux coupes n'en fassent qu'un chacun.
        let turn = match m {
            [Some(_), None, None] | [Some(_), Some(_), None] => 0,
            [None, Some(_), _] => 1,
            [_, None, Some(_)] => 2,
            _ => 0,
        };
        let v: [u32; 3] = std::array::from_fn(|k| [a, b, c][(k + turn) % 3]);
        let m: [Option<u32>; 3] = std::array::from_fn(|k| m[(k + turn) % 3]);
        match m {
            [Some(x), Some(y), Some(z)] => next.extend([v[0], x, z, x, v[1], y, z, y, v[2], x, y, z]),
            [Some(x), Some(y), None] => {
                next.extend([x, v[1], y]);
                let gap = |p: u32, q: u32| {
                    let d = sub(verts[p as usize].position, verts[q as usize].position);
                    dot(d, d)
                };
                // La diagonale la plus courte du quadrilatère qui reste.
                if gap(v[0], y) < gap(x, v[2]) {
                    next.extend([v[0], x, y, v[0], y, v[2]]);
                } else {
                    next.extend([v[0], x, v[2], x, y, v[2]]);
                }
            }
            [Some(x), None, None] => next.extend([v[0], x, v[2], x, v[1], v[2]]),
            _ => next.extend(v),
        }
    }
    let changed = next.len() != tris.len();
    *tris = next;
    changed
}

/// Déplace chaque point le long de sa normale, puis refait les normales.
fn chisel(verts: &mut [ModelVertex], tris: &[u32], laid: &Laid, size: f32, mesh: f32) {
    let mut ids: HashMap<[u32; 3], u32> = HashMap::with_capacity(verts.len());
    let mut points: Vec<Point> = Vec::with_capacity(verts.len());
    let of: Vec<u32> = verts.iter().map(|v| {
        *ids.entry(key(v.position)).or_insert_with(|| {
            points.push(v.position);
            points.len() as u32 - 1
        })
    }).collect();
    let faces: Vec<[u32; 3]> = tris.as_chunks::<3>().0.iter().map(|t| t.map(|i| of[i as usize])).collect();
    let smooth = |points: &[Point]| {
        let mut sums = vec![[0.0f32; 3]; points.len()];
        for f in &faces {
            let [a, b, c] = f.map(|i| points[i as usize]);
            let n = cross(sub(b, a), sub(c, a));
            for &i in f {
                let sum = &mut sums[i as usize];
                *sum = std::array::from_fn(|k| sum[k] + n[k]);
            }
        }
        sums.into_iter().map(unit).collect::<Vec<Point>>()
    };
    let mut uses: HashMap<(u32, u32), i32> = HashMap::with_capacity(faces.len() * 3 / 2);
    for f in &faces {
        for (a, b) in [(f[0], f[1]), (f[1], f[2]), (f[2], f[0])] {
            *uses.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let mut held = vec![false; points.len()];
    for (&(a, b), _) in uses.iter().filter(|(_, n)| **n != 2) {
        (held[a as usize], held[b as usize]) = (true, true);
    }
    let before = smooth(&points);
    let after: Vec<Point> = points.iter().zip(&before).zip(&held).map(|((&p, &n), &held)| {
        let shift = if held { 0.0 } else { depth(p, n, size, mesh) * laid.freedom(p) };
        std::array::from_fn(|k| p[k] + n[k] * shift)
    }).collect();
    let bent = smooth(&after);
    // Les creux gardent la poussière et l'ombre. De combien les voisins d'un point le dominent :
    let mut around = vec![([0.0f32; 3], 0.0f32); after.len()];
    for f in &faces {
        for (a, b) in [(f[0], f[1]), (f[1], f[2]), (f[2], f[0])] {
            let (sum, count) = &mut around[a as usize];
            *sum = std::array::from_fn(|k| sum[k] + after[b as usize][k] - points[b as usize][k]);
            *count += 1.0;
        }
    }
    for (v, &id) in verts.iter_mut().zip(&of) {
        let id = id as usize;
        v.position = after[id];
        // La normale du fichier porte des plis voulus : n'y ajouter que ce que la taille a changé.
        let normal = unit(std::array::from_fn(|k| v.normal[k] + bent[id][k] - before[id][k]));
        if dot(normal, normal) > 0.5 {
            v.normal = normal;
        }
        let (sum, count) = around[id];
        let own = sub(after[id], points[id]);
        let hollow = dot(sub(sum.map(|c| c / count.max(1.0)), own), bent[id]) / mesh;
        let shade = 1.0 - (hollow * 2.6).clamp(0.0, 0.42);
        for c in &mut v.color[..3] {
            *c = (f32::from(*c) * shade) as u8;
        }
    }
}

/// Le relief en un point : positif vers le dehors.
fn depth(p: Point, n: Point, size: f32, mesh: f32) -> f32 {
    let mut total = 0.0;
    // Des éclats du tiers de la pierre jusqu'à ce que la maille ne puisse plus les dessiner.
    let mut wave = (size * 0.3).clamp(18.0, 170.0);
    while wave >= 2.6 * mesh {
        total += facet(p, wave) * wave * 0.19;
        wave *= 0.47;
    }
    // Ce qui est haut s'est déposé en couches, qui ressortent sur les parois et pas sur le dessus.
    if size > 260.0 {
        let steep = 1.0 - n[2].abs();
        let layer = (p[2] + 9.0 * noise(p.map(|v| v / 190.0))) / 58.0;
        let edge = layer - layer.floor();
        let ledge = if edge < 0.8 { edge / 0.8 } else { (1.0 - edge) / 0.2 };
        total += steep * (ledge - 0.5) * 9.0;
    }
    // Bornes douces : au-delà, le relief s'écrase au lieu de se couper net.
    let flat = ((n[2] - 0.45) / 0.3).clamp(0.0, 1.0);
    let scale = (size / 320.0).clamp(0.12, 1.0);
    let bound = match total > 0.0 {
        true => OUT * scale * (1.0 - flat) + OUT_UNDERFOOT.min(OUT * scale) * flat,
        false => IN * scale * (1.0 - flat) + IN_UNDERFOOT.min(IN * scale) * flat,
    };
    bound * (total / bound).tanh()
}

fn hash(cell: [i32; 3], salt: u32) -> f32 {
    let mut h = (cell[0] as u32).wrapping_mul(0x8da6_b343) ^ (cell[1] as u32).wrapping_mul(0xd816_3841) ^ (cell[2] as u32).wrapping_mul(0xcb1a_b31f) ^ salt.wrapping_mul(0x9e37_79b9);
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
    ((h ^ (h >> 15)) >> 8) as f32 / 16_777_216.0
}

/// Des plans inclinés au hasard, un par germe d'un pavage irrégulier, qui se coupent en arêtes : le
/// plus haut des deux plus proches l'emporte. Entre -1 et 1 environ.
fn facet(p: Point, wave: f32) -> f32 {
    let q = p.map(|v| v / wave);
    let base = q.map(|v| v.floor() as i32);
    let mut near = [(f32::MAX, [0; 3], [0.; 3]); 2];
    for i in 0..27 {
        let cell = [base[0] + i % 3 - 1, base[1] + i / 3 % 3 - 1, base[2] + i / 9 - 1];
        let away: Point = std::array::from_fn(|k| q[k] - cell[k] as f32 - hash(cell, k as u32));
        let far = dot(away, away);
        if far < near[0].0 {
            near = [(far, cell, away), near[0]];
        } else if far < near[1].0 {
            near[1] = (far, cell, away);
        }
    }
    // La pente et la hauteur ne servent pas à départager les distances.
    // Les calculer seulement pour les deux plans qui donnent la surface.
    let height = |(far, cell, away): (f32, [i32; 3], Point)| {
        if far == f32::MAX {
            return 0.0;
        }
        let tilt: Point = std::array::from_fn(|k| hash(cell, 3 + k as u32) * 2.0 - 1.0);
        dot(away, tilt) + 0.7 * (hash(cell, 6) - 0.5)
    };
    // Fondre les deux plans autour de leur frontière : la maille ne sait pas dessiner une marche.
    let border = (near[1].0.sqrt() - near[0].0.sqrt()).clamp(0.0, 0.35) / 0.35;
    let mix = 0.5 + 0.5 * border;
    height(near[0]) * mix + height(near[1]) * (1.0 - mix)
}

fn noise(p: Point) -> f32 {
    let base = p.map(f32::floor);
    let t: Point = std::array::from_fn(|k| {
        let f = p[k] - base[k];
        f * f * (3.0 - 2.0 * f)
    });
    (0..8).map(|i: i32| {
        let corner = [i & 1, i >> 1 & 1, i >> 2 & 1];
        let weight: f32 = (0..3).map(|k| if corner[k] == 1 { t[k] } else { 1.0 - t[k] }).product();
        weight * hash(std::array::from_fn(|k| base[k] as i32 + corner[k]), 9)
    }).sum::<f32>() * 2.0 - 1.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::shaders;

    /// Un bloc fermé, chaque face avec ses propres sommets, comme aux coutures d'un vrai rocher.
    fn block(half: f32) -> (Vec<ModelVertex>, Vec<u32>) {
        let corner = |i: u32| -> Point { std::array::from_fn(|k| if i >> k & 1 == 1 { half } else { -half }) };
        let faces = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let vertices: Vec<ModelVertex> = faces.iter().flat_map(|&[a, b, c, d]| [a, b, c, a, c, d]).collect::<Vec<u32>>()
            .as_chunks::<3>().0.iter().flat_map(|t| {
                let [a, b, c] = t.map(corner);
                let normal = unit(cross(sub(b, a), sub(c, a)));
                [a, b, c].map(|position| ModelVertex { position, normal, uv: [0.0; 2], color: shaders::OPAQUE_WHITE })
            }).collect();
        let indices = (0..vertices.len() as u32).collect();
        (vertices, indices)
    }

    fn uses(vertices: &[ModelVertex], indices: &[u32]) -> HashMap<([u32; 3], [u32; 3]), u32> {
        let mut uses = HashMap::new();
        for t in indices.as_chunks::<3>().0 {
            let p = t.map(|i| key(vertices[i as usize].position));
            for (a, b) in [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])] {
                *uses.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        uses
    }

    #[test]
    fn only_a_shared_edge_longer_than_the_limit_gets_a_midpoint() {
        let limit = 8.0f32;
        for length in [limit.next_down(), limit, limit.next_up()] {
            let mut verts: Vec<_> = [[0., 0., 0.], [length, 0., 0.], [4., 3., 0.], [4., -3., 0.]]
                .into_iter().map(|position| ModelVertex {
                    position, normal: [0., 0., 1.], uv: [0.; 2], color: shaders::OPAQUE_WHITE,
                }).collect();
            let mut tris = vec![0, 1, 2, 1, 0, 3];
            assert_eq!(divide(&mut verts, &mut tris, &Laid::default(), limit), length > limit);
            if length > limit {
                assert_eq!(verts.len(), 5);
                assert_eq!(tris, [0, 4, 2, 4, 1, 2, 1, 4, 3, 4, 0, 3]);
            } else {
                assert_eq!(verts.len(), 4);
                assert_eq!(tris, [0, 1, 2, 1, 0, 3]);
            }
        }
    }

    #[test]
    fn a_carved_block_is_closed_fine_and_close_to_the_original() {
        let (vertices, indices) = block(150.0);
        let (fine, tris) = carve(&vertices, &indices, &Laid::default()).unwrap();
        assert!(tris.len() > 40 * indices.len());
        assert!(uses(&fine, &tris).values().all(|&n| n == 2), "une fente");
        let reach = 150.0 + OUT + 1.6 * 7.0;
        assert!(OUT + 4.0 <= crate::render::rocks::SWELL);
        assert!(fine.iter().all(|v| v.position.iter().all(|c| c.abs() <= reach)));
        // Le relief se voit : les points d'une face ne sont plus dans son plan.
        let top: Vec<f32> = fine.iter().filter(|v| v.position[2] > 130.0 && v.position[0].abs() < 100.0 && v.position[1].abs() < 100.0).map(|v| v.position[2]).collect();
        let (low, high) = top.iter().fold((f32::MAX, f32::MIN), |(l, h), &z| (l.min(z), h.max(z)));
        assert!(high - low > 3.0, "{low} {high}");
    }

    #[test]
    fn what_lies_on_the_rock_keeps_touching_it() {
        let (vertices, indices) = block(150.0);
        let sheet = NifSubMesh {
            positions: vec![[-40.0, -40.0, 151.0], [40.0, -40.0, 151.0], [0.0, 50.0, 151.0]],
            indices: vec![0, 1, 2],
            ..Default::default()
        };
        let gap = |laid: &Laid| {
            let (fine, _) = carve(&vertices, &indices, laid).unwrap();
            fine.iter().filter(|v| v.position[2] > 100.0 && v.position[0].hypot(v.position[1]) < 30.0).map(|v| (v.position[2] - 150.0).abs()).fold(0.0, f32::max)
        };
        assert!(gap(&Laid::default()) > 1.0);
        assert!(gap(&Laid::new([&sheet].into_iter())) < 0.01);
    }

    #[test]
    fn facets_follow_the_two_closest_seeds_across_cell_edges() {
        for p in [[0., 0., 0.], [-1., 0.5, 2.], [0.99999, -0.5, -0.125], [1.00001, -0.5, -0.125]] {
            let base = p.map(|x: f32| x.floor() as i32);
            let mut planes = std::array::from_fn::<_, 27, _>(|i| {
                let i = i as i32;
                let cell = [base[0] + i % 3 - 1, base[1] + i / 3 % 3 - 1, base[2] + i / 9 - 1];
                let d = std::array::from_fn(|k| p[k] - cell[k] as f32 - hash(cell, k as u32));
                let tilt = std::array::from_fn(|k| hash(cell, 3 + k as u32) * 2.0 - 1.0);
                (dot(d, d), dot(d, tilt) + 0.7 * (hash(cell, 6) - 0.5))
            });
            planes.sort_by(|a, b| a.0.total_cmp(&b.0));
            let [(a, u), (b, v)] = [planes[0], planes[1]];
            let mix = 0.5 + 0.5 * ((b.sqrt() - a.sqrt()).clamp(0.0, 0.35) / 0.35);
            assert_eq!(facet(p, 1.).to_bits(), (u * mix + v * (1.0 - mix)).to_bits());
        }
    }

    #[test]
    fn an_open_rim_does_not_move() {
        let (vertices, mut indices) = block(150.0);
        indices.truncate(30);
        let rim: Vec<Point> = uses(&vertices, &indices).into_iter().filter(|(_, n)| *n == 1).flat_map(|((a, b), _)| [a, b]).map(|p| p.map(f32::from_bits)).collect();
        let (fine, _) = carve(&vertices, &indices, &Laid::default()).unwrap();
        assert!(!rim.is_empty());
        assert!(rim.iter().all(|r| fine.iter().any(|v| v.position == *r)));
    }
}
