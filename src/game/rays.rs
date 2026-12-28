//! Le décor solide, rangé pour y lancer des rayons par centaines de milliers.
//!
//! [`CollisionWorld::ray_surface`] confronte un tir à tous les triangles des objets proches : c'est
//! parfait pour une balle, et mille fois trop lent pour la lumière indirecte. Ici chaque coque
//! garde un arbre de boîtes, bâti la première fois qu'un rayon l'approche et partagé par toutes ses
//! occurrences ; un second arbre range les objets posés autour du joueur.
//!
//! La photo ([`Stage`]) ne copie aucun triangle : les coques sont partagées par comptage de
//! références. Un autre fil peut donc y lancer ses rayons pendant que le jeu ouvre une porte.
//!
//! [`CollisionWorld::ray_surface`]: super::collision::CollisionWorld::ray_surface

use std::sync::Arc;

use super::collision::Shape;
use super::terrain::{HeightField, STEP};

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| a[i] - b[i])
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Ce qu'une surface renvoie de la lumière, pour ce qui n'a pas à la voir de près.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paint {
    /// Couleur moyenne des textures du modèle, en linéaire.
    pub tint: V3,
    /// Un grillage arrête le joueur et laisse passer la lumière.
    pub opaque: bool,
    /// Sa matière Havok, quand le modèle la dit : de quoi savoir ce qu'on foule et ce qu'on frappe.
    pub matter: Option<u8>,
}

impl Default for Paint {
    /// Un bois ou une tôle ordinaires : la médiane des textures du jeu.
    fn default() -> Self {
        Self { tint: [0.10, 0.09, 0.08], opaque: true, matter: None }
    }
}

/// La matière d'un modèle d'après celles de ses coques, un bit par numéro.
///
/// La pierre est la valeur par défaut des modeleurs : elle ne compte que seule. La peau, sur un
/// décor, est une erreur.
pub fn matter_of(shells: u32) -> Option<u8> {
    const SKIN: u32 = 1 << 7;
    match shells & !1 & !SKIN {
        0 => (shells & 1 != 0).then_some(0),
        named => Some(named.trailing_zeros() as u8),
    }
}

/// Ce qu'un rayon a rencontré.
#[derive(Debug, Clone, Copy)]
pub struct Hit {
    pub distance: f32,
    /// Tournée vers l'origine du rayon.
    pub normal: V3,
    pub tint: V3,
    /// La surface a été prise à revers : le rayon part de l'intérieur d'un volume.
    pub back: bool,
}

#[derive(Clone, Copy)]
struct Bounds {
    low: V3,
    high: V3,
}

impl Bounds {
    const NONE: Self = Self { low: [f32::MAX; 3], high: [f32::MIN; 3] };

    fn grow(&mut self, p: V3) {
        for a in 0..3 {
            self.low[a] = self.low[a].min(p[a]);
            self.high[a] = self.high[a].max(p[a]);
        }
    }

    fn join(&mut self, other: &Self) {
        self.grow(other.low);
        self.grow(other.high);
    }

    fn centre(&self) -> V3 {
        std::array::from_fn(|a| (self.low[a] + self.high[a]) * 0.5)
    }

    /// Où le rayon entre dans la boîte, s'il y entre avant `range`.
    fn entry(&self, origin: V3, inverse: V3, range: f32) -> Option<f32> {
        let (mut enter, mut leave) = (0.0f32, range);
        for a in 0..3 {
            // Ordonner les faces avant la division. Sur un bord parallèle,
            // 0 × ∞ donne NaN. max et min gardent alors la borne précédente.
            let (near, far) = if inverse[a] < 0. {
                (self.high[a], self.low[a])
            } else {
                (self.low[a], self.high[a])
            };
            enter = enter.max((near - origin[a]) * inverse[a]);
            leave = leave.min((far - origin[a]) * inverse[a]);
        }
        (enter <= leave).then_some(enter)
    }
}

#[derive(Clone, Copy)]
struct Node {
    bounds: Bounds,
    /// Une feuille : son premier élément et leur nombre. Un nœud : son second enfant, et zéro ; le
    /// premier le suit immédiatement.
    link: u32,
    count: u32,
}

/// Range des boîtes en arbre. Rend l'ordre dans lequel les feuilles les citent.
fn arrange(boxes: &[Bounds]) -> (Vec<Node>, Vec<u32>) {
    fn split(boxes: &[Bounds], order: &mut [u32], first: usize, nodes: &mut Vec<Node>) {
        let mut bounds = Bounds::NONE;
        let mut centres = Bounds::NONE;
        for &i in order.iter() {
            bounds.join(&boxes[i as usize]);
            centres.grow(boxes[i as usize].centre());
        }
        let at = nodes.len();
        nodes.push(Node { bounds, link: first as u32, count: order.len() as u32 });
        let extent = sub(centres.high, centres.low);
        let axis = (0..3).max_by(|&a, &b| extent[a].total_cmp(&extent[b])).unwrap_or(0);
        if order.len() <= 4 || extent[axis] <= 0.0 {
            return;
        }
        let half = order.len() / 2;
        let key = |i: &u32| boxes[*i as usize].low[axis] + boxes[*i as usize].high[axis];
        order.select_nth_unstable_by(half, |a, b| key(a).total_cmp(&key(b)));
        let (left, right) = order.split_at_mut(half);
        split(boxes, left, first, nodes);
        nodes[at].link = nodes.len() as u32;
        nodes[at].count = 0;
        split(boxes, right, first + half, nodes);
    }
    let mut order: Vec<u32> = (0..boxes.len() as u32).collect();
    let mut nodes = Vec::new();
    if !boxes.is_empty() {
        split(boxes, &mut order, 0, &mut nodes);
    }
    (nodes, order)
}

/// Parcourt un arbre, l'enfant le plus proche d'abord. `visit` reçoit une feuille et rend la portée
/// qu'il reste à explorer ; zéro arrête tout.
fn walk(nodes: &[Node], origin: V3, direction: V3, mut range: f32, mut visit: impl FnMut(std::ops::Range<usize>, f32) -> f32) {
    let inverse = direction.map(f32::recip);
    let mut stack = [(0u32, 0.0f32); 64];
    let mut depth = 0;
    if nodes.first().and_then(|n| n.bounds.entry(origin, inverse, range)).is_none() {
        return;
    }
    // Descendre d'abord dans l'enfant le plus proche. Seul l'autre attend.
    // Les partages médians de l'arbre imposent au plus 32 frères sur une branche.
    let mut at = 0u32;
    loop {
        let node = &nodes[at as usize];
        if node.count > 0 {
            range = visit(node.link as usize..(node.link + node.count) as usize, range);
            if range <= 0.0 {
                return;
            }
        } else {
            let (left, right) = (at + 1, node.link);
            let entry = |i: u32| nodes[i as usize].bounds.entry(origin, inverse, range);
            let next = match (entry(left), entry(right)) {
                (Some(a), Some(b)) => {
                    let (first, later) = if a <= b { (left, (right, b)) } else { (right, (left, a)) };
                    stack[depth] = later;
                    depth += 1;
                    Some(first)
                }
                (Some(_), None) => Some(left),
                (None, Some(_)) => Some(right),
                (None, None) => None,
            };
            if let Some(first) = next {
                at = first;
                continue;
            }
        }
        // Une feuille plus proche a pu raccourcir la portée entre-temps.
        loop {
            if depth == 0 {
                return;
            }
            depth -= 1;
            let (next, entry) = stack[depth];
            if entry > range {
                continue;
            }
            at = next;
            break;
        }
    }
}

/// L'arbre d'une coque, dans le repère de son fichier.
pub(super) struct Tree {
    nodes: Vec<Node>,
    /// Un coin et deux arêtes par triangle.
    faces: Vec<[V3; 3]>,
}

impl Tree {
    pub(super) fn new(vertices: &[V3], triangles: &[[u32; 3]]) -> Self {
        let corners: Vec<[V3; 3]> = triangles.iter().map(|t| t.map(|i| vertices[i as usize])).collect();
        let boxes: Vec<Bounds> = corners
            .iter()
            .map(|c| {
                let mut b = Bounds::NONE;
                c.iter().for_each(|&p| b.grow(p));
                b
            })
            .collect();
        let (nodes, order) = arrange(&boxes);
        let faces = order.iter().map(|&i| corners[i as usize]).map(|[a, b, c]| [a, sub(b, a), sub(c, a)]).collect();
        Self { nodes, faces }
    }

    /// La première face avant `range`, des deux côtés, et sa normale non normée.
    fn hit(&self, origin: V3, direction: V3, range: f32, any: bool) -> Option<(f32, V3)> {
        let mut best: Option<(f32, usize)> = None;
        walk(&self.nodes, origin, direction, range, |leaf, mut range| {
            for i in leaf {
                let [a, e1, e2] = self.faces[i];
                let p = cross(direction, e2);
                let det = dot(e1, p);
                if det.abs() < 1e-8 {
                    continue;
                }
                let inverse = 1.0 / det;
                let s = sub(origin, a);
                let u = dot(s, p) * inverse;
                if !(0.0..=1.0).contains(&u) {
                    continue;
                }
                let q = cross(s, e1);
                let v = dot(direction, q) * inverse;
                if v < 0.0 || u + v > 1.0 {
                    continue;
                }
                let t = dot(e2, q) * inverse;
                if t > 0.0 && t <= range {
                    best = Some((t, i));
                    range = t;
                    if any {
                        return 0.0;
                    }
                }
            }
            range
        });
        best.map(|(t, i)| (t, cross(self.faces[i][1], self.faces[i][2])))
    }
}

/// Un objet posé, tel que la photo le retient.
pub struct Solid {
    pub(super) shape: Arc<Shape>,
    pub(super) position: V3,
    pub(super) rotation: [V3; 3],
    pub(super) scale: f32,
}

impl Solid {
    fn hit(&self, origin: V3, direction: V3, range: f32, any: bool) -> Option<(f32, V3)> {
        let scale = self.scale.abs().max(1e-4);
        let away = sub(origin, self.position);
        let local = |v: V3| -> V3 {
            std::array::from_fn(|r| {
                self.rotation[0][r] * v[0] + self.rotation[1][r] * v[1] + self.rotation[2][r] * v[2]
            })
        };
        let start = local(away).map(|v| v / scale);
        self.shape.tree().hit(start, local(direction), range / scale, any).map(|(t, n)| (t * scale, n))
    }

    fn bounds(&self) -> Bounds {
        let mut out = Bounds::NONE;
        let Some(root) = self.shape.tree().nodes.first() else { return out };
        for corner in 0..8 {
            let v: V3 = std::array::from_fn(|a| match corner >> a & 1 {
                0 => root.bounds.low[a],
                _ => root.bounds.high[a],
            });
            out.grow(std::array::from_fn(|r| dot(self.rotation[r], v) * self.scale + self.position[r]));
        }
        out
    }
}

/// Le relief autour du joueur, à plat dans un seul tableau : la carte du jeu cherche sa cellule
/// dans une table à chaque carreau, et un rayon en franchit cinquante.
#[derive(Default)]
struct Ground {
    low: [i32; 2],
    side: i32,
    tiles: Vec<Tile>,
    /// Matière Havok par bloc de seize carreaux, le quadrant d'une cellule.
    tints: Vec<V3>,
    bottom: f32,
    top: f32,
}

const BLOCK: i32 = 16;

/// Les deux bornes servent à écarter un rayon avant de lire les triangles.
/// Deux cellules voisines n'ont pas toujours les mêmes hauteurs sur leur bord.
#[derive(Clone, Copy)]
struct Tile {
    bottom: f32,
    top: f32,
    ceiling: f32,
    heights: [f32; 4],
}

impl Tile {
    const EMPTY: Self = Self { bottom: f32::MAX, top: f32::MIN, ceiling: f32::MIN, heights: [f32::NAN; 4] };
}

impl Ground {
    fn new(field: &HeightField, centre: V3, reach: f32) -> Self {
        let tiles = ((2.0 * reach / STEP) as i32 / BLOCK + 2) * BLOCK;
        let low = [0, 1].map(|a| (((centre[a] - reach) / STEP).floor() as i32).div_euclid(BLOCK) * BLOCK);
        let side = tiles + 1;
        // Une rangée de garde au sud et à l'ouest, avec sa matière. Seul un
        // rayon sur le bord peut y lire le carreau voisin. La photo ne bouge pas.
        let mut ground = vec![Tile::EMPTY; (side * side) as usize];
        let mut bottom = f32::MAX;
        let mut top = f32::MIN;
        for y in -1..tiles {
            for x in std::iter::once(-1).chain((0..tiles).step_by(BLOCK as usize)) {
                let Some((south, north)) = field.rows(low[0] + x, low[1] + y) else { continue };
                let begin = ((y + 1) * side + x + 1) as usize;
                let width = if x < 0 { 1 } else { BLOCK as usize };
                for i in 0..width {
                    let [sw, se, nw, ne] = [south[i], south[i + 1], north[i], north[i + 1]];
                    let floor = sw.min(se).min(nw).min(ne);
                    let high = sw.max(se).max(nw).max(ne);
                    ground[begin + i] = Tile { bottom: floor, top: high, ceiling: high, heights: [sw, se, nw, ne] };
                    bottom = bottom.min(floor);
                    top = top.max(high);
                }
            }
        }
        // Chaque carreau connaît le sommet le plus haut du voisinage,
        // diminué de 24 unités par pas en X ou Y. Arrondir vers le haut :
        // le plafond peut être trop haut, jamais trop bas.
        fn spread(line: &mut [Tile], stride: usize) {
            for i in stride..line.len() {
                let near = (line[i - stride].ceiling - STEP * 0.1875).next_up();
                line[i].ceiling = line[i].ceiling.max(near);
            }
            for i in (stride..line.len()).rev() {
                let near = (line[i].ceiling - STEP * 0.1875).next_up();
                line[i - stride].ceiling = line[i - stride].ceiling.max(near);
            }
        }
        for row in ground.chunks_mut(side as usize) {
            spread(row, 1);
        }
        spread(&mut ground, side as usize);
        let blocks = tiles / BLOCK + 1;
        let tints = (0..blocks * blocks)
            .map(|i| {
                let middle = |low: i32, i: i32| (low + i * BLOCK - BLOCK / 2) as f32 * STEP;
                ground_tint(field.material_at(middle(low[0], i % blocks), middle(low[1], i / blocks)))
            })
            .collect();
        Self { low, side, tiles: ground, tints, bottom, top }
    }

    fn tile(&self, x: i32, y: i32) -> &Tile {
        &self.tiles[((y + 1) * self.side + x + 1) as usize]
    }

    #[cold]
    fn locate(&self, x: i32, y: i32, west: bool, south: bool) -> (i32, i32) {
        super::terrain::border(x, y, west, south, |i, j| {
            let tile = self.tile(i, j);
            tile.bottom <= tile.top
        })
    }

    fn below(&self, at: V3) -> bool {
        use super::terrain::{bilinear, local_tile};
        use crate::formats::esm::{CELL_SIZE, LAND_GRID};

        let axis = |p: f32, low: i32| {
            let cell = (p / CELL_SIZE).floor() as i32;
            let (index, t) = local_tile(p, cell);
            let tile = i64::from(cell) * (LAND_GRID as i64 - 1) + index as i64 - i64::from(low);
            (0..i64::from(self.side - 1)).contains(&tile).then_some((tile as i32, t, p == cell as f32 * CELL_SIZE))
        };
        let Some((x, u, west)) = axis(at[0], self.low[0]) else { return false };
        let Some((y, v, south)) = axis(at[1], self.low[1]) else { return false };
        let (i, j) = if west || south { self.locate(x, y, west, south) } else { (x, y) };
        // En cas de repli sur la cellule voisine, on touche son bord opposé.
        let u = if i == x { u } else { 1. };
        let v = if j == y { v } else { 1. };
        at[2] < bilinear(self.tile(i, j).heights, u, v)
    }

    /// Le même parcours que [`HeightField::ray`], carreau après carreau.
    fn hit(&self, origin: V3, dir: V3, range: f32) -> Option<Hit> {
        let end = origin[2] + dir[2] * range;
        // La hauteur calculée à la sortie du carreau peut rater de quelques
        // arrondis un triangle touché à la portée exacte. Élargir le filtre seul.
        let margin = 4. * f32::EPSILON * (origin[2].abs() + (dir[2] * range).abs()).max(1.);
        let (bottom, top) = (self.bottom - margin, self.top + margin);
        if self.side < 2
            || origin[2] > top && end > top || origin[2] < bottom && end < bottom
        {
            return None;
        }
        let mut walk = super::terrain::Walk::new(origin, dir, range)?;
        if walk.x < self.low[0] || walk.y < self.low[1] {
            return None;
        }
        let west = dir[0] == 0. && origin[0] == walk.x as f32 * STEP;
        let south = dir[1] == 0. && origin[1] == walk.y as f32 * STEP;
        walk.x -= self.low[0];
        walk.y -= self.low[1];
        let rising = dir[2] >= 0.;
        // À cette pente, chaque pas horizontal complet fait monter d'au
        // moins 25,6 unités. Deux pas peuvent être partiels (un par axe).
        // Au-dessus du plafond + 64, le rayon ne peut plus toucher le sol.
        let lift = if dir[2] > 0.2 * (dir[0].abs() + dir[1].abs()) {
            0.5 * STEP + 4. * margin
        } else {
            f32::INFINITY
        };
        let mut height = origin[2];
        let mut stop = range;

        // Dans la garde, seul le bord commun appartient à la photo. Le
        // premier triangle touche le début de ce segment et rien d'autre.
        #[cold]
        fn on_edge(origin: V3, dir: V3, axis: usize, start: V3, end: V3, first: bool) -> bool {
            let from = |i: usize| f64::from(origin[i]) - f64::from(start[i]);
            let (x, y, z) = (from(axis), from(1 - axis), f64::from(start[2]));
            let [dx, dy, dz] = [axis, 1 - axis, 2].map(|i| f64::from(dir[i]));
            let step = f64::from(STEP);
            let slope = (f64::from(end[2]) - z) / step;
            let on = |u: f64, h: f64| (0.0..=step).contains(&u) && (!first || u == 0.) && f64::from(origin[2]) == h;
            let round = |v: f64| f64::from(v as f32);

            // Chercher d'abord l'altitude de départ exacte, avant toute division.
            let along = y * dx - x * dy;
            let rise = x * dz + along * slope;
            let height = round(z + rise / dx);
            if (height - z) * dx == rise {
                return on(along / dx, height);
            }
            // Sinon, accepter les déplacements f32 seulement s'ils retrouvent
            // le départ dans l'autre sens, au lieu du flottant voisin.
            let [du, dh] = [dy, dz].map(|d| round(x * d / dx));
            if dy != 0. && round(du * dx / dy) != x || dz != 0. && round(dh * dx / dz) != x {
                return false;
            }
            on(y - du, z + (y - du) * slope + dh)
        }
        loop {
            let (x, y) = (walk.x, walk.y);
            if (x + 1) as u32 >= self.side as u32 || (y + 1) as u32 >= self.side as u32 {
                // Le premier voisin d'un sommet peut être hors de la photo,
                // alors que l'autre s'y trouve encore.
                if walk.try_other_side() {
                    continue;
                }
                return None;
            }
            let edge = walk.edge();
            let last = edge > stop;
            let to = if last { stop } else { edge };
            let next = origin[2] + dir[2] * to;
            let (lo, hi) = if rising { (height, next) } else { (next, height) };
            let tile = self.tile(x, y);
            let (i, j, tile) = if (west || south) && tile.bottom > tile.top {
                let (i, j) = self.locate(x, y, west, south);
                (i, j, self.tile(i, j))
            } else {
                (x, y, tile)
            };
            if lo - margin <= tile.top && hi + margin >= tile.bottom {
                let [sw, se, nw, ne] = tile.heights;
                let (x, y) = (i, j);
                let corner = |i: i32, j: i32, z: f32| {
                    [(x + i + self.low[0]) as f32 * STEP, (y + j + self.low[1]) as f32 * STEP, z]
                };
                let (sw, se, nw, ne) = (corner(0, 0, sw), corner(1, 0, se), corner(0, 1, nw), corner(1, 1, ne));
                let mut best: Option<(f32, V3)> = None;
                for (first, [a, b, c]) in [(true, [sw, se, nw]), (false, [se, ne, nw])] {
                    if let Some(t) = super::collision::ray_triangle(origin, dir, a, b, c)
                        && t <= range
                        && (walk.x >= 0 || on_edge(origin, dir, 0, se, ne, first))
                        && (walk.y >= 0 || on_edge(origin, dir, 1, nw, ne, first))
                        && best.is_none_or(|hit| t < hit.0)
                    {
                        best = Some((t, super::collision::face_normal(a, b, c, dir)));
                    }
                }
                if let Some((distance, normal)) = best {
                    let blocks = (self.side - 1) / BLOCK + 1;
                    let block = |i: i32| i.div_euclid(BLOCK) + 1;
                    let tint = self.tints[(block(y) * blocks + block(x)) as usize];
                    return Some(Hit { distance, normal, tint, back: false });
                }
            }
            // Le carreau suivant peut commencer exactement à la portée du tir.
            if last || (if rising { next > top || next > tile.ceiling + lift } else { next < bottom }) {
                return None;
            }
            height = next;
            walk.advance();
            // À la sortie, le carreau de garde ne compte qu'au bord même.
            if walk.x < 0 || walk.y < 0 {
                stop = to;
            }
        }
    }
}

/// Couleur moyenne des sols du jeu, par matière Havok.
fn ground_tint(material: Option<u8>) -> V3 {
    match material {
        // Pierre, pierre lourde, béton cassé.
        Some(0 | 10 | 19) => [0.16, 0.14, 0.12],
        // Herbe.
        Some(4) => [0.14, 0.13, 0.07],
        // Sable, neige de cendre.
        Some(14 | 18) => [0.26, 0.20, 0.13],
        _ => [0.20, 0.155, 0.105],
    }
}

/// Le décor solide autour d'un point, figé.
pub struct Stage {
    solids: Vec<Solid>,
    nodes: Vec<Node>,
    ground: Ground,
}

impl Stage {
    pub fn new(solids: Vec<Solid>, field: Option<&HeightField>, centre: V3, reach: f32) -> Self {
        let boxes: Vec<Bounds> = solids.iter().map(Solid::bounds).collect();
        let (nodes, order) = arrange(&boxes);
        let mut kept: Vec<Option<Solid>> = solids.into_iter().map(Some).collect();
        let solids = order.iter().filter_map(|&i| kept[i as usize].take()).collect();
        let ground = field.filter(|f| !f.is_empty()).map(|f| Ground::new(f, centre, reach)).unwrap_or_default();
        Self { solids, nodes, ground }
    }

    pub fn solid_count(&self) -> usize {
        self.solids.len()
    }

    /// La première surface rencontrée.
    pub fn first(&self, origin: V3, direction: V3, range: f32) -> Option<Hit> {
        let mut best = self.ground.hit(origin, direction, range);
        let range = best.map_or(range, |hit| hit.distance);
        walk(&self.nodes, origin, direction, range, |leaf, mut range| {
            for solid in &self.solids[leaf] {
                if let Some((distance, n)) = solid.hit(origin, direction, range, false) {
                    range = distance;
                    let n: V3 = std::array::from_fn(|r| dot(solid.rotation[r], n));
                    let facing = dot(n, direction);
                    let factor = dot(n, n).sqrt().max(1e-12).recip().copysign(-facing);
                    best = Some(Hit {
                        distance,
                        normal: n.map(|v| v * factor),
                        tint: solid.shape.paint.tint,
                        back: facing > 0.0,
                    });
                }
            }
            range
        });
        best
    }

    /// Quelque chose coupe-t-il ce segment ?
    pub fn blocked(&self, origin: V3, direction: V3, range: f32) -> bool {
        let mut stopped = false;
        walk(&self.nodes, origin, direction, range, |leaf, range| {
            stopped = self.solids[leaf].iter().any(|s| s.hit(origin, direction, range, true).is_some());
            if stopped { 0.0 } else { range }
        });
        stopped || self.ground.hit(origin, direction, range).is_some()
    }

    /// Ce point est-il sous le relief ?
    pub fn buried(&self, at: V3) -> bool {
        self.ground.side >= 2 && self.ground.below(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::{CELL_SIZE, LAND_GRID};
    use crate::game::collision::CollisionWorld;

    #[test]
    fn walk_keeps_equal_entries_and_skips_a_sibling_now_out_of_reach() {
        let node = |x, link, count| Node { bounds: Bounds { low: [x, -1.0, -1.0], high: [8.0, 1.0, 1.0] }, link, count };
        let nodes = [
            node(1.0, 4, 0),
            node(1.0, 3, 0),
            node(2.0, 0, 1),
            node(1.0, 1, 1),
            node(1.0, 2, 1),
        ];
        let mut order = Vec::new();
        walk(&nodes, [0.0; 3], [1.0, 0.0, 0.0], 8.0, |leaf, range| {
            order.push((leaf.start, range));
            1.0
        });
        assert_eq!(order, [(1, 8.0), (2, 1.0)]);
    }

    /// Une suite pseudo-aléatoire, la même à chaque passage.
    fn dice(seed: &mut u32) -> f32 {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
    }

    #[test]
    fn buried_matches_the_player_at_both_sides_of_cell_seams() {
        let mut field = HeightField::default();
        // La même pente recommence dans chaque cellule. Le bord commun a deux hauteurs.
        let slope = std::array::from_fn(|r| {
            std::array::from_fn(|c| (c as f32 - 31.) * 8. + (r as f32 - 31.) * 16.)
        });
        for y in -1..=1 {
            for x in -1..=1 {
                field.insert((x, y), &slope);
            }
        }
        let stage = Stage::new(Vec::new(), Some(&field), [0.; 3], 2. * CELL_SIZE);
        // Une fraction arrondie dans le repère du monde déplace le seuil, surtout juste avant 0.
        let points = [
            -CELL_SIZE, (-STEP).next_down(), -64.1, -1.23, -0.00001, 0., 0.00001, 1.23,
            CELL_SIZE.next_down(), CELL_SIZE, CELL_SIZE.next_up(), 2. * CELL_SIZE,
        ];
        for x in points {
            for y in points {
                let z = field.height_at(x, y).unwrap();
                assert!(!stage.buried([x, y, z]), "sur le sol en {x}, {y} à {z}");
                assert!(stage.buried([x, y, z.next_down()]), "juste sous le sol en {x}, {y} à {z}");
            }
        }
    }

    fn hills() -> HeightField {
        let mut field = HeightField::default();
        for (gx, gy) in [(0, 0), (-1, 0), (0, -1), (-1, -1)] {
            let heights = std::array::from_fn(|row| {
                std::array::from_fn(|col| {
                    let x = gx as f32 * CELL_SIZE + col as f32 * CELL_SIZE / (LAND_GRID - 1) as f32;
                    let y = gy as f32 * CELL_SIZE + row as f32 * CELL_SIZE / (LAND_GRID - 1) as f32;
                    (x * 0.003).sin() * 180.0 + (y * 0.002).cos() * 140.0
                })
            });
            field.insert((gx, gy), &heights);
        }
        field
    }

    #[test]
    fn the_stage_sees_the_last_cell_even_on_its_west_and_south_limits() {
        let world = CollisionWorld::default();
        let down = [0., 0., -1.];
        for (cell, centre, [x, y], outside) in [
            ((-1, 0), [1024., 0., 0.], [0., 0.], [-1., 0., 64.]),
            ((0, -1), [0., 1024., 0.], [0., 0.], [0., -1., 64.]),
            ((-1, -1), [1024., 1024., 0.], [0., 0.], [-1., -1., 64.]),
            ((-2, 0), [-3072., 0., 0.], [-CELL_SIZE, 64.], [-CELL_SIZE - 1., 64., 64.]),
        ] {
            let mut field = HeightField::default();
            field.insert(cell, &[[0.; LAND_GRID]; LAND_GRID]);
            field.set_materials(cell, [0, 4, 18, 2]);
            let stage = Stage::new(Vec::new(), Some(&field), centre, 1024.);
            let from = [x, y, 64.];
            let hit = stage.first(from, down, 64.);
            assert_eq!(hit.map(|h| h.distance), Some(64.), "{cell:?}");
            assert!(stage.blocked(from, down, 64.));
            let shot = world.ray_surface(from, down, 64., Some(&field)).unwrap();
            assert_eq!(hit.unwrap().tint, ground_tint(shot.2));
            assert!(stage.buried([x, y, -1.]));
            assert!(!stage.buried([x, y, 0.]));
            assert!(!stage.blocked(outside, down, 64.));
            assert!(!stage.buried([outside[0], outside[1], -1.]));
        }
    }

    #[test]
    fn the_last_tile_keeps_its_own_height_even_where_the_next_cell_has_a_cliff() {
        let mut field = HeightField::default();
        field.insert((-1, -1), &[[0.; LAND_GRID]; LAND_GRID]);
        field.insert((-1, 0), &[[256.; LAND_GRID]; LAND_GRID]);
        let stage = Stage::new(Vec::new(), Some(&field), [0.; 3], 512.);
        for x in [-64., 0.] {
            assert!(stage.buried([x, -64., -1.]));
            assert!(!stage.buried([x, -64., 1.]));
            let down = [0., 0., -1.];
            let from = [x, -64., 192.];
            assert_eq!(field.ray(from, down, 256.).unwrap().0, 192.);
            assert_eq!(stage.first(from, down, 256.).unwrap().distance, 192.);
            assert!(!stage.blocked(from, down, 191.));
        }

        // Les voisines fournissent trois sommets au coin de la cellule vide.
        // Il ne doit pas y apparaître un triangle qui arrêterait la lumière.
        field.insert((0, -1), &[[0.; LAND_GRID]; LAND_GRID]);
        let stage = Stage::new(Vec::new(), Some(&field), [0.; 3], 512.);
        let from = [STEP / 4., STEP / 4., 256.];
        assert!(!stage.blocked(from, [0., 0., -1.], 128.));
        assert!(field.ray(from, [0., 0., -1.], 128.).is_none());
    }

    #[test]
    fn both_directions_can_graze_a_lone_corner_at_maximum_range() {
        let mut field = HeightField::default();
        field.insert((-1, 0), &[[0.; LAND_GRID]; LAND_GRID]);
        let stage = Stage::new(Vec::new(), Some(&field), [0.; 3], 256.);
        for sign in [-1., 1.] {
            let from = [-32. * sign, -64. * sign, 64.];
            let dir = [sign / 3., 2. * sign / 3., -2. / 3.];
            assert_eq!(field.ray(from, dir, 96.).unwrap().0, 96.);
            assert_eq!(stage.first(from, dir, 96.).unwrap().distance, 96.);
            assert!(!stage.blocked(from, dir, 95.));
        }
    }

    #[test]
    fn stone_only_counts_alone() {
        assert_eq!(matter_of(0), None);
        assert_eq!(matter_of(1), Some(0));
        assert_eq!(matter_of(1 | 1 << 9), Some(9), "un plancher de bois sur ses fondations");
        assert_eq!(matter_of(1 << 7), None);
    }

    #[test]
    fn a_long_ray_keeps_the_tile_that_begins_at_its_exact_range() {
        let k = 1. / 41f32.sqrt();
        let m = 1. / 11f32.sqrt();
        for (cell, from, dir, t) in [
            ((0, 0), [64., -640., 512.], [0., 5. * k, -4. * k], 512. / (4. * k)),
            ((-1, 0), [-256., -768., 256.], [m, 3. * m, -m], 256. / m),
        ] {
            let mut field = HeightField::default();
            field.insert(cell, &[[0.; LAND_GRID]; LAND_GRID]);
            let stage = Stage::new(Vec::new(), Some(&field), [0.; 3], 1024.);
            for (range, want) in [(t.next_down(), None), (t, Some(t)), (900., Some(t))] {
                assert_eq!(field.ray(from, dir, range).map(|h| h.0), want);
                assert_eq!(stage.first(from, dir, range).map(|h| h.distance), want);
                assert_eq!(stage.blocked(from, dir, range), want.is_some());
            }
        }
    }

    #[test]
    fn the_south_guard_keeps_only_the_contact_on_the_slope() {
        let mut field = HeightField::default();
        let row = std::array::from_fn(|i| -STEP * i as f32);
        field.insert((0, -1), &[row; LAND_GRID]);
        let stage = Stage::new(Vec::new(), Some(&field), [0., 1024., 0.], 1024.);
        // À Y = 0 la pente vaut -32,5. Le triangle rend la même distance
        // pour trois altitudes voisines, mais une seule touche la limite.
        let from = [32.5, 30.75, 8.5];
        let dir = [0., -0.6, -0.8];
        let t = 51.25f32;
        assert_eq!(stage.first(from, dir, t).unwrap().distance, t);
        assert!(!stage.blocked(from, dir, t.next_down()));
        for z in [8.5f32.next_down(), 8.5f32.next_up()] {
            assert!(!stage.blocked([32.5, 30.75, z], dir, 100.));
        }
    }

    #[test]
    fn only_a_hit_on_the_edge_counts_on_leaving_the_stage() {
        let k = 1. / 2f32.sqrt();
        let dir = [-k, 0., -k];
        for rise in [0., 208., -112.] {
            let mut field = HeightField::default();
            let row = std::array::from_fn(|i| if i == LAND_GRID - 1 { 0. } else { rise });
            field.insert((-1, 0), &[row; LAND_GRID]);
            let stage = Stage::new(Vec::new(), Some(&field), [1024., 0., 0.], 1024.);
            // Un cran plus haut, l'intersection tombe à l'ouest de la photo,
            // même si le triangle renvoie parfois la même distance arrondie.
            let at = [128., 112., 128.];
            let t = field.ray(at, dir, 256.).unwrap().0;
            assert_eq!(stage.first(at, dir, 256.).unwrap().distance, t);
            assert!(!stage.blocked(at, dir, t.next_down()));
            assert!(!stage.blocked([128., 112., 128f32.next_up()], dir, 256.));
        }
    }

    /// Le parcours rapide doit rendre exactement ce que rend le tir du jeu.
    #[test]
    fn the_stage_agrees_with_the_shot() {
        let mut seed = 7;
        let mut world = CollisionWorld::default();
        for _ in 0..6 {
            let vertices: Vec<V3> = (0..60).map(|_| std::array::from_fn(|_| dice(&mut seed) * 90.0)).collect();
            let triangles: Vec<[u32; 3]> = (0..20).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect();
            let shape = world.add_shape(&vertices, &triangles).unwrap();
            for _ in 0..12 {
                let (sin, cos) = (dice(&mut seed) * 3.0).sin_cos();
                let at = std::array::from_fn(|a| dice(&mut seed) * if a == 2 { 400.0 } else { 1500.0 });
                world.place(shape, at, [[cos, -sin, 0.0], [sin, cos, 0.0], [0.0, 0.0, 1.0]], 1.0 + 0.5 * dice(&mut seed));
            }
        }
        let field = hills();
        let stage = Stage::new(world.solids_near([0.0; 3], 4000.0), Some(&field), [0.0; 3], 4000.0);
        assert_eq!(stage.solid_count(), 72);
        let mut met = 0;
        for _ in 0..3000 {
            let origin = [dice(&mut seed) * 1500.0, dice(&mut seed) * 1500.0, dice(&mut seed) * 600.0];
            let way: V3 = std::array::from_fn(|_| dice(&mut seed));
            let length = dot(way, way).sqrt().max(1e-3);
            let way = way.map(|w| w / length);
            let slow = world.ray_surface(origin, way, 2500.0, Some(&field));
            let fast = stage.first(origin, way, 2500.0);
            assert_eq!(slow.is_some(), stage.blocked(origin, way, 2500.0));
            match (slow, fast) {
                (Some(a), Some(b)) => {
                    met += 1;
                    assert!((a.0 - b.distance).abs() < 0.1, "{} contre {}", a.0, b.distance);
                }
                (None, None) => {}
                other => panic!("{other:?}"),
            }
        }
        assert!(met > 1000, "{met} rencontres seulement");
    }

    #[test]
    fn a_ray_parallel_to_the_edge_of_a_wall_still_meets_it() {
        let mut world = CollisionWorld::default();
        let wall = [[0., -32., -32.], [0., 32., -32.], [0., 32., 32.], [0., -32., 32.]];
        let shape = world.add_shape(&wall, &[[0, 1, 2], [0, 2, 3]]).unwrap();
        world.place(shape, [128., 0., 0.], [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], 1.);
        let stage = Stage::new(world.solids_near([0.; 3], 500.), None, [0.; 3], 500.);
        for zero in [0., -0.] {
            let dir = [1., zero, zero];
            for y in [-33., -31., 0., 31., 33.] {
                let from = [0., y, 32.];
                let hit = (-32.0..=32.0).contains(&y).then_some(128.);
                assert_eq!(world.ray(from, dir, 128.), hit);
                assert_eq!(stage.first(from, dir, 128.).map(|h| h.distance), hit);
                assert_eq!(stage.blocked(from, dir, 128.), hit.is_some());
                assert!(!stage.blocked(from, dir, 128f32.next_down()));
            }
        }
    }

    #[test]
    fn a_fence_lets_light_through() {
        let mut world = CollisionWorld::default();
        let square = [[0.0, -50.0, -50.0], [0.0, 50.0, -50.0], [0.0, 50.0, 50.0], [0.0, -50.0, 50.0]];
        let shape = world.add_shape(&square, &[[0, 1, 2], [0, 2, 3]]).unwrap();
        world.place(shape, [100.0, 0.0, 0.0], [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], 1.0);
        let through = |world: &CollisionWorld| {
            !Stage::new(world.solids_near([0.0; 3], 500.0), None, [0.0; 3], 500.0).blocked([0.0; 3], [1.0, 0.0, 0.0], 300.0)
        };
        assert!(!through(&world));
        world.paint(shape, Paint { opaque: false, ..Paint::default() });
        assert!(through(&world));
        assert!(world.ray([0.0; 3], [1.0, 0.0, 0.0], 300.0).is_some(), "le grillage arrête toujours une balle");
    }
}
