//! Stations du Pip-Boy. Le TACT désigne une station, le REFR qui la diffuse donne sa
//! portée. La position du studio ne dit pas toujours où se trouve l'antenne.

use std::collections::HashSet;

use super::{EsmContents, INITIALLY_DISABLED, f32_at, u32_at};

const DELETED: u32 = 0x20;

#[derive(Debug, Clone)]
pub struct Station {
    pub form: u32,
    pub name: String,
    pub disabled: bool,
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
    pipboy: HashSet<u32>,
    sources: Vec<Source>,
}

struct Source {
    form: u32,
    disabled: bool,
    antenna: Option<(u32, f32)>,
}

impl Index {
    pub fn activator(&mut self, form: u32, flags: u32) {
        const STATION: u32 = 1 << 17;
        const NON_PIPBOY: u32 = 1 << 28;
        if flags & (STATION | NON_PIPBOY | DELETED) == STATION {
            self.pipboy.insert(form);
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
            let Some(base) = esm.bases.get(&form).filter(|id| self.pipboy.contains(id)) else { continue };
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
            stations.push(Station { form, name: name.clone(), disabled, area });
        }
        stations.sort_by(|a, b| a.name.cmp(&b.name));
        stations
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_or_unplaced_antenna_is_not_worldwide() {
        let mut index = Index::default();
        let mut esm = EsmContents::default();
        index.activator(7, 1 << 17);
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
        index.activator(7, 1 << 17);
        index.source(1, 0, &data);
        let stations = index.finish(&esm);
        assert!(stations[0].reaches(0, 3, [0.; 3]));
        assert!(stations[0].reaches(42, 0, [500_000.; 3]));
    }
}
