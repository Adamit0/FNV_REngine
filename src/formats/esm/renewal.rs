//! Ce qui se renouvelle quand le joueur s'absente : trois jours (`iHoursToRespawnCell`) et le lieu se
//! refait.
//!
//! Le plugin dit qui en est, un drapeau à la fois : 158 coffres sur 2 478 se regarnissent, 1 482 habitants
//! et 586 créatures reviennent, et quarante cellules ne changent jamais, par leur zone de rencontre
//! (`ECZN`) — le Repconn, les abris 3, 11, 22 et 34. Les scripts ont `OnReset` : c'est ainsi que
//! repoussent les plantes.
//!
//! Ce qui traînait et qu'on a ramassé ne revient pas. Rien dans le plugin ne protège du retour les
//! cinquante-deux livres de compétence, les armes uniques et les boules à neige : si le reste revenait, eux
//! aussi.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::{subrecord, u32_at, u32_subrecord, EsmContents, Standing, CELL_SIZE};

/// Un lieu qui se refait d'un bloc : une pièce, ou un carré du dehors.
pub type Plot = (u32, i32, i32);

/// Le carré où se trouve un point d'un monde ouvert.
pub fn plot_at(place: u32, at: [f32; 3]) -> Plot {
    (place, (at[0] / CELL_SIZE).floor() as i32, (at[1] / CELL_SIZE).floor() as i32)
}

#[derive(Debug, Clone, Default)]
pub struct Renewal {
    /// Les personnages et les créatures qui reviennent (`ACBS`, bit 3).
    returning: HashSet<u32>,
    /// La zone de rencontre de chaque cellule ou monde, et celles qui ne se refont pas.
    zones: HashMap<u32, u32>,
    lasting: HashSet<u32>,
    /// Ce que chaque lieu refait.
    pub sites: HashMap<Plot, Vec<Site>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Site {
    Chest(u32),
    /// Quelqu'un qui revient, là où le plugin le pose.
    Resident(u32, Standing),
    /// Une chose dont le script attend `OnReset`.
    Scripted(u32),
}

impl Renewal {
    pub(super) fn read(&mut self, sig: &[u8], form: u32, body: &[u8]) {
        match sig {
            b"NPC_" | b"CREA" => {
                const RETURNS: u32 = 1 << 3;
                if subrecord(body, b"ACBS").is_some_and(|d| d.len() >= 4 && u32_at(d, 0) & RETURNS != 0) {
                    self.returning.insert(form);
                }
            }
            b"CELL" | b"WRLD" => {
                if let Some(zone) = u32_subrecord(body, b"XEZN").filter(|&zone| zone != 0) {
                    self.zones.insert(form, zone);
                }
            }
            b"ECZN" => {
                if subrecord(body, b"DATA").and_then(|d| d.get(6)).is_some_and(|flags| flags & 1 != 0) {
                    self.lasting.insert(form);
                }
            }
            _ => {}
        }
    }

    fn lasts(&self, cell: u32) -> bool {
        self.zones.get(&cell).is_some_and(|zone| self.lasting.contains(zone))
    }
}

impl EsmContents {
    /// Range chaque chose qui se renouvelle dans son lieu. À appeler quand les lieux sont rangés.
    pub(super) fn plan_renewal(&mut self, main: u32) {
        let mut renewal = std::mem::take(Arc::make_mut(&mut self.renewal));
        renewal.sites.clear();
        let waits = |script: &u32| self.scripts.get(script).is_some_and(|s| s.source.to_ascii_lowercase().contains("onreset"));
        let waiting: HashSet<u32> = self.object_scripts.iter().filter(|(_, script)| waits(script)).map(|(&base, _)| base).collect();
        // Seules ces bases ont quelque chose à renouveler. Écarter le décor
        // avant de chercher les zones et garder tous les rôles d'une même base.
        let bases: HashSet<_> = self.trade.restocking.iter().chain(&renewal.returning).chain(&waiting).copied().collect();
        let outside = self.references.iter().chain(&self.actor_refs).filter(|r| r.worldspace == main).map(|r| (0, true, r));
        let inside = self.interiors.iter().flat_map(|(&place, c)| c.references.iter().chain(&c.actors).map(move |r| (place, c.open, r)));
        for (place, open, r) in outside.chain(inside) {
            if !bases.contains(&r.base_id) || renewal.lasts(r.cell_form) || open && renewal.lasts(r.worldspace) {
                continue;
            }
            let plot = if open { plot_at(place, r.position) } else { (place, 0, 0) };
            let mut add = |site| renewal.sites.entry(plot).or_default().push(site);
            if self.trade.restocking.contains(&r.base_id) {
                add(Site::Chest(r.form_id));
            }
            if renewal.returning.contains(&r.base_id) {
                add(Site::Resident(r.form_id, Standing { place, position: r.position, yaw: r.rotation[2] }));
            }
            if waiting.contains(&r.base_id) {
                add(Site::Scripted(r.form_id));
            }
        }
        self.renewal = Arc::new(renewal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outdoor_plot_is_one_cell_wide() {
        assert_eq!(plot_at(0, [-1.0, 4096.0, 0.0]), (0, -1, 1));
    }

    #[test]
    fn renewal_keeps_each_role_in_order_and_skips_lasting_cells() {
        use crate::formats::esm::{Reference, Script, ScriptKind};

        let mut esm = EsmContents::default();
        esm.trade.restocking.insert(10);
        let renewal = Arc::make_mut(&mut esm.renewal);
        renewal.returning.insert(20);
        renewal.zones.insert(5, 6);
        renewal.lasting.insert(6);
        esm.scripts.insert(7, Script {
            editor_id: String::new(), kind: ScriptKind::Object, source: "OnReset".into(),
            variables: Vec::new(), indices: Vec::new(),
        });
        esm.object_scripts.extend([(10, 7), (30, 7)]);
        let at = |form_id, base_id, cell_form| Reference {
            form_id, base_id, worldspace: 1, cell_form, ..Default::default()
        };
        esm.references = vec![at(11, 10, 4), at(12, 10, 5), at(31, 30, 4), at(41, 40, 4)];
        esm.actor_refs.push(at(21, 20, 4));
        esm.plan_renewal(1);

        let home = Standing { place: 0, position: [0.; 3], yaw: 0. };
        assert_eq!(esm.renewal.sites.len(), 1);
        assert_eq!(esm.renewal.sites[&(0, 0, 0)], [
            Site::Chest(11), Site::Scripted(11), Site::Scripted(31), Site::Resident(21, home),
        ]);
    }

    #[test]
    #[ignore]
    fn installed_plants_chests_and_raiders_come_back_but_not_in_the_vaults() {
        let order = crate::formats::esm::load_order::LoadOrder::find(&crate::vfs::installed_data(), crate::DEFAULT_ESM, true);
        let mut esm = order.load(None).unwrap();
        let main = esm.worldspace_by_editor_id("WastelandNV").unwrap().form_id;
        esm.open_worlds(main);
        let sites = &esm.renewal.sites;
        let count = |which: fn(&Site) -> bool| sites.values().flatten().filter(|site| which(site)).count();
        let (chests, people, scripts) = (count(|s| matches!(s, Site::Chest(_))), count(|s| matches!(s, Site::Resident(..))), count(|s| matches!(s, Site::Scripted(_))));
        println!("{} lieux : {chests} coffres, {people} revenants, {scripts} scripts", sites.len());
        assert!(chests > 100 && people > 500 && scripts > 500);
        let vault = esm.interiors.iter().find(|(_, c)| c.editor_id == "Vault22a").unwrap().0;
        assert!(!sites.contains_key(&(*vault, 0, 0)));
    }
}
