//! Les abris du plan de marche : les bords de triangle derrière lesquels on se cache.
//!
//! Les quatre derniers octets d'un triangle (`NVTR`+12) décrivent deux de ses arêtes, la première (bits 16
//! à 21) et la deuxième (22 à 27) : quatre bits de hauteur, puis deux pour les côtés d'où l'on peut tirer.
//! Le code 1 domine (22 567 arêtes sur 34 000 environ) : un bord sans abri. À partir de 4, c'est un mur de
//! 64 unités, plus 8 par cran, et 15 n'a pas de limite — l'échelle que donne xEdit pour le jeu suivant du
//! même moteur ; ici, les côtés ne sont remplis qu'à partir de 4, ce qui la confirme.

use super::{f32_at, subrecord, u16_at, u32_at};
use std::collections::HashMap;

/// De combien on se tient en retrait du mur, en unités : la largeur d'un homme.
const SHOULDER: f32 = 28.0;
/// Le côté d'une case de l'index.
const TILE: f32 = 1_024.0;
/// Le premier code qui soit un abri.
const COVERED: u32 = 4;

/// Un endroit où se tenir à couvert.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cover {
    pub at: [f32; 3],
    /// Vers le mur, dans le plan du sol : il protège de ce qui vient de là.
    pub toward: [f32; 2],
    /// La hauteur du mur, en unités.
    pub height: f32,
}

/// Les abris de tous les lieux, par monde (ou par cellule intérieure) et par case.
#[derive(Debug, Clone, Default)]
pub struct Covers(HashMap<(u32, i32, i32), Vec<Cover>>);

impl Covers {
    /// Lit ceux d'un maillage. `space` : son monde, ou sa cellule pour un intérieur.
    pub(super) fn read(&mut self, body: &[u8], worldspace: u32) {
        let (Some(data), Some(points), Some(triangles)) =
            (subrecord(body, b"DATA").filter(|d| d.len() >= 4), subrecord(body, b"NVVX"), subrecord(body, b"NVTR"))
        else {
            return;
        };
        let space = if worldspace != 0 { worldspace } else { u32_at(data, 0) };
        let count = points.len() / 12;
        for triangle in triangles.chunks_exact(16) {
            let flags = u32_at(triangle, 12);
            for (edge, shift) in [(0, 16), (1, 22)] {
                let code = flags >> shift & 0xF;
                let ranks: [usize; 3] = std::array::from_fn(|c| usize::from(u16_at(triangle, (edge + c) % 3 * 2)));
                if code < COVERED || ranks.iter().any(|&rank| rank >= count) {
                    continue;
                }
                let [a, b, c] = ranks.map(|rank| std::array::from_fn::<f32, 3, _>(|axis| f32_at(points, rank * 12 + axis * 4)));
                if let Some(cover) = behind(a, b, c, code) {
                    self.0.entry(tile(space, cover.at)).or_default().push(cover);
                }
            }
        }
    }

    /// Les abris à moins de `radius` de `at`.
    pub fn near(&self, space: u32, at: [f32; 3], radius: f32) -> impl Iterator<Item = &Cover> {
        let low = tile(space, [at[0] - radius, at[1] - radius, 0.0]);
        let high = tile(space, [at[0] + radius, at[1] + radius, 0.0]);
        (low.1..=high.1)
            .flat_map(move |x| (low.2..=high.2).map(move |y| (space, x, y)))
            .filter_map(|key| self.0.get(&key))
            .flatten()
            .filter(move |cover| (cover.at[0] - at[0]).hypot(cover.at[1] - at[1]) <= radius)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.0.values().map(Vec::len).sum()
    }
}

fn tile(space: u32, at: [f32; 3]) -> (u32, i32, i32) {
    (space, (at[0] / TILE).floor() as i32, (at[1] / TILE).floor() as i32)
}

/// L'abri que donne l'arête `ab` d'un triangle dont `c` est le troisième sommet.
fn behind(a: [f32; 3], b: [f32; 3], c: [f32; 3], code: u32) -> Option<Cover> {
    let along = [b[0] - a[0], b[1] - a[1]];
    let length = along[0].hypot(along[1]);
    if length < 1.0 {
        return None;
    }
    let mut toward = [along[1] / length, -along[0] / length];
    if (c[0] - a[0]) * toward[0] + (c[1] - a[1]) * toward[1] > 0.0 {
        toward = toward.map(|v| -v);
    }
    let middle: [f32; 3] = std::array::from_fn(|axis| (a[axis] + b[axis]) * 0.5);
    Some(Cover {
        at: [middle[0] - toward[0] * SHOULDER, middle[1] - toward[1] * SHOULDER, middle[2]],
        toward,
        height: if code == 15 { f32::INFINITY } else { 64.0 + 8.0 * (code - COVERED) as f32 },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_stands_inside_the_triangle_facing_the_wall() {
        // Le mur est au sud, l'arête va d'ouest en est.
        let cover = behind([0.0; 3], [200.0, 0.0, 0.0], [100.0, 300.0, 0.0], 6).unwrap();
        assert_eq!((cover.at, cover.toward, cover.height), ([100.0, 28.0, 0.0], [0.0, -1.0], 80.0));
        // Dans l'autre sens aussi.
        assert_eq!(behind([200.0, 0.0, 0.0], [0.0; 3], [100.0, 300.0, 0.0], 15).unwrap().toward, [0.0, -1.0]);
    }

    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn installed_navigation_meshes_have_thousands_of_covers() {
        let esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        println!("{} abris", esm.covers.len());
        assert!((8_000..20_000).contains(&esm.covers.len()));
    }
}
