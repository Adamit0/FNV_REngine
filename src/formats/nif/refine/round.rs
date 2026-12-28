//! Retrouver le cercle derrière un décor à huit pans.
//!
//! Le fichier ne dit jamais « ceci est un arc », mais il le laisse deviner : les normales donnent
//! la tangente aux deux bouts d'une arête, donc le rayon de l'arc qui les relie, et les arêtes
//! suivantes doivent annoncer le même. Un tuyau passe ; le plateau d'une caisse aux coins adoucis
//! non, car son « rayon » est celui de la caisse, et celui de son chanfrein, dix fois moindre.
//!
//! Un rail ne dit rien par ses normales : son dessus est plat, ses flancs sont des planches. Reste
//! sa ligne : des segments qui tournent tous du même angle, dans le même plan, sont une courbe.
//!
//! Chaque arête se décide une fois pour toutes les faces qui la touchent, d'une forme à l'autre du
//! modèle : le couvercle suit le fût, et rien ne se fend. Les points du fichier ne bougent pas.

use super::{NifSubMesh, Pair, Point, cross, divide, dot, ordered, sub, unit};
use std::collections::{HashMap, HashSet};

/// Deux copies d'un point placées par deux nœuds du fichier diffèrent d'un arrondi.
const GRID: f32 = 256.0;
/// Au-delà de 75° entre deux normales, c'est un coin adouci. Un poteau à six pans en fait 60.
const WIDEST: f32 = 0.2588;
/// Une normale penche de trente degrés vers la suite, au plus, sur un hexagone. Au coin d'un cube, de
/// trente-cinq.
const STEEPEST: f32 = 0.54;
/// Un vrai pan ne tourne pas de plus de 74° sur le suivant : 72 pour un pentagone, 90 pour une boîte.
const SHARPEST: f32 = 0.28;
/// De combien le rayon peut changer d'une arête à la suivante.
const SAME_RADIUS: f32 = 2.5;
/// En deçà de 1,6 % de la corde, soit sept degrés entre deux pans, l'œil ne voit plus l'angle.
const FINE: f32 = 0.016;
/// Sauf sur ce qui est grand : un écart d'un centimètre compte dès quatre degrés.
const FINE_WHEN_BIG: f32 = 0.009;
const BIG: f32 = 0.7;
/// Un quart de millimètre. Un boulon de cette taille n'a pas besoin d'être plus rond.
const TINY: f32 = 0.018;

/// Une ligne qui tourne de plus de seize degrés par segment peut être un vrai polygone ; de moins
/// d'un et demi, elle est droite.
const LINE_TURNS: std::ops::Range<f32> = 0.026..0.276;
/// De combien la courbure d'une ligne peut changer d'un point au suivant.
const SAME_TURN: f32 = 0.35;

/// Ce qu'une face sait d'une de ses arêtes.
#[derive(Clone, Copy)]
struct Side {
    /// La normale au milieu de l'arête, telle que la face la porte.
    normal: Point,
    /// De combien la surface s'écarte du segment, le long de cette normale.
    height: f32,
    /// L'écart des normales, d'un bout à l'autre, et le rayon qu'il annonce.
    turn: Point,
    radius: f32,
}

enum Reading {
    Flat(Point),
    Curved(Side),
    /// Ni plane ni ronde : un creux qui se retourne, un coin adouci.
    Odd,
}

fn read(d: Point, na: Point, nb: Point) -> Reading {
    let normal = unit(std::array::from_fn(|k| na[k] + nb[k]));
    let length = dot(d, d).sqrt();
    let (u, v) = (dot(d, na) / length, dot(d, nb) / length);
    if dot(na, nb) < WIDEST || u.abs().max(v.abs()) > STEEPEST {
        return Reading::Odd;
    }
    if (v - u).abs() < 0.04 {
        return if (u + v).abs() < 0.2 { Reading::Flat(normal) } else { Reading::Odd };
    }
    if u * v >= 0.0 || (u + v).abs() > (v - u).abs() * 0.5 {
        return Reading::Odd;
    }
    // La corde dans le plan où la surface tourne, même si l'arête file de biais le long du tuyau,
    // puis la flèche exacte de son arc.
    let turn = sub(nb, na);
    let bend = dot(turn, turn).sqrt();
    let half = (0.5 * bend).min(0.99).asin();
    let height = 0.5 * dot(d, turn) / bend * (0.5 * half).tan();
    Reading::Curved(Side { normal, height, turn, radius: dot(d, turn) / (bend * bend) })
}

#[derive(Default)]
struct Edge {
    /// Par face, la normale au milieu et l'écart à la corde.
    faces: Vec<(Point, f32)>,
    curves: Vec<Side>,
    /// Une forme qui ne doit pas changer la touche.
    held: bool,
    /// Une face y voit un coin, ou un creux.
    odd: bool,
}

/// Le déplacement le plus court qui satisfait toutes les faces : le bord d'un couvercle s'écarte
/// avec le fût, et reste dans son plan. `None` si elles se contredisent.
fn settle(sides: &[(Point, f32)]) -> Option<Point> {
    let most = sides.iter().fold(0.0f32, |m, s| m.max(s.1.abs()));
    if most == 0.0 {
        return None;
    }
    // Moindres carrés, à peine retenus pour que deux normales voisines ne s'emballent pas.
    let mut m = [[0.0f32; 3]; 3];
    let mut r = [0.0f32; 3];
    for &(n, k) in sides {
        for i in 0..3 {
            r[i] += n[i] * k;
            for j in 0..3 {
                m[i][j] += n[i] * n[j];
            }
        }
    }
    for (i, row) in m.iter_mut().enumerate() {
        row[i] += 0.003;
    }
    let det = dot(m[0], cross(m[1], m[2]));
    let columns = [cross(m[1], m[2]), cross(m[2], m[0]), cross(m[0], m[1])];
    let shift: Point = std::array::from_fn(|k| (0..3).map(|i| columns[i][k] * r[i]).sum::<f32>() / det);
    let fits = sides.iter().all(|&(n, k)| (dot(shift, n) - k).abs() < 0.25 * most);
    (fits && dot(shift, shift) < 2.25 * most * most).then_some(shift)
}

/// Le réseau des arêtes, pour suivre une ligne d'un segment au suivant.
struct Lines<'a> {
    points: &'a [Point],
    next: Vec<Vec<u32>>,
}

impl Lines<'_> {
    /// Les suites possibles de `a → b` après `b`, et leur courbure : l'axe autour duquel la ligne
    /// tourne, et l'inverse du rayon pour longueur. Vide si elle s'arrête, `None` si elle file droit.
    fn beyond(&self, a: u32, b: u32) -> Option<Vec<(u32, Point)>> {
        let d = sub(self.points[b as usize], self.points[a as usize]);
        let length = dot(d, d).sqrt();
        let mut found = Vec::new();
        for &c in self.next[b as usize].iter().filter(|&&c| c != a) {
            let e = sub(self.points[c as usize], self.points[b as usize]);
            let other = dot(e, e).sqrt();
            if dot(d, e) <= 0.0 || !(0.4..2.5).contains(&(other / length)) {
                continue;
            }
            let axis = cross(d, e).map(|v| v / (length * other));
            let sine = dot(axis, axis).sqrt();
            if sine < LINE_TURNS.start {
                return None;
            }
            if sine < LINE_TURNS.end {
                found.push((c, axis.map(|v| v * 2.0 / (length + other))));
            }
        }
        // À courbure égale, arc garde la première suite. La choisir dans l'ordre des
        // sommets du modèle, indépendamment de celui de la table des arêtes.
        found.sort_unstable_by_key(|&(c, _)| c);
        Some(found)
    }

    /// Où va le milieu de `a b` si la ligne qui le porte est un arc.
    fn arc(&self, [a, b]: Pair) -> Option<Point> {
        // La ligne se parcourt de `a` vers `b` : en amont, l'axe s'inverse.
        let before: Vec<_> = self.beyond(b, a)?.into_iter().map(|(c, k)| (c, k.map(|v| -v))).collect();
        let after = self.beyond(a, b)?;
        let mut best = (SAME_TURN, [0.0; 3]);
        let mut weigh = |p: Point, q: Point| {
            let gap = sub(p, q);
            let apart = (dot(gap, gap) / dot(p, p).max(dot(q, q))).sqrt();
            if apart < best.0 {
                best = (apart, std::array::from_fn(|k| 0.5 * (p[k] + q[k])));
            }
        };
        for &(_, p) in &before {
            after.iter().for_each(|&(_, q)| weigh(p, q));
        }
        // Trois points sont toujours sur un cercle : au bout de la ligne, en demander quatre.
        if before.is_empty() {
            for &(c, p) in &after {
                self.beyond(b, c)?.iter().for_each(|&(_, q)| weigh(p, q));
            }
        } else if after.is_empty() {
            for &(c, p) in &before {
                self.beyond(a, c)?.iter().for_each(|&(_, q)| weigh(p, q.map(|v| -v)));
            }
        }
        let d = sub(self.points[b as usize], self.points[a as usize]);
        (best.0 < SAME_TURN).then(|| cross(d, best.1).map(|v| v * dot(d, d).sqrt() / 8.0))
    }
}

/// Arrondit d'un cran les formes que `open` autorise. Les autres retiennent leurs bords.
fn pass(shapes: &mut [NifSubMesh], open: &[bool]) -> bool {
    let count = shapes.iter().map(|s| s.positions.len()).sum::<usize>();
    let mut known: HashMap<[i32; 3], u32> = HashMap::with_capacity((count / 2).min(16_384));
    let mut points: Vec<Point> = Vec::new();
    let ids: Vec<Vec<u32>> = shapes
        .iter()
        .map(|s| {
            let id = |&p: &Point| {
                *known.entry(p.map(|v| (v * GRID).round() as i32)).or_insert_with(|| {
                    points.push(p);
                    points.len() as u32 - 1
                })
            };
            s.positions.iter().map(id).collect()
        })
        .collect();

    drop(known);

    // Ce que chaque face dit de ses arêtes, et par point, les courbures qui en partent.
    // Une surface fermée triangulée présente environ trois arêtes par point.
    let faces = shapes.iter().map(|s| s.indices.len() / 3).sum::<usize>();
    let mut edges: HashMap<Pair, Edge> = HashMap::with_capacity((3 * points.len()).min(2 * faces).min(16_384));
    let mut visits = vec![0usize; points.len()];
    let parts: Vec<_> = shapes.iter().zip(&ids).zip(open).filter(|((s, ids), _)| {
        s.normals.len() == s.positions.len() && s.indices.iter().all(|&i| (i as usize) < ids.len())
    }).collect();
    for ((s, ids), _) in &parts {
        for &i in &s.indices {
            visits[ids[i as usize] as usize] += 1;
        }
    }
    let mut leaving: Vec<Vec<(Point, Point, f32)>> = visits.into_iter().map(|n| Vec::with_capacity((2 * n).min(16))).collect();
    for ((s, ids), &open) in parts {
        for face in s.indices.as_chunks::<3>().0 {
            for (i, j) in [(0, 1), (1, 2), (2, 0)] {
                let (mut a, mut b) = (face[i] as usize, face[j] as usize);
                if ids[a] > ids[b] {
                    std::mem::swap(&mut a, &mut b);
                }
                if ids[a] == ids[b] {
                    continue;
                }
                let entry = edges.entry([ids[a], ids[b]]).or_default();
                entry.held |= !open;
                let d = sub(points[ids[b] as usize], points[ids[a] as usize]);
                let (normal, height) = match read(d, unit(s.normals[a]), unit(s.normals[b])) {
                    Reading::Odd => {
                        entry.odd = true;
                        leaving[ids[a] as usize].push((d, unit(s.normals[a]), 0.0));
                        leaving[ids[b] as usize].push((d.map(|v| -v), unit(s.normals[b]), 0.0));
                        continue;
                    }
                    Reading::Flat(normal) => {
                        leaving[ids[a] as usize].push((d, unit(s.normals[a]), f32::INFINITY));
                        leaving[ids[b] as usize].push((d.map(|v| -v), unit(s.normals[b]), f32::INFINITY));
                        (normal, 0.0)
                    }
                    Reading::Curved(side) => {
                        if !entry.curves.iter().any(|o| dot(o.normal, side.normal) > 0.999) {
                            if entry.curves.is_empty() {
                                entry.curves.reserve_exact(1);
                            }
                            entry.curves.push(side);
                            leaving[ids[a] as usize].push((d, unit(s.normals[a]), side.radius));
                            leaving[ids[b] as usize].push((d.map(|v| -v), unit(s.normals[b]), side.radius));
                        }
                        (side.normal, side.height)
                    }
                };
                if !entry.faces.iter().any(|o| dot(o.0, normal) > 0.999) {
                    if entry.faces.is_empty() {
                        entry.faces.reserve_exact(2);
                    }
                    entry.faces.push((normal, height));
                }
            }
        }
    }

    // L'arc continue-t-il de l'autre côté du point, avec le même rayon ? Et la surface y tourne-t-elle
    // vraiment d'autant ? Un bac à fleurs aux normales adoucies annonce partout le même cercle ; ses
    // coins n'en font pas moins quatre-vingt-dix degrés.
    let goes_on = |at: u32, side: &Side, d: Point, sign: f32| {
        let across = unit(side.turn);
        // Vu dans le plan où la surface tourne, sans ce qui file le long du tuyau.
        let seen = |d: Point| {
            let (x, y) = (dot(d, across), dot(d, side.normal));
            let size = x.hypot(y).max(1e-6);
            [x / size, y / size]
        };
        let here = seen(d.map(|v| v * sign));
        // Écouter celle qui prolonge le mieux la ligne. Un coffre-fort a un biseau de deux unités à
        // chaque coin : c'est lui qui dit le vrai rayon, pas l'arête d'en face, aussi longue.
        let mut verdict = (-2.0f32, 1);
        for &(other, normal, radius) in &leaving[at as usize] {
            let beyond = sign * dot(other, side.turn) * side.radius.signum() < -0.2 * (dot(other, other) * dot(side.turn, side.turn)).sqrt();
            let straight = -sign * dot(unit(other), unit(d));
            if !(beyond || straight > 0.5) || dot(normal, side.normal) < 0.5 {
                continue;
            }
            let there = seen(other);
            let gentle = here[0] * there[0] + here[1] * there[1] < -SHARPEST;
            let ratio = radius / side.radius;
            let says = match gentle {
                true if (1.0 / SAME_RADIUS..SAME_RADIUS).contains(&ratio) => 2,
                // L'arc débouche sur du plat, ou sur plus large que lui.
                true if ratio.abs() >= SAME_RADIUS => 1,
                _ => 0,
            };
            if straight > verdict.0 {
                verdict = (straight, says);
            }
        }
        verdict.1
    };
    // Chaque voisin a déjà fourni une direction, parfois une sur chacune de ses faces.
    let mut next: Vec<Vec<u32>> = leaving.iter().map(|l| Vec::with_capacity(l.len().min(8))).collect();
    for &[a, b] in edges.keys() {
        next[a as usize].push(b);
        next[b as usize].push(a);
    }
    let lines = Lines { points: &points, next };
    let mut cuts: HashMap<Pair, Point> = HashMap::new();
    let mut lined: HashSet<Pair> = HashSet::new();
    for (&[a, b], edge) in edges.iter().filter(|(_, edge)| !edge.held) {
        let d = sub(points[b as usize], points[a as usize]);
        let curves = &edge.curves;
        let round = !edge.odd && !curves.is_empty() && curves.iter().all(|c| {
            let ends = [goes_on(a, c, d, 1.0), goes_on(b, c, d, -1.0)];
            ends.contains(&2) && !ends.contains(&0)
        });
        let (shift, chord) = match round.then(|| settle(&edge.faces)).flatten() {
            // Le long d'un tuyau, la diagonale est longue et sa flèche petite : juger sur la corde.
            Some(shift) => {
                let across = |c: &Side| (c.radius * c.radius * dot(c.turn, c.turn)).min(dot(d, d));
                (shift, curves.iter().map(across).fold(0.0, f32::max))
            }
            None => match lines.arc([a, b]) {
                Some(shift) => (shift, dot(d, d)),
                None => continue,
            },
        };
        let size = dot(shift, shift);
        // Une ligne ne coûte que quelques faces : la suivre dès qu'un écart se mesure.
        let fine = match size > BIG * BIG {
            true if round => FINE_WHEN_BIG,
            true => 0.0,
            false => FINE,
        };
        if size > fine * fine * chord && size > TINY * TINY {
            if !round {
                lined.insert([a, b]);
            }
            cuts.insert([a, b], shift);
        }
    }

    if cuts.is_empty() {
        return false;
    }

    // Entre deux longs côtés qui se courbent ensemble, la diagonale les suit. Et une bande plus
    // étroite que la courbe se courbe tout entière, de proche en proche : le rail des montagnes
    // russes de Primm a douze unités de large pour une flèche de dix, un flanc resté droit le
    // replierait.
    for _ in 0..8 {
        let mut pulled: HashMap<Pair, Vec<(Point, bool)>> = HashMap::new();
        for ((s, ids), _) in shapes.iter().zip(&ids).zip(open).filter(|(_, open)| **open) {
            for face in s.indices.as_chunks::<3>().0 {
                let f = face.map(|t| ids[t as usize]);
                let pairs = [(0, 1), (1, 2), (2, 0)].map(|(i, j)| ordered(f[i], f[j]));
                let shifts = pairs.map(|p| cuts.get(&p));
                if shifts.iter().all(Option::is_none) {
                    continue;
                }
                let along = |[a, b]: Pair| sub(points[b as usize], points[a as usize]);
                for (i, &pair) in pairs.iter().enumerate() {
                    if shifts[i].is_some() || edges.get(&pair).is_none_or(|e| e.held) {
                        continue;
                    }
                    let d = along(pair);
                    for (beside, &shift) in pairs.iter().zip(&shifts) {
                        let Some(&shift) = shift else { continue };
                        let e = along(*beside);
                        if dot(unit(d), unit(e)).abs() < 0.9 || !(0.6..1.6).contains(&(dot(d, d) / dot(e, e))) {
                            continue;
                        }
                        let area = cross(d, e);
                        let narrow = dot(area, area) < 9.0 * dot(shift, shift) * dot(e, e);
                        if narrow || lined.contains(beside) {
                            pulled.entry(pair).or_default().push((shift, narrow));
                        }
                    }
                }
            }
        }
        let before = cuts.len();
        for (pair, by) in pulled {
            if by.len() < 2 && !by[0].1 {
                continue;
            }
            let mean: Point = std::array::from_fn(|k| by.iter().map(|(p, _)| p[k]).sum::<f32>() / by.len() as f32);
            let agree = by.iter().all(|(p, _)| {
                let gap = sub(*p, mean);
                dot(gap, gap) < 0.1 * dot(mean, mean)
            });
            if agree {
                cuts.insert(pair, mean);
                lined.insert(pair);
            }
        }
        if cuts.len() == before {
            break;
        }
    }

    // Une face que la coupe replierait garde ses trois côtés droits. Ses voisines sont à revoir.
    loop {
        let mut dropped: HashSet<Pair> = HashSet::new();
        for ((s, ids), &open) in shapes.iter().zip(&ids).zip(open) {
            if !open {
                continue;
            }
            for face in s.indices.as_chunks::<3>().0 {
                let f = face.map(|t| ids[t as usize]);
                let pairs = [(0, 1), (1, 2), (2, 0)].map(|(i, j)| ordered(f[i], f[j]));
                let shifts = pairs.map(|p| cuts.get(&p));
                if shifts.iter().all(Option::is_none) {
                    continue;
                }
                let p = f.map(|t| points[t as usize]);
                let mid: [Point; 3] = std::array::from_fn(|i| {
                    let shift = shifts[i].copied().unwrap_or_default();
                    std::array::from_fn(|k| 0.5 * (p[i][k] + p[(i + 1) % 3][k]) + shift[k])
                });
                let area = |a: Point, b: Point, c: Point| cross(sub(b, a), sub(c, a));
                let whole = area(p[0], p[1], p[2]);
                let size = dot(whole, whole).sqrt();
                let sound = |t: Point| {
                    let part = dot(t, t).sqrt();
                    part > 0.02 * size && dot(t, whole) > 0.7 * part * size
                };
                let pieces = [
                    area(p[0], mid[0], mid[2]),
                    area(p[1], mid[1], mid[0]),
                    area(p[2], mid[2], mid[1]),
                    area(mid[0], mid[1], mid[2]),
                ];
                if size > 0.0 && !pieces.into_iter().all(sound) {
                    dropped.extend(pairs.iter().filter(|pair| cuts.contains_key(*pair)));
                }
            }
        }
        if dropped.is_empty() {
            break;
        }
        cuts.retain(|pair, _| !dropped.contains(pair));
    }
    if cuts.is_empty() {
        return false;
    }
    for ((s, ids), &open) in shapes.iter_mut().zip(&ids).zip(open) {
        if open {
            divide(s, ids, &cuts, &mut Vec::new());
        }
    }
    true
}

/// `limits` dit combien de passes chaque forme supporte ; zéro la laisse telle quelle.
pub fn shapes(shapes: &mut [NifSubMesh], limits: &[u8]) {
    for turn in 0..limits.iter().copied().max().unwrap_or(0) {
        let open: Vec<bool> = limits.iter().map(|&limit| limit > turn).collect();
        if !pass(shapes, &open) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un prisme à `n` pans, normales rondes, et son couvercle plat dans une autre forme.
    fn drum(n: u32, radius: f32) -> [NifSubMesh; 2] {
        let mut side = NifSubMesh::default();
        let mut lid = NifSubMesh::default();
        lid.positions.push([0.0, 0.0, 40.0]);
        lid.normals.push([0.0, 0.0, 1.0]);
        for i in 0..n {
            let (y, x) = (i as f32 * std::f32::consts::TAU / n as f32).sin_cos();
            for z in [0.0, 40.0] {
                side.positions.push([radius * x, radius * y, z]);
                side.normals.push([x, y, 0.0]);
            }
            lid.positions.push([radius * x, radius * y, 40.0]);
            lid.normals.push([0.0, 0.0, 1.0]);
            let j = (i + 1) % n;
            side.indices.extend([2 * i, 2 * j, 2 * i + 1, 2 * j, 2 * j + 1, 2 * i + 1]);
            lid.indices.extend([0, i + 1, j + 1]);
        }
        [side, lid]
    }

    #[test]
    fn equal_arcs_keep_the_same_bend_whichever_neighbor_comes_first() {
        // Deux arcs symétriques passent par le segment 0 → 1.
        let points = [
            [0., 0., 0.], [10., 0., 0.],
            [-10., 1., 0.], [-10., -1., 0.],
            [20., 1., 0.], [20., -1., 0.],
        ];
        let mut lines = Lines {
            points: &points,
            next: vec![vec![1, 2, 3], vec![0, 4, 5], vec![0], vec![0], vec![1], vec![1]],
        };
        let shift = lines.arc([0, 1]).unwrap();
        assert!(shift[1] < -0.1);
        lines.next[0].reverse();
        lines.next[1].reverse();
        assert_eq!(lines.arc([0, 1]), Some(shift));
    }

    #[test]
    fn the_lid_keeps_its_own_normals_and_uvs_in_the_same_shape() {
        let [mut side, lid] = drum(8, 20.0);
        let rim = side.positions.len();
        side.positions.extend(lid.positions);
        side.normals.extend(lid.normals);
        side.indices.extend(lid.indices.iter().map(|&i| i + rim as u32));
        side.uvs = (0..side.positions.len()).map(|i| [if i < rim { 0.0 } else { 1.0 }, 0.0]).collect();
        let original = side.positions.len();
        shapes(std::slice::from_mut(&mut side), &[1]);
        let mut added = [0; 2];
        for i in original..side.positions.len() {
            if side.positions[i][2] == 40.0 {
                let top = side.uvs[i][0];
                assert_eq!(side.normals[i][2], top);
                added[top as usize] += 1;
            }
        }
        assert_eq!(added, [8, 8]);
    }

    #[test]
    fn an_eight_sided_drum_becomes_round_and_its_lid_follows() {
        for sides in [6, 8, 12] {
            let mut shapes_ = drum(sides, 20.0);
            shapes(&mut shapes_, &[2, 2]);
            let on_circle = |p: &Point| (p[0].hypot(p[1]) - 20.0).abs() < 0.05;
            assert!(shapes_[0].positions.iter().all(on_circle), "{sides} pans");
            let rim = |s: &NifSubMesh| {
                let mut rim: Vec<_> = s.positions.iter().filter(|p| p[2] == 40.0 && p[0].hypot(p[1]) > 1.0).map(|p| p.map(f32::to_bits)).collect();
                rim.sort();
                rim.dedup();
                rim
            };
            assert_eq!(rim(&shapes_[0]).len(), 4 * sides as usize);
            assert_eq!(rim(&shapes_[0]), rim(&shapes_[1]), "aucune fente");
        }
    }

    /// Sur tous les modèles du jeu : pas une fente, et rien qui gonfle.
    #[test]
    #[ignore = "lit l'installation du jeu"]
    fn installed_models_never_split_nor_swell() {
        use rayon::prelude::*;
        type Key = [i32; 3];
        let key = |p: &Point| -> Key { p.map(|v| (v * GRID).round() as i32) };
        let vfs = crate::vfs::VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap();
        // Les arêtes qu'une seule face touche, à la position près, d'une forme à l'autre.
        let open = |model: &crate::formats::nif::NifModel| {
            let mut uses: HashMap<(Key, Key), u32> = HashMap::new();
            for s in model.submeshes.iter().filter(|s| s.skin.is_none()) {
                for f in s.indices.as_chunks::<3>().0 {
                    let p = f.map(|i| s.positions.get(i as usize).map(key));
                    let [Some(a), Some(b), Some(c)] = p else { continue };
                    for (x, y) in [(a, b), (b, c), (c, a)] {
                        *uses.entry((x.min(y), x.max(y))).or_default() += 1;
                    }
                }
            }
            uses
        };
        let bounds = |model: &crate::formats::nif::NifModel| {
            let mut b = [f32::MAX, f32::MAX, f32::MAX, f32::MIN, f32::MIN, f32::MIN];
            for p in model.submeshes.iter().flat_map(|s| &s.positions) {
                for k in 0..3 {
                    b[k] = b[k].min(p[k]);
                    b[k + 3] = b[k + 3].max(p[k]);
                }
            }
            b
        };
        let started = std::time::Instant::now();
        let paths: Vec<String> = vfs.find(".nif").into_iter().filter(|p| p.ends_with(".nif") && !p.contains("characters")).collect();
        let found: Vec<(usize, usize, usize, Option<String>)> = paths
            .par_iter()
            .filter_map(|path| {
                let before = crate::formats::nif::parse(&vfs.read(path).ok()?).ok()?;
                let mut after = before.clone();
                crate::formats::nif::refine::model(&mut after, path, 1);
                let count = |m: &crate::formats::nif::NifModel| m.submeshes.iter().map(|s| s.triangle_count()).sum::<usize>();
                let (t0, t1) = (count(&before), count(&after));
                if t0 == t1 {
                    return Some((t0, t1, t1, None));
                }
                let mut fault = None;
                let old = open(&before);
                // Une arête restée entière alors que sa voisine s'est coupée se retrouve seule.
                let split = open(&after).into_iter().filter(|(e, n)| *n == 1 && old.get(e).is_some_and(|&m| m > 1)).count();
                if split > 0 {
                    fault = Some(format!("{path} : {split} fente(s)"));
                }
                let (b, a) = (bounds(&before), bounds(&after));
                let size = (0..3).map(|k| b[k + 3] - b[k]).fold(0.0, f32::max);
                let grown = (0..3).map(|k| (b[k] - a[k]).max(a[k + 3] - b[k + 3])).fold(0.0, f32::max);
                // Un hexagone devenu cercle gagne 6,7 % de chaque côté, un pentagone 10.
                if grown > 0.1 * size {
                    fault = Some(format!("{path} : gonfle de {grown:.1} sur {size:.1}"));
                }
                let mut high = before;
                crate::formats::nif::refine::model(&mut high, path, 2);
                Some((t0, t1, count(&high), fault))
            })
            .collect();
        let sum = |f: fn(&(usize, usize, usize, Option<String>)) -> usize| found.iter().map(f).sum::<usize>();
        let changed = found.iter().filter(|f| f.0 != f.2).count();
        println!("{} modèles, {changed} arrondis, triangles {} -> {} -> {} en {:.1?}", found.len(), sum(|f| f.0), sum(|f| f.1), sum(|f| f.2), started.elapsed());
        let faults: Vec<&String> = found.iter().filter_map(|f| f.3.as_ref()).collect();
        for fault in faults.iter().take(40) {
            println!("{fault}");
        }
        assert!(faults.is_empty(), "{} défaut(s)", faults.len());
    }

    /// Un bac dont les normales penchent de 35° à chaque coin : elles dessinent un cercle, pas lui.
    #[test]
    fn a_box_with_soft_normals_is_no_barrel() {
        let mut s = NifSubMesh::default();
        for (x, y) in [(-47.0f32, -25.0f32), (47.0, -25.0), (47.0, 25.0), (-47.0, 25.0)] {
            for z in [0.0, 40.0] {
                for along_x in [true, false] {
                    let tilt = 35.0f32.to_radians();
                    let (near, far) = (tilt.cos(), tilt.sin());
                    let n = if along_x { [x.signum() * far, y.signum() * near, 0.0] } else { [x.signum() * near, y.signum() * far, 0.0] };
                    s.positions.push([x, y, z]);
                    s.normals.push(n);
                }
            }
        }
        for corner in 0..4u32 {
            let side = corner % 2;
            let (a, b) = (4 * corner + side, 4 * ((corner + 1) % 4) + side);
            s.indices.extend([a, b, a + 2, b, b + 2, a + 2]);
        }
        let mut one = [s];
        shapes(&mut one, &[2]);
        assert_eq!(one[0].positions.len(), 16);
    }

    /// Un rail plat, aux flancs droits et aux normales de planche : seule sa ligne tourne.
    fn track(bends: impl Fn(usize) -> f32) -> NifSubMesh {
        let mut s = NifSubMesh::default();
        let (mut at, mut heading) = ([0.0f32, 0.0], 0.0f32);
        for i in 0..6 {
            let (sin, cos) = (heading + 0.5 * bends(i)).sin_cos();
            for side in [-6.0, 6.0] {
                s.positions.push([at[0] - sin * side, at[1] + cos * side, 0.0]);
                s.normals.push([0.0, 0.0, 1.0]);
            }
            heading += bends(i);
            at = [at[0] + 256.0 * heading.cos(), at[1] + 256.0 * heading.sin()];
        }
        for i in (0..10).step_by(2) {
            s.indices.extend([i, i + 2, i + 1, i + 2, i + 3, i + 1]);
        }
        s
    }

    #[test]
    fn each_cut_follows_its_edge_when_the_face_starts_elsewhere() {
        let mut positions = Vec::new();
        for start in 0..3 {
            let mut rail = track(|_| 4.5f32.to_radians());
            for face in rail.indices.chunks_exact_mut(3) {
                face.rotate_left(start);
            }
            shapes(std::slice::from_mut(&mut rail), &[1]);
            assert_eq!(rail.positions.len(), 27);
            let mut points: Vec<_> = rail.positions.iter().map(|p| p.map(f32::to_bits)).collect();
            points.sort_unstable();
            if start == 0 {
                positions = points;
            } else {
                assert_eq!(points, positions);
            }
        }
    }

    #[test]
    fn a_curved_rail_follows_its_line_and_a_straight_one_stays() {
        let step = 4.5f32.to_radians();
        let mut curve = [track(|_| step)];
        shapes(&mut curve, &[2]);
        assert_eq!(curve[0].positions.len(), 12 + 15, "deux rives et une diagonale par segment");
        let radius = 128.0 / (0.5 * step).sin();
        for p in &curve[0].positions[12..] {
            let off = (p[0] - 0.0).hypot(p[1] - 0.0);
            assert!(off < 1500.0 && p[2] == 0.0);
        }
        // Le milieu d'une rive s'écarte de sa corde de la flèche de l'arc.
        let chord: Point = std::array::from_fn(|k| 0.5 * (curve[0].positions[4][k] + curve[0].positions[6][k]));
        let sagitta = radius * (1.0 - (0.5 * step).cos());
        let near = curve[0].positions[12..].iter().map(|p| { let d = sub(*p, chord); dot(d, d).sqrt() });
        assert!((near.fold(f32::MAX, f32::min) - sagitta).abs() < 0.1, "{sagitta}");
        for straight in [track(|_| 0.0), track(|i| if i % 2 == 0 { step } else { -step })] {
            let mut one = [straight];
            shapes(&mut one, &[2]);
            assert_eq!(one[0].positions.len(), 12);
        }
    }

    #[test]
    fn a_lid_that_may_not_change_holds_the_drum() {
        let mut shapes_ = drum(8, 20.0);
        shapes(&mut shapes_, &[2, 0]);
        let top = shapes_[0].positions.iter().filter(|p| p[2] == 40.0).count();
        assert_eq!((top, shapes_[1].positions.len()), (8, 9));
    }

    /// Un plateau large au bord adouci : ses normales penchent, mais ce n'est pas un dôme.
    #[test]
    fn a_softened_box_stays_flat() {
        let mut s = NifSubMesh::default();
        let lean = 0.35f32;
        for (x, z, tilt) in [(-52.0, -2.0, -1.2), (-50.0, 0.0, -lean), (50.0, 0.0, lean), (52.0, -2.0, 1.2f32)] {
            for y in [0.0, 80.0] {
                s.positions.push([x, y, z]);
                s.normals.push([tilt.sin(), 0.0, tilt.cos()]);
            }
        }
        for i in [0, 2, 4] {
            s.indices.extend([i, i + 2, i + 1, i + 2, i + 3, i + 1]);
        }
        let mut one = [s];
        shapes(&mut one, &[2]);
        assert!(one[0].positions.iter().all(|p| p[2] <= 0.0));
    }
}
