//! Comment réagit quelqu'un qu'un coup vient de toucher.
//!
//! Le jeu ne fait pas sursauter à chaque balle. Presque toutes les réactions (24 branches, 145
//! conditions) exigent que le membre touché soit hors d'usage : l'homme dont le bras vient de céder
//! le ramène contre lui, celui qu'on touche au bras valide continue de tirer. Seules quelques
//! créatures réagissent sans cette condition.

use super::Machine;
use crate::formats::esm::gestures::{Gestures, flinch::HIT_LOCATION};

impl Machine {
    /// Les membres touchés depuis le dernier appel : qui, et où (`GetHitLocation`).
    pub fn take_struck(&mut self) -> Vec<(u32, u8)> {
        std::mem::take(&mut self.combat.struck)
    }

    /// Le geste que l'arbre du jeu donne à `who`, touché à cet endroit. `branches` : celles de son
    /// corps, voir [`Gestures::flinches`]. `moving` : il marche ou court.
    pub fn flinch(&mut self, gestures: &Gestures, branches: &[u32], who: u32, limb: u8, moving: bool) -> Option<u32> {
        if self.is_dead(who) || self.is_unconscious(who) {
            return None;
        }
        branches.iter().find_map(|&branch| {
            self.search_idle(gestures, branch, who, 0, &mut |_, c| match c.function {
                HIT_LOCATION => Some(f32::from(limb)),
                // IsMoving.
                25 => Some(if moving { 1.0 } else { 0.0 }),
                // GetCurrentAIProcedure : 12, il vaque. Les réactions accroupies veulent 16 ou 34, que
                // nul habitant n'a encore chez nous.
                143 => Some(12.0),
                // GetForceHitReaction : l'exécutable la connaît, mais rien dans le plugin ne dit ce
                // qui la met à un. Elle reste donc nulle.
                601 => Some(0.0),
                _ => None,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::vats::HUMANOID;

    /// Un garde du Gomorrah : sa balle au bras ne l'arrête qu'une fois le bras perdu.
    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn installed_people_only_flinch_once_the_limb_gives_way() {
        let esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        let mut m = Machine::load(&esm);
        let who = esm.forms_by_name["sunnyref"];
        let branches = esm.gestures.flinches(crate::game::animator::ACTIONS);
        let arm = esm.body_parts[&HUMANOID].iter().find(|part| part.value == 27).unwrap().clone();
        assert!((3..=4).contains(&arm.kind));
        m.wound(who, &arm, 1.0, 0, 0);
        assert_eq!(m.take_struck(), [(who, arm.kind)]);
        assert_eq!(m.flinch(&esm.gestures, &branches, who, arm.kind, false), None);
        m.wound(who, &arm, 10_000.0, 0, 0);
        let idle = m.flinch(&esm.gestures, &branches, who, arm.kind, false).unwrap();
        let path = esm.gestures.idles[&idle].path.to_ascii_lowercase();
        assert!(path.contains(r"\mt_hitarmleft"), "{path}");
        // L'autre bras va bien.
        assert_eq!(m.flinch(&esm.gestures, &branches, who, 5, false), None);
        // Où que le coup porte, les gestes de la vue subjective restent au joueur : ils ne posent que
        // sa caméra.
        for part in &esm.body_parts[&HUMANOID] {
            m.wound(who, part, 10_000.0, 0, 0);
            for idle in [false, true].into_iter().filter_map(|moving| m.flinch(&esm.gestures, &branches, who, part.kind, moving)) {
                let path = esm.gestures.idles[&idle].path.to_ascii_lowercase();
                assert!(path.contains(r"\mt_hit"), "{} : {path}", part.kind);
            }
        }
    }
}
