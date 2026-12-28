//! Des versions allégées de chaque modèle, faites par le moteur et choisies au pixel près.
//!
//! Le jeu ne fournit de version lointaine que pour ses grands bâtiments et une partie de ses arbres.
//! Tout le reste gardait son maillage complet jusqu'à s'effacer. Compté à Goodsprings en 2560 × 1600 :
//! 780 000 triangles dans l'image et 3,3 millions dans les ombres allaient à des objets de moins de
//! 50 pixels.
//!
//! Une version allégée ne garde qu'une partie des **sommets d'origine**. Elle ne coûte donc qu'une
//! liste d'indices, et une peau, une image ou une couleur y restent justes. Chacune connaît son
//! écart au modèle, en unités du jeu : on la dessine dès que cet écart passe sous une fraction de
//! pixel, et la bascule ne se voit pas. Aucun fondu n'est nécessaire.
//!
//! Des fils à part les fabriquent pendant la partie. En attendant, le modèle complet se dessine.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::camera::{vec3_cross, vec3_dot};
use super::shaders::{InstanceRaw, ModelVertex};
use super::{DrawGroup, Renderer, meshes, shaders};
use super::{BlendMode, Layer};
use std::ops::Range;

/// Versions allégées d'un modèle, au plus.
pub(super) const LEVELS: usize = 4;

/// L'écart toléré à l'écran, en pixels rendus. L'erreur est une moyenne quadratique autour de
/// chaque sommet : l'écart le plus grand la dépasse, d'où la marge sous le pixel. À 0,6, les branches
/// d'un arbre de Josué, larges d'un pixel, disparaissaient et ses touffes flottaient.
pub(super) const PIXELS: f32 = 0.25;

/// L'écart toléré dans une carte d'ombre, en texels. Son bord est déjà lissé sur plus d'un texel.
pub(super) const TEXELS: f32 = 0.5;

/// En deçà, une commande de dessin de plus coûterait davantage que les triangles épargnés.
const SMALLEST: usize = 48;

/// Une version vaut la peine d'être gardée si elle enlève au moins ce qui reste ici de la précédente.
const WORTH: f32 = 0.62;

/// L'écart le plus fort, rapporté au rayon du modèle. Au-delà, la silhouette n'a plus rien de l'objet.
const COARSEST: f32 = 0.12;

type Vec3 = [f32; 3];

/// Une version allégée : ses triangles, sur les sommets du modèle, et son écart.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Level {
    pub indices: Vec<u32>,
    pub error: f32,
}

fn minus(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}

fn length(v: Vec3) -> f32 {
    vec3_dot(v, v).sqrt()
}

/// La somme pondérée des carrés des distances à des plans, et la somme des poids.
#[derive(Clone, Copy, Default)]
struct Quadric {
    /// xx, yy, zz, xy, xz, yz
    square: [f64; 6],
    linear: [f64; 3],
    constant: f64,
    weight: f64,
}

impl Quadric {
    /// `normal` est unitaire, `point` sur le plan.
    fn plane(normal: Vec3, point: Vec3, weight: f32) -> Self {
        let [x, y, z] = normal.map(f64::from);
        let d = -(0..3).map(|i| f64::from(normal[i]) * f64::from(point[i])).sum::<f64>();
        let w = f64::from(weight);
        Self {
            square: [x * x, y * y, z * z, x * y, x * z, y * z].map(|v| v * w),
            linear: [x * d, y * d, z * d].map(|v| v * w),
            constant: d * d * w,
            weight: w,
        }
    }

    fn add(&mut self, other: &Self) {
        self.square.iter_mut().zip(other.square).for_each(|(a, b)| *a += b);
        self.linear.iter_mut().zip(other.linear).for_each(|(a, b)| *a += b);
        self.constant += other.constant;
        self.weight += other.weight;
    }

    /// La distance quadratique moyenne de `p` aux plans.
    fn distance(&self, p: Vec3) -> f32 {
        let [x, y, z] = p.map(f64::from);
        let [xx, yy, zz, xy, xz, yz] = self.square;
        let sum = xx * x * x + yy * y * y + zz * z * z + 2.0 * (xy * x * y + xz * x * z + yz * y * z)
            + 2.0 * (self.linear[0] * x + self.linear[1] * y + self.linear[2] * z)
            + self.constant;
        (sum.max(0.0) / self.weight.max(1e-12)).sqrt() as f32
    }
}

/// Les triangles de chaque point, à la suite les uns des autres.
struct Around {
    first: Vec<u32>,
    list: Vec<u32>,
}

impl Around {
    fn of(points: usize, triangles: &[[u32; 3]], point_of: &[u32]) -> Self {
        let mut first = vec![0u32; points + 1];
        for t in triangles.iter().flatten() {
            first[point_of[*t as usize] as usize + 1] += 1;
        }
        for i in 0..points {
            first[i + 1] += first[i];
        }
        let mut next = first.clone();
        let mut list = vec![0u32; triangles.len() * 3];
        for (rank, triangle) in triangles.iter().enumerate() {
            for v in triangle {
                let at = &mut next[point_of[*v as usize] as usize];
                list[*at as usize] = rank as u32;
                *at += 1;
            }
        }
        Self { first, list }
    }

    fn at(&self, point: u32) -> &[u32] {
        &self.list[self.first[point as usize] as usize..self.first[point as usize + 1] as usize]
    }
}

/// Les copies d'un même point gardent leur ordre de rencontre et leur destination.
struct Moves {
    pairs: Vec<(u32, u32)>,
    ranks: Vec<u32>,
}

impl Moves {
    fn rank(&self, vertex: u32) -> Option<usize> {
        // Seule la liste est vidée entre deux essais. Un ancien rang n'est
        // valable que si le même sommet figure déjà à cette place.
        let i = self.ranks[vertex as usize] as usize;
        self.pairs.get(i).filter(|m| m.0 == vertex).map(|_| i)
    }

    fn add(&mut self, from: u32, to: u32) -> usize {
        let rank = self.pairs.len();
        self.ranks[from as usize] = rank as u32;
        self.pairs.push((from, to));
        rank
    }
}

struct Mesh<'a> {
    vertices: &'a [ModelVertex],
    /// Les sommets d'une même position n'en font qu'un pour la forme : une arête vive et une couture
    /// d'image en portent plusieurs.
    point_of: Vec<u32>,
    places: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    quadrics: Vec<Quadric>,
    /// Le glissement d'image, de lumière et de couleur déjà consenti autour de chaque point.
    slipped: Vec<f32>,
}

/// Combien pèse, dans l'écart, une normale ou une couleur qui change du tout au tout, rapporté à la
/// taille de la face qui en change.
///
/// Rapporté à l'arête retirée, le faîte d'un toit, fait d'un biseau de quelques unités, ne coûtait
/// rien : un pan entier prenait la lumière de l'autre versant, et un coin noirci s'étalait en tache.
const SHADING: f32 = 0.3;

impl<'a> Mesh<'a> {
    fn new(vertices: &'a [ModelVertex], indices: &[u32]) -> Option<Self> {
        let mut known = HashMap::with_capacity(vertices.len());
        let mut places = Vec::new();
        let point_of: Vec<u32> = vertices.iter().map(|v| {
            let key = v.position.map(|c| if c == 0.0 { 0 } else { c.to_bits() });
            *known.entry(key).or_insert_with(|| {
                places.push(v.position);
                places.len() as u32 - 1
            })
        }).collect();
        if indices.iter().any(|&i| i as usize >= vertices.len()) || !places.iter().flatten().all(|c| c.is_finite()) {
            return None;
        }
        let triangles: Vec<[u32; 3]> = indices.as_chunks::<3>().0.iter().copied().filter(|t| {
            let [a, b, c] = t.map(|v| point_of[v as usize]);
            a != b && b != c && c != a
        }).collect();
        let mut mesh = Self { vertices, slipped: vec![0.0; places.len()], quadrics: vec![Quadric::default(); places.len()], point_of, places, triangles };
        mesh.weigh();
        Some(mesh)
    }

    fn corners(&self, triangle: [u32; 3]) -> [Vec3; 3] {
        triangle.map(|v| self.vertices[v as usize].position)
    }

    /// Les plans des faces, puis ceux qui retiennent les bords et les coutures.
    fn weigh(&mut self) {
        let mut sides: HashMap<(u32, u32), (u32, bool)> = HashMap::with_capacity(self.triangles.len() * 2);
        for t in &self.triangles {
            for i in 0..3 {
                let pair = edge(t[i], t[(i + 1) % 3]);
                sides.entry(pair).or_insert((0, false)).0 += 1;
            }
        }
        for rank in 0..self.triangles.len() {
            let t = self.triangles[rank];
            let [a, b, c] = self.corners(t);
            let cross = vec3_cross(minus(b, a), minus(c, a));
            let area = length(cross);
            if area <= 0.0 {
                continue;
            }
            let normal = cross.map(|v| v / area);
            let face = Quadric::plane(normal, a, area);
            for v in t {
                self.quadrics[self.point_of[v as usize] as usize].add(&face);
            }
            for i in 0..3 {
                let (u, v) = (t[i], t[(i + 1) % 3]);
                if sides[&edge(u, v)].0 != 1 {
                    continue;
                }
                let (p, q) = (self.vertices[u as usize].position, self.vertices[v as usize].position);
                let along = minus(q, p);
                let across = vec3_cross(along, normal);
                let size = length(across);
                if size > 0.0 {
                    let wall = Quadric::plane(across.map(|v| v / size), p, vec3_dot(along, along) * 2.0);
                    for v in [u, v] {
                        self.quadrics[self.point_of[v as usize] as usize].add(&wall);
                    }
                }
            }
        }
    }

    /// Les faces sont déjà groupées par point. Compter chaque arête depuis son
    /// plus petit point et réutiliser les compteurs dès que l'on passe au suivant.
    fn open_edges(&self, around: &Around) -> (Vec<(u32, u32, bool)>, Vec<bool>) {
        let mut edges = Vec::with_capacity(self.triangles.len() * 2);
        let mut rim = vec![false; self.places.len()];
        let mut counts = vec![0u32; self.places.len()];
        for a in 0..self.places.len() as u32 {
            let first = edges.len();
            for &face in around.at(a) {
                for v in self.triangles[face as usize] {
                    let b = self.point_of[v as usize];
                    if b <= a {
                        continue;
                    }
                    let count = &mut counts[b as usize];
                    if *count == 0 {
                        edges.push((a, b, false));
                    }
                    *count += 1;
                }
            }
            for (_, b, open) in &mut edges[first..] {
                // Trois faces sur une arête : la forme s'y croise, et rien ne doit l'y défaire.
                *open = std::mem::take(&mut counts[*b as usize]) != 2;
                if *open {
                    rim[a as usize] = true;
                    rim[*b as usize] = true;
                }
            }
        }
        (edges, rim)
    }

    /// Ce qu'il en coûte de ramener le point `from` sur `to`, et où va chacun de ses sommets.
    /// `None` si une face se retourne ou si une couture se déchire.
    fn collapse(&self, from: u32, to: u32, faces: &[u32], moves: &mut Moves) -> Option<f32> {
        moves.pairs.clear();
        let lies = |v: u32, point: u32| self.point_of[v as usize] == point;
        // Les faces qui portent l'arête disent quel sommet d'arrivée prolonge chaque sommet de départ.
        for &face in faces {
            let t = self.triangles[face as usize];
            if let (Some(&u), Some(&v)) = (t.iter().find(|&&v| lies(v, from)), t.iter().find(|&&v| lies(v, to))) {
                if let Some(rank) = moves.rank(u) {
                    let old = moves.pairs[rank].1;
                    if old != v && !same(&self.vertices[old as usize], &self.vertices[v as usize]) {
                        return None;
                    }
                } else {
                    moves.add(u, v);
                }
            }
        }
        let (start, end) = (self.places[from as usize], self.places[to as usize]);
        // Où tombe l'ancien point dans les nouvelles faces : le plus près de l'intérieur l'emporte.
        let mut best: [(f32, f32); 8] = [(f32::MAX, 0.0); 8];
        for &face in faces {
            let t = self.triangles[face as usize];
            if t.iter().any(|&v| lies(v, to)) {
                continue;
            }
            let corner = t.iter().position(|&v| lies(v, from))?;
            let (u, v, w) = (t[corner], t[(corner + 1) % 3], t[(corner + 2) % 3]);
            // Seules les copies encore dans une face à projeter ont besoin d'un rang dans best.
            let rank = match moves.rank(u) {
                Some(rank) if rank < best.len() => rank,
                None if moves.pairs.len() < best.len() => {
                    // Deux sommets d'aspect identique, dédoublés sans raison, en valent un seul.
                    let twin = moves.pairs.iter().find(|m| same(&self.vertices[m.0 as usize], &self.vertices[u as usize]))?.1;
                    moves.add(u, twin)
                }
                _ => return None,
            };
            let (q, r) = (self.vertices[v as usize].position, self.vertices[w as usize].position);
            let old = vec3_cross(minus(q, start), minus(r, start));
            let new = vec3_cross(minus(q, end), minus(r, end));
            let (old_size, new_size) = (length(old), length(new));
            if vec3_dot(old, new) <= 0.25 * old_size * new_size {
                return None;
            }
            // D'un petit quart de tour à l'autre, une face finirait à l'envers : les normales des
            // sommets se souviennent de l'endroit.
            let lit = |v: u32, face: Vec3| vec3_dot(self.vertices[v as usize].normal, face);
            let (rest, end_vertex) = (|face| lit(v, face) + lit(w, face), moves.pairs[rank].1);
            if lit(u, old) + rest(old) > 0.0 && lit(end_vertex, new) + rest(new) <= 0.0 {
                return None;
            }
            // Les coordonnées barycentriques de l'ancien point, projeté sur la nouvelle face.
            let square = new_size * new_size;
            let part = |a: Vec3, b: Vec3| vec3_dot(vec3_cross(minus(a, start), minus(b, start)), new) / square;
            let shares = [part(q, r), part(r, end), part(end, q)];
            let outside = -shares.iter().copied().fold(0.0f32, f32::min);
            if outside < best[rank].0 {
                let ends = [moves.pairs[rank].1, v, w].map(|v| &self.vertices[v as usize]);
                best[rank] = (outside, self.slip(&self.vertices[u as usize], ends, shares, new_size));
            }
        }
        // Un point de bord tombe à côté de ses nouvelles faces : c'est l'arête qui l'a remplacé, et
        // la distance au plan du bord le compte déjà.
        let slip = best.iter().filter(|(outside, _)| *outside < f32::MAX).map(|b| b.1).fold(0.0f32, f32::max);
        Some(self.slipped[from as usize] + slip)
    }

    /// De combien l'image, la lumière et la couleur changent à la place d'un sommet retiré.
    fn slip(&self, was: &ModelVertex, ends: [&ModelVertex; 3], shares: [f32; 3], area: f32) -> f32 {
        // Hors de la face, la suite de l'image ne se lit plus : on s'en tient au bord.
        let shares = shares.map(|s| s.clamp(0.0, 1.0));
        let sum = shares.iter().sum::<f32>().max(1e-6);
        let mix = |get: &dyn Fn(&ModelVertex) -> f32| (0..3).map(|i| get(ends[i]) * shares[i]).sum::<f32>() / sum;
        let [a, b, c] = ends.map(|v| v.uv);
        let spread = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs();
        let drift = (0..2).map(|i| (mix(&|v| v.uv[i]) - was.uv[i]).powi(2)).sum::<f32>().sqrt();
        // Combien d'unités du jeu vaut une unité d'image sur cette face.
        let per_uv = if spread > 1e-9 { (area / spread).sqrt() } else { 0.0 };
        let turn = (0..3).map(|i| (mix(&|v| v.normal[i]) - was.normal[i]).powi(2)).sum::<f32>().sqrt();
        let shade = (0..4).map(|i| (mix(&|v| f32::from(v.color[i])) - f32::from(was.color[i])).abs()).fold(0.0f32, f32::max) / 255.0;
        (drift * per_uv).max(turn.max(shade) * area.sqrt() * SHADING)
    }

    /// Retire les morceaux détachés trop menus pour se voir : boulons, éclats, brins.
    fn drop_crumbs(&mut self, limit: f32) {
        let mut parent: Vec<u32> = (0..self.places.len() as u32).collect();
        fn root(parent: &mut [u32], mut i: u32) -> u32 {
            while parent[i as usize] != i {
                parent[i as usize] = parent[parent[i as usize] as usize];
                i = parent[i as usize];
            }
            i
        }
        for t in &self.triangles {
            let [a, b, c] = t.map(|v| self.point_of[v as usize]);
            for other in [b, c] {
                let (x, y) = (root(&mut parent, a), root(&mut parent, other));
                parent[x as usize] = y;
            }
        }
        // Dès que la diagonale dépasse la limite, agrandir encore la
        // boîte ne changera rien. L'indice de la racine suffit aux autres faces.
        let mut keep = vec![false; self.places.len()];
        let mut boxes: HashMap<u32, (Vec3, Vec3)> = HashMap::new();
        let mut retained = 0;
        for t in &self.triangles {
            let r = root(&mut parent, self.point_of[t[0] as usize]);
            if keep[r as usize] {
                continue;
            }
            let (low, high) = boxes.entry(r).or_insert(([f32::MAX; 3], [f32::MIN; 3]));
            for p in t.map(|v| self.vertices[v as usize].position) {
                for a in 0..3 {
                    low[a] = low[a].min(p[a]);
                    high[a] = high[a].max(p[a]);
                }
            }
            if length(minus(*high, *low)) > limit {
                keep[r as usize] = true;
                retained += 1;
            }
        }
        if retained != boxes.len() {
            let point_of = &self.point_of;
            self.triangles.retain(|t| keep[root(&mut parent, point_of[t[0] as usize]) as usize]);
        }
    }

    /// Une passe : chaque point bouge au plus une fois, et ses voisins attendent la suivante.
    /// Rend le nombre de points retirés et l'écart le plus grand consenti.
    fn pass(&mut self, limit: f32, enough: usize) -> (usize, f32) {
        let around = Around::of(self.places.len(), &self.triangles, &self.point_of);
        let (edges, rim) = self.open_edges(&around);
        let mut wanted: Vec<(f32, u32, u32)> = Vec::new();
        for &(a, b, open) in &edges {
            let cost = |from: u32, to: u32| {
                if rim[from as usize] && !open {
                    return f32::MAX;
                }
                let mut both = self.quadrics[from as usize];
                both.add(&self.quadrics[to as usize]);
                both.distance(self.places[to as usize]).max(self.slipped[from as usize])
            };
            for (from, to) in [(a, b), (b, a)] {
                let cost = cost(from, to);
                if cost <= limit {
                    wanted.push((cost, from, to));
                }
            }
        }
        wanted.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));

        let mut busy = vec![false; self.places.len()];
        let mut moves = Moves { pairs: Vec::new(), ranks: vec![0; self.vertices.len()] };
        let (mut taken, mut worst, mut left) = (0, 0.0f32, self.triangles.len());
        for (cost, from, to) in wanted {
            if left <= enough {
                break;
            }
            if busy[from as usize] || busy[to as usize] {
                continue;
            }
            let faces = around.at(from);
            let Some(slipped) = self.collapse(from, to, faces, &mut moves) else { continue };
            if slipped > limit {
                continue;
            }
            // Aucun point de ces faces ne bougera encore dans cette passe.
            // On peut donc déjà remplacer le sommet de départ, couture par couture.
            for &face in faces {
                let triangle = &mut self.triangles[face as usize];
                let points = triangle.map(|v| self.point_of[v as usize]);
                left -= usize::from(points.contains(&to));
                for (p, v) in points.into_iter().zip(triangle) {
                    busy[p as usize] = true;
                    if p == from {
                        *v = moves.pairs[moves.ranks[*v as usize] as usize].1;
                    }
                }
            }
            busy[to as usize] = true;
            let moved = self.quadrics[from as usize];
            self.quadrics[to as usize].add(&moved);
            self.slipped[to as usize] = self.slipped[to as usize].max(slipped);
            worst = worst.max(cost).max(slipped);
            taken += 1;
        }
        if taken > 0 {
            let point_of = &self.point_of;
            self.triangles.retain(|t| {
                let [a, b, c] = t.map(|v| point_of[v as usize]);
                a != b && b != c && c != a
            });
        }
        (taken, worst)
    }
}

fn edge(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

/// Deux sommets que rien ne distingue à l'œil.
fn same(a: &ModelVertex, b: &ModelVertex) -> bool {
    (0..2).all(|i| (a.uv[i] - b.uv[i]).abs() < 1e-4)
        && vec3_dot(a.normal, b.normal) > 0.995
        && (0..4).all(|i| a.color[i].abs_diff(b.color[i]) < 4)
}

/// Les versions allégées d'un modèle, de la plus fidèle à la plus grossière.
pub(super) fn levels(vertices: &[ModelVertex], indices: &[u32]) -> Vec<Level> {
    let whole = indices.len() / 3;
    let mut found: Vec<Level> = Vec::new();
    if whole < SMALLEST {
        return found;
    }
    let Some(mut mesh) = Mesh::new(vertices, indices) else { return found };
    let [low, high] = super::lamps::bounds(vertices);
    let radius = length(minus(high, low)) * 0.5;
    if radius.is_nan() || radius <= 0.0 {
        return found;
    }
    let (mut last, mut error, mut limit) = (whole, 0.0f32, radius * 0.0015);
    while found.len() < LEVELS && last > 8 {
        let goal = (last as f32 * WORTH) as usize;
        let (taken, worst) = mesh.pass(limit, goal);
        error = error.max(worst);
        let done = mesh.triangles.len() <= goal;
        if !done && taken * 50 > mesh.triangles.len() {
            continue;
        }
        if !done {
            if limit >= radius * COARSEST {
                break;
            }
            limit = (limit * 1.7).min(radius * COARSEST);
            let before = mesh.triangles.len();
            mesh.drop_crumbs(limit);
            if mesh.triangles.len() < before {
                error = error.max(limit);
            }
            if mesh.triangles.len() > goal {
                continue;
            }
        }
        if mesh.triangles.is_empty() {
            break;
        }
        last = mesh.triangles.len();
        found.push(Level { indices: mesh.triangles.as_flattened().to_vec(), error });
    }
    found
}

/// Les versions d'un lot, une fois sur la carte.
#[derive(Default)]
pub(super) struct Coarse {
    ticket: u32,
    pub levels: Vec<(meshes::Piece, u32)>,
    errors: [f32; LEVELS],
}

impl Coarse {
    /// La version la plus légère dont l'écart, à cette échelle, tient dans `allowed`. Zéro : le modèle.
    pub fn pick(&self, model: &[[f32; 4]; 4], allowed: f32) -> usize {
        let [x, y, z, _] = model[0];
        let scale = (x * x + y * y + z * z).sqrt();
        fitting(&self.errors[..self.levels.len()], scale, allowed)
    }
}

fn fitting(errors: &[f32], scale: f32, allowed: f32) -> usize {
    errors.iter().take_while(|&&error| error * scale <= allowed).count()
}

/// Met à la suite les instances de chaque version allégée, et dit où chacune commence.
pub(super) fn append(all: &mut Vec<InstanceRaw>, slim: &mut [Vec<InstanceRaw>; LEVELS]) -> [u32; LEVELS] {
    std::array::from_fn(|version| {
        let start = all.len() as u32;
        all.append(&mut slim[version]);
        start
    })
}

struct Order {
    ticket: u32,
    vertices: Vec<ModelVertex>,
    indices: Vec<u32>,
}

/// Les fils qui allègent, et ce qu'ils ont rendu.
#[derive(Default)]
pub(super) struct Workshop {
    line: Option<(Sender<Order>, Receiver<(u32, Vec<Level>)>)>,
    tickets: u32,
    waiting: usize,
    ready: HashMap<u32, Vec<Level>>,
    /// Triangles des modèles allégés, puis de leur version la plus légère.
    tally: [usize; 2],
    since: Option<Instant>,
}

impl Workshop {
    fn line(&mut self) -> &(Sender<Order>, Receiver<(u32, Vec<Level>)>) {
        self.line.get_or_insert_with(|| {
            let (orders, queue) = channel::<Order>();
            let (send, inbox) = channel();
            let queue = Arc::new(Mutex::new(queue));
            let threads = std::thread::available_parallelism().map_or(1, |n| (n.get() / 4).max(1));
            for _ in 0..threads {
                let (queue, send) = (queue.clone(), send.clone());
                let work = move || loop {
                    // Le verrou se rend avant le travail : les autres fils prennent la suite.
                    let next = queue.lock().ok().and_then(|queue| queue.recv().ok());
                    let Some(order) = next else { return };
                    let made = levels(&order.vertices, &order.indices);
                    if send.send((order.ticket, made)).is_err() {
                        return;
                    }
                };
                if let Err(e) = std::thread::Builder::new().name("allegement".into()).spawn(work) {
                    eprintln!("[LOD] Fil d'allègement indisponible ({e}).");
                }
            }
            (orders, inbox)
        })
    }

    /// Met un modèle en file. Ce qui revient trouvera son lot par le numéro rendu.
    pub fn order(&mut self, vertices: Vec<ModelVertex>, indices: Vec<u32>) -> Coarse {
        if indices.len() / 3 < SMALLEST {
            return Coarse::default();
        }
        self.tickets += 1;
        let ticket = self.tickets;
        self.tally[0] += indices.len() / 3;
        self.since.get_or_insert_with(Instant::now);
        if self.line().0.send(Order { ticket, vertices, indices }).is_ok() {
            self.waiting += 1;
        }
        Coarse { ticket, ..Default::default() }
    }

    /// Si le quota n'a pas interrompu le parcours, tous les tickets restants
    /// sont périmés, quel que soit leur nombre après un changement de qualité.
    fn finish(&mut self, scanned: bool) {
        if scanned {
            self.ready.clear();
        }
        // La dernière réponse peut n'avoir fourni aucun niveau plus léger.
        if self.waiting == 0 && self.ready.is_empty() && let Some(since) = self.since.take() {
            let [full, light] = std::mem::take(&mut self.tally);
            let took = since.elapsed().as_secs_f32();
            println!("[LOD] Modèles allégés en {took:.1} s : {} k triangles, {} k au plus loin.", full / 1000, light / 1000);
        }
    }

    fn collect(&mut self, wait: bool) {
        let Some((_, inbox)) = &self.line else { return };
        while self.waiting > 0 {
            let next = if wait { inbox.recv().ok() } else { inbox.try_recv().ok() };
            let Some((ticket, levels)) = next else { break };
            self.waiting -= 1;
            if !levels.is_empty() {
                self.ready.insert(ticket, levels);
            }
        }
    }
}

/// Versions posées à une image, au plus : chacune écrit dans la mémoire vidéo.
const PER_FRAME: usize = 48;

impl DrawGroup {
    /// Les morceaux de `range`, et la version que chacun dessine. `slot` : la vue, puis les cascades.
    pub(super) fn spans(&self, slot: usize, range: Range<u32>) -> impl Iterator<Item = (meshes::Detail, Range<u32>)> + use<> {
        let cuts = self.cuts[slot];
        (0..=LEVELS).filter_map(move |version| {
            let from = version.checked_sub(1).map_or(range.start, |at| cuts[at].max(range.start));
            let to = cuts.get(version).map_or(range.end, |&next| next.min(range.end));
            let detail = version.checked_sub(1).map_or(meshes::Detail::Whole, meshes::Detail::Slim);
            (from < to).then_some((detail, from..to))
        })
    }

    /// Ce lot peut-il se dessiner allégé ? Le sol a ses propres niveaux, et ce qui se déforme ou
    /// s'ouvre change de géométrie à chaque image.
    pub(super) fn slims(&self) -> bool {
        self.layer == Layer::Solid && self.blend == BlendMode::Opaque && self.particles.is_none() && self.fabric.is_none()
            && self.cast.is_none() && !self.grass && self.glass.is_none() && self.cloud.is_none()
            && self.instances[0].flags & shaders::MATERIAL_GROUND == 0
    }
}

impl Renderer {
    /// Donne à leurs lots les versions que les fils ont finies. `all` les attend toutes : une
    /// capture ne doit pas dépendre de leur vitesse.
    pub(super) fn slim_down(&mut self, all: bool) {
        self.workshop.collect(all);
        if self.workshop.ready.is_empty() {
            self.workshop.finish(false);
            return;
        }
        let mut left = if all { usize::MAX } else { PER_FRAME };
        for group in &mut self.groups {
            if left == 0 {
                break;
            }
            if group.coarse.ticket == 0 || !group.coarse.levels.is_empty() {
                continue;
            }
            let Some(levels) = self.workshop.ready.remove(&group.coarse.ticket) else { continue };
            left -= 1;
            if !group.slims() {
                continue;
            }
            for (rank, level) in levels.iter().enumerate() {
                group.coarse.errors[rank] = level.error;
                let piece = self.meshes.indices(&self.device, &self.queue, &level.indices);
                group.coarse.levels.push((piece, level.indices.len() as u32));
            }
            self.workshop.tally[1] += levels.last().map_or(0, |l| l.indices.len() / 3);
        }
        self.meshes.seal();
        self.workshop.finish(left > 0);
    }

    /// Ce qu'un pixel rendu couvre à une unité de l'œil, à la tolérance [`PIXELS`] près.
    pub(super) fn slack(&self) -> f32 {
        2.0 * (self.camera.fovy * 0.5).tan() / self.height_drawn.max(1) as f32 * PIXELS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertex(position: Vec3, normal: Vec3, uv: [f32; 2]) -> ModelVertex {
        ModelVertex { position, normal, uv, color: [255; 4] }
    }

    /// Une nappe de `n` × `n` carreaux, de côté 100, à la hauteur que donne `height`.
    fn sheet(n: u32, height: impl Fn(f32, f32) -> f32) -> (Vec<ModelVertex>, Vec<u32>) {
        let at = |i: u32| i as f32 / n as f32;
        let vertices = (0..=n).flat_map(|y| (0..=n).map(move |x| (at(x), at(y))))
            .map(|(x, y)| vertex([x * 100.0, y * 100.0, height(x, y)], [0.0, 0.0, 1.0], [x, y]))
            .collect();
        let indices = (0..n).flat_map(|y| (0..n).flat_map(move |x| {
            let i = y * (n + 1) + x;
            [i, i + 1, i + n + 2, i, i + n + 2, i + n + 1]
        })).collect();
        (vertices, indices)
    }

    fn area(vertices: &[ModelVertex], indices: &[u32]) -> f32 {
        indices.as_chunks::<3>().0.iter().map(|t| {
            let [a, b, c] = t.map(|v| vertices[v as usize].position);
            length(vec3_cross(minus(b, a), minus(c, a))) * 0.5
        }).sum()
    }

    /// Deux versants joints par un biseau d'une demi-unité : l'un ne prend pas la lumière de l'autre.
    #[test]
    fn a_slope_never_borrows_the_light_of_the_other() {
        let n = 8u32;
        let (mut vertices, mut indices) = (Vec::new(), Vec::new());
        for side in [-1.0f32, 1.0] {
            let base = vertices.len() as u32;
            for (x, y) in (0..=n).flat_map(|y| (0..=n).map(move |x| (x as f32 * 12.5, y as f32 * 12.5))) {
                let normal = [side * std::f32::consts::FRAC_1_SQRT_2, 0.0, std::f32::consts::FRAC_1_SQRT_2];
                vertices.push(vertex([side * (0.25 + x), y, -x], normal, [x / 100.0, y / 100.0]));
            }
            for (x, y) in (0..n).flat_map(|y| (0..n).map(move |x| (x, y))) {
                let a = base + y * (n + 1) + x;
                let quad = [a, a + 1, a + n + 2, a, a + n + 2, a + n + 1];
                indices.extend(if side > 0.0 { quad } else { [quad[0], quad[2], quad[1], quad[3], quad[5], quad[4]] });
            }
        }
        let other = (n + 1) * (n + 1);
        for y in 0..n {
            let (a, b) = (y * (n + 1), (y + 1) * (n + 1));
            indices.extend([a, a + other, b + other, a, b + other, b]);
        }
        let found = levels(&vertices, &indices);
        assert!(!found.is_empty());
        for level in found.iter().filter(|level| level.error < 5.0) {
            for t in level.indices.as_chunks::<3>().0 {
                let [a, b, c] = t.map(|v| vertices[v as usize]);
                let area = length(vec3_cross(minus(b.position, a.position), minus(c.position, a.position)));
                let bent = vec3_dot(a.normal, b.normal).min(vec3_dot(a.normal, c.normal)) < 0.9;
                assert!(!bent || area < 200.0, "une face de {area} à cheval, écart {}", level.error);
            }
        }
    }

    #[test]
    fn an_edge_counts_faces_across_seams_and_crossings() {
        // Les deux derniers sommets dédoublent les deux premiers pour une couture d'image.
        let vertices: Vec<_> = [
            [0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [1., -1., 0.],
            [0., 0., 1.], [0., 0., 0.], [1., 0., 0.],
        ].into_iter().enumerate().map(|(i, p)| vertex(p, [0., 0., 1.], [i as f32, 0.])).collect();
        let indices = [0, 1, 2, 6, 5, 3, 0, 2, 3, 5, 1, 4];
        for (n, crossing) in [(9, false), (12, true)] {
            let mesh = Mesh::new(&vertices, &indices[..n]).unwrap();
            let around = Around::of(mesh.places.len(), &mesh.triangles, &mesh.point_of);
            let (edges, rim) = mesh.open_edges(&around);
            assert_eq!(edges.len(), if crossing { 8 } else { 6 });
            assert!(edges.contains(&(0, 1, crossing)));
            assert!(edges.contains(&(0, 2, false)));
            assert_eq!(rim, [crossing, true, true, true, crossing]);
        }
    }

    #[test]
    fn a_flat_sheet_loses_its_triangles_for_free() {
        let (vertices, indices) = sheet(16, |_, _| 0.0);
        let made = levels(&vertices, &indices);
        let last = made.last().unwrap();
        assert!(last.indices.len() / 3 < 100, "{}", last.indices.len() / 3);
        assert!(last.error < 0.01, "{}", last.error);
        assert!((area(&vertices, &last.indices) - 10_000.0).abs() < 1.0);
    }

    #[test]
    fn an_image_that_slides_counts_as_a_gap() {
        let (mut vertices, indices) = sheet(16, |_, _| 0.0);
        // L'image s'étire sur une seule rangée : plate, la nappe n'est pas pour autant simple.
        for v in &mut vertices {
            v.uv[0] += if v.position[0] == 50.0 { 0.3 } else { 0.0 };
        }
        let made = levels(&vertices, &indices);
        let free = made.iter().filter(|l| l.error < 0.01).map(|l| l.indices.clone()).next_back().unwrap_or(indices);
        let kept: std::collections::HashSet<u32> = free.iter().copied().collect();
        assert!((0..=16u32).filter(|y| kept.contains(&(y * 17 + 8))).count() >= 2, "la rangée étirée a disparu sans rien coûter");
    }

    #[test]
    fn a_pass_moves_both_copies_of_a_vertex_on_disjoint_faces() {
        let (mut vertices, mut indices) = (Vec::new(), Vec::new());
        for x in [0., 3.] {
            let base = vertices.len() as u32;
            // Le coin sud-est porte deux sommets, un par triangle.
            for [u, v] in [[1., 0.], [0., 0.], [0., 1.], [1., 1.], [1., 0.]] {
                vertices.push(vertex([x + u, v, 0.], [0., 0., 1.], [0.; 2]));
            }
            indices.extend([1, 0, 2, 4, 3, 2].map(|i| base + i));
        }
        let mut mesh = Mesh::new(&vertices, &indices).unwrap();
        // À coût égal, le numéro du point fait tomber les deux coins sud-est vers l'ouest.
        mesh.quadrics.fill(Quadric::default());
        assert_eq!(mesh.pass(0., 2), (2, 0.));
        assert_eq!(mesh.triangles, [[1, 3, 2], [6, 8, 7]]);
    }

    #[test]
    fn nine_source_copies_leave_the_other_half_of_the_square() {
        let corner = |x, y| vertex([x, y, 0.], [0., 0., 1.], [0.; 2]);
        let mut vertices = vec![corner(1., 0.); 9];
        vertices.extend([corner(0., 0.), corner(0., 1.), corner(1., 1.)]);
        let mut faces: Vec<_> = (0..9).flat_map(|u| [9, u, 10]).collect();
        faces.extend([0, 11, 10]);
        // Cinquante triangles superposés, sans bord libre. Neuf copies du même coin.
        let made = levels(&vertices, &faces.repeat(5));
        assert_eq!(made, [Level { indices: [9, 11, 10].repeat(5), error: 0. }]);
    }

    #[test]
    fn a_rejected_collapse_leaves_no_copy_in_the_next_one() {
        let corner = |x, y| vertex([x, y, 0.], [0., 0., 1.], [0.; 2]);
        let mut vertices = vec![corner(1., 0.); 9];
        vertices.extend([corner(0., 0.), corner(0., 1.), corner(1., 1.)]);
        vertices.push(vertex([0., 0., 0.], [0., 0., 1.], [1., 0.]));
        let mut faces: Vec<_> = (0..9).flat_map(|u| [9, u, 10]).collect();
        faces.extend([8, 11, 10, 0, 11, 10, 12, 0, 10]);
        let mesh = Mesh::new(&vertices, &faces).unwrap();
        let mut moves = Moves { pairs: Vec::new(), ranks: vec![0; vertices.len()] };
        // La neuvième copie devrait être projetée. Ensuite, la couture change d'image.
        assert_eq!(mesh.collapse(0, 1, &(0..10).collect::<Vec<_>>(), &mut moves), None);
        assert_eq!(mesh.collapse(0, 1, &[1, 11, 0], &mut moves), None);
        // Le sommet 2 occupe l'ancien rang du sommet 0. Ce dernier doit retrouver son jumeau.
        assert_eq!(mesh.collapse(0, 1, &[1, 2, 10], &mut moves), Some(0.));
        assert_eq!(moves.pairs, [(1, 9), (2, 9), (0, 9)]);
    }

    #[test]
    fn a_crowded_edge_leaves_one_face_in_one_pass() {
        let n = 4096;
        let corner = |x, y| vertex([x, y, 0.], [0., 0., 1.], [0.; 2]);
        let mut vertices = vec![corner(1., 0.); n as usize];
        vertices.extend([corner(0., 0.), corner(0., 1.), corner(1., 1.)]);
        let mut faces: Vec<_> = (0..n).flat_map(|u| [n, u, n + 1]).collect();
        faces.extend([0, n + 2, n + 1]);
        let mut mesh = Mesh::new(&vertices, &faces).unwrap();
        mesh.quadrics.fill(Quadric::default());
        assert_eq!(mesh.pass(0., 1), (1, 0.));
        assert_eq!(mesh.triangles, [[n, n + 2, n + 1]]);
    }

    #[test]
    fn small_islands_leave_together_exactly_at_their_diameter() {
        let v = [[0., 0.], [3., 0.], [0., 4.], [3., 4.], [7., 0.], [8., 0.], [7., 8.]]
            .map(|[x, y]| vertex([x, y, 0.], [0., 0., 1.], [0.; 2]));
        let mut mesh = Mesh::new(&v, &[0, 1, 2, 4, 5, 6, 2, 1, 3]).unwrap();
        mesh.drop_crumbs(5f32.next_down());
        assert_eq!(mesh.triangles.len(), 3);
        mesh.drop_crumbs(5.);
        assert_eq!(mesh.triangles, [[4, 5, 6]]);
    }

    #[test]
    fn errors_grow_and_triangles_shrink() {
        let (vertices, indices) = sheet(32, |x, y| (x * 9.0).sin() * (y * 7.0).cos() * 8.0);
        let made = levels(&vertices, &indices);
        assert!(made.len() >= 3, "{}", made.len());
        for pair in made.windows(2) {
            assert!(pair[1].indices.len() < pair[0].indices.len());
            assert!(pair[1].error >= pair[0].error);
        }
        // Aucune face ne se retourne, aucun sommet n'est inventé.
        for t in made.iter().flat_map(|l| l.indices.as_chunks::<3>().0) {
            let [a, b, c] = t.map(|v| vertices[v as usize].position);
            assert!(vec3_cross(minus(b, a), minus(c, a))[2] > 0.0);
        }
    }

    #[test]
    fn old_tickets_wait_only_for_a_complete_scan() {
        let mut shop = Workshop { waiting: 1, tally: [1000, 100], since: Some(Instant::now()), ..Default::default() };
        for ticket in 1..=PER_FRAME as u32 + 1 {
            shop.ready.insert(ticket, vec![Level { indices: vec![0, 1, 2], error: 0. }]);
        }
        shop.finish(false);
        assert_eq!(shop.ready.len(), PER_FRAME + 1);
        shop.finish(true);
        assert!(shop.ready.is_empty() && shop.since.is_some());
        // La dernière réponse est vide.
        shop.waiting = 0;
        shop.finish(false);
        assert!(shop.since.is_none());
        assert_eq!(shop.tally, [0; 2]);
    }

    /// Un cube aux arêtes vives : chaque coin y a trois sommets, et l'alléger ne doit pas l'ouvrir.
    #[test]
    fn a_hard_edge_stays_closed() {
        let (mut vertices, mut indices) = (Vec::new(), Vec::new());
        for axis in 0..3usize {
            for side in [0.0f32, 1.0] {
                let (sheet, faces) = sheet(6, |_, _| side * 100.0);
                let base = vertices.len() as u32;
                vertices.extend(sheet.into_iter().map(|v| {
                    let mut turned = v;
                    turned.position = std::array::from_fn(|a| v.position[(a + axis) % 3]);
                    turned.normal = std::array::from_fn(|a| if (a + axis) % 3 == 2 { side * 2.0 - 1.0 } else { 0.0 });
                    turned
                }));
                for t in faces.as_chunks::<3>().0 {
                    let t = if side == 1.0 { *t } else { [t[0], t[2], t[1]] };
                    indices.extend(t.map(|v| v + base));
                }
            }
        }
        let made = levels(&vertices, &indices);
        let last = &made.last().unwrap();
        assert!(last.indices.len() / 3 <= 100, "{}", last.indices.len() / 3);
        assert!((area(&vertices, &last.indices) - 60_000.0).abs() < 60.0, "{}", area(&vertices, &last.indices));
    }

    #[test]
    fn the_lightest_version_that_fits_is_drawn() {
        let errors = [0.1, 0.5, 2.0];
        assert_eq!([0.05, 0.1, 0.6, 9.0].map(|allowed| fitting(&errors, 1.0, allowed)), [0, 1, 2, 3]);
        assert_eq!(fitting(&errors, 4.0, 0.6), 1);
    }
}
