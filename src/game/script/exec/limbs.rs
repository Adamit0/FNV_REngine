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
