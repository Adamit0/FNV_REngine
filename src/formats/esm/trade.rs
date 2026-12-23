//! Ce que le plugin dit du commerce : qui vend, dans quel coffre, et quoi.
//!
//! Un marchand ne porte pas sa marchandise. Sa référence désigne un coffre (`XMRC`), posé presque
//! toujours hors de portée dans la cellule `NVVendorChestsCell` : 77 personnages en ont un, et 71 de ces
//! coffres se regarnissent (`CONT.DATA`, bit 2). Ce qu'il achète est dans son `AIDT` : un bit par famille.

use std::collections::{HashMap, HashSet};

use super::{subrecord, u32_subrecord};

/// Les familles de marchandises (`AIDT`, octets 8 à 11). Relevé de xEdit (`wbServiceFlags`).
pub mod service {
    pub const WEAPONS: u32 = 1;
    pub const ARMOR: u32 = 1 << 1;
    pub const ALCOHOL: u32 = 1 << 2;
    pub const BOOKS: u32 = 1 << 3;
    pub const FOOD: u32 = 1 << 4;
    pub const CHEMS: u32 = 1 << 5;
    pub const STIMPAKS: u32 = 1 << 6;
    pub const MISC: u32 = 1 << 10;
}

#[derive(Debug, Clone, Default)]
pub struct Trade {
    /// Le coffre de chaque marchand posé.
    pub chests: HashMap<u32, u32>,
    /// Les coffres (`CONT`) qui se regarnissent.
    pub restocking: HashSet<u32>,
    /// La famille de chaque objet.
    pub wares: HashMap<u32, u32>,
    /// Les objets de quête (bit 10 de l'en-tête) : 252 en tout, dont 179 babioles et 52 clés. Le jeu
    /// refuse qu'on s'en sépare.
    pub quest_items: HashSet<u32>,
}

impl Trade {
    pub(super) fn read(&mut self, sig: &[u8], form: u32, flags: u32, body: &[u8]) {
        const QUEST_ITEM: u32 = 0x400;
        const RESPAWNS: u8 = 2;
        let family = match sig {
            b"ACHR" | b"ACRE" => {
                if let Some(chest) = u32_subrecord(body, b"XMRC").filter(|&chest| chest != 0) {
                    self.chests.insert(form, chest);
                }
                return;
            }
            b"CONT" => {
                if subrecord(body, b"DATA").and_then(|d| d.first()).is_some_and(|bits| bits & RESPAWNS != 0) {
                    self.restocking.insert(form);
                }
                return;
            }
            // Aucun bit ne parle de munitions. Elles suivent les armes : c'est une approximation.
            b"WEAP" | b"AMMO" => service::WEAPONS,
            b"ARMO" => service::ARMOR,
            b"BOOK" => service::BOOKS,
            // La case d'équipement (`ETYP`) distingue les 189 consommables : 129 à manger ou à boire,
            // 15 alcools, 34 drogues, 6 stimulants.
            b"ALCH" => match u32_subrecord(body, b"ETYP") {
                Some(10) => service::CHEMS,
                Some(11) => service::STIMPAKS,
                Some(12) => service::FOOD,
                Some(13) => service::ALCOHOL,
                _ => service::MISC,
            },
            b"MISC" | b"KEYM" | b"IMOD" | b"CCRD" | b"CHIP" | b"CMNY" => service::MISC,
            _ => return,
        };
        self.wares.insert(form, family);
        if flags & QUEST_ITEM != 0 {
            self.quest_items.insert(form);
        }
    }

    /// Un marchand qui rend ces services achète-t-il cet objet ?
    pub fn buys(&self, services: u32, item: u32) -> bool {
        !self.quest_items.contains(&item) && self.wares.get(&item).is_some_and(|family| services & family != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
        [sig.as_slice(), &(data.len() as u16).to_le_bytes(), data].concat()
    }

    #[test]
    fn a_merchant_buys_what_his_services_name_and_never_a_quest_item() {
        let mut trade = Trade::default();
        trade.read(b"ACHR", 1, 0, &field(b"XMRC", &7u32.to_le_bytes()));
        trade.read(b"CONT", 8, 0, &field(b"DATA", &[2, 0, 0, 0, 0]));
        trade.read(b"CONT", 9, 0, &field(b"DATA", &[0, 0, 0, 0, 0]));
        trade.read(b"ALCH", 10, 0, &field(b"ETYP", &13u32.to_le_bytes()));
        trade.read(b"WEAP", 11, 0, &[]);
        trade.read(b"MISC", 12, 0x400, &[]);
        assert_eq!(trade.chests[&1], 7);
        assert!(trade.restocking.contains(&8) && !trade.restocking.contains(&9));
        // Trudy : à boire et à manger.
        let trudy = service::ALCOHOL | service::FOOD;
        assert!(trade.buys(trudy, 10) && !trade.buys(trudy, 11));
        assert!(!trade.buys(u32::MAX, 12));
    }

    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn installed_merchants_have_their_chests() {
        let esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        assert_eq!(esm.trade.chests.len(), 77);
        // Le coffre de Chet, qui se regarnit ; ses services : de tout, sauf la réparation.
        let chest = esm.trade.chests[&0x104c79];
        assert_eq!(chest, 0x104c7a);
        assert!(esm.trade.restocking.contains(&esm.stores.placed[&chest]));
        assert_eq!(esm.resolved_actor(0x104c78).unwrap().services, 1151);
        assert_eq!(esm.trade.quest_items.len(), 252);
    }
}
