//! La forme d'un objet telle qu'on la voit, pour savoir si le regard la touche.
//!
//! Le plugin donne bien une boîte à chaque objet (`OBND`), mais elle est vide pour 392 coffres sur 2 478 et
//! la moitié des armes, et la boîte d'une étagère ou d'un évier est surtout faite d'air. Les triangles
//! affichés, eux, ne mentent pas : ce que le réticule recouvre est ce qu'il désigne.

use std::sync::Arc;

use crate::formats::nif::{NifSubMesh, NifTransform};

/// En dessous, une porte est une planche : on la vise sur toute sa boîte, barreaux et jours compris.
const PLANK: f32 = 45.0;

#[derive(Debug, Default)]
pub struct Outline {
    low: [f32; 3],
    high: [f32; 3],
    triangles: Vec<[[f32; 3]; 3]>,
}

impl Outline {
    pub fn new(triangles: Vec<[[f32; 3]; 3]>) -> Option<Arc<Self>> {
        let mut corners = triangles.iter().flatten().filter(|p| p.iter().all(|v| v.is_finite())).peekable();
        let first = **corners.peek()?;
        let (low, high) = corners.fold((first, first), |(low, high), p| {
            (std::array::from_fn(|k| low[k].min(p[k])), std::array::from_fn(|k| high[k].max(p[k])))
        });
        Some(Arc::new(Self { low, high, triangles }))
    }

    pub fn of(submeshes: &[NifSubMesh]) -> Option<Arc<Self>> {
        let triangles = submeshes.iter().flat_map(|sub| {
            let at = |i: u32| sub.positions.get(i as usize).copied();
            sub.indices.chunks_exact(3).filter_map(move |t| Some([at(t[0])?, at(t[1])?, at(t[2])?]))
        });
        Self::new(triangles.collect())
    }

    /// La sphère qui la contient, dans son repère.
    pub fn sphere(&self) -> ([f32; 3], f32) {
        let centre = std::array::from_fn(|k| (self.low[k] + self.high[k]) * 0.5);
        let half = (0..3).map(|k| (self.high[k] - self.low[k]).powi(2)).sum::<f32>().sqrt() * 0.5;
        (centre, half)
    }

    /// Où le rayon entre dans la boîte, à `slack` près. Le pas du rayon n'a pas à être unitaire.
    fn enters(&self, from: [f32; 3], step: [f32; 3], slack: f32) -> Option<f32> {
        let (mut enter, mut leave) = (0.0f32, f32::INFINITY);
        for k in 0..3 {
            let (low, high) = (self.low[k] - slack, self.high[k] + slack);
            if step[k].abs() < 1e-9 {
                if from[k] < low || from[k] > high {
                    return None;
                }
                continue;
            }
            let (a, b) = ((low - from[k]) / step[k], (high - from[k]) / step[k]);
            (enter, leave) = (enter.max(a.min(b)), leave.min(a.max(b)));
        }
        (enter <= leave).then_some(enter)
    }

    /// À quelle distance du monde un rayon la touche, posée en `placed`. `door` : une porte plate se vise
    /// sur toute sa surface.
    pub fn struck(&self, placed: &Stance, eye: [f32; 3], forward: [f32; 3], reach: f32, door: bool) -> Option<f32> {
        let (from, step) = placed.bring(eye, forward);
        let entry = self.enters(from, step, 0.01).filter(|&far| far <= reach)?;
        let thin = (0..3).any(|k| (self.high[k] - self.low[k]) * placed.scale() < PLANK);
        if door && thin {
            return Some(entry);
        }
        let hits = self.triangles.iter().filter_map(|t| crossed(from, step, t)).filter(|&far| far <= reach);
        hits.min_by(f32::total_cmp)
    }
}

/// Où se trouve un objet : ce qui ramène un rayon du monde dans son repère.
#[derive(Debug, Clone, Copy)]
pub struct Stance([[f32; 4]; 4]);

impl Stance {
    pub fn from_matrix(matrix: [[f32; 4]; 4]) -> Self {
        Self(matrix)
    }

    pub fn from_placement(placed: &NifTransform) -> Self {
        let origin = placed.apply_point([0.0; 3]);
        let axis = |k: usize| {
            let tip = placed.apply_point(std::array::from_fn(|i| if i == k { 1.0 } else { 0.0 }));
            [tip[0] - origin[0], tip[1] - origin[1], tip[2] - origin[2], 0.0]
        };
        Self([axis(0), axis(1), axis(2), [origin[0], origin[1], origin[2], 1.0]])
    }

    fn squared(&self) -> f32 {
        self.0[0][..3].iter().map(|v| v * v).sum::<f32>().max(1e-12)
    }

    pub fn scale(&self) -> f32 {
        self.squared().sqrt()
    }

    pub fn apply(&self, p: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| (0..3).map(|k| self.0[k][i] * p[k]).sum::<f32>() + self.0[3][i])
    }

    /// Le rayon dans le repère de l'objet. Le pas y reste celui du monde : les distances se lisent telles
    /// quelles.
    fn bring(&self, eye: [f32; 3], forward: [f32; 3]) -> ([f32; 3], [f32; 3]) {
        let square = self.squared();
        let turn = |v: [f32; 3]| std::array::from_fn(|k| (0..3).map(|i| self.0[k][i] * v[i]).sum::<f32>() / square);
        (turn(std::array::from_fn(|i| eye[i] - self.0[3][i])), turn(forward))
    }
}

/// Möller et Trumbore, les deux faces comprises.
fn crossed(from: [f32; 3], step: [f32; 3], [a, b, c]: &[[f32; 3]; 3]) -> Option<f32> {
    let sub = |p: &[f32; 3], q: &[f32; 3]| [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
    let cross = |p: [f32; 3], q: [f32; 3]| [p[1] * q[2] - p[2] * q[1], p[2] * q[0] - p[0] * q[2], p[0] * q[1] - p[1] * q[0]];
    let dot = |p: [f32; 3], q: [f32; 3]| p[0] * q[0] + p[1] * q[1] + p[2] * q[2];
    let (one, two) = (sub(b, a), sub(c, a));
    let side = cross(step, two);
    let det = dot(one, side);
    if det.abs() < 1e-12 {
        return None;
    }
    let to = sub(&from, a);
    let u = dot(to, side) / det;
    let other = cross(to, one);
    let v = dot(step, other) / det;
    let far = dot(two, other) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && far >= 0.0).then_some(far)
}

/// Une boîte, pour les essais.
#[cfg(test)]
pub fn boxed(low: [f32; 3], high: [f32; 3]) -> Arc<Outline> {
    let corner = |i: usize| std::array::from_fn(|k| if i >> k & 1 == 1 { high[k] } else { low[k] });
    let faces = [[0, 1, 3, 2], [4, 5, 7, 6], [0, 1, 5, 4], [2, 3, 7, 6], [0, 2, 6, 4], [1, 3, 7, 5]];
    let triangles = faces.iter().flat_map(|&[a, b, c, d]| {
        [[corner(a), corner(b), corner(c)], [corner(a), corner(c), corner(d)]]
    });
    Outline::new(triangles.collect()).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_and_scaled_box_is_struck_where_it_stands() {
        let shape = boxed([-10.0, -1.0, 0.0], [10.0, 1.0, 20.0]);
        // Un quart de tour, deux fois plus grand, à cent unités.
        let stance = Stance::from_matrix([[0.0, 2.0, 0.0, 0.0], [-2.0, 0.0, 0.0, 0.0], [0.0, 0.0, 2.0, 0.0], [100.0, 0.0, 0.0, 1.0]]);
        let hit = |y: f32, z: f32| shape.struck(&stance, [0.0, y, z], [1.0, 0.0, 0.0], 150.0, false);
        assert!((hit(0.5, 10.0).unwrap() - 98.0).abs() < 1e-3);
        assert!(hit(19.0, 39.0).is_some() && hit(21.0, 10.0).is_none() && hit(0.0, 41.0).is_none());
        assert_eq!(shape.struck(&stance, [0.0, 0.0, 10.0], [1.0, 0.0, 0.0], 90.0, false), None);
    }

    #[test]
    fn a_barred_gate_opens_through_its_gaps_but_a_shelf_does_not() {
        let bar = |y: f32| [[0.0, y, 0.0], [0.0, y + 2.0, 0.0], [0.0, y, 100.0]];
        let gate = Outline::new(vec![bar(-40.0), bar(38.0)]).unwrap();
        let stance = Stance::from_placement(&NifTransform::identity());
        let through = |door| gate.struck(&stance, [-50.0, 0.0, 50.0], [1.0, 0.0, 0.0], 150.0, door);
        assert!((through(true).unwrap() - 50.0).abs() < 0.1);
        assert_eq!(through(false), None);
    }
}
