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
    if let Some(root) = nodes.first() && let Some(t) = root.bounds.entry(origin, inverse, range) {
        stack[0] = (0, t);
        depth = 1;
    }
    while depth > 0 {
        depth -= 1;
        let (at, entry) = stack[depth];
        if entry > range {
            continue;
        }
        let node = &nodes[at as usize];
        if node.count > 0 {
            range = visit(node.link as usize..(node.link + node.count) as usize, range);
            if range <= 0.0 {
                return;
            }
            continue;
        }
        let children = [at + 1, node.link];
        let entries = children.map(|c| nodes[c as usize].bounds.entry(origin, inverse, range));
        let order = match entries {
            [Some(a), Some(b)] if a <= b => [1, 0],
            _ => [0, 1],
        };
        for i in order {
            if let Some(t) = entries[i] && depth < stack.len() {
                stack[depth] = (children[i], t);
                depth += 1;
            }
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
    /// `NaN` là où le relief manque.
    heights: Vec<f32>,
    /// Matière Havok par bloc de seize carreaux, le quadrant d'une cellule.
    tints: Vec<V3>,
    top: f32,
}

const BLOCK: i32 = 16;

impl Ground {
    fn new(field: &HeightField, centre: V3, reach: f32) -> Self {
        let tiles = ((2.0 * reach / STEP) as i32 / BLOCK + 2) * BLOCK;
        let low = [0, 1].map(|a| (((centre[a] - reach) / STEP).floor() as i32).div_euclid(BLOCK) * BLOCK);
        let side = tiles + 1;
        let mut heights = Vec::with_capacity((side * side) as usize);
        for y in 0..side {
            for x in 0..side {
                heights.push(field.corner(low[0] + x, low[1] + y).unwrap_or(f32::NAN));
            }
        }
        let blocks = tiles / BLOCK;
        let tints = (0..blocks * blocks)
            .map(|i| {
                let middle = |low: i32, i: i32| (low + i * BLOCK + BLOCK / 2) as f32 * STEP;
                ground_tint(field.material_at(middle(low[0], i % blocks), middle(low[1], i / blocks)))
            })
            .collect();
        let top = heights.iter().copied().filter(|h| !h.is_nan()).fold(f32::MIN, f32::max);
        Self { low, side, heights, tints, top }
    }

    fn at(&self, x: i32, y: i32) -> f32 {
        self.heights[(y * self.side + x) as usize]
    }

    fn below(&self, at: V3) -> bool {
        let (x, y) = (at[0] / STEP - self.low[0] as f32, at[1] / STEP - self.low[1] as f32);
        let (i, j) = (x.floor() as i32, y.floor() as i32);
        if i < 0 || j < 0 || i >= self.side - 1 || j >= self.side - 1 {
            return false;
        }
        let (u, v) = (x - i as f32, y - j as f32);
        let south = self.at(i, j) * (1.0 - u) + self.at(i + 1, j) * u;
        let north = self.at(i, j + 1) * (1.0 - u) + self.at(i + 1, j + 1) * u;
        at[2] < south * (1.0 - v) + north * v
    }

    /// Le même parcours que [`HeightField::ray`], carreau après carreau.
    fn hit(&self, origin: V3, dir: V3, range: f32) -> Option<Hit> {
        if self.side < 2 || (dir[2] >= 0.0 && origin[2] > self.top) {
            return None;
        }
        let axis = |p: f32, d: f32, low: i32| {
            let tile = (p / STEP).floor() as i32;
            if d == 0.0 {
                return (tile - low, 0, f32::INFINITY, f32::INFINITY);
            }
            let edge = (tile as f32 + f32::from(d > 0.0)) * STEP;
            (tile - low, if d > 0.0 { 1 } else { -1 }, (edge - p) / d, STEP / d.abs())
        };
        let (mut x, sx, mut tx, dx) = axis(origin[0], dir[0], self.low[0]);
        let (mut y, sy, mut ty, dy) = axis(origin[1], dir[1], self.low[1]);
        let mut from = 0.0f32;
        loop {
            if x < 0 || y < 0 || x >= self.side - 1 || y >= self.side - 1 {
                return None;
            }
            let to = tx.min(ty).min(range);
            let [sw, se, nw, ne] = [self.at(x, y), self.at(x + 1, y), self.at(x, y + 1), self.at(x + 1, y + 1)];
            let (a, b) = (origin[2] + dir[2] * from, origin[2] + dir[2] * to);
            let (low, high) = (sw.min(se).min(nw).min(ne), sw.max(se).max(nw).max(ne));
            // `NaN` rend les deux comparaisons fausses : un trou du relief laisse passer.
            if a.min(b) <= high && a.max(b) >= low {
                let corner = |i: i32, j: i32, z: f32| {
                    [(x + i + self.low[0]) as f32 * STEP, (y + j + self.low[1]) as f32 * STEP, z]
                };
                let (sw, se, nw, ne) = (corner(0, 0, sw), corner(1, 0, se), corner(0, 1, nw), corner(1, 1, ne));
                let mut best: Option<(f32, V3)> = None;
                for [a, b, c] in [[sw, se, nw], [se, ne, nw]] {
                    if let Some(t) = super::collision::ray_triangle(origin, dir, a, b, c)
                        && t <= range
                        && best.is_none_or(|hit| t < hit.0)
                    {
                        best = Some((t, super::collision::face_normal(a, b, c, dir)));
                    }
                }
                if let Some((distance, normal)) = best {
                    let blocks = (self.side - 1) / BLOCK;
                    let tint = self.tints[(y / BLOCK * blocks + x / BLOCK) as usize];
                    return Some(Hit { distance, normal, tint, back: false });
                }
            }
            if to >= range {
                return None;
            }
            from = to;
            if tx <= ty {
                x += sx;
                tx += dx;
            } else {
                y += sy;
                ty += dy;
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

    /// Une suite pseudo-aléatoire, la même à chaque passage.
    fn dice(seed: &mut u32) -> f32 {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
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
    fn stone_only_counts_alone() {
        assert_eq!(matter_of(0), None);
        assert_eq!(matter_of(1), Some(0));
        assert_eq!(matter_of(1 | 1 << 9), Some(9), "un plancher de bois sur ses fondations");
        assert_eq!(matter_of(1 << 7), None);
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
