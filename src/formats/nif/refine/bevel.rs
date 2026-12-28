//! Casser les arêtes vives : rien de ce qui a servi n'a de coin tranchant.
//!
//! Une caisse du jeu a douze triangles et douze arêtes parfaites, qui n'accrochent aucune lumière. Ici
//! chaque arête saillante se change en une bande étroite. Les faces reculent d'autant, la bande relie
//! leurs deux bords, et garde la normale de chacun : l'éclairage passe de l'un à l'autre comme sur un
//! arrondi, pour deux triangles.
//!
//! Tout se décide sur les points soudés, d'une forme à l'autre du modèle, pour que rien ne se fende. Un
//! point dont le voisinage n'est pas clair (creux, arête partagée par trois faces, raccord avec une
//! autre pièce du kit) reste où il est, et la bande s'y termine en pointe.

use super::{NifSubMesh, Pair, Point, cross, dot, ordered, sub, unit};
use std::collections::HashMap;

/// Deux copies d'un point placées par deux nœuds du fichier diffèrent d'un arrondi.
const GRID: f32 = 256.0;
/// Deux faces qui tournent de moins de 35° sont les pans d'une même courbe.
const SHARP: f32 = 0.82;
/// Largeur du biseau, en part de la taille de l'objet, et ses bornes en unités : deux millimètres et
/// deux centimètres.
const WEAR: f32 = 0.010;
const WIDTHS: (f32, f32) = (0.14, 1.4);
/// Une arme est plus soignée qu'une caisse, et se voit à trente centimètres.
const WEAR_OF_WEAPONS: f32 = 0.004;
/// En dessous, la bande ne se verrait jamais.
const LEAST: f32 = 0.06;
/// Part de la plus courte arête voisine qu'un point peut parcourir.
const REACH: f32 = 0.3;

struct Face {
    shape: u32,
    /// Son rang dans la forme.
    slot: u32,
    corners: [u32; 3],
    ids: [u32; 3],
    normal: Point,
    area: f32,
}

/// Une arête et ses deux faces : la première la parcourt dans le sens de la clé.
#[derive(Clone, Copy)]
struct Edge {
    along: u32,
    against: u32,
    uses: u8,
    sharp: bool,
}

const NONE: u32 = u32::MAX;

/// Ce que devient un point soudé : son recul par groupe de faces.
#[derive(Default)]
struct Corner {
    /// Par groupe, le recul pour une largeur d'une unité.
    moves: Vec<Point>,
    /// Le groupe de chaque face qui touche le point.
    groups: Vec<(u32, u8)>,
    width: f32,
}

impl Corner {
    fn group(&self, face: u32) -> Option<usize> {
        self.groups.iter().find(|g| g.0 == face).map(|g| g.1 as usize)
    }
}

fn along(points: &[Point], a: u32, b: u32) -> Point {
    sub(points[b as usize], points[a as usize])
}

fn length(v: Point) -> f32 {
    dot(v, v).sqrt()
}

/// Biseaute les formes que `open` désigne. Les autres retiennent leurs bords.
pub fn shapes(shapes: &mut [NifSubMesh], open: &[bool], path: &str) {
    if !open.contains(&true) {
        return;
    }
    let mut known: HashMap<[i32; 3], u32> = HashMap::new();
    let mut points: Vec<Point> = Vec::new();
    let mut faces: Vec<Face> = Vec::new();
    let mut held: Vec<bool> = Vec::new();
    for (number, (s, &open)) in shapes.iter().zip(open).enumerate() {
        let ids: Vec<u32> = s.positions.iter().map(|&p| {
            *known.entry(p.map(|v| (v * GRID).round() as i32)).or_insert_with(|| {
                points.push(p);
                held.push(false);
                points.len() as u32 - 1
            })
        }).collect();
        if !open {
            ids.iter().for_each(|&id| held[id as usize] = true);
            continue;
        }
        for (slot, &corners) in s.indices.as_chunks::<3>().0.iter().enumerate() {
            let f = corners.map(|i| ids[i as usize]);
            let area = cross(along(&points, f[0], f[1]), along(&points, f[0], f[2]));
            let size = length(area);
            if f[0] == f[1] || f[1] == f[2] || f[0] == f[2] || size < 1e-5 {
                f.iter().for_each(|&id| held[id as usize] = true);
                continue;
            }
            faces.push(Face { shape: number as u32, slot: slot as u32, corners, ids: f, normal: area.map(|v| v / size), area: size });
        }
    }
    let Some(edges) = network(shapes, &points, &faces, &mut held) else { return };
    let size = {
        let (low, high) = points.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(low, high), p| {
            (std::array::from_fn(|k| low[k].min(p[k])), std::array::from_fn(|k| high[k].max(p[k])))
        });
        seams(&edges, &points, low, high, &mut held);
        length(sub(high, low))
    };
    let weapon = path.split(['/', '\\']).any(|dir| dir.eq_ignore_ascii_case("weapons"));
    let width = (size * if weapon { WEAR_OF_WEAPONS } else { WEAR }).clamp(WIDTHS.0, WIDTHS.1);

    let mut corners = corners(&points, &faces, &edges, &held, width);
    let rings = rings(&edges, &corners);
    settle((shapes, &points, &faces), &edges, &rings, &mut corners);
    if corners.values().all(|c| c.width == 0.0) {
        return;
    }
    build(shapes, &points, &faces, &edges, &corners, &rings);
}

/// Le réseau des arêtes, et lesquelles sont à casser. `None` s'il n'y en a pas.
fn network(shapes: &[NifSubMesh], points: &[Point], faces: &[Face], held: &mut [bool]) -> Option<HashMap<Pair, Edge>> {
    let mut edges: HashMap<Pair, Edge> = HashMap::with_capacity(faces.len() * 3 / 2);
    for (number, face) in faces.iter().enumerate() {
        for i in 0..3 {
            let (a, b) = (face.ids[i], face.ids[(i + 1) % 3]);
            let edge = edges.entry(ordered(a, b)).or_insert(Edge { along: NONE, against: NONE, uses: 0, sharp: false });
            edge.uses = edge.uses.saturating_add(1);
            let side = if a < b { &mut edge.along } else { &mut edge.against };
            // Deux faces dans le même sens : la surface se replie sur elle-même.
            if *side != NONE {
                edge.uses = 3;
            }
            *side = number as u32;
        }
    }
    let mut any = false;
    for (&[a, b], edge) in &mut edges {
        if edge.uses > 2 {
            held[a as usize] = true;
            held[b as usize] = true;
        }
        if edge.uses != 2 {
            continue;
        }
        let (f, g) = (&faces[edge.along as usize], &faces[edge.against as usize]);
        if dot(f.normal, g.normal) > SHARP {
            continue;
        }
        let far = g.ids.into_iter().find(|id| ![a, b].contains(id)).unwrap_or(a);
        if dot(f.normal, along(points, a, far)) > 0.0 || dot(f.normal, g.normal) < -0.9 {
            // Un creux, ou une lame sans épaisseur.
            held[a as usize] = true;
            held[b as usize] = true;
            continue;
        }
        // Une arête que les normales adoucissent déjà n'est pas une arête.
        let normal = |face: &Face, id: u32| {
            let at = face.ids.iter().position(|&i| i == id).unwrap_or(0);
            unit(shapes[face.shape as usize].normals[face.corners[at] as usize])
        };
        edge.sharp = [a, b].iter().all(|&id| dot(normal(f, id), normal(g, id)) < 0.9);
        any |= edge.sharp;
    }
    any.then_some(edges)
}

/// Un mur de kit s'arrête net là où le suivant commence : ses bords ouverts doivent rester exacts. Le
/// dessous d'un meuble, ouvert lui aussi, ne touche personne.
fn seams(edges: &HashMap<Pair, Edge>, points: &[Point], low: Point, high: Point, held: &mut [bool]) {
    if (0..3).all(|k| high[k] - low[k] < 100.0) {
        return;
    }
    for id in edges.iter().filter(|(_, e)| e.uses == 1).flat_map(|(pair, _)| *pair) {
        let p = points[id as usize];
        held[id as usize] |= (0..3).any(|k| (p[k] - low[k]).abs() < 0.5 || (p[k] - high[k]).abs() < 0.5);
    }
}

/// Le recul de chaque point que touche une arête vive.
fn corners(points: &[Point], faces: &[Face], edges: &HashMap<Pair, Edge>, held: &[bool], width: f32) -> HashMap<u32, Corner> {
    let mut around: HashMap<u32, Vec<u32>> = HashMap::new();
    for id in edges.iter().filter(|(_, e)| e.sharp).flat_map(|(pair, _)| *pair) {
        around.entry(id).or_default();
    }
    for (number, face) in faces.iter().enumerate() {
        for id in face.ids {
            if let Some(list) = around.get_mut(&id) {
                list.push(number as u32);
            }
        }
    }
    around.into_iter().map(|(id, touching)| {
        let corner = match held[id as usize] {
            true => None,
            false => corner(id, &touching, points, faces, edges, width),
        };
        (id, corner.unwrap_or_default())
    }).collect()
}

fn corner(id: u32, touching: &[u32], points: &[Point], faces: &[Face], edges: &HashMap<Pair, Edge>, width: f32) -> Option<Corner> {
    // Les faces du point, réunies tant qu'aucune arête vive ne les sépare.
    let mut group: Vec<u8> = (0..u8::try_from(touching.len()).ok()?).collect();
    let rank = |face: u32| touching.iter().position(|&f| f == face);
    let mut near = f32::MAX;
    let mut sharp = 0;
    // Par arête du point : sa direction, ses deux faces, et si elle est vive.
    let mut spokes: Vec<(Point, Edge)> = Vec::new();
    for &face in touching {
        let f = &faces[face as usize];
        let at = f.ids.iter().position(|&i| i == id)?;
        for other in [f.ids[(at + 1) % 3], f.ids[(at + 2) % 3]] {
            let edge = *edges.get(&ordered(id, other))?;
            // La voir une fois : depuis sa première face, ou la seule.
            let first = if edge.along != NONE { edge.along } else { edge.against };
            if first != face {
                continue;
            }
            let way = along(points, id, other);
            near = near.min(length(way));
            sharp += usize::from(edge.sharp);
            spokes.push((unit(way), edge));
            if !edge.sharp && edge.uses == 2 {
                let (x, y) = (group[rank(edge.along)?], group[rank(edge.against)?]);
                group.iter_mut().filter(|g| **g == y).for_each(|g| *g = x);
            }
        }
    }
    if sharp < 2 {
        return None;
    }
    let mut names: Vec<u8> = group.clone();
    names.sort_unstable();
    names.dedup();
    // Deux nappes qui ne se touchent qu'en ce point laisseraient un trou : une seule suite de groupes.
    let mut chain = group.clone();
    for (_, edge) in spokes.iter().filter(|(_, e)| e.sharp) {
        let (x, y) = (chain[rank(edge.along)?], chain[rank(edge.against)?]);
        chain.iter_mut().filter(|g| **g == y).for_each(|g| *g = x);
    }
    if chain.iter().any(|&g| g != chain[0]) {
        return None;
    }
    let mut moves = Vec::with_capacity(names.len());
    for &name in &names {
        // Un groupe a deux bords : deux arêtes vives, ou une arête vive et le bord de la surface.
        let mut inward: Vec<Point> = Vec::new();
        let mut rim: Vec<Point> = Vec::new();
        for (way, edge) in &spokes {
            for face in [edge.along, edge.against].into_iter().filter(|&f| f != NONE) {
                if group[rank(face)?] != name {
                    continue;
                }
                if edge.sharp {
                    let f = &faces[face as usize];
                    let side = unit(cross(f.normal, *way));
                    // Vers l'intérieur de la face, quel que soit le sens où elle parcourt l'arête.
                    let middle: Point = std::array::from_fn(|k| f.ids.iter().map(|&i| points[i as usize][k]).sum::<f32>() / 3.0);
                    let into = dot(side, sub(middle, points[id as usize]));
                    inward.push(if into < 0.0 { side.map(|v| -v) } else { side });
                } else if edge.uses == 1 {
                    rim.push(*way);
                }
            }
        }
        moves.push(match (&inward[..], &rim[..]) {
            ([a, b], []) => {
                let open = 1.0 + dot(*a, *b);
                if open < 0.35 {
                    return None;
                }
                std::array::from_fn(|k| (a[k] + b[k]) / open)
            }
            ([a], [way]) => {
                let open = dot(*way, *a);
                if open < 0.35 {
                    return None;
                }
                way.map(|v| v / open)
            }
            _ => return None,
        });
    }
    let longest = moves.iter().map(|&m| length(m)).fold(1.0, f32::max);
    let width = width.min(REACH * near / longest);
    let groups = touching.iter().zip(&group).map(|(&face, name)| (face, names.iter().position(|n| n == name).unwrap_or(0) as u8)).collect();
    (width >= LEAST).then_some(Corner { moves, groups, width })
}

/// Aucune face ne doit se retourner, ni perdre sa forme : réduire le recul de celles qui le feraient.
fn settle((shapes, points, faces): (&[NifSubMesh], &[Point], &[Face]), edges: &HashMap<Pair, Edge>, rings: &HashMap<u32, Vec<u32>>, corners: &mut HashMap<u32, Corner>) {
    let touched: Vec<u32> = (0..faces.len() as u32).filter(|&f| faces[f as usize].ids.iter().any(|id| corners.get(id).is_some_and(|c| c.width > 0.0))).collect();
    for turn in 0..8 {
        let mut shrink: Vec<u32> = Vec::new();
        for &number in &touched {
            let face = &faces[number as usize];
            let p = face.ids.map(|id| placed(points, corners, id, number));
            let area = cross(sub(p[1], p[0]), sub(p[2], p[0]));
            let size = length(area);
            if size < 0.12 * face.area || dot(area, face.normal) < 0.94 * size {
                shrink.extend(face.ids);
            }
        }
        // Une bande doit regarder du même côté que les deux faces qu'elle relie.
        for (&[a, b], edge) in edges.iter().filter(|(_, e)| e.sharp) {
            let (f, g) = (edge.along, edge.against);
            let out: Point = std::array::from_fn(|k| faces[f as usize].normal[k] + faces[g as usize].normal[k]);
            let [af, bf, ag, bg] = [(a, f), (b, f), (a, g), (b, g)].map(|(id, face)| placed(points, corners, id, face));
            let back = |p: Point, q: Point, r: Point| dot(cross(sub(q, p), sub(r, p)), out) < 0.0;
            if back(bf, af, ag) || back(bf, ag, bg) {
                shrink.extend([a, b]);
            }
        }
        for (&id, ring) in rings {
            if corners[&id].width > 0.0 && apex((shapes, points, faces), corners, id, ring).is_none() && let Some(corner) = corners.get_mut(&id) {
                corner.width = 0.0;
                shrink.push(id);
            }
        }
        if shrink.is_empty() {
            return;
        }
        shrink.sort_unstable();
        shrink.dedup();
        for id in shrink {
            if let Some(corner) = corners.get_mut(&id) {
                corner.width = if turn >= 4 || corner.width < 2.0 * LEAST { 0.0 } else { 0.5 * corner.width };
            }
        }
    }
    // Au bout du compte, ce qui résiste encore ne bouge pas.
    corners.values_mut().for_each(|c| c.width = 0.0);
}

/// Autour de chaque point où trois groupes ou plus se rencontrent, une face de chacun, dans l'ordre où
/// le petit polygone du coin les relie.
fn rings(edges: &HashMap<Pair, Edge>, corners: &HashMap<u32, Corner>) -> HashMap<u32, Vec<u32>> {
    let mut steps: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
    let mut sharp: Vec<(&Pair, &Edge)> = edges.iter().filter(|(_, e)| e.sharp).collect();
    sharp.sort_unstable_by_key(|(pair, _)| **pair);
    for (&[a, b], edge) in sharp {
        steps.entry(a).or_default().push((edge.against, edge.along));
        steps.entry(b).or_default().push((edge.along, edge.against));
    }
    steps.into_iter().filter_map(|(id, steps)| {
        let c = corners.get(&id).filter(|c| c.moves.len() > 2)?;
        let next = |group: usize| steps.iter().find(|(from, _)| c.group(*from) == Some(group)).map(|&(_, to)| to);
        let start = steps.iter().find(|(from, _)| !steps.iter().any(|(_, to)| c.group(*to) == c.group(*from))).unwrap_or(&steps[0]).0;
        let mut ring = vec![start];
        while let Some(to) = ring.last().and_then(|&f| next(c.group(f)?)) {
            if c.group(to) == c.group(start) || ring.len() >= c.moves.len() {
                break;
            }
            ring.push(to);
        }
        Some((id, ring))
    }).collect()
}

/// Le rang d'où ouvrir l'éventail du coin sans qu'aucun de ses triangles ne se retourne.
fn apex((shapes, points, faces): (&[NifSubMesh], &[Point], &[Face]), corners: &HashMap<u32, Corner>, id: u32, ring: &[u32]) -> Option<usize> {
    let at: Vec<(Point, Point)> = ring.iter().map(|&number| {
        let face = &faces[number as usize];
        let vertex = face.corners[face.ids.iter().position(|&i| i == id).unwrap_or(0)];
        (placed(points, corners, id, number), shapes[face.shape as usize].normals[vertex as usize])
    }).collect();
    let n = at.len();
    (0..n).find(|&first| (1..n - 1).all(|k| {
        let [p, q, r] = [first, (first + k) % n, (first + k + 1) % n].map(|i| at[i]);
        let area = cross(sub(q.0, p.0), sub(r.0, p.0));
        length(area) < 1e-5 || [p, q, r].iter().any(|v| dot(area, v.1) >= 0.0)
    }))
}

/// Où va le point `id` vu de la face `face`.
fn placed(points: &[Point], corners: &HashMap<u32, Corner>, id: u32, face: u32) -> Point {
    let p = points[id as usize];
    match corners.get(&id).filter(|c| c.width > 0.0).and_then(|c| Some(c.moves[c.group(face)?].map(|v| v * c.width))) {
        Some(shift) => std::array::from_fn(|k| p[k] + shift[k]),
        None => p,
    }
}

fn build(shapes: &mut [NifSubMesh], points: &[Point], faces: &[Face], edges: &HashMap<Pair, Edge>, corners: &HashMap<u32, Corner>, rings: &HashMap<u32, Vec<u32>>) {
    let old_uvs: Vec<Vec<[f32; 2]>> = shapes.iter().map(|s| s.uvs.clone()).collect();
    // Chaque sommet du fichier suit son groupe. Un sommet que deux groupes se partagent se dédouble.
    let mut mine: HashMap<(u32, u32), usize> = HashMap::new();
    let mut order: Vec<u32> = (0..faces.len() as u32).collect();
    // La plus grande face d'un sommet dit le mieux comment sa texture s'étale.
    order.sort_unstable_by(|&a, &b| faces[b as usize].area.total_cmp(&faces[a as usize].area).then(a.cmp(&b)));
    let mut split: HashMap<(u32, u32, usize), u32> = HashMap::new();
    for &number in &order {
        let face = &faces[number as usize];
        let s = &mut shapes[face.shape as usize];
        for (at, &id) in face.ids.iter().enumerate() {
            let vertex = face.corners[at];
            let group = corners.get(&id).filter(|c| c.width > 0.0).and_then(|c| c.group(number));
            let Some(group) = group else { continue };
            let owner = *mine.entry((face.shape, vertex)).or_insert(group);
            let target = if owner == group { vertex } else {
                *split.entry((face.shape, vertex, group)).or_insert_with(|| copy(s, vertex))
            };
            // Le triangle réserve déjà trois cases. Ses coins d'origine restent dans Face.
            s.indices[3 * face.slot as usize + at] = target;
            let to = placed(points, corners, id, number);
            if s.positions[target as usize] == to {
                continue;
            }
            s.positions[target as usize] = to;
            if let Some(uvs) = Some(&old_uvs[face.shape as usize]).filter(|uvs| !uvs.is_empty()) {
                let shift = sub(to, points[id as usize]);
                let delta = stretch(points, face, face.corners.map(|c| uvs[c as usize]), shift);
                let uv = uvs[vertex as usize];
                s.uvs[target as usize] = [uv[0] + delta[0], uv[1] + delta[1]];
            }
        }
    }

    // Les bandes, puis les petits polygones des coins.
    let mut sharp: Vec<(&Pair, &Edge)> = edges.iter().filter(|(_, e)| e.sharp).collect();
    sharp.sort_unstable_by_key(|(pair, _)| **pair);
    for (&[a, b], edge) in sharp {
        let (f, g) = (edge.along, edge.against);
        let moves = |id: u32| corners.get(&id).is_some_and(|c| c.width > 0.0);
        let (near, far) = (moves(a), moves(b));
        if !near && !far {
            continue;
        }
        let shape = faces[f as usize].shape;
        let mut corner = |id: u32, face: u32| seen(shapes, &old_uvs, faces, shape, (id, f), face);
        // La face `f` va de a vers b : la bande la longe dans l'autre sens.
        let [af, bf, ag, bg] = [corner(a, f), corner(b, f), corner(a, g), corner(b, g)];
        let s = &mut shapes[shape as usize];
        if near && far {
            s.indices.extend([bf, af, ag, bf, ag, bg]);
        } else if near {
            s.indices.extend([bf, af, ag]);
        } else {
            s.indices.extend([bf, af, bg]);
        }
    }
    let mut rings: Vec<_> = rings.iter().filter(|(id, _)| corners[id].width > 0.0).collect();
    rings.sort_unstable_by_key(|(id, _)| **id);
    for (&id, ring) in rings {
        let Some(first) = apex((shapes, points, faces), corners, id, ring) else { continue };
        let start = ring[first];
        let shape = faces[start as usize].shape;
        let at: Vec<u32> = ring.iter().cycle().skip(first).take(ring.len()).map(|&face| seen(shapes, &old_uvs, faces, shape, (id, start), face)).collect();
        for pair in at[1..].windows(2) {
            shapes[shape as usize].indices.extend([at[0], pair[0], pair[1]]);
        }
    }
}

/// Le sommet que la face `face` a au point `id`, dans la forme `shape`. S'il vient d'ailleurs, ou d'un
/// autre morceau de la texture, une copie prend la couleur qu'a la face de référence à cet endroit.
fn seen(
    shapes: &mut [NifSubMesh], old_uvs: &[Vec<[f32; 2]>], faces: &[Face],
    shape: u32, (id, from): (u32, u32), face: u32,
) -> u32 {
    let slot = |f: &Face| f.ids.iter().position(|&i| i == id).unwrap_or(0);
    let (from, face) = (&faces[from as usize], &faces[face as usize]);
    let at = slot(face);
    let there = face.shape;
    let vertex = shapes[there as usize].indices[3 * face.slot as usize + at];
    let (reference, other) = (from.corners[slot(from)], face.corners[at]);
    let uv = old_uvs[shape as usize].get(reference as usize).copied();
    if there == shape && uv.is_none_or(|uv| {
        let own = old_uvs[shape as usize][other as usize];
        (uv[0] - own[0]).abs() + (uv[1] - own[1]).abs() < 0.004
    }) {
        return vertex;
    }
    let (position, normal) = (shapes[there as usize].positions[vertex as usize], shapes[there as usize].normals[vertex as usize]);
    let s = &mut shapes[shape as usize];
    let made = copy(s, reference);
    s.positions[made as usize] = position;
    s.normals[made as usize] = normal;
    if let Some(uv) = uv {
        s.uvs[made as usize] = uv;
    }
    made
}

fn copy(s: &mut NifSubMesh, vertex: u32) -> u32 {
    let i = vertex as usize;
    s.positions.push(s.positions[i]);
    s.normals.push(s.normals[i]);
    if !s.uvs.is_empty() {
        s.uvs.push(s.uvs[i]);
    }
    if !s.colors.is_empty() {
        s.colors.push(s.colors[i]);
    }
    s.positions.len() as u32 - 1
}

/// De combien la texture avance quand un point de la face se déplace de `shift`.
fn stretch(points: &[Point], face: &Face, uv: [[f32; 2]; 3], shift: Point) -> [f32; 2] {
    let (e, f) = (along(points, face.ids[0], face.ids[1]), along(points, face.ids[0], face.ids[2]));
    let (ee, ef, ff) = (dot(e, e), dot(e, f), dot(f, f));
    let (se, sf) = (dot(shift, e), dot(shift, f));
    let det = ee * ff - ef * ef;
    if det <= 1e-9 {
        return [0.0; 2];
    }
    let (s, t) = ((se * ff - sf * ef) / det, (sf * ee - se * ef) / det);
    std::array::from_fn(|k| s * (uv[1][k] - uv[0][k]) + t * (uv[2][k] - uv[0][k]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Une caisse de `half` unités de demi-côté, quatre sommets par face.
    fn crate_(half: f32) -> NifSubMesh {
        let mut s = NifSubMesh::default();
        for axis in 0..3 {
            for side in [-1.0f32, 1.0] {
                let base = s.positions.len() as u32;
                for (u, v) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                    let mut p = [0.0; 3];
                    (p[axis], p[(axis + 1) % 3], p[(axis + 2) % 3]) = (side * half, u * half, v * half);
                    let mut n = [0.0; 3];
                    n[axis] = side;
                    s.positions.push(p);
                    s.normals.push(n);
                    s.uvs.push([u * 0.5 + 0.5, v * 0.5 + 0.5]);
                }
                let quad = if side > 0.0 { [0, 1, 2, 0, 2, 3] } else { [0, 2, 1, 0, 3, 2] };
                s.indices.extend(quad.map(|i| base + i));
            }
        }
        s
    }

    /// Les arêtes que deux faces ne parcourent pas chacune dans un sens.
    fn torn(shapes: &[NifSubMesh]) -> usize {
        let mut uses: HashMap<[[i32; 3]; 2], i32> = HashMap::new();
        for s in shapes {
            for f in s.indices.as_chunks::<3>().0 {
                let p = f.map(|i| s.positions[i as usize].map(|v| (v * GRID).round() as i32));
                for (a, b) in [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])] {
                    if a != b {
                        *uses.entry([a.min(b), a.max(b)]).or_default() += if a < b { 1 } else { -1 };
                    }
                }
            }
        }
        uses.values().filter(|&&n| n != 0).count()
    }

    #[test]
    fn a_flat_triangle_keeps_its_place_before_the_beveled_faces() {
        let mut s = crate_(30.0);
        // Une face sans aire occupe sa place dans les indices, pas dans le réseau des arêtes.
        let spare = s.positions.len() as u32;
        s.positions.push([0.; 3]);
        s.normals.push([0., 0., 1.]);
        s.uvs.push([0.5; 2]);
        s.indices.splice(..0, [spare; 3]);
        shapes(std::slice::from_mut(&mut s), &[true], "box.nif");
        assert_eq!(&s.indices[..3], &[spare; 3]);
        assert_eq!(s.triangle_count(), 45);
        assert_eq!(torn(&[s]), 0);
    }

    #[test]
    fn a_crate_loses_its_edges_and_stays_closed() {
        let mut s = [crate_(30.0)];
        assert_eq!(torn(&s), 0);
        shapes(&mut s, &[true], "clutter\\crate.nif");
        let s = &s[0];
        // Deux triangles par face, deux par arête, un par coin.
        assert_eq!(s.triangle_count(), 12 + 24 + 8);
        assert_eq!(torn(std::slice::from_ref(s)), 0);
        for f in s.indices.as_chunks::<3>().0 {
            let p = f.map(|i| s.positions[i as usize]);
            let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
            assert!(f.iter().all(|&i| dot(n, s.normals[i as usize]) > 0.0), "face retournée");
        }
        let width = 60.0 * 3f32.sqrt() * WEAR;
        assert!(s.positions.iter().all(|p| p.iter().filter(|v| (v.abs() - 30.0).abs() < 1e-3).count() == 1));
        assert!(s.positions.iter().all(|p| p.iter().filter(|v| (v.abs() - 30.0 + width).abs() < 1e-3).count() == 2));
        // La texture n'a pas glissé : chaque point garde celle qui était dessous.
        for (p, uv) in s.positions.iter().zip(&s.uvs).take(24) {
            assert!(uv.iter().all(|&c| p.iter().any(|v| ((v / 60.0 + 0.5) - c).abs() < 1e-3)), "{p:?} {uv:?}");
        }
    }

    #[test]
    fn two_shapes_that_share_a_box_stay_joined() {
        let whole = crate_(30.0);
        let part = |from: usize, to: usize| {
            let mut s = whole.clone();
            s.indices = whole.indices[from..to].to_vec();
            s
        };
        let mut both = [part(0, 18), part(18, 36)];
        shapes(&mut both, &[true, true], "clutter\\box.nif");
        assert_eq!(torn(&both), 0);
        assert_eq!(both.iter().map(NifSubMesh::triangle_count).sum::<usize>(), 44);
        // Une vitre ou une bâche retient ses bords, et le reste s'y raccorde.
        let mut held = [part(0, 18), part(18, 36)];
        shapes(&mut held, &[true, false], "clutter\\box.nif");
        assert_eq!(torn(&held), 0);
        assert_eq!(held[1].positions, whole.positions);
    }

    #[test]
    fn hollows_and_soft_corners_are_left_alone() {
        let mut inside = crate_(30.0);
        inside.indices.as_chunks_mut::<3>().0.iter_mut().for_each(|f| f.swap(1, 2));
        inside.normals.iter_mut().for_each(|n| *n = n.map(|v| -v));
        let mut soft = crate_(30.0);
        soft.normals = soft.positions.iter().map(|&p| unit(p)).collect();
        for s in [inside, soft] {
            let mut after = [s.clone()];
            shapes(&mut after, &[true], "clutter\\box.nif");
            assert_eq!(after[0].positions, s.positions);
            assert_eq!(after[0].indices, s.indices);
        }
    }

    /// Sur tous les modèles du jeu : pas une fente, pas une face retournée, et rien qui rétrécisse.
    #[test]
    #[ignore = "lit l'installation du jeu"]
    fn installed_models_stay_closed() {
        use crate::formats::nif::{NifModel, parse, refine};
        use rayon::prelude::*;
        type Key = [i32; 3];
        let vfs = crate::vfs::VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap();
        let uses = |model: &NifModel| {
            let mut uses: HashMap<(Key, Key), u32> = HashMap::new();
            for s in model.submeshes.iter().filter(|s| s.skin.is_none()) {
                for f in s.indices.as_chunks::<3>().0 {
                    let p = f.map(|i| s.positions[i as usize].map(|v| (v * GRID).round() as i32));
                    for (x, y) in [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])] {
                        if x != y {
                            *uses.entry((x.min(y), x.max(y))).or_default() += 1;
                        }
                    }
                }
            }
            uses
        };
        let count = |m: &NifModel| m.submeshes.iter().map(NifSubMesh::triangle_count).sum::<usize>();
        let started = std::time::Instant::now();
        let paths: Vec<String> = vfs.find(".nif").into_iter().filter(|p| p.ends_with(".nif") && !p.contains("characters")).collect();
        let found: Vec<(usize, usize, usize, String)> = paths.par_iter().filter_map(|path| {
            let raw = parse(&vfs.read(path).ok()?).ok()?;
            let mut before = raw.clone();
            refine::model(&mut before, path, 2);
            let mut after = raw;
            refine::model(&mut after, path, 3);
            let (old, new) = (uses(&before), uses(&after));
            // Une arête née du biseau et bordée d'une seule face : une fente, sauf au bord d'une
            // surface qui était déjà ouverte.
            let was_open = old.values().filter(|&&n| n == 1).count();
            let torn = new.iter().filter(|(e, n)| **n == 1 && !old.contains_key(e)).count();
            // Une face entièrement retournée contre ses propres normales.
            let against = |m: &NifModel| m.submeshes.iter().filter(|s| s.skin.is_none() && s.normals.len() == s.positions.len()).flat_map(|s| s.indices.as_chunks::<3>().0.iter().map(move |f| (s, f))).filter(|(s, f)| {
                let p = f.map(|i| s.positions[i as usize]);
                let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
                // Un éclat d'un tiers de millimètre n'a pas d'endroit.
                let long = (0..3).map(|k| length(sub(p[(k + 1) % 3], p[k]))).fold(0.0, f32::max);
                length(n) > 0.02 * long && f.iter().all(|&i| dot(n, s.normals[i as usize]) < 0.0)
            }).count();
            let mut fault = String::new();
            let still = new.values().filter(|&&n| n == 1).count();
            if still > was_open + torn / 2 {
                fault = format!("{path} : {was_open} bords ouverts, puis {still}");
            }
            let (b, a) = (against(&before), against(&after));
            if a > b {
                fault = format!("{path} : {} face(s) retournée(s)", a - b);
            }
            Some((count(&before), count(&after), usize::from(count(&before) != count(&after)), fault))
        }).collect();
        let sum = |f: fn(&(usize, usize, usize, String)) -> usize| found.iter().map(f).sum::<usize>();
        println!("{} modèles, {} biseautés, triangles {} -> {} en {:.1?}", found.len(), sum(|f| f.2), sum(|f| f.0), sum(|f| f.1), started.elapsed());
        let faults: Vec<&String> = found.iter().map(|f| &f.3).filter(|f| !f.is_empty()).collect();
        faults.iter().take(40).for_each(|f| println!("{f}"));
        assert!(faults.is_empty(), "{} défaut(s)", faults.len());
    }
}
