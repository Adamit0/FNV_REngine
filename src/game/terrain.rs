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

/// Les hauteurs de terrain des cellules chargées, et ce dont ce sol est fait.
/// Le rendu des pierres partage la grille avec la simulation après chargement.
#[derive(Clone, Default)]
pub struct HeightField {
    cells: Arc<HashMap<(i32, i32), Vec<f32>>>,
    /// Matière Havok des quatre quadrants de chaque cellule : 0 = sud-ouest, 1 = sud-est,
    /// 2 = nord-ouest, 3 = nord-est, comme `esm::Land::base_textures`.
    ///
    /// C'est ce qui décide du bruit des pas. La résolution est celle du quadrant — 2 048 unités,
    /// une trentaine de mètres — parce que c'est celle de la texture *de base* du terrain. Les
    /// couches peintes par-dessus, dont les routes, sont plus fines et ne sont pas prises en
    /// compte : traverser du bitume s'entend donc encore comme de la terre battue.
    materials: Arc<HashMap<(i32, i32), [u8; 4]>>,
}

impl HeightField {
    /// Enregistre le relief d'une cellule, en ligne d'abord (`heights[ligne][colonne]`).
    pub fn insert(&mut self, grid: (i32, i32), heights: &[[f32; LAND_GRID]; LAND_GRID]) {
        Arc::make_mut(&mut self.cells).insert(grid, heights.iter().flatten().copied().collect());
    }

    /// Enregistre la matière des quatre quadrants d'une cellule.
    pub fn set_materials(&mut self, grid: (i32, i32), materials: [u8; 4]) {
        Arc::make_mut(&mut self.materials).insert(grid, materials);
    }

    /// Matière du sol sous `(x, y)`, ou `None` si la cellule n'en déclare pas.
    pub fn material_at(&self, x: f32, y: f32) -> Option<u8> {
        let cell = |v: f32| (v / CELL_SIZE).floor() as i32;
        let grid = (cell(x), cell(y));
        let quadrants = self.materials.get(&grid)?;
        // Moitié est ? bit 0. Moitié nord ? bit 1.
        let half = |v: f32, origin: i32| usize::from(v - origin as f32 * CELL_SIZE >= CELL_SIZE / 2.0);
        Some(quadrants[half(x, grid.0) + half(y, grid.1) * 2])
    }

    /// Hauteur d'un point de la grille, compté en carreaux depuis l'origine du monde.
    pub(super) fn corner(&self, x: i32, y: i32) -> Option<f32> {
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
    pub(super) fn ray(&self, origin: [f32; 3], dir: [f32; 3], range: f32) -> Option<SurfaceHit> {
        const SIDE: i32 = LAND_GRID as i32 - 1;
        if self.cells.is_empty() {
            return None;
        }
        let axis = |p: f32, d: f32| {
            let tile = (p / STEP).floor() as i32;
            // À la verticale, les deux frontières sont à l'infini. On ne
            // regarde alors que le carreau de départ, sans diviser par zéro.
            if d == 0. {
                return (tile, 0, f32::INFINITY, f32::INFINITY);
            }
            let side = if d > 0. { 1 } else { -1 };
            let edge = (tile as f32 + f32::from(d > 0.)) * STEP;
            (tile, side, (edge - p) / d, STEP / d.abs())
        };
        let (mut x, sx, mut tx, dx) = axis(origin[0], dir[0]);
        let (mut y, sy, mut ty, dy) = axis(origin[1], dir[1]);
        loop {
            let grid = (x.div_euclid(SIDE), y.div_euclid(SIDE));
            if let Some(heights) = self.cells.get(&grid) {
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
                        let material = self.material_at(sw[0], sw[1]).unwrap_or(2);
                        best = Some((t, face_normal(a, b, c, dir), Some(material)));
                    }
                }
                if best.is_some() {
                    return best;
                }
            }
            if tx.min(ty) > range {
                return None;
            }
            if tx <= ty {
                x += sx;
                tx += dx;
            } else {
                y += sy;
                ty += dy;
            }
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
        let grid = ((x / CELL_SIZE).floor() as i32, (y / CELL_SIZE).floor() as i32);
        let heights = self.cells.get(&grid)?;

        // Position dans la cellule, exprimée en carreaux : 0 au bord ouest/sud, 32 au bord
        // opposé. Le dernier carreau est borné à 31 pour que `+1` reste dans la grille — le
        // point 32 est de toute façon partagé avec la cellule voisine.
        let local = |v: f32, origin: i32| {
            let t = (v - origin as f32 * CELL_SIZE) / STEP;
            let index = (t.floor() as isize).clamp(0, LAND_GRID as isize - 2) as usize;
            (index, (t - index as f32).clamp(0.0, 1.0))
        };
        let (col, tx) = local(x, grid.0);
        let (row, ty) = local(y, grid.1);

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
        let south = at(row, col) + (at(row, col + 1) - at(row, col)) * tx;
        let north = at(row + 1, col) + (at(row + 1, col + 1) - at(row + 1, col)) * tx;
        Some(south + (north - south) * ty)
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

    /// Le bord est de la cellule est le dernier point de la grille, pas le début d'un carreau
    /// qui déborderait.
    #[test]
    fn the_far_edge_stays_inside_the_grid() {
        let field = ramp((0, 0));
        let edge = field.height_at(CELL_SIZE - 0.01, 0.0).unwrap();
        assert!((edge - 32.0).abs() < 0.01, "hauteur au bord {edge}");
    }
}
