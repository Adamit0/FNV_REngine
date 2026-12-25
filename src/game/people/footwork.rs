//! Les jambes d'un combattant : poursuivre par un chemin praticable, et se déplacer sans quitter son
//! adversaire des yeux.
//!
//! Une poursuite allait en ligne droite, murs compris. Elle suit maintenant le plan de marche : tout
//! droit s'il porte jusqu'au but, par un chemin sinon. Ce n'est que lorsqu'aucun chemin n'existe — les
//! geckos du puits de Goodsprings — qu'elle garde la ligne droite.

use super::{ARRIVED, Crowd, PICKUP, Person, distance, foothold};
use crate::game::navigation::Navigation;

/// Temps entre deux recherches de chemin, en secondes : celui d'une cible qui court la fait bouger
/// de cent cinquante unités, moins qu'une pièce.
const RETHINK: f32 = 0.5;
/// Et après une recherche sans résultat, la plus chère de toutes : elle a visité six mille triangles.
const DISCOURAGED: f32 = 2.0;
/// Le pas dont on sonde le plan de marche le long d'une ligne droite, en unités.
const PROBE: f32 = 24.0;

/// Ce que ses jambes ont en tête pendant un combat.
#[derive(Debug, Clone, Default)]
pub(super) struct Drive {
    /// Le point qu'il garde devant lui, s'il se déplace sans se tourner vers son but.
    facing: Option<[f32; 3]>,
    /// Le chemin qui reste, à l'envers : le prochain virage est le dernier.
    trail: Vec<[f32; 3]>,
    /// Temps avant de le rechercher.
    wait: f32,
}

impl Drive {
    pub(super) fn stop_facing(&mut self) {
        self.facing = None;
    }
}

impl Person {
    /// Un pas de combat vers `goal`.
    pub(super) fn pursue(&mut self, nav: &Navigation, goal: [f32; 3], dt: f32) {
        if let Some(face) = self.drive.facing {
            return self.sidle(nav, goal, face, dt);
        }
        self.drift = 0.0;
        let way = self.next_turn(nav, goal, dt);
        self.hunt(nav, way, self.hunt_pace, dt);
    }

    /// Le prochain virage du chemin qui mène à `goal`, ou `goal` si rien ne l'en sépare.
    fn next_turn(&mut self, nav: &Navigation, goal: [f32; 3], dt: f32) -> [f32; 3] {
        self.drive.wait -= dt;
        if self.drive.wait <= 0.0 && !nav.is_empty() {
            self.drive.wait = RETHINK;
            self.drive.trail.clear();
            // Le but peut être debout sur un meuble, que le plan de marche contourne.
            let ground = nav.locate(goal).map(|_| goal).or_else(|| foothold(nav, goal, self.yaw));
            if ground.is_none_or(|ground| {
                let end = along(nav, self.position, ground);
                distance(end, ground) > PROBE || (end[2] - ground[2]).abs() > PROBE
            }) {
                match ground.and_then(|ground| nav.route(self.position, ground)) {
                    Some(mut trail) => {
                        // Le dernier point, c'est le but : on le suit à la trace, pas là où il était.
                        trail.pop();
                        trail.reverse();
                        self.drive.trail = trail;
                    }
                    None => self.drive.wait = DISCOURAGED,
                }
            }
        }
        while self.drive.trail.last().is_some_and(|&turn| {
            distance(turn, self.position) <= ARRIVED && (turn[2] - self.position[2]).abs() <= ARRIVED
        }) {
            self.drive.trail.pop();
        }
        self.drive.trail.last().copied().unwrap_or(goal)
    }

    /// Un pas vers `goal` en gardant `face` devant soi : de côté ou à reculons. Le plan de marche fait
    /// loi, et il s'arrête à son bord.
    fn sidle(&mut self, nav: &Navigation, goal: [f32; 3], face: [f32; 3], dt: f32) {
        self.turn_to((face[0] - self.position[0]).atan2(face[1] - self.position[1]), dt);
        let to = [goal[0] - self.position[0], goal[1] - self.position[1]];
        let far = to[0].hypot(to[1]);
        let pace = self.hunt_pace * self.stride;
        if far < 1.0 || pace <= 0.0 {
            self.speed = 0.0;
            return;
        }
        let gain = pace / PICKUP;
        let wanted = pace.min((2.0 * gain * far).sqrt());
        self.speed += (wanted - self.speed).clamp(-2.0 * gain * dt, gain * dt);
        let step = (self.speed * dt).min(far) / far;
        let next = [self.position[0] + to[0] * step, self.position[1] + to[1] * step, self.position[2]];
        let from = self.ground.or_else(|| nav.locate(self.position));
        let Some((triangle, height)) = from.and_then(|from| nav.step(from, next)) else {
            self.speed = 0.0;
            return;
        };
        (self.ground, self.position) = (Some(triangle), [next[0], next[1], height]);
        // Le lacet tourne dans le sens des aiguilles d'une montre ; l'allure compte la gauche en plus.
        self.drift = (self.yaw - to[0].atan2(to[1]) + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    }
}

impl Crowd {
    /// Déplace l'habitant de cette référence vers `goal` sans qu'il quitte `face` des yeux, à cette
    /// allure. [`Crowd::hunt`] l'arrête, ou le relance droit devant lui.
    pub fn sidle(&mut self, reference: u32, goal: [f32; 3], face: [f32; 3], pace: f32) {
        if self.hunt(reference, Some(goal), pace)
            && let Some(who) = self.people.iter_mut().find(|p| p.reference == reference)
        {
            who.drive.facing = Some(face);
        }
    }
}

/// Jusqu'où le plan de marche porte de `from` vers `to`, en ligne droite.
pub fn along(nav: &Navigation, from: [f32; 3], to: [f32; 3]) -> [f32; 3] {
    let Some(mut triangle) = nav.locate(from) else { return from };
    let far = distance(from, to);
    let steps = (far / PROBE).ceil().max(1.0);
    let mut last = from;
    for n in 1..=steps as u32 {
        let t = n as f32 / steps;
        let point = [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t, last[2]];
        let Some((next, height)) = nav.step(triangle, point) else { break };
        (triangle, last) = (next, [point[0], point[1], height]);
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::{NavMesh, NavTriangle};

    /// Un couloir en équerre : on va de (0, 0) à (400, 400) en passant par (400, 0).
    fn corner() -> Navigation {
        let mut mesh = NavMesh::default();
        let mut pad = |x: f32, y: f32| {
            let base = mesh.vertices.len() as u16;
            mesh.vertices.extend([[x, y, 0.0], [x + 100.0, y, 0.0], [x + 100.0, y + 100.0, 0.0], [x, y + 100.0, 0.0]]);
            for corners in [[base, base + 1, base + 2], [base, base + 2, base + 3]] {
                mesh.triangles.push(NavTriangle { corners, neighbours: [-1; 3] });
            }
        };
        for n in 0..5 {
            pad(n as f32 * 100.0 - 50.0, -50.0);
        }
        for n in 1..5 {
            pad(350.0, n as f32 * 100.0 - 50.0);
        }
        // Le premier triangle de chaque carré touche le second par la diagonale.
        for n in (0..mesh.triangles.len()).step_by(2) {
            mesh.triangles[n].neighbours[2] = n as i16 + 1;
            mesh.triangles[n + 1].neighbours[0] = n as i16;
        }
        Navigation::build(&[&mesh])
    }

    fn fighter() -> Crowd {
        let mut who = Person::new([0.0; 3], 0.0, 1.0, 0, 1);
        who.reference = 7;
        Crowd::new(vec![who])
    }

    #[test]
    fn a_new_pursuit_after_a_stop_forgets_the_old_corner() {
        let (mut crowd, nav) = (fighter(), corner());
        crowd.hunt(7, Some([400., 380., 0.]), 200.);
        crowd.stir(&nav, [0.; 3], 12., 80., 1. / 60.);
        assert!(!crowd.people[0].drive.trail.is_empty());
        crowd.hunt(7, None, 0.);
        crowd.hunt(7, Some([120., 0., 0.]), 200.);
        crowd.stir(&nav, [0.; 3], 12., 80., 1. / 60.);
        assert!(crowd.people[0].drive.trail.is_empty());
    }


    #[test]
    fn a_chase_goes_round_the_corner() {
        let nav = corner();
        let mut crowd = fighter();
        for _ in 0..600 {
            crowd.hunt(7, Some([400.0, 380.0, 0.0]), 200.0);
            crowd.stir(&nav, [0.0; 3], 12.0, 80.0, 1.0 / 60.0);
            let [x, y, _] = crowd.people[0].position;
            assert!(y <= 60.0 || x >= 340.0, "il coupe à travers le mur : {x} {y}");
        }
        assert!(distance(crowd.people[0].position, [400.0, 380.0, 0.0]) < 2.0 * ARRIVED);
    }

    #[test]
    fn a_sidestep_keeps_facing_the_foe_and_stops_at_the_edge() {
        let nav = corner();
        let mut crowd = fighter();
        // L'adversaire est au nord ; il part vers l'est, donc vers sa droite.
        for _ in 0..30 {
            crowd.sidle(7, [300.0, 0.0, 0.0], [0.0, 5_000.0, 0.0], 200.0);
            crowd.stir(&nav, [0.0; 3], 12.0, 80.0, 1.0 / 60.0);
        }
        let who = &crowd.people[0];
        assert!(who.position[0] > 30.0 && who.yaw.abs() < 0.1);
        assert!((who.drift + std::f32::consts::FRAC_PI_2).abs() < 0.2, "{}", who.drift);
        // Au sud, le plan s'arrête à cinquante unités.
        for _ in 0..240 {
            crowd.sidle(7, [who_x(&crowd), -300.0, 0.0], [0.0, 5_000.0, 0.0], 200.0);
            crowd.stir(&nav, [0.0; 3], 12.0, 80.0, 1.0 / 60.0);
        }
        assert!(crowd.people[0].position[1] >= -50.0);
        assert_eq!(crowd.people[0].speed, 0.0);
    }

    fn who_x(crowd: &Crowd) -> f32 {
        crowd.people[0].position[0]
    }

    #[test]
    fn the_plan_says_how_far_a_straight_line_goes() {
        let nav = corner();
        let end = along(&nav, [0.0; 3], [0.0, 300.0, 0.0]);
        assert!(end[1] > 20.0 && end[1] <= 50.0, "{end:?}");
        assert_eq!(along(&nav, [0.0; 3], [200.0, 0.0, 0.0]), [200.0, 0.0, 0.0]);
    }
}
