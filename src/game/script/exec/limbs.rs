//! L'état des membres est un pourcentage, indépendant des PV et de la fatigue.
//! GenericScript assimile une tête à zéro à une commotion. Une partie ancienne,
//! ou un acteur sans blessure, doit donc commencer à 100 sur chaque membre.

use super::{Machine, PlayerState, slumber::Change};
use std::ops::RangeInclusive;

/// Tête, tronc, bras gauche et droit, jambes gauche et droite, cerveau.
pub(super) const LIMBS: RangeInclusive<u32> = 25..=31;

impl PlayerState {
    pub fn limb(&self, code: u32) -> f32 {
        self.values.get(&code).copied().unwrap_or(100.).clamp(0., 100.)
    }
}

impl Machine {
    /// La base est l'intégrité d'un membre sain. Une blessure ne la diminue pas.
    pub fn limb(&self, who: u32, code: u32) -> f32 {
        if !LIMBS.contains(&code) {
            return 100.;
        }
        if who == self.player_form {
            self.player.limb(code)
        } else {
            self.combat.limbs.get(&who).map_or(100., |parts| parts[(code - 25) as usize].clamp(0., 100.))
        }
    }

    pub(super) fn change_limb(&mut self, who: u32, code: u32, change: Change) {
        if !LIMBS.contains(&code) || self.is_dead(who) || (who != self.player_form && self.facts_of(who).is_none()) {
            return;
        }
        let current = self.limb(who, code);
        let next = match change {
            Change::Set(v) | Change::Force(v) => v,
            Change::Add(by) | Change::Heal(by) => current + by,
        };
        if !next.is_finite() {
            return;
        }
        let next = next.clamp(0., 100.);
        if next == current {
            return;
        }
        if who == self.player_form {
            if next == 100. {
                self.player.values.remove(&code);
            } else {
                self.player.values.insert(code, next);
            }
        } else {
            let parts = self.combat.limbs.entry(who).or_insert([100.; 7]);
            parts[(code - 25) as usize] = next;
            if *parts == [100.; 7] {
                self.combat.limbs.remove(&who);
            }
        }
    }

    /// Le jeu donne un seul facteur par état, jamais le produit des deux.
    /// Une jambe blessée mais encore valide ne ralentit pas la marche.
    pub fn stride_factor(&self, who: u32) -> f32 {
        let (key, fallback) = match (self.limb(who, 29) == 0., self.limb(who, 30) == 0.) {
            (false, false) => return 1.,
            (true, true) => ("fmovetwocrippledlegsspeedmult", 0.75),
            _ => ("fmoveonecrippledlegspeedmult", 0.85),
        };
        self.settings.get(key).copied().filter(|n| n.is_finite() && *n >= 0.).unwrap_or(fallback)
    }

    pub(super) fn mend_limbs(&mut self, who: u32) {
        if who == self.player_form {
            for code in LIMBS {
                self.player.values.remove(&code);
            }
        } else {
            self.combat.limbs.remove(&who);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::EsmContents;

    #[test]
    fn legs_only_slow_at_zero_and_use_the_games_settings() {
        let mut esm = EsmContents::default();
        esm.settings.insert("fmoveonecrippledlegspeedmult".into(), 0.7);
        esm.settings.insert("fmovetwocrippledlegsspeedmult".into(), 0.4);
        let mut m = Machine::load(&esm);
        let p = m.player_form();
        for (left, right, gain) in [
            (100., 1., 1.), (0., 5., 0.7), (10., 0., 0.7), (0., 0., 0.4), (100., 100., 1.),
        ] {
            m.change_limb(p, 29, Change::Set(left));
            m.change_limb(p, 30, Change::Set(right));
            assert_eq!(m.stride_factor(p), gain);
            assert_eq!(m.stride_factor(0xdef), 1.);
        }
    }
}
