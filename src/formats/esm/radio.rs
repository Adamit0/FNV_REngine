//! Stations du Pip-Boy. Le TACT désigne une station, le REFR qui la diffuse donne sa
//! portée. La position du studio ne dit pas toujours où se trouve l'antenne.

use std::collections::HashMap;

use super::dialogue::{Compare, Condition, Operand, RunOn, parse_condition};
use super::{EsmContents, INITIALLY_DISABLED, f32_at, subrecords, u32_at, u32_subrecord};

const DELETED: u32 = 0x20;

#[derive(Debug, Clone)]
#[cfg_attr(test, derive(Default))]
pub struct Station {
    pub form: u32,
    pub name: String,
    pub disabled: bool,
    pub voice: u32,
    pub quests: Vec<u32>,
    area: Option<Area>,
}

#[derive(Debug, Clone)]
struct Area {
    world: u32,
    cell: u32,
    center: [f32; 3],
    radius: f32,
}

impl Station {
    pub fn reaches(&self, world: u32, here: u32, position: [f32; 3]) -> bool {
        let Some(a) = &self.area else { return true };
        // Deux intérieurs ont des coordonnées qui se superposent. Un émetteur extérieur
        // ne doit pas non plus se retrouver dans le salon du joueur par coïncidence.
        if a.world == 0 {
            if here == 0 || here != a.cell {
                return false;
            }
        } else if here != 0 || world != a.world {
            return false;
        }
        let [x, y, z] = position;
        let [cx, cy, cz] = a.center;
        let d = (x - cx).hypot(y - cy).hypot(z - cz);
        d <= a.radius
    }
}

/// Les groupes TACT, CELL et WRLD peuvent arriver dans n'importe quel ordre.
#[derive(Default)]
pub(super) struct Index {
    voices: HashMap<u32, u32>,
    quests: HashMap<u32, Vec<u32>>,
    sources: Vec<Source>,
}

struct Source {
    form: u32,
    disabled: bool,
    antenna: Option<(u32, f32)>,
}

impl Index {
    pub fn activator(&mut self, form: u32, flags: u32, body: &[u8]) {
        const STATION: u32 = 1 << 17;
        const NON_PIPBOY: u32 = 1 << 28;
        if flags & (STATION | NON_PIPBOY | DELETED) == STATION {
            self.voices.insert(form, u32_subrecord(body, b"VNAM").unwrap_or_default());
        }
    }

    // Les stations partagent le même sujet RadioHello. Les cinq quêtes de diffusion
    // du plugin désignent chacune leur émetteur par une seule condition GetIsID.
    // Un filtre plus complexe ne doit jamais être réduit à sa première condition.
    pub fn quest(&mut self, form: u32, body: &[u8]) {
        let mut filters = subrecords(body)
            .take_while(|(k, _)| !matches!(*k, b"INDX" | b"QOBJ"))
            .filter(|(k, _)| *k == b"CTDA");
        if let Some(Condition {
            function: 72, params: [base, _], run_on: RunOn::Subject,
            compare: Compare::Equal, operand: Operand::Number(1.0), or: false,
        }) = filters.next().and_then(|(_, data)| parse_condition(data))
            && filters.next().is_none()
        {
            self.quests.entry(base).or_default().push(form);
        }
    }

    pub fn source(&mut self, form: u32, flags: u32, data: &[u8]) {
        if data.len() < 16 || flags & DELETED != 0 {
            return;
        }
        let radius = f32_at(data, 0);
        let antenna = match u32_at(data, 4) {
            0 if radius.is_finite() && radius > 0.0 => {
                let origin = u32_at(data, 12);
                Some((if origin == 0 { form } else { origin }, radius))
            }
            1 => None, // Partout, même si le studio est une cellule inaccessible.
            _ => return,
        };
        self.sources.push(Source { form, disabled: flags & INITIALLY_DISABLED != 0, antenna });
    }

    pub fn finish(self, esm: &EsmContents) -> Vec<Station> {
        let mut stations = Vec::new();
        for Source { form, disabled, antenna } in self.sources {
            let Some(base) = esm.bases.get(&form) else { continue };
            let Some(&voice) = self.voices.get(base) else { continue };
            let quests = self.quests.get(base).cloned().unwrap_or_default();
            let Some(name) = esm.names.get(base) else { continue };
            // Seules trois antennes à rayon sont destinées au Pip-Boy dans le plugin de base.
            // Chercher ces références une fois évite d'indexer toutes les positions du monde.
            let area = if let Some((id, radius)) = antenna {
                let mut refs =
                    esm.references.iter().chain(esm.interiors.values().flat_map(|c| &c.references));
                let Some(r) = refs.find(|r| r.form_id == id) else { continue };
                Some(Area { world: r.worldspace, cell: r.cell_form, center: r.position, radius })
            } else {
                None
            };
            stations.push(Station { form, name: name.clone(), disabled, area, voice, quests });
        }
        stations.sort_by(|a, b| a.name.cmp(&b.name));
        stations
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unambiguous_quest_filter_binds_a_station() {
        let mut data = [0; 28];
        data[4..8].copy_from_slice(&1f32.to_le_bytes());
        data[8] = 72;
        data[12] = 7;
        let mut filter = b"CTDA\x1c\0".to_vec();
        filter.extend_from_slice(&data);
        let mut index = Index::default();
        index.quest(1, &filter);
        index.quest(2, &[filter.clone(), filter.clone()].concat());
        index.quest(3, &[b"INDX\x02\0\0\0".as_slice(), &filter].concat());
        filter[6] = 1; // OU
        index.quest(4, &filter);
        filter[6] = 0;
        filter[26] = 1; // la cible au lieu du sujet
        index.quest(5, &filter);
        assert_eq!(index.quests[&7], [1]);
    }

    #[test]
    fn a_broken_or_unplaced_antenna_is_not_worldwide() {
        let mut index = Index::default();
        let mut esm = EsmContents::default();
        index.activator(7, 1 << 17, &[]);
        esm.names.insert(7, "Signal".into());
        esm.bases.insert(1, 7);
        index.source(1, 0, &[0; 15]);
        let mut data = [0; 16];
        for radius in [f32::NAN, f32::INFINITY, -1., 0., 5000.] {
            data[..4].copy_from_slice(&radius.to_le_bytes());
            index.source(1, 0, &data);
        }
        data[4] = 1;
        index.source(1, DELETED, &data);
        assert!(index.finish(&esm).is_empty());
        let mut index = Index::default();
        index.activator(7, 1 << 17, &[]);
        index.source(1, 0, &data);
        let stations = index.finish(&esm);
        assert!(stations[0].reaches(0, 3, [0.; 3]));
        assert!(stations[0].reaches(42, 0, [500_000.; 3]));
    }
}
