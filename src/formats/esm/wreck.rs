//! Ce qui se détruit (`DEST`) : les radios et les projecteurs d'hologrammes de la Sierra Madre, les
//! voitures, les générateurs, les pièges au gaz.
//!
//! Le record donne des points de vie et des paliers. Chacun se franchit à un pourcentage : il montre un
//! autre modèle, explose, continue de brûler, éteint l'objet ou le met hors d'usage. Trente scripts
//! attendent ce franchissement, dont les haut-parleurs de Dead Money, qu'il faut abattre pour passer.
//!
//! L'épave est une doublure, comme celles de `PlaceAtMe` : posée d'avance, éteinte, au même endroit.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::summon::BORN;
use super::{shuffle, subrecord, subrecords, u32_at, BaseObject, EsmContents, Reference, Standing};

/// Les dégâts ne dépassent pas ce palier d'un coup.
pub const CAPPED: u8 = 1;
/// L'objet disparaît.
pub const VANISHES: u8 = 2;
/// Il est hors d'usage : `GetDestroyed`.
pub const BROKEN: u8 = 4;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tier {
    /// Le pourcentage de vie où l'on y passe.
    pub below: f32,
    /// Le numéro que rend `GetDestructionStage`. Ce n'est pas le rang du palier : la radio du Ranger n'en
    /// a qu'un, de rang 0, et son script attend 1.
    pub number: u8,
    pub flags: u8,
    /// Ce qu'il perd ensuite de lui-même, en points par seconde.
    pub burn: f32,
    pub explosion: u32,
    pub model: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Wreck {
    pub health: f32,
    pub tiers: Vec<Tier>,
    /// Les deux coins de sa boîte (`OBND`).
    pub bounds: [[f32; 3]; 2],
}

/// Une référence qui peut être détruite.
#[derive(Debug, Clone)]
pub struct Site {
    pub place: u32,
    pub base: u32,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: f32,
    /// L'épave de chaque palier qui en montre une.
    pub hulks: Vec<(usize, u32)>,
}

pub(super) fn read(out: &mut EsmContents, form: u32, body: &[u8]) {
    let Some(header) = subrecord(body, b"DEST").filter(|d| d.len() >= 4) else { return };
    let mut wreck = Wreck { health: u32_at(header, 0) as i32 as f32, ..Wreck::default() };
    for (kind, data) in subrecords(body) {
        match kind {
            b"DSTD" if data.len() >= 20 => wreck.tiers.push(Tier {
                below: f32::from(data[0]),
                number: data[2],
                flags: data[3],
                burn: (u32_at(data, 4) as i32).max(0) as f32,
                explosion: u32_at(data, 8),
                model: String::new(),
            }),
            b"DMDL" => {
                if let Some(tier) = wreck.tiers.last_mut() {
                    tier.model = super::decode_string(data);
                }
            }
            _ => {}
        }
    }
    if let Some(box_) = subrecord(body, b"OBND").filter(|d| d.len() >= 12) {
        let corner = |at: usize| std::array::from_fn(|k| f32::from(i16::from_le_bytes([box_[at + k * 2], box_[at + k * 2 + 1]])));
        wreck.bounds = [corner(0), corner(6)];
    }
    if wreck.health > 0.0 && !wreck.tiers.is_empty() {
        Arc::make_mut(&mut out.wrecks).insert(form, wreck);
    }
}

impl EsmContents {
    /// Relève les références destructibles et pose leurs épaves. À appeler quand les lieux sont rangés.
    pub(super) fn plan_wrecks(&mut self, main: u32) {
        let wrecks = self.wrecks.clone();
        let outside = self.references.iter().filter(|r| r.worldspace == main).map(|r| (0, r));
        let inside = self.interiors.iter().flat_map(|(&place, c)| c.references.iter().map(move |r| (place, r)));
        // Peu de modèles se détruisent. Écarter le décor courant par les
        // douze derniers bits puis vérifier le numéro entier, plugin compris.
        let suffix = |base: u32| (base & 0xFFF) as usize;
        let mut possible = [false; 4096];
        for &base in wrecks.keys() {
            possible[suffix(base)] = true;
        }
        let mut found: Vec<(u32, Reference)> = outside.chain(inside)
            .filter(|(_, r)| possible[suffix(r.base_id)] && wrecks.contains_key(&r.base_id))
            .map(|(place, r)| (place, r.clone()))
            .collect();
        found.sort_unstable_by_key(|(_, r)| r.form_id);

        // Un numéro à part, le même à chaque lancement : une sauvegarde s'en souvient.
        // Les numéros existants sont déjà dans bases. Réserver aussi les
        // nouveaux modèles, qui ne sont pas eux-mêmes des références.
        let mut taken = HashSet::new();
        let mut number = |seed: u32, bases: &HashMap<u32, u32>| {
            let mut form = BORN | (shuffle(seed) & 0x00FF_FFFF);
            while form == BORN || bases.contains_key(&form) || !taken.insert(form) {
                form = BORN | (form.wrapping_add(1) & 0x00FF_FFFF);
            }
            form
        };
        let mut models: HashMap<String, u32> = HashMap::new();
        let mut sites = HashMap::new();
        let (mut dormant, mut standing) = (Vec::new(), Vec::new());
        for (place, r) in found {
            let mut hulks = Vec::new();
            for (rank, tier) in wrecks[&r.base_id].tiers.iter().enumerate().filter(|(_, t)| !t.model.is_empty()) {
                let base = *models.entry(tier.model.to_lowercase()).or_insert_with(|| {
                    let base = number(r.base_id ^ 0x00DE_5700 ^ rank as u32, &self.bases);
                    let hulk = BaseObject { kind: *b"STAT", model: tier.model.clone(), visible_when_distant: false };
                    self.base_objects.insert(base, hulk);
                    base
                });
                let form = number(r.form_id.wrapping_add(rank as u32 + 1).wrapping_mul(0x9E37_79B9), &self.bases);
                self.bases.insert(form, base);
                let hulk = Reference {
                    form_id: form, base_id: base, initially_disabled: true, linked: 0, teleport: None,
                    radius_delta: None, primitive: None, count: 1, ..r.clone()
                };
                standing.push((form, Standing { place, position: r.position, yaw: r.rotation[2] }));
                dormant.push(form);
                match place {
                    0 => self.references.push(hulk),
                    _ => self.interiors.get_mut(&place).expect("lieu d'une épave").references.push(hulk),
                }
                hulks.push((rank, form));
            }
            sites.insert(r.form_id, Site { place, base: r.base_id, position: r.position, rotation: r.rotation, scale: r.scale, hulks });
        }
        let stage = Arc::make_mut(&mut self.stage);
        stage.add_dormant(dormant.into_iter());
        stage.add_movable(sites.keys().copied());
        Arc::make_mut(&mut self.places).extend(standing);
        self.wreck_sites = Arc::new(sites);
    }
}

impl Site {
    /// Le milieu de sa boîte, dans le monde.
    pub fn heart(&self, wreck: &Wreck) -> [f32; 3] {
        let turn = crate::render::shaders::placement_rotation(self.rotation);
        let middle: [f32; 3] = std::array::from_fn(|k| (wreck.bounds[0][k] + wreck.bounds[1][k]) * 0.5 * self.scale);
        std::array::from_fn(|k| self.position[k] + (0..3).map(|j| turn[k][j] * middle[j]).sum::<f32>())
    }

    /// La distance d'un point à sa boîte, nulle au-dedans.
    pub fn distance(&self, wreck: &Wreck, at: [f32; 3]) -> f32 {
        let turn = crate::render::shaders::placement_rotation(self.rotation);
        let off: [f32; 3] = std::array::from_fn(|k| at[k] - self.position[k]);
        let gap = (0..3).map(|k| {
            let own = (0..3).map(|j| turn[j][k] * off[j]).sum::<f32>() / self.scale.max(1e-3);
            (wreck.bounds[0][k] - own).max(own - wreck.bounds[1][k]).max(0.0)
        });
        gap.map(|v| v * v).sum::<f32>().sqrt() * self.scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wreck_numbers_skip_both_existing_references_and_new_models() {
        let mut esm = EsmContents::default();
        // Le modèle et l'épave essaient d'abord le même numéro, déjà pris.
        let seed = 2u32.wrapping_mul(0x9E37_79B9);
        let base = seed ^ 0x00DE_5700;
        let taken = BORN | (shuffle(seed) & 0x00FF_FFFF);
        esm.bases.insert(taken, 42);
        let tier = Tier { model: "test.nif".into(), ..Default::default() };
        Arc::make_mut(&mut esm.wrecks).insert(base, Wreck { tiers: vec![tier], ..Default::default() });
        let at = |form_id, base_id, worldspace| Reference { form_id, base_id, worldspace, ..Default::default() };
        esm.references = vec![at(1, base, 3), at(2, base, 4), at(3, base ^ 0x1000, 3)];

        esm.plan_wrecks(3);
        assert_eq!(esm.wreck_sites.len(), 1);
        assert_eq!(esm.wreck_sites[&1].hulks, [(0, taken + 2)]);
        assert_eq!(esm.bases[&taken], 42);
        assert_eq!(esm.bases[&(taken + 2)], taken + 1);
        assert_eq!(esm.base_objects[&(taken + 1)].model, "test.nif");
    }

    #[test]
    fn a_point_is_measured_to_a_turned_box() {
        let wreck = Wreck { bounds: [[-10.0, -50.0, 0.0], [10.0, 50.0, 40.0]], ..Wreck::default() };
        let site = Site { place: 0, base: 1, position: [100.0, 0.0, 0.0], rotation: [0.0, 0.0, std::f32::consts::FRAC_PI_2], scale: 2.0, hulks: vec![] };
        assert!(site.distance(&wreck, [195.0, 0.0, 10.0]) < 0.01, "sa longueur suit le quart de tour");
        assert!((site.distance(&wreck, [100.0, 60.0, 10.0]) - 40.0).abs() < 0.01);
        assert_eq!(site.heart(&wreck), [100.0, 0.0, 40.0]);
    }

    /// Les destructibles du jeu ont chacun leur épave, au même numéro d'un lancement à l'autre.
    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn installed_wrecks_are_ready() {
        let load = || {
            let mut esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
            let main = esm.worldspace_by_editor_id("WastelandNV").unwrap().form_id;
            esm.open_worlds(main);
            esm
        };
        let esm = load();
        let hulks: usize = esm.wreck_sites.values().map(|site| site.hulks.len()).sum();
        println!("{} modèles, {} références, {hulks} épaves", esm.wrecks.len(), esm.wreck_sites.len());
        assert!(esm.wrecks.len() > 60 && hulks > 20);
        let radio = esm.forms_by_name["hvrangerradio"];
        assert_eq!((esm.wrecks[&radio].tiers.len(), esm.wrecks[&radio].tiers[0].number), (1, 1));
        let again = load();
        for (form, site) in esm.wreck_sites.iter() {
            assert_eq!(again.wreck_sites[form].hulks, site.hulks);
        }
    }
}
