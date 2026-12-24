//! Ce que l'arme en vue subjective sent du corps qui la porte.
//!
//! Le jeu ne fait vivre les bras que par ses séquences, et n'a de pas que pour le pistolet et l'arme de
//! mêlée à une main : un demi-dixième de l'image, au rythme de la foulée. Un fusil reste vissé à l'écran,
//! et rien, pour aucune arme, ne suit un regard qui tourne, un saut ou un mur. Ce module l'ajoute
//! par-dessus la pose, d'un bloc, autour de la poignée :
//!
//! - l'arme **traîne** derrière un regard qui tourne et le rattrape, d'autant plus tard qu'elle est lourde ;
//! - elle suit la **foulée**, avec l'ampleur que le jeu donne au pistolet, quand il n'a rien prévu ;
//! - elle **pèse** au départ d'un saut et à la réception ;
//! - elle **s'abaisse** devant un mur au lieu de le traverser ;
//! - à l'arrêt, elle **respire**.
//!
//! Le viseur à l'œil n'en garde presque rien : la balle part au centre de l'image, et l'arme doit le dire.
//! Tout est dans le repère des bras : +X à droite, +Y devant, +Z en haut, en unités du jeu.

use super::animator::Stance;
use super::poise::{about_point, turned, Spring};
use crate::formats::nif::NifTransform;

/// La poignée, depuis l'œil : c'est autour d'elle que l'arme pivote.
const GRIP: [f32; 3] = [7.0, 20.0, -13.0];

/// Les deux pas d'un cycle, au pas puis en courant : l'allure de `mtforward` et de `mtfastforward` (85 et
/// 354 unités par seconde) par leur durée.
const STRIDE: [f32; 2] = [102.0, 283.0];
/// L'ampleur d'une foulée, de côté et en hauteur : celle de `1hpforward`, puis de `1hpfastforward`.
const STEP: [[f32; 2]; 2] = [[0.42, 0.2], [0.5, 0.42]];

/// Le retard par radian par seconde de regard, en radians, et son plafond.
const LAG: f32 = 0.016;
const MOST_LAG: f32 = 0.075;

/// Ce qui reste de tout cela le viseur à l'œil.
const SIGHTED: f32 = 0.12;

/// D'où à où une arme commence à céder devant un mur, à partir de sa longueur.
const ROOM: f32 = 22.0;

/// Ce que fait le porteur pendant cette image.
#[derive(Debug, Clone, Copy, Default)]
pub struct Bearer {
    /// Le regard, en radians, comme la caméra.
    pub yaw: f32,
    pub pitch: f32,
    /// La vitesse des pieds dans le monde.
    pub velocity: [f32; 3],
    /// Celle de sa chute ou de son saut.
    pub vertical: f32,
    pub on_ground: bool,
    pub stance: Stance,
    /// Le jeu a sa propre séquence de pas pour cette arme.
    pub stepping: bool,
    /// L'arme portée à l'œil, de 0 à 1.
    pub sighted: f32,
    /// À quelle distance de l'œil est le mur d'en face, s'il y en a un à portée.
    pub wall: Option<f32>,
    /// Elle tire, frappe ou se recharge : ce n'est pas le moment de la baisser.
    pub busy: bool,
}

/// L'état de l'arme d'une image à l'autre.
#[derive(Debug, Clone, Default)]
pub struct Handling {
    gaze: Option<[f32; 2]>,
    /// Le retard sur le regard, en lacet puis en tangage.
    lag: Spring<2>,
    /// Le décalage dû aux pas de côté, et à la hauteur.
    drift: Spring<2>,
    phase: f32,
    /// Ce qu'il y a de marche, puis de course, de 0 à 1.
    walking: f32,
    running: f32,
    /// L'immobilité, où l'on voit la respiration.
    still: f32,
    falling: f32,
    breath: f32,
    lowered: f32,
    sighted: f32,
}

/// Jusqu'où porte le bout de l'arme, devant l'œil. Zéro : rien à baisser.
pub fn length(stance: Stance) -> f32 {
    match stance {
        Stance::Pistol => 44.0,
        Stance::Rifle | Stance::RifleAutomatic | Stance::Handle | Stance::Launcher => 62.0,
        _ => 0.0,
    }
}

/// La vivacité d'une arme dans les mains.
fn pace(stance: Stance) -> f32 {
    match stance {
        Stance::Handle | Stance::Launcher => 7.0,
        Stance::Rifle | Stance::RifleAutomatic | Stance::TwoHandMelee => 9.5,
        _ => 12.0,
    }
}

impl Handling {
    pub fn step(&mut self, bearer: Bearer, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        let toward = |at: &mut f32, goal: f32, rate: f32| *at += (goal - *at) * (1.0 - (-dt * rate).exp());
        let gaze = [bearer.yaw, bearer.pitch];
        let turned = self.gaze.map_or([0.0; 2], |last| std::array::from_fn(|i| wrapped(gaze[i] - last[i]) / dt));
        self.gaze = Some(gaze);
        // Une porte, un siège, la console : le regard a sauté, il n'a pas tourné.
        let turned = if turned.iter().any(|t| t.abs() * dt > 0.8) { [0.0; 2] } else { turned };
        let pace = pace(bearer.stance);
        self.lag.pull(turned.map(|t| (-t * LAG).clamp(-MOST_LAG, MOST_LAG)), pace, 0.62, dt);

        let (sin, cos) = bearer.yaw.sin_cos();
        let right = bearer.velocity[0] * sin - bearer.velocity[1] * cos;
        let speed = bearer.velocity[0].hypot(bearer.velocity[1]).min(600.0);
        if bearer.on_ground {
            if self.falling < -120.0 {
                self.drift.speed[1] -= (-self.falling * 0.05).min(34.0);
            }
            self.falling = 0.0;
        } else {
            self.falling = bearer.vertical;
        }
        let aloft = (-self.falling * 0.003).clamp(-1.0, 1.0);
        self.drift.pull([(-right * 0.002).clamp(-0.6, 0.6), aloft], pace, 0.6, dt);

        let afoot = f32::from(bearer.on_ground && !bearer.stepping);
        toward(&mut self.walking, (speed / 85.0).min(1.0) * afoot, 7.0);
        toward(&mut self.still, 1.0 - (speed / 40.0).min(1.0), 4.0);
        toward(&mut self.running, ((speed - 150.0) / 150.0).clamp(0.0, 1.0), 5.0);
        let stride = STRIDE[0] + (STRIDE[1] - STRIDE[0]) * self.running;
        self.phase = (self.phase + speed * dt / stride).fract();
        self.breath = (self.breath + dt / 4.2).fract();

        let long = length(bearer.stance);
        let near = bearer.wall.filter(|_| long > 0.0 && !bearer.busy);
        toward(&mut self.lowered, near.map_or(0.0, |far| ((long - far) / ROOM).clamp(0.0, 1.0)), 9.0);
        self.sighted = bearer.sighted;
    }

    /// Ce qu'il faut ajouter aux bras, dont l'œil est en `eye`. `amount` règle l'ampleur ; zéro ne change rien.
    pub fn carried(&self, eye: [f32; 3], amount: f32) -> Option<NifTransform> {
        use std::f32::consts::TAU;
        if amount <= 0.0 {
            return None;
        }
        let free = 1.0 - self.sighted.clamp(0.0, 1.0);
        let amount = amount * (SIGHTED + (1.0 - SIGHTED) * free);
        let swing = (self.phase * TAU).sin();
        let bounce = (self.phase * 2.0 * TAU).cos();
        let [side, height] = std::array::from_fn(|i| STEP[0][i] + (STEP[1][i] - STEP[0][i]) * self.running);
        let rest = (self.breath * TAU).sin() * self.still;
        let step = self.walking;
        let shift = [
            step * side * swing + self.drift.at[0] - self.lag.at[0] * 9.0,
            0.0,
            step * height * bounce + self.drift.at[1] + 0.09 * rest + self.lag.at[1] * 7.0,
        ];
        let yaw = self.lag.at[0] - step * 0.005 * swing;
        let pitch = self.lag.at[1] + 0.003 * rest + step * self.running * 0.012 * bounce;
        let roll = self.drift.at[0] * 0.05 + self.lag.at[0] * 0.5;
        // Le mur, lui, n'est pas une affaire de goût : la même arme le traverserait, léger ou ample.
        let low = self.lowered * self.lowered * (3.0 - 2.0 * self.lowered) * free;
        let turn = NifTransform::combine(
            &turned([0.0, 0.0, 1.0], yaw * amount + low * 0.2),
            &NifTransform::combine(&turned([1.0, 0.0, 0.0], pitch * amount - low * 0.3), &turned([0.0, 1.0, 0.0], roll * amount)),
        );
        let mut carried = about_point(std::array::from_fn(|i| eye[i] + GRIP[i]), &turn);
        for (at, by) in carried.translation.iter_mut().zip(shift) {
            *at += by * amount;
        }
        // Contre l'épaule, et le canon vers le bas : baissée, mais encore à l'image.
        carried.translation[1] -= low * 5.0;
        Some(carried)
    }
}

/// Un écart d'angle, par le plus court.
fn wrapped(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (angle + PI).rem_euclid(TAU) - PI
}

#[cfg(test)]
mod tests {
    use super::*;

    const EYE: [f32; 3] = [0.0, -3.7, 118.0];
    const DT: f32 = 1.0 / 60.0;

    fn rifle() -> Bearer {
        Bearer { stance: Stance::Rifle, on_ground: true, ..Default::default() }
    }

    /// Où passe le bout du canon, par rapport à la pose du jeu.
    fn muzzle(hands: &Handling, amount: f32) -> [f32; 3] {
        let tip = [EYE[0] + 7.0, EYE[1] + 60.0, EYE[2] - 12.0];
        let at = hands.carried(EYE, amount).map_or(tip, |t| t.apply_point(tip));
        std::array::from_fn(|i| at[i] - tip[i])
    }

    #[test]
    fn a_quick_turn_leaves_the_barrel_behind_then_it_catches_up() {
        let mut hands = Handling::default();
        let mut bearer = rifle();
        hands.step(bearer, DT);
        for _ in 0..12 {
            // Vers la gauche.
            bearer.yaw += 3.0 * DT;
            hands.step(bearer, DT);
        }
        let behind = muzzle(&hands, 1.0)[0];
        assert!((1.0..5.0).contains(&behind), "le canon reste à droite : {behind}");
        (0..90).for_each(|_| hands.step(bearer, DT));
        assert!(muzzle(&hands, 1.0)[0].abs() < 0.1);
        // Une porte franchie n'est pas un demi-tour.
        bearer.yaw += 2.5;
        hands.step(bearer, DT);
        assert!(muzzle(&hands, 1.0)[0].abs() < 0.1);
    }

    #[test]
    fn steps_stay_small_vanish_in_the_sights_and_leave_the_pistol_to_the_game() {
        let sway = |bearer: Bearer, amount: f32| {
            let mut hands = Handling::default();
            let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
            for frame in 0..300 {
                hands.step(bearer, DT);
                if frame > 100 {
                    let at = muzzle(&hands, amount);
                    low = std::array::from_fn(|i| low[i].min(at[i]));
                    high = std::array::from_fn(|i| high[i].max(at[i]));
                }
            }
            (high[0] - low[0]).max(high[2] - low[2])
        };
        for speed in [85.0, 354.0] {
            let walking = Bearer { velocity: [speed, 0.0, 0.0], ..rifle() };
            let free = sway(walking, 1.0);
            assert!((0.35..3.0).contains(&free), "{speed} u/s : {free}");
            assert!(sway(Bearer { sighted: 1.0, ..walking }, 1.0) < free * 0.2);
            assert!(sway(Bearer { stepping: true, ..walking }, 1.0) < free * 0.3);
            assert_eq!(sway(walking, 0.0), 0.0);
        }
    }

    #[test]
    fn a_landing_dips_and_the_frame_rate_does_not_matter() {
        let dip = |dt: f32| {
            let mut hands = Handling::default();
            for vertical in [-100.0, -400.0] {
                hands.step(Bearer { on_ground: false, vertical, ..rifle() }, dt);
            }
            (0..(1.0 / dt) as usize).fold(0.0f32, |low, _| {
                hands.step(rifle(), dt);
                low.min(muzzle(&hands, 1.0)[2])
            })
        };
        let (slow, fast) = (dip(1.0 / 30.0), dip(1.0 / 144.0));
        assert!((-3.0..-0.4).contains(&fast), "{fast}");
        assert!((slow - fast).abs() < 0.35, "{slow} contre {fast}");
    }

    #[test]
    fn a_wall_lowers_the_barrel_unless_it_fires() {
        let facing = |bearer: Bearer| {
            let mut hands = Handling::default();
            (0..120).for_each(|_| hands.step(bearer, DT));
            muzzle(&hands, 1.0)
        };
        let close = Bearer { wall: Some(30.0), ..rifle() };
        assert!(facing(close)[1] < -4.0 && facing(close)[2] < -8.0, "{:?}", facing(close));
        assert!(facing(Bearer { busy: true, ..close })[2].abs() < 0.5);
        assert!(facing(Bearer { wall: Some(200.0), ..rifle() })[2].abs() < 0.5);
        assert!(facing(Bearer { stance: Stance::HandToHand, ..close })[2].abs() < 0.5);
    }
}
