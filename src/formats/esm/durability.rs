//! Ce qui s'use : la solidité des armes et des tenues, avec quoi on les répare, et l'état où on les trouve.

use std::collections::HashMap;

use super::{f32_subrecord, f32_at, subrecord, subrecords, u32_at, u32_subrecord};

#[derive(Debug, Clone, Default)]
pub struct Durability {
    /// Les points de solidité d'une arme (`WEAP`) ou d'une tenue (`ARMO`) : `DATA`+4. 150 pour le pistolet
    /// 9 mm, 1200 pour la minigun. Les cinq armes à zéro ne s'usent pas.
    pub health: HashMap<u32, f32>,
    /// La liste de ce qui peut la réparer (`REPL`), en plus de sa pareille.
    pub mends: HashMap<u32, u32>,
    /// Les états où le plugin met un objet dans une liste, un coffre ou un sac (`COED`+8).
    pub states: HashMap<u32, Vec<f32>>,
    /// Les points de solidité d'un objet posé dans le monde (`XHLP`).
    pub placed: HashMap<u32, f32>,
}

impl Durability {
    pub(super) fn read(&mut self, sig: &[u8], form: u32, body: &[u8]) {
        match sig {
            b"WEAP" | b"ARMO" => {
                let health = subrecord(body, b"DATA").filter(|d| d.len() >= 8).map_or(0, |d| u32_at(d, 4) as i32);
                if health > 0 {
                    self.health.insert(form, health as f32);
                }
                if let Some(list) = u32_subrecord(body, b"REPL") {
                    self.mends.insert(form, list);
                }
            }
            // `COED` suit l'entrée qu'il précise.
            b"LVLI" | b"NPC_" | b"CREA" | b"CONT" => {
                let mut item = 0;
                for (sig, data) in subrecords(body) {
                    match sig {
                        b"LVLO" if data.len() >= 8 => item = u32_at(data, 4),
                        b"CNTO" if data.len() >= 4 => item = u32_at(data, 0),
                        b"COED" if data.len() >= 12 && item != 0 => {
                            let state = f32_at(data, 8);
                            if state > 0.0 && state <= 1.0 {
                                self.states.entry(item).or_default().push(state);
                            }
                        }
                        _ => {}
                    }
                }
            }
            b"REFR" => {
                if let Some(health) = f32_subrecord(body, b"XHLP").filter(|h| *h > 0.0) {
                    self.placed.insert(form, health);
                }
            }
            _ => {}
        }
    }

    /// L'état d'un objet trouvé chez `holder`, toujours le même pour ce porteur. Ce que le plugin ne précise
    /// nulle part est neuf.
    ///
    /// Le butin retient des objets et des nombres, pas l'entrée de liste dont chacun sort : l'état se tire
    /// donc parmi tous ceux que le plugin donne à cet objet, et non parmi ceux de cette liste-là.
    pub fn found(&self, holder: u32, item: u32, rank: u32) -> f32 {
        let Some(states) = self.states.get(&item).filter(|_| self.health.contains_key(&item)) else { return 1.0 };
        let mixed = (holder ^ item.rotate_left(11) ^ rank.wrapping_mul(0x9E37_79B9)).wrapping_mul(0x85EB_CA6B);
        states[(mixed >> 8) as usize % states.len()]
    }

    /// L'état d'une chose posée dans le monde, d'après ses points de solidité.
    pub fn lying(&self, reference: u32, item: u32) -> f32 {
        match (self.placed.get(&reference), self.health.get(&item)) {
            (Some(left), Some(whole)) => (left / whole).clamp(0.01, 1.0),
            _ => 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_found_item_has_one_of_the_states_the_plugin_gives_it() {
        let mut wear = Durability::default();
        wear.health.insert(5, 150.0);
        assert_eq!(wear.found(1, 5, 0), 1.0);
        wear.states.insert(5, vec![0.3, 0.5]);
        assert_eq!(wear.found(1, 5, 0), wear.found(1, 5, 0));
        let seen: Vec<f32> = (0..40).map(|holder| wear.found(holder, 5, 0)).collect();
        assert!(seen.contains(&0.3) && seen.contains(&0.5));
        wear.placed.insert(9, 75.0);
        assert_eq!((wear.lying(9, 5), wear.lying(8, 5)), (0.5, 1.0));
    }

    /// Relevé dans le plugin.
    #[test]
    #[ignore]
    fn the_9mm_pistol_lasts_as_long_as_in_the_game() {
        let esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        let wear = &esm.durability;
        // 150 points, un cinquième par balle : 750 tirs.
        assert_eq!(wear.health[&esm.forms_by_name["weapnv9mmpistol"]], 150.0);
        assert_eq!(esm.setting("fDamageToWeaponValue", 0.0), 0.2);
        assert!(wear.mends.len() > 400 && wear.states.len() > 100, "{} {}", wear.mends.len(), wear.states.len());
        assert!(wear.mends.values().filter(|list| esm.form_lists.contains_key(list)).count() > 400);
        assert!(wear.placed.len() > 500);
    }
}
