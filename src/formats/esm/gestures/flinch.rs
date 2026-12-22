//! Où l'arbre des gestes range les réactions aux coups d'un corps.
//!
//! Chaque sorte de corps a les siennes, sous une branche dont les conditions demandent où le coup a
//! porté (`GetHitLocation`) : `HitReactionIdles` pour les humains, `DHitReactions` pour l'écorcheur…
//! Aucun record ne lie la branche au corps : seul le dossier des séquences les rapproche.

use super::{Compare, Condition, Gestures, Operand};

/// `GetHitLocation` : le membre touché, ou -1 si aucun coup ne vient de porter.
pub const HIT_LOCATION: u16 = 391;

/// Cette condition veut-elle qu'un coup ait porté ? Celle qui relève un homme mis à terre
/// (`KnockedDownIdles`) demande au contraire qu'aucun ne l'ait touché.
fn asks(c: &Condition) -> bool {
    c.function == HIT_LOCATION && !matches!((c.compare, &c.operand), (Compare::Equal, Operand::Number(n)) if *n == -1.0)
}

impl Gestures {
    /// Les branches où chercher comment réagit un corps dont les séquences sont dans `folder`.
    pub fn flinches(&self, folder: &str) -> Vec<u32> {
        let folder = format!("{}\\", folder.to_ascii_lowercase());
        let mut found: Vec<u32> = self
            .idles
            .iter()
            .filter(|(_, idle)| idle.path.to_ascii_lowercase().starts_with(&folder))
            .filter_map(|(&form, _)| self.flinch_root(form))
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// La plus haute branche au-dessus de ce geste qui parle encore d'un coup reçu.
    fn flinch_root(&self, form: u32) -> Option<u32> {
        let mut top = None;
        let mut at = form;
        // Dix étages : l'arbre du jeu en a six au plus, et un plugin fautif pourrait boucler.
        for _ in 0..10 {
            let Some(idle) = self.idles.get(&at) else { break };
            if idle.conditions.iter().any(asks) {
                // Les réactions de la goule luisante (`YGHitReactions`) ont une branche sans
                // condition : c'est elle qui les met en ordre.
                let bare = !idle.path.is_empty() && self.idles.contains_key(&idle.parent);
                top = Some(if bare { idle.parent } else { at });
            }
            at = idle.parent;
        }
        top
    }
}

#[cfg(test)]
mod tests {
    /// Dans les données du jeu : 24 sortes de corps ont de quoi réagir, chacun sous sa branche.
    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn installed_bodies_have_their_own_reactions() {
        let esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        let of = |folder: &str| esm.gestures.flinches(folder);
        assert_eq!(of(crate::game::animator::ACTIONS), [0x014f54]);
        assert_eq!(of(r"meshes\Creatures\NVGecko"), [0x11e740]);
        assert_eq!(of(r"meshes\Creatures\Deathclaw"), [0x093260]);
        assert!(of(r"meshes\Creatures\Rien").is_empty());
    }
}
