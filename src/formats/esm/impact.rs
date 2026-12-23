//! Le bruit de ce qui frappe : une balle dans du bois, une lame sur de la tôle, une masse sur de la
//! chair.
//!
//! L'arme nomme un jeu d'impacts (`WEAP.INAM` : 237 des 261 armes), qui en désigne un par matière
//! (`IPDS`, 60), et l'impact porte son bruit (`IPCT.SNAM` : 109 des 125).

use std::collections::HashMap;

use super::{subrecord, u32_at, u32_subrecord};

/// Les matières d'un jeu d'impacts, dans l'ordre de `IPDS.DATA`. C'est aussi ce que porte le corps
/// de chaque créature (`NAM4`) : un robot est en métal creux.
pub const FLESH: usize = 6;
pub const WATER: usize = 8;
const KINDS: usize = 12;

#[derive(Debug, Clone, Default)]
pub struct Impacts {
    sets: HashMap<u32, [u32; KINDS]>,
    sounds: HashMap<u32, u32>,
    weapons: HashMap<u32, u32>,
    bodies: HashMap<u32, u8>,
}

impl Impacts {
    pub(super) fn read(&mut self, sig: &[u8], form: u32, body: &[u8]) {
        match sig {
            b"IPDS" => {
                if let Some(data) = subrecord(body, b"DATA") {
                    let mut set = [0; KINDS];
                    set.iter_mut().zip(data.chunks_exact(4)).for_each(|(slot, form)| *slot = u32_at(form, 0));
                    self.sets.insert(form, set);
                }
            }
            b"IPCT" => {
                self.sounds.insert(form, u32_subrecord(body, b"SNAM").unwrap_or(0));
            }
            b"WEAP" => {
                self.weapons.insert(form, u32_subrecord(body, b"INAM").unwrap_or(0));
            }
            b"NPC_" | b"CREA" => {
                let kind = u32_subrecord(body, b"NAM4").filter(|&kind| (kind as usize) < KINDS);
                // Une bête mord avec son propre jeu d'impacts : elle est sa propre arme.
                if let Some(set) = u32_subrecord(body, b"CNAM").filter(|_| sig == b"CREA") {
                    self.weapons.insert(form, set);
                }
                if let Some(kind) = kind.filter(|&kind| kind as usize != FLESH) {
                    self.bodies.insert(form, kind as u8);
                }
            }
            _ => {}
        }
    }

    /// Le bruit de cette arme sur cette matière, ou zéro.
    pub fn sound(&self, weapon: u32, kind: usize) -> u32 {
        let set = self.weapons.get(&weapon).and_then(|set| self.sets.get(set));
        set.and_then(|set| self.sounds.get(set.get(kind)?)).copied().unwrap_or(0)
    }

    /// De quoi est fait le corps de cet habitant, par son objet de base.
    pub fn body(&self, base: u32) -> usize {
        self.bodies.get(&base).map_or(FLESH, |&kind| kind.into())
    }
}

/// La case d'un jeu d'impacts pour une matière Havok : les deux listes ne se numérotent pas pareil.
pub fn kind_of(matter: u8) -> usize {
    match matter {
        1 => 7,
        2 | 14 | 18 => 1,
        3 => 3,
        4 => 2,
        5 | 11 | 13 | 17 => 4,
        6 | 7 => FLESH,
        8 => WATER,
        9 | 12 => 5,
        15 | 16 => 9,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn installed_weapons_sound_different_on_each_matter() {
        let esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        let name = |weapon: &str, kind| {
            let sound = esm.impacts.sound(esm.forms_by_name[weapon], kind);
            esm.sounds.get(&sound).map_or("", |s| s.file.as_str()).to_lowercase()
        };
        let kinds: Vec<String> = [0, 1, 4, 5, FLESH].map(|kind| name("weapnv9mmpistol", kind)).into();
        println!("{kinds:?}");
        assert!(kinds.iter().all(|file| !file.is_empty()));
        let mut unique = kinds.clone();
        unique.dedup();
        assert_eq!(unique.len(), kinds.len());
        let robots = esm.impacts.bodies.values().filter(|&&kind| kind == 9 || kind == 4).count();
        println!("{} corps qui ne sont pas de chair, dont {robots} de métal", esm.impacts.bodies.len());
        assert!(robots > 50);
    }
}
