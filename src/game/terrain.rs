//! Le relief du monde vu depuis le sol : de quoi savoir à quelle altitude poser les pieds.
//!
//! Le renderer reconstruit déjà ce relief pour le dessiner, mais il l'oublie aussitôt — un
//! maillage GPU ne se réinterroge pas. On en garde donc une copie côté CPU, sous la seule forme
//! qui serve à la marche : une grille de hauteurs par cellule, et une interpolation entre ses
//! points.
//!
//! Coût mémoire : 33x33 flottants par cellule, soit 4,3 Ko ; sur la Mojave entière (16 386
//! cellules) une soixantaine de mégaoctets. C'est le prix d'un sol partout praticable sans
//! rechargement, et il reste sous celui des textures résidentes.

use std::{collections::HashMap, sync::Arc};

use crate::formats::esm::{CELL_SIZE, LAND_GRID};
use super::collision::{SurfaceHit, face_normal, ray_triangle};

/// Pas de la grille de relief : 4096 unités divisées en 32 carreaux.
pub(super) const STEP: f32 = CELL_SIZE / (LAND_GRID - 1) as f32;

/// Carreau et fraction depuis le bord ouest ou sud de la cellule.
/// Arrondir dans ce repère, même pour les sondes. Au bord opposé, garder
/// le dernier carreau avec une fraction de 1 pour lire ses deux sommets.
pub(super) fn local_tile(v: f32, origin: i32) -> (usize, f32) {
    let t = (v - origin as f32 * CELL_SIZE) / STEP;
    let index = (t.floor() as isize).clamp(0, LAND_GRID as isize - 2) as usize;
    (index, (t - index as f32).clamp(0.0, 1.0))
}

/// Même interpolation pour les pieds et pour savoir si une sonde est enfouie.
/// L'ordre des opérations compte si la sonde se trouve exactement au niveau du sol.
pub(super) fn bilinear([sw, se, nw, ne]: [f32; 4], u: f32, v: f32) -> f32 {
    let south = sw + (se - sw) * u;
    let north = nw + (ne - nw) * u;
    south + (north - south) * v
}

/// Un point sur un bord appartient aux deux cellules. Préférer celle qui
/// commence ici, comme pour les sommets de la grille, puis l'ouest et le sud.
pub(super) fn border(x: i32, y: i32, west: bool, south: bool, loaded: impl Fn(i32, i32) -> bool) -> (i32, i32) {
    if (!west && !south) || loaded(x, y) {
        return (x, y);
    }
    let (w, s) = (x.saturating_sub(1), y.saturating_sub(1));
    if west && loaded(w, y) { (w, y) }
    else if south && loaded(x, s) { (x, s) }
    else if west && south && loaded(w, s) { (w, s) }
    else { (x, y) }
}

/// Même marche de carreau en carreau pour un tir et pour un rayon de lumière.
pub(super) struct Walk {
    pub x: i32,
    pub y: i32,
    sx: i32,
    sy: i32,
    // Accumuler en double précision pour ne pas déplacer un croisement d'un
    // flottant après quelques pas. Comparer à la précision du rayon.
    tx: f64,
    ty: f64,
    dx: f64,
    dy: f64,
    other: bool,
}

impl Walk {
    #[inline]
    pub fn new(origin: [f32; 3], dir: [f32; 3], range: f32) -> Option<Self> {
        if range < 0. || !range.is_finite() || origin.iter().chain(&dir).any(|x| !x.is_finite()) {
            return None;
        }
        if origin[0].abs().max(origin[1].abs()) >= i32::MAX as f32 * STEP {
            return None;
        }
        let axis = |p: f32, d: f32| {
            let tile = (p / STEP).floor() as i32;
            if d == 0. {
                return (tile, 0, f64::INFINITY, f64::INFINITY);
            }
            let edge = f64::from(tile + i32::from(d > 0.)) * f64::from(STEP);
            let inv = f64::from(d).recip();
            let first = (edge - f64::from(p)) * inv;
            (tile, if d > 0. { 1 } else { -1 }, first, f64::from(STEP) * inv.abs())
        };
        let (x, sx, tx, dx) = axis(origin[0], dir[0]);
        let (y, sy, ty, dy) = axis(origin[1], dir[1]);
        Some(Self { x, y, sx, sy, tx, ty, dx, dy, other: false })
    }

    pub fn edge(&self) -> f32 {
        let (tx, ty) = (self.tx as f32, self.ty as f32);
        if tx <= ty { tx } else { ty }
    }

    #[inline]
    pub fn advance(&mut self) {
        let (tx, ty) = (self.tx as f32, self.ty as f32);
        if tx < ty {
            self.x += self.sx;
            self.tx += self.dx;
        } else if tx > ty {
            self.y += self.sy;
            self.ty += self.dy;
        } else if !self.try_other_side() {
            // Les deux carreaux effleurés au sommet peuvent se trouver à des
            // hauteurs différentes. Les visiter tous deux avant la diagonale.
            self.x += self.sx;
            self.other = true;
        }
    }

    pub fn try_other_side(&mut self) -> bool {
        if !self.other {
            return false;
        }
        self.x -= self.sx;
        self.y += self.sy;
        self.ty += self.dy;
        self.other = false;
        true
    }
}

/// Les hauteurs de terrain des cellules chargées, et ce dont ce sol est fait.
/// Le rendu des pierres partage la grille avec la simulation après chargement.
#[derive(Clone, Default)]
pub struct HeightField {
    cells: Arc<HashMap<(i32, i32), Vec<f32>>>,
    materials: Arc<HashMap<(i32, i32), Soil>>,
}

#[derive(Clone)]
struct Soil {
    /// Matières Havok du sud-ouest au nord-est, comme `esm::Land::base_textures`.
    base: [u8; 4],
    layers: Vec<Paint>,
}

/// Rectangle de la couche réellement dessinée. Un octet par sommet, sans garder le maillage.
#[derive(Clone)]
struct Paint {
    order: usize,
    material: u8,
    rect: [u8; 4],
    alpha: Box<[u8]>,
}

impl Paint {
    fn opacity(&self, x: f32, y: f32) -> f32 {
        let [west, south, width, height] = self.rect.map(usize::from);
        let (x, y) = (x - west as f32, y - south as f32);
        if x < 0. || y < 0. || x > (width - 1) as f32 || y > (height - 1) as f32 {
            return 0.;
        }
        let (c, r) = ((x as usize).min(width - 2), (y as usize).min(height - 2));
        let (u, v) = (x - c as f32, y - r as f32);
        let i = r * width + c;
        let at = |j| f32::from(self.alpha[j]) / 255.;
        // Même diagonale que le relief, y compris aux deux bords du rectangle.
        let (se, nw) = (at(i + 1), at(i + width));
        if u + v <= 1. {
            at(i) * (1. - u - v) + se * u + nw * v
        } else {
            at(i + width + 1) * (u + v - 1.) + nw * (1. - u) + se * (1. - v)
        }
    }
}

impl HeightField {
    /// Enregistre le relief d'une cellule, en ligne d'abord (`heights[ligne][colonne]`).
    pub fn insert(&mut self, grid: (i32, i32), heights: &[[f32; LAND_GRID]; LAND_GRID]) {
        Arc::make_mut(&mut self.cells).insert(grid, heights.iter().flatten().copied().collect());
    }

    /// Enregistre la matière des quatre quadrants d'une cellule.
    pub fn set_materials(&mut self, grid: (i32, i32), materials: [u8; 4]) {
        Arc::make_mut(&mut self.materials).insert(grid, Soil { base: materials, layers: Vec::new() });
    }

    /// Une route peut traverser plusieurs quadrants. Elle garde son rang dans le bloc dessiné.
    pub(crate) fn paint(&mut self, grid: (i32, i32), order: usize, material: u8, rect: [usize; 4], alpha: Box<[u8]>) {
        let [x, y, w, h] = rect;
        if !(2..=LAND_GRID).contains(&w) || !(2..=LAND_GRID).contains(&h)
            || x > LAND_GRID - w || y > LAND_GRID - h || alpha.len() != w * h {
            return;
        }
        let Some(soil) = Arc::make_mut(&mut self.materials).get_mut(&grid) else { return };
        let i = soil.layers.partition_point(|layer| layer.order <= order);
        soil.layers.insert(i, Paint { order, material, rect: rect.map(|v| v as u8), alpha });
    }

    fn shared_cell(&self, (x, y): (i32, i32), west: bool, south: bool) -> (i32, i32) {
        border(x, y, west, south, |i, j| self.cells.contains_key(&(i, j)))
    }

    fn cell_at(&self, x: f32, y: f32) -> (i32, i32) {
        let grid = ((x / CELL_SIZE).floor() as i32, (y / CELL_SIZE).floor() as i32);
        self.shared_cell(grid, x == grid.0 as f32 * CELL_SIZE, y == grid.1 as f32 * CELL_SIZE)
    }

    /// Matière du sol sous `(x, y)`, ou `None` si la cellule n'en déclare pas.
    pub fn material_at(&self, x: f32, y: f32) -> Option<u8> {
        self.material_in(self.cell_at(x, y), x, y)
    }

    fn material_in(&self, grid: (i32, i32), x: f32, y: f32) -> Option<u8> {
        self.weights(grid, x, y).map(|(_, best)| best)
    }

    /// La part visible de chaque matière en un point, et la plus présente.
    fn weights(&self, grid: (i32, i32), x: f32, y: f32) -> Option<([f32; 256], u8)> {
        let soil = self.materials.get(&grid)?;
        let x = x - grid.0 as f32 * CELL_SIZE;
        let y = y - grid.1 as f32 * CELL_SIZE;
        let base = soil.base[usize::from(x >= CELL_SIZE / 2.) + usize::from(y >= CELL_SIZE / 2.) * 2];
        // Du dessus vers le fond, chaque couche prend sa part de ce qui reste visible.
        // Plusieurs textures de sable comptent ensemble face à la terre du dessous.
        let mut weights = [0.0f32; 256];
        let mut best = base;
        let mut left = 1.;
        for layer in soil.layers.iter().rev() {
            let share = left * layer.opacity(x / STEP, y / STEP);
            left -= share;
            let id = layer.material;
            weights[id as usize] += share;
            if weights[id as usize] > weights[best as usize] {
                best = id;
            }
            if left <= 0. {
                break;
            }
        }
        weights[base as usize] += left;
        Some((weights, if weights[base as usize] > weights[best as usize] { base } else { best }))
    }

    /// Ce que le sol a de sable, de terre puis de roche, en un point de la grille : le reste est du bitume. Sur la limite de deux quadrants, dont les fonds diffèrent, c'est leur moyenne.
    pub(crate) fn softness(&self, x: i32, y: i32) -> [f32; 3] {
        const HALF: i32 = (LAND_GRID as i32 - 1) / 2;
        const SAND: usize = 18;
        const EARTH: [usize; 2] = [2, 4];
        const ROCK: usize = 10;
        let around = |v: i32| if v.rem_euclid(HALF) == 0 { [-0.01, 0.01] } else { [0.01; 2] };
        let (columns, rows) = (around(x), around(y));
        let mut soft = [0.0; 3];
        for (dx, dy) in rows.into_iter().flat_map(|dy| columns.map(|dx| (dx, dy))) {
            let at = [(x as f32 + dx) * STEP, (y as f32 + dy) * STEP];
            let grid = at.map(|v| (v / CELL_SIZE).floor() as i32);
            if let Some((weights, _)) = self.weights((grid[0], grid[1]), at[0], at[1]) {
                soft[0] += 0.25 * weights[SAND];
                soft[2] += 0.25 * weights[ROCK];
                soft[1] += 0.25 * EARTH.iter().map(|&m| weights[m]).sum::<f32>();
            }
            // Hors des raccords, les quatre points sont identiques.
            // Garder les mêmes additions, sans relire toutes les couches.
            if columns[0] == columns[1] && rows[0] == rows[1] {
                return soft.map(|v| v + v + v + v);
            }
        }
        soft
    }

    /// Deux lignes de sommets à partir du bord sud-ouest du carreau, jusqu'au
    /// bord est de sa cellule. Sur un raccord, chaque côté garde sa propre hauteur.
    pub(super) fn rows(&self, x: i32, y: i32) -> Option<(&[f32], &[f32])> {
        const SIDE: i32 = LAND_GRID as i32 - 1;
        let heights = self.cells.get(&(x.div_euclid(SIDE), y.div_euclid(SIDE)))?;
        let col = x.rem_euclid(SIDE) as usize;
        let row = y.rem_euclid(SIDE) as usize;
        let line = |r: usize| &heights[r * LAND_GRID + col..(r + 1) * LAND_GRID];
        Some((line(row), line(row + 1)))
    }

    /// Hauteur d'un point de la grille, compté en carreaux depuis l'origine du monde.
    pub(crate) fn corner(&self, x: i32, y: i32) -> Option<f32> {
        const SIDE: i32 = LAND_GRID as i32 - 1;
        // Le bord est commun à deux cellules : à défaut de l'une, l'autre le connaît.
        [(0, 0), (-1, 0), (0, -1), (-1, -1)].into_iter().find_map(|(dx, dy)| {
            let (gx, gy) = ((x + dx).div_euclid(SIDE), (y + dy).div_euclid(SIDE));
            let heights = self.cells.get(&(gx, gy))?;
            heights.get(((y - gy * SIDE) * LAND_GRID as i32 + x - gx * SIDE) as usize).copied()
        })
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    /// Parcourir les carreaux dans l'ordre du tir. La marche interpole entre
    /// quatre hauteurs. Un impact doit coïncider avec les triangles dessinés
    /// par TerrainGrid, même au sommet d'une crête étroite.
    pub(crate) fn ray(&self, origin: [f32; 3], dir: [f32; 3], range: f32) -> Option<SurfaceHit> {
        const SIDE: i32 = LAND_GRID as i32 - 1;
        if self.cells.is_empty() {
            return None;
        }
        let mut walk = Walk::new(origin, dir, range)?;
        let west = dir[0] == 0. && origin[0] == walk.x.div_euclid(SIDE) as f32 * CELL_SIZE;
        let south = dir[1] == 0. && origin[1] == walk.y.div_euclid(SIDE) as f32 * CELL_SIZE;
        loop {
            let (x, y) = (walk.x, walk.y);
            let cell = (x.div_euclid(SIDE), y.div_euclid(SIDE));
            let grid = self.shared_cell(cell, west, south);
            if let Some(heights) = self.cells.get(&grid) {
                let x = x - i32::from(grid.0 != cell.0);
                let y = y - i32::from(grid.1 != cell.1);
                let col = x.rem_euclid(SIDE) as usize;
                let row = y.rem_euclid(SIDE) as usize;
                let corner = |i: usize, j: usize| {
                    [
                        (x as f32 + i as f32) * STEP,
                        (y as f32 + j as f32) * STEP,
                        heights[(row + j) * LAND_GRID + col + i],
                    ]
                };
                let (sw, se, nw, ne) = (corner(0, 0), corner(1, 0), corner(0, 1), corner(1, 1));
                let mut best: Option<SurfaceHit> = None;
                for [a, b, c] in [[sw, se, nw], [se, ne, nw]] {
                    if let Some(t) = ray_triangle(origin, dir, a, b, c)
                        && t <= range
                        && best.is_none_or(|hit| t < hit.0)
                    {
                        // Sans LTEX, la terre (Dirt) est aussi le repli du rendu.
                        let material = self.material_in(grid, origin[0] + t * dir[0], origin[1] + t * dir[1]).unwrap_or(2);
                        best = Some((t, face_normal(a, b, c, dir), Some(material)));
                    }
                }
                if best.is_some() {
                    return best;
                }
            }
            if walk.edge() > range {
                return None;
            }
            walk.advance();
        }
    }

    /// Altitude du sol sous `(x, y)`, ou `None` si la cellule n'est pas chargée.
    ///
    /// L'interpolation est bilinéaire sur le carreau de 128 unités : marcher sur une pente donne
    /// une montée continue, là où prendre le point le plus proche ferait monter le personnage par
    /// marches d'escalier bien visibles.
    pub fn height_at(&self, x: f32, y: f32) -> Option<f32> {
        self.interpolate(x, y, false)
    }

    /// Hauteur du triangle dessiné, notamment pour le contact des pierres.
    pub fn surface_at(&self, x: f32, y: f32) -> Option<f32> {
        self.interpolate(x, y, true)
    }

    fn interpolate(&self, x: f32, y: f32, triangles: bool) -> Option<f32> {
        let grid = self.cell_at(x, y);
        let heights = self.cells.get(&grid)?;

        let (col, tx) = local_tile(x, grid.0);
        let (row, ty) = local_tile(y, grid.1);

        let at = |r: usize, c: usize| heights[r * LAND_GRID + c];
        if triangles {
            let se = at(row, col + 1);
            let nw = at(row + 1, col);
            return Some(if tx + ty <= 1.0 {
                let sw = at(row, col);
                sw + (se - sw) * tx + (nw - sw) * ty
            } else {
                let ne = at(row + 1, col + 1);
                ne + (nw - ne) * (1.0 - tx) + (se - ne) * (1.0 - ty)
            });
        }
        Some(bilinear([at(row, col), at(row, col + 1), at(row + 1, col), at(row + 1, col + 1)], tx, ty))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Une cellule dont la hauteur croît de 1 par carreau vers l'est, de 10 vers le nord.
    fn ramp(grid: (i32, i32)) -> HeightField {
        let mut heights = [[0.0f32; LAND_GRID]; LAND_GRID];
        for (row, line) in heights.iter_mut().enumerate() {
            for (col, h) in line.iter_mut().enumerate() {
                *h = col as f32 + row as f32 * 10.0;
            }
        }
        let mut field = HeightField::default();
        field.insert(grid, &heights);
        field
    }

    #[test]
    fn a_shot_and_a_step_meet_the_same_painted_road() {
        let mut field = HeightField::default();
        field.insert((-1, 0), &[[0.; LAND_GRID]; LAND_GRID]);
        field.set_materials((-1, 0), [2; 4]);
        // Seuls les deux coins de la diagonale sud-est / nord-ouest portent la route.
        field.paint((-1, 0), 0, 19, [4, 3, 2, 2], Box::new([0, 255, 255, 0]));
        for (fraction, expected) in [(0.1, 2), (0.3, 19), (0.5, 19), (0.7, 19), (0.9, 2)] {
            let x = -CELL_SIZE + (4. + fraction) * STEP;
            let y = (3. + fraction) * STEP;
            assert_eq!(field.material_at(x, y), Some(expected));
            // Un impact oblique doit interroger le point touché, pas le coin du triangle.
            let hit = field.ray([x - 24., y, 32.], [0.6, 0., -0.8], 50.).unwrap();
            assert_eq!(hit.2, Some(expected));
        }
    }

    #[test]
    fn softness_keeps_all_four_contributions_at_an_open_corner() {
        let mut field = HeightField::default();
        field.set_materials((-1, -1), [18; 4]);
        field.set_materials((0, -1), [2; 4]);
        field.set_materials((-1, 0), [10; 4]);
        assert_eq!(field.softness(-1, -1), [1., 0., 0.]);
        assert_eq!(field.softness(0, -1), [0.5, 0.5, 0.]);
        assert_eq!(field.softness(-1, 0), [0.5, 0., 0.5]);
        assert_eq!(field.softness(0, 0), [0.25; 3]);
    }

    #[test]
    fn the_softness_of_a_point_follows_what_shows_there() {
        let mut field = HeightField::default();
        // Sable à l'ouest, bitume à l'est, puis un chemin de terre peint à demi sur le sable.
        field.set_materials((0, 0), [18, 19, 18, 19]);
        field.paint((0, 0), 0, 2, [4, 4, 2, 2], Box::new([128; 4]));
        let close = |at: (i32, i32), [sand, earth]: [f32; 2]| {
            let found = field.softness(at.0, at.1);
            assert!((found[0] - sand).abs() < 0.01 && (found[1] - earth).abs() < 0.01, "{at:?} : {found:?}");
        };
        close((2, 2), [1.0, 0.0]);
        assert_eq!(field.softness(2, 2)[2], 0.0);
        close((4, 4), [0.5, 0.5]);
        close((20, 7), [0.0, 0.0]);
        // Entre deux quadrants, la moyenne : les quatre carreaux qui se touchent là montent d'autant.
        close((16, 7), [0.5, 0.0]);
        // Hors de ce qui est chargé, rien ne se soulève.
        close((40, 40), [0.0, 0.0]);
    }

    #[test]
    fn repeated_materials_share_their_weight_in_drawing_order() {
        let mut field = HeightField::default();
        field.set_materials((0, 0), [2; 4]);
        let rect = [0, 0, 2, 2];
        // Deux voiles de sable à 40 % pèsent ensemble 64 %. L'un seul laisse la terre première.
        field.paint((0, 0), 2, 18, rect, Box::new([102; 4]));
        assert_eq!(field.material_at(12., 34.), Some(2));
        field.paint((0, 0), 0, 18, rect, Box::new([102; 4]));
        assert_eq!(field.material_at(12., 34.), Some(18));
        field.paint((0, 0), 1, 19, rect, Box::new([255; 4]));
        assert_eq!(field.material_at(12., 34.), Some(19));
        field.paint((0, 0), 3, 4, rect, Box::new([160; 4]));
        assert_eq!(field.material_at(12., 34.), Some(4));
        assert_eq!(field.material_at(256., 50.), Some(2));
    }

    #[test]
    fn a_vertical_ray_hits_the_drawn_triangle_not_the_bilinear_patch() {
        let mut heights = [[0.; LAND_GRID]; LAND_GRID];
        heights[1][1] = STEP;
        let mut field = HeightField::default();
        field.insert((-1, -1), &heights);
        field.set_materials((-1, -1), [5, 2, 9, 0]);
        for (f, distance) in [(0.25, 128.), (0.5, 128.), (0.75, 64.)] {
            let p = -CELL_SIZE + f * STEP;
            let (d, n, m) = field.ray([p, p, STEP], [0., 0., -1.], 128.).unwrap();
            assert_eq!((d, m), (distance, Some(5)));
            assert!(n[2] > 0.);
            assert_ne!(STEP - field.height_at(p, p).unwrap(), d);
            assert_eq!(field.surface_at(p, p), Some(STEP - d));
        }
    }

    #[test]
    fn a_ground_hit_without_a_texture_is_still_ground() {
        let field = ramp((0, 0));
        let (d, _, m) = field.ray([STEP, STEP, 51.], [0., 0., -1.], 40.).unwrap();
        assert_eq!((d, m), (40., Some(2)));
    }

    #[test]
    fn a_shot_crosses_a_missing_cell_and_a_negative_grid_line() {
        let mut field = HeightField::default();
        let mut heights = [[0.; LAND_GRID]; LAND_GRID];
        for row in &mut heights {
            row[LAND_GRID - 2] = 128.;
        }
        field.insert((-1, 0), &heights);
        field.set_materials((-1, 0), [0, 9, 2, 5]);
        let dir = [-1., 0., 0.];
        for x in [0., STEP, CELL_SIZE] {
            let (d, n, m) = field.ray([x, 64., 32.], dir, x + 32.).unwrap();
            assert_eq!((d, m), (x + 32., Some(9)));
            assert!(n[0] > 0.7 && n[2] > 0.7);
        }
    }

    #[test]
    fn reads_the_height_at_a_grid_point() {
        let field = ramp((0, 0));
        assert_eq!(field.height_at(0.0, 0.0), Some(0.0));
        assert_eq!(field.height_at(STEP * 3.0, STEP * 2.0), Some(23.0));
    }

    /// Entre deux points, la hauteur doit varier continûment : c'est ce qui distingue une pente
    /// d'un escalier.
    #[test]
    fn interpolates_between_grid_points() {
        let field = ramp((0, 0));
        let half = field.height_at(STEP * 0.5, 0.0).unwrap();
        assert!((half - 0.5).abs() < 1e-4, "milieu de carreau, hauteur {half}");
        let diagonal = field.height_at(STEP * 1.5, STEP * 1.5).unwrap();
        assert!((diagonal - (1.5 + 15.0)).abs() < 1e-3, "hauteur {diagonal}");
    }

    /// Les coordonnées négatives tombent dans les cellules d'indice négatif : la Mojave en est
    /// pleine, Goodsprings est en (-13, -1).
    #[test]
    fn negative_coordinates_land_in_the_right_cell() {
        let field = ramp((-13, -1));
        let x = -13.0 * CELL_SIZE + STEP;
        let y = -1.0 * CELL_SIZE;
        assert_eq!(field.height_at(x, y), Some(1.0));
        assert_eq!(field.height_at(0.0, 0.0), None, "cellule non chargée");
    }

    /// Les quatre quadrants doivent se répartir dans le bon coin de la cellule.
    #[test]
    fn each_quadrant_answers_for_its_own_corner() {
        let mut field = ramp((-13, -1));
        field.set_materials((-13, -1), [2, 5, 9, 18]);
        let (ox, oy) = (-13.0 * CELL_SIZE, -1.0 * CELL_SIZE);
        let (near, far) = (CELL_SIZE * 0.25, CELL_SIZE * 0.75);
        assert_eq!(field.material_at(ox + near, oy + near), Some(2), "sud-ouest");
        assert_eq!(field.material_at(ox + far, oy + near), Some(5), "sud-est");
        assert_eq!(field.material_at(ox + near, oy + far), Some(9), "nord-ouest");
        assert_eq!(field.material_at(ox + far, oy + far), Some(18), "nord-est");
        assert_eq!(field.material_at(0.0, 0.0), None, "cellule sans matière déclarée");
    }

    #[test]
    fn the_last_loaded_edge_supports_steps_and_hits() {
        let mut field = ramp((-1, -1));
        field.set_materials((-1, -1), [2, 5, 9, 18]);
        let mid = -CELL_SIZE + STEP * 0.5;
        for (x, y, height, material) in [(0., mid, 37., 5), (mid, 0., 320.5, 9), (0., 0., 352., 18)] {
            assert_eq!(field.height_at(x, y), Some(height));
            assert_eq!(field.surface_at(x, y), Some(height));
            assert_eq!(field.material_at(x, y), Some(material));
            let hit = field.ray([x, y, height + 64.], [0., 0., -1.], 64.).unwrap();
            assert_eq!((hit.0, hit.2), (64., Some(material)));
        }
        // Le tir passe d'une cellule vide à la pente qu'il longe par l'est.
        let shot = field.ray([0., -CELL_SIZE - STEP, 37.], [0., 1., 0.], 2. * STEP).unwrap();
        assert!((shot.0 - 1.5 * STEP).abs() < 0.001);
        assert_eq!(field.height_at(0.01, mid), None);
        assert_eq!(field.material_at(mid, 0.01), None);
        assert!(field.ray([0.01, mid, 100.], [0., 0., -1.], 128.).is_none());

        // Dès que la voisine existe, c'est elle qui fixe le raccord.
        field.insert((0, -1), &[[77.; LAND_GRID]; LAND_GRID]);
        field.set_materials((0, -1), [4; 4]);
        assert_eq!(field.height_at(0., mid), Some(77.));
        let hit = field.ray([0., mid, 100.], [0., 0., -1.], 64.).unwrap();
        assert_eq!((hit.0, hit.2), (23., Some(4)));
    }

    /// Le bord est de la cellule est le dernier point de la grille, pas le début d'un carreau
    /// qui déborderait.
    #[test]
    fn the_far_edge_stays_inside_the_grid() {
        let field = ramp((0, 0));
        let edge = field.height_at(CELL_SIZE - 0.01, 0.0).unwrap();
        assert!((edge - 32.0).abs() < 0.01, "hauteur au bord {edge}");
    }
}
