//! Portée des armes de jet dans le V.A.T.S. On cherche la trajectoire basse qui
//! rejoint le membre. Un plafond peut la couper même quand on voit la cible.

use super::{EsmContents, Machine, point};

type Point = [f32; 3];

#[derive(Clone, Copy)]
pub(crate) struct Flight {
    speed: f32,
    gravity: f32,
    range: f32,
}

impl Flight {
    pub(crate) fn for_weapon(data: &EsmContents, machine: &mut Machine, form: u32, gravity: f32) -> Option<Self> {
        let weapon = data.weapons.get(&form)?;
        if weapon.anim_type != 13 {
            return None;
        }
        let p = data.projectiles.get(&weapon.projectile)?;
        let speed = machine.through_perks(point::THROW_SPEED, p.speed, form, 0);
        Some(Self { speed, gravity: p.gravity * gravity, range: p.range })
    }

    /// À la fraction u du temps de vol, ajouter h·u·(1−u) à la ligne droite.
    /// La vitesse imposée donne une équation du second degré en temps au carré.
    /// La petite racine s'écrit sans soustraire deux nombres presque égaux.
    fn lift(self, from: Point, to: Point) -> Option<f32> {
        if !self.speed.is_finite() || self.speed <= 0. || !self.gravity.is_finite() || self.gravity < 0. {
            return None;
        }
        let [x, y, z] = std::array::from_fn(|k| f64::from(to[k]) - f64::from(from[k]));
        let d2 = x * x + y * y + z * z;
        if !d2.is_finite() || d2 <= 0. || (self.range > 0. && d2 > f64::from(self.range).powi(2)) {
            return None;
        }
        let g = f64::from(self.gravity);
        let a = f64::from(self.speed).powi(2) - g * z;
        let disc = a * a - g * g * d2;
        if a <= 0. || disc < 0. {
            return None;
        }
        let h = (g * d2 / (a + disc.sqrt())) as f32;
        h.is_finite().then_some(h)
    }

    /// L'écart maximal à une corde est h/(4·n²). Viser une unité, sans dépasser
    /// 64 rayons par membre même pour une portée démesurée.
    pub(crate) fn clear(self, from: Point, to: Point, mut free: impl FnMut(Point, Point, bool) -> bool) -> bool {
        let Some(h) = self.lift(from, to) else { return false };
        let n = ((h * 0.25).sqrt().ceil() as u32).clamp(1, 64);
        let mut prev = from;
        for i in 1..=n {
            let u = i as f32 / n as f32;
            let mut at = if i == n { to } else { std::array::from_fn(|k| from[k] + (to[k] - from[k]) * u) };
            at[2] += h * u * (1. - u);
            if !free(prev, at, i == n) {
                return false;
            }
            prev = at;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const THROW: Flight = Flight { speed: 10., gravity: 10., range: 100. };

    #[test]
    fn a_velocity_perk_changes_the_throw_but_not_the_rifle() {
        use crate::formats::esm::magic::{Change, Maths, PerkRules};
        use crate::formats::esm::{Projectile, Weapon};
        let mut data = EsmContents::default();
        data.projectiles.insert(1, Projectile { speed: 10., gravity: 0.5, range: 100. });
        data.weapons.insert(2, Weapon { anim_type: 13, projectile: 1, ..Default::default() });
        data.weapons.insert(3, Weapon { anim_type: 6, projectile: 1, ..Default::default() });
        let boost = Change::Point { point: 59, how: Maths::Multiply, by: 2., conditions: Vec::new() };
        std::sync::Arc::make_mut(&mut data.magic).perks.insert(4, PerkRules {
            ranks: 1, changes: vec![(0, 0, boost)], ..Default::default()
        });
        let mut m = Machine::load(&data);
        let in_reach = |m: &mut Machine| Flight::for_weapon(&data, m, 2, 20.).unwrap().lift([0.; 3], [40., 0., 0.]);
        assert_eq!(in_reach(&mut m), None);
        m.add_perk(4);
        assert_eq!(in_reach(&mut m), Some(40.));
        assert!(Flight::for_weapon(&data, &mut m, 3, 20.).is_none());
    }

    #[test]
    fn a_throw_has_a_low_arc_and_a_height_limit() {
        let from = [0.; 3];
        // Portée à plat v²/g = 10. À six unités, l'arc bas culmine à 0,5 et l'autre à 4,5.
        assert_eq!(THROW.lift(from, [6., 0., 0.]), Some(2.));
        assert_eq!(THROW.lift(from, [0., 10., 0.]), Some(10.));
        assert_eq!(THROW.lift(from, [0., 10.1, 0.]), None);
        assert_eq!(THROW.lift(from, [0., 0., 5.]), Some(5.));
        assert_eq!(THROW.lift(from, [0., 0., 5.1]), None);
        assert!(THROW.lift(from, [11., 0., -2.]).is_some());
        let straight = Flight { gravity: 0., range: 5., ..THROW };
        assert_eq!(straight.lift(from, [3., 4., 0.]), Some(0.));
        assert_eq!(straight.lift(from, [3., 4., 1.]), None);
        assert_eq!(THROW.lift(from, from), None);
        assert_eq!(THROW.lift(from, [f32::NAN, 0., 0.]), None);
    }

    #[test]
    fn a_ceiling_can_stop_an_otherwise_clear_throw() {
        let from = [0.; 3];
        let to = [10., 0., 0.];
        let mut segments = Vec::new();
        assert!(THROW.clear(from, to, |a, b, last| {
            segments.push((a, b, last));
            true
        }));
        let top = [5., 0., 2.5];
        assert_eq!(segments, [(from, top, false), (top, to, true)]);
        assert!(!THROW.clear(from, to, |_, b, _| b[2] < 2.));
        assert!(!THROW.clear(from, [11., 0., 0.], |_, _, _| unreachable!()));
    }
}
