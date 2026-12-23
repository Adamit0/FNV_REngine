//! Les apparitions lointaines : ce que le jeu ne montre que vu de certains endroits (`REGN`, `RDID`).
//!
//! Une région peut nommer des références posées ailleurs : elles ne paraissent que tant que le
//! joueur se tient chez elle. Le jeu s'en sert surtout pour les lumières du Strip. Le néon du Tops
//! existe ainsi en plusieurs exemplaires, un par distance : `StripImposterClose` allume ceux qu'on
//! voit des abords de Vegas, `StripImposterJacobstown` ceux qu'on voit de la montagne. Sans cette
//! règle ils brillent tous à la fois, les uns dans les autres.
//!
//! `FalloutNV.esm` compte 18 de ces régions. Leurs contours sont des polygones, plusieurs par région.

use std::collections::HashMap;

use super::{subrecords, u32_at};

/// L'étendue d'une région, que `IsPlayerInRegion` interroge 54 fois : c'est ainsi que Cass commente les
/// endroits où on l'emmène, et que le Lucky 38 sait qu'on approche.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Territory {
    worldspace: u32,
    areas: Vec<Vec<[f32; 2]>>,
}

impl Territory {
    pub(super) fn read(body: &[u8]) -> Territory {
        let mut land = Territory::default();
        for (tag, data) in subrecords(body) {
            match tag {
                b"WNAM" if data.len() >= 4 => land.worldspace = u32_at(data, 0),
                b"RPLD" => land.areas.push(corners(data)),
                _ => {}
            }
        }
        land
    }

    /// La Mojave n'a pas de numéro parmi les lieux du moteur : elle y vaut 0.
    pub(super) fn settle(&mut self, main: u32) {
        if self.worldspace == main {
            self.worldspace = 0;
        }
    }

    pub fn holds(&self, place: u32, at: [f32; 3]) -> bool {
        self.worldspace == place && self.areas.iter().any(|area| encloses(area, [at[0], at[1]]))
    }
}

fn corners(data: &[u8]) -> Vec<[f32; 2]> {
    data.chunks_exact(8).map(|p| [0, 4].map(|at| f32::from_bits(u32_at(p, at)))).collect()
}

/// Une région, et ce qu'on voit depuis elle.
#[derive(Debug, Clone, Default, PartialEq)]
struct Lookout {
    worldspace: u32,
    areas: Vec<Vec<[f32; 2]>>,
    shown: Vec<u32>,
}

impl Lookout {
    fn holds(&self, worldspace: u32, at: [f32; 2]) -> bool {
        self.worldspace == worldspace && self.areas.iter().any(|area| encloses(area, at))
    }
}

/// Toutes ces régions, et qui dépend de laquelle.
#[derive(Debug, Default)]
pub struct Vistas {
    lookouts: Vec<Lookout>,
    by_form: HashMap<u32, Vec<usize>>,
}

impl Vistas {
    /// Lit une région, si elle montre quelque chose.
    pub(super) fn read(&mut self, body: &[u8]) {
        let mut lookout = Lookout::default();
        for (tag, data) in subrecords(body) {
            match tag {
                b"WNAM" if data.len() >= 4 => lookout.worldspace = u32_at(data, 0),
                b"RPLD" => lookout.areas.push(corners(data)),
                b"RDID" => lookout.shown.extend(data.chunks_exact(4).map(|form| u32_at(form, 0))),
                _ => {}
            }
        }
        if lookout.shown.is_empty() {
            return;
        }
        for &form in &lookout.shown {
            self.by_form.entry(form).or_default().push(self.lookouts.len());
        }
        self.lookouts.push(lookout);
    }

    /// Les références que ces régions commandent.
    pub fn forms(&self) -> impl Iterator<Item = u32> + '_ {
        self.by_form.keys().copied()
    }

    /// Les régions où se trouve ce point, par leur rang.
    pub fn around(&self, worldspace: u32, at: [f32; 3]) -> Vec<usize> {
        let at = [at[0], at[1]];
        (0..self.lookouts.len()).filter(|&i| self.lookouts[i].holds(worldspace, at)).collect()
    }

    /// Cette référence se montre-t-elle à qui se tient dans ces régions ?
    pub fn shows(&self, form: u32, around: &[usize]) -> bool {
        self.by_form.get(&form).is_none_or(|from| from.iter().any(|i| around.contains(i)))
    }

    /// Ce qui change en passant des unes aux autres.
    pub fn changed(&self, before: &[usize], after: &[usize]) -> Vec<u32> {
        self.forms().filter(|&form| self.shows(form, before) != self.shows(form, after)).collect()
    }
}

/// Le point est-il dans le polygone ? Un rayon vers l'est en croise le bord un nombre impair de fois.
fn encloses(area: &[[f32; 2]], [x, y]: [f32; 2]) -> bool {
    let mut inside = false;
    for (i, a) in area.iter().enumerate() {
        let b = area[(i + 1) % area.len()];
        if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push(body: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        body.extend_from_slice(tag);
        body.extend_from_slice(&(data.len() as u16).to_le_bytes());
        body.extend_from_slice(data);
    }

    fn region(worldspace: u32, square: [f32; 2], shown: &[u32]) -> Vec<u8> {
        let [from, to] = square;
        let corners = [from, from, to, from, to, to, from, to];
        let mut body = Vec::new();
        push(&mut body, b"WNAM", &worldspace.to_le_bytes());
        push(&mut body, b"RPLD", &corners.iter().flat_map(|c: &f32| c.to_le_bytes()).collect::<Vec<_>>());
        push(&mut body, b"RDID", &shown.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<_>>());
        body
    }

    #[test]
    fn a_far_light_shows_only_from_its_regions() {
        let mut vistas = Vistas::default();
        vistas.read(&region(1, [0., 10.], &[7, 8]));
        vistas.read(&region(1, [5., 20.], &[8]));
        vistas.read(&region(1, [0., 90.], &[]));
        let (near, both, far) =
            (vistas.around(1, [2., 2., 0.]), vistas.around(1, [7., 7., 0.]), vistas.around(1, [15., 15., 0.]));
        assert_eq!((near.len(), both.len(), far.len()), (1, 2, 1));
        assert!(vistas.around(2, [7., 7., 0.]).is_empty(), "un autre monde");
        assert!(vistas.shows(7, &near) && !vistas.shows(7, &far) && vistas.shows(8, &far));
        assert!(!vistas.shows(8, &[]) && vistas.shows(9, &[]), "le reste du décor n'en dépend pas");
        assert_eq!(vistas.changed(&near, &far), [7]);
        assert!(vistas.changed(&both, &near).is_empty());
    }

    /// Aux trois endroits où les façades de Vegas se dédoublaient.
    #[test]
    #[ignore = "lit le dossier Data de l'installation (FNV_DATA ou chemin par défaut)"]
    fn the_strip_has_one_set_of_lights_at_a_time() {
        let esm = crate::formats::esm::load(&crate::vfs::installed_data().join(crate::DEFAULT_ESM)).unwrap();
        let mojave = esm.worldspace_by_editor_id("WastelandNV").unwrap().form_id;
        assert_eq!(esm.vistas.lookouts.len(), 18);
        let lit = |at: [f32; 3]| {
            let around = esm.vistas.around(mojave, at);
            esm.vistas.forms().filter(|&form| esm.vistas.shows(form, &around)).count()
        };
        // Entre McCarran et Freeside, puis à Jacobstown, puis à Goodsprings.
        assert_eq!(lit([-10_000., 80_000., 0.]), 11);
        assert_eq!(lit([-110_000., 110_000., 0.]), 190);
        assert_eq!(lit([-67_967., 2_222., 0.]), 0);
        assert!(esm.vistas.forms().all(|form| esm.stage.is_movable(form)));
    }
}
