//! Ce que le plugin dit de la musique et des ambiances : quoi, où, à quelle heure.
//!
//! New Vegas a remplacé la musique de Fallout 3 (`CELL.XCMO`, qui nomme encore des dossiers absents
//! de `Music\`) par une chaîne de trois records. Des **repères** invisibles sont posés dans le monde
//! (`REFR` portant `MMRK` : 689, dont 190 dans la Mojave), chacun avec un rayon ; il désigne un
//! **contrôleur** (`ALOC`, 93), qui propose des **jeux de pistes** (`MSET`, 143).
//!
//! L'ambiance suit une autre chaîne : la cellule nomme un **espace acoustique** (`XCAS` vers `ASPC`,
//! 145 ; 19 333 cellules du dehors et 485 pièces en ont un), qui donne un fond en boucle par moment
//! de la journée et renvoie à une **région** (`REGN`), où sont les bruits de passage, les musiques
//! de désert et les musiques de combat de l'endroit.

use std::collections::HashMap;

use super::{f32_at, f32_subrecord, i32_at, string_subrecord, subrecord, subrecords, u32_at, u32_subrecord};

/// Un repère sonore posé dans le monde.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Marker {
    pub form: u32,
    pub controller: u32,
    pub position: [f32; 3],
    /// Du quart de Boulder City (1 000 unités) à Jacobstown (14 000).
    pub radius: f32,
}

/// Un contrôleur de musique de lieu (`ALOC`).
#[derive(Debug, Clone, Default)]
pub struct Controller {
    pub editor_id: String,
    /// Heures où commencent les couches de jour et de nuit : 6 h et 23 h 54 dans les 93 records.
    pub day: f32,
    pub night: f32,
    /// Les jeux du lieu. Quand il y en a, les quatre listes suivantes ne servent pas.
    pub places: Vec<u32>,
    pub neutral: Vec<u32>,
    pub ally: Vec<u32>,
    pub friend: Vec<u32>,
    pub enemy: Vec<u32>,
    pub battles: Vec<u32>,
    /// La faction dont l'opinion choisit entre les quatre listes.
    pub faction: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SetKind {
    Battle,
    #[default]
    Location,
    Dungeon,
    Incidental,
}

/// Un jeu de pistes (`MSET`). Le sens des champs dépend de `kind` : voir les méthodes.
#[derive(Debug, Clone, Default)]
pub struct MediaSet {
    pub editor_id: String,
    pub kind: SetKind,
    /// Relatifs à `Music\`. Combat : la boucle. Souterrain : combat, exploration, menace. Lieu : de
    /// jour au bord, à mi-chemin, au cœur, puis les mêmes de nuit.
    pub files: [String; 6],
    pub decibels: [f32; 6],
    /// Lieu : jusqu'à quelle part du rayon chaque couche s'étend, en pourcents (100, 66,6 et 33,3).
    pub bounds: [f32; 6],
    /// Lieu : les couches en service, un bit chacune.
    pub enabled: u8,
    /// `DNAM`, `ENAM`, `FNAM`, `GNAM`.
    pub times: [f32; 4],
    pub intro: u32,
    pub outro: u32,
}

impl MediaSet {
    /// La couche d'un lieu à cette distance, comptée de 0 au repère à 1 au bord : la plus étroite de
    /// celles qui vont jusque-là, sinon la plus large.
    pub fn layer(&self, distance: f32, night: bool) -> Option<usize> {
        let half = if night { 3 } else { 0 };
        let on = |i: &usize| self.enabled & (1 << i) != 0 && !self.files[*i].is_empty();
        let reach = |i: &usize| self.bounds[*i] >= distance * 100.0;
        // Trois jeux n'ont de couches que d'un côté de la journée.
        let layers = |half: usize| (half..half + 3).rev().filter(on).find(reach).or_else(|| (half..half + 3).find(on));
        layers(half).or_else(|| layers(3 - half))
    }

    pub fn gain(&self, layer: usize) -> f32 {
        10f32.powf(self.decibels[layer].min(0.0) / 20.0)
    }
}

/// Un espace acoustique (`ASPC`).
#[derive(Debug, Clone, Default)]
pub struct Acoustics {
    pub editor_id: String,
    /// Aube, jour, crépuscule, nuit. Le premier sert partout où un autre manque.
    pub beds: [u32; 4],
    pub region: u32,
}

/// Un bruit de passage d'une région (`RDSD`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Passing {
    pub sound: u32,
    /// Temps clair, couvert, pluie, neige : un bit chacun.
    pub skies: u32,
    /// En dix-millièmes de pourcent. 600 000 le plus souvent, 10 000 000 pour les boucles.
    pub chance: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Region {
    pub editor_id: String,
    pub passing: Vec<Passing>,
    /// Le jeu de musiques brèves, une fois par quart d'heure (`RDSI`).
    pub incidental: u32,
    pub battles: Vec<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct Soundscape {
    /// Les repères, par pièce ou par monde.
    pub markers: HashMap<u32, Vec<Marker>>,
    pub controllers: HashMap<u32, Controller>,
    pub sets: HashMap<u32, MediaSet>,
    pub acoustics: HashMap<u32, Acoustics>,
    pub regions: HashMap<u32, Region>,
    /// L'espace acoustique de chaque pièce.
    pub rooms: HashMap<u32, u32>,
    /// Celui de chaque cellule du dehors, par monde et coordonnées.
    pub grounds: HashMap<(u32, i32, i32), u32>,
}

impl Soundscape {
    /// `world` et `room` disent où est ce qu'on lit : le monde en cours, ou zéro, et la cellule.
    pub(super) fn read(&mut self, sig: &[u8], form: u32, body: &[u8], world: u32, room: u32) {
        match sig {
            b"REFR" => {
                if subrecord(body, b"MMRK").is_none() {
                    return;
                }
                if let Some(marker) = parse_marker(form, body) {
                    self.markers.entry(if world != 0 { world } else { room }).or_default().push(marker);
                }
            }
            b"CELL" => {
                let Some(space) = u32_subrecord(body, b"XCAS").filter(|&space| space != 0) else { return };
                if world == 0 {
                    self.rooms.insert(form, space);
                } else if let Some(grid) = subrecord(body, b"XCLC").filter(|d| d.len() >= 8) {
                    self.grounds.insert((world, i32_at(grid, 0), i32_at(grid, 4)), space);
                }
            }
            b"ALOC" => {
                self.controllers.insert(form, parse_controller(body));
            }
            b"MSET" => {
                if let Some(set) = parse_set(body) {
                    self.sets.insert(form, set);
                }
            }
            b"ASPC" => {
                self.acoustics.insert(form, parse_acoustics(body));
            }
            b"REGN" => {
                let region = parse_region(body);
                if !region.passing.is_empty() || region.incidental != 0 || !region.battles.is_empty() {
                    self.regions.insert(form, region);
                }
            }
            _ => {}
        }
    }

    /// Le repère qui commande ici : le plus petit de ceux qui contiennent le point, puis le plus
    /// proche. Le camp de la RNC (2 500) tient ainsi dans Primm (16 000).
    ///
    /// `held` est celui qui commandait déjà : il ne lâche prise qu'un vingtième de rayon plus loin,
    /// sans quoi marcher sur le cercle ferait bégayer la musique.
    pub fn marker_at(&self, place: u32, at: [f32; 3], held: u32) -> Option<(Marker, f32)> {
        let inside = |marker: &&Marker| {
            let slack = if marker.form == held { 1.05 } else { 1.0 };
            marker.away(at) <= marker.radius * slack
        };
        let marker = self.markers.get(&place)?.iter().filter(inside).min_by(|a, b| {
            a.radius.total_cmp(&b.radius).then(a.away(at).total_cmp(&b.away(at)))
        })?;
        Some((*marker, (marker.away(at) / marker.radius).min(1.0)))
    }

    /// L'espace acoustique d'un point.
    pub fn acoustics_at(&self, place: u32, indoors: bool, at: [f32; 3]) -> Option<&Acoustics> {
        let cell = |v: f32| (v / super::CELL_SIZE).floor() as i32;
        let form = match indoors {
            true => self.rooms.get(&place)?,
            false => self.grounds.get(&(place, cell(at[0]), cell(at[1])))?,
        };
        self.acoustics.get(form)
    }
}

impl Marker {
    fn away(&self, at: [f32; 3]) -> f32 {
        (0..3).map(|k| (self.position[k] - at[k]).powi(2)).sum::<f32>().sqrt()
    }
}

/// Une heure rangée sur un octet : 64 vaut six heures. Le cri des insectes de nuit (183 à 49) et
/// celui des oiseaux (60 à 101) n'ont de sens que dans cette unité.
pub(super) fn hour(byte: u8) -> f32 {
    byte as f32 * 24.0 / 256.0
}

fn parse_marker(form: u32, body: &[u8]) -> Option<Marker> {
    let data = subrecord(body, b"DATA").filter(|d| d.len() >= 12)?;
    let radius = f32_subrecord(body, b"XRDS").filter(|r| r.is_finite() && *r > 0.0)?;
    Some(Marker {
        form,
        controller: u32_subrecord(body, b"CNAM").filter(|&c| c != 0)?,
        position: [f32_at(data, 0), f32_at(data, 4), f32_at(data, 8)],
        radius,
    })
}

fn parse_controller(body: &[u8]) -> Controller {
    let start = |sub: &[u8; 4], fallback: u8| hour(u32_subrecord(body, sub).map_or(fallback, |v| v.min(255) as u8));
    let mut out = Controller {
        editor_id: string_subrecord(body, b"EDID").unwrap_or_default(),
        day: start(b"NAM5", 64),
        night: start(b"NAM6", 255),
        faction: u32_subrecord(body, b"RNAM").unwrap_or(0),
        ..Default::default()
    };
    for (sub, data) in subrecords(body).filter(|(_, data)| data.len() >= 4) {
        let list = match sub {
            b"LNAM" => &mut out.places,
            b"HNAM" => &mut out.neutral,
            b"ZNAM" => &mut out.ally,
            b"XNAM" => &mut out.friend,
            b"YNAM" => &mut out.enemy,
            b"GNAM" => &mut out.battles,
            _ => continue,
        };
        list.push(u32_at(data, 0));
    }
    out
}

fn parse_set(body: &[u8]) -> Option<MediaSet> {
    let kind = match u32_subrecord(body, b"NAM1")? {
        0 => SetKind::Battle,
        1 => SetKind::Location,
        2 => SetKind::Dungeon,
        3 => SetKind::Incidental,
        _ => return None,
    };
    let number = |sub: &[u8; 4]| f32_subrecord(body, sub).filter(|v| v.is_finite()).unwrap_or(0.0);
    let form = |sub: &[u8; 4]| u32_subrecord(body, sub).unwrap_or(0);
    Some(MediaSet {
        editor_id: string_subrecord(body, b"EDID").unwrap_or_default(),
        kind,
        files: [b"NAM2", b"NAM3", b"NAM4", b"NAM5", b"NAM6", b"NAM7"]
            .map(|sub| string_subrecord(body, sub).unwrap_or_default().to_lowercase().replace('/', "\\")),
        decibels: [b"NAM8", b"NAM9", b"NAM0", b"ANAM", b"BNAM", b"CNAM"].map(number),
        bounds: [b"JNAM", b"KNAM", b"LNAM", b"MNAM", b"NNAM", b"ONAM"].map(number),
        enabled: subrecord(body, b"PNAM").and_then(|d| d.first()).copied().unwrap_or(0),
        times: [b"DNAM", b"ENAM", b"FNAM", b"GNAM"].map(|sub| number(sub).max(0.0)),
        intro: form(b"HNAM"),
        outro: form(b"INAM"),
    })
}

fn parse_acoustics(body: &[u8]) -> Acoustics {
    // Cinq `SNAM` : le cinquième, la rumeur d'une foule, est vide dans les 145 records.
    let mut beds = [0; 4];
    let found = subrecords(body).filter(|(sub, data)| *sub == b"SNAM" && data.len() >= 4);
    for (slot, (_, data)) in beds.iter_mut().zip(found) {
        *slot = u32_at(data, 0);
    }
    Acoustics {
        editor_id: string_subrecord(body, b"EDID").unwrap_or_default(),
        beds,
        region: u32_subrecord(body, b"RDAT").unwrap_or(0),
    }
}

fn parse_region(body: &[u8]) -> Region {
    let mut out = Region { editor_id: string_subrecord(body, b"EDID").unwrap_or_default(), ..Default::default() };
    for (sub, data) in subrecords(body) {
        match sub {
            b"RDSD" => out.passing.extend(data.chunks_exact(12).map(|entry| Passing {
                sound: u32_at(entry, 0),
                skies: u32_at(entry, 4),
                chance: u32_at(entry, 8),
            })),
            b"RDSI" if data.len() >= 4 => out.incidental = u32_at(data, 0),
            b"RDSB" if data.len() >= 4 => out.battles.push(u32_at(data, 0)),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(form: u32, x: f32, radius: f32) -> Marker {
        Marker { form, controller: form, position: [x, 0.0, 0.0], radius }
    }

    #[test]
    fn the_smallest_circle_commands_and_lets_go_a_little_later() {
        let mut scape = Soundscape::default();
        scape.markers.insert(1, vec![marker(10, 0.0, 16000.0), marker(11, 3000.0, 2500.0)]);
        let form = |x: f32, held| scape.marker_at(1, [x, 0.0, 0.0], held).map(|(m, _)| m.form);
        assert_eq!(form(3000.0, 0), Some(11), "le camp dans la ville");
        assert_eq!(form(0.0, 0), Some(10));
        assert_eq!(form(5600.0, 0), Some(10));
        assert_eq!(form(5600.0, 11), Some(11), "celui qui commande tient un peu plus loin");
        assert_eq!(form(17000.0, 10), None);
        assert!(scape.marker_at(2, [0.0; 3], 0).is_none(), "un autre monde");
    }

    #[test]
    fn a_layer_follows_the_distance_and_the_hour() {
        let mut set = MediaSet { enabled: 0x3f, bounds: [100.0, 66.6, 33.3, 100.0, 66.6, 33.3], ..Default::default() };
        for (i, file) in set.files.iter_mut().enumerate() {
            *file = format!("{i}.mp3");
        }
        let at = |set: &MediaSet, night| [0.9, 0.5, 0.1].map(|d| set.layer(d, night).unwrap());
        assert_eq!(at(&set, false), [0, 1, 2]);
        assert_eq!(at(&set, true), [3, 4, 5]);
        set.enabled = 0x1b;
        assert_eq!(at(&set, false), [0, 1, 1], "pas de cœur : la couche du milieu y va");
        set.enabled = 0x07;
        assert_eq!(at(&set, true), [0, 1, 2], "rien pour la nuit : celles du jour");
        set.enabled = 0;
        assert_eq!(set.layer(0.0, false), None);
    }

    #[test]
    fn an_empty_or_cut_record_is_harmless() {
        let mut scape = Soundscape::default();
        for sig in [b"REFR", b"CELL", b"ALOC", b"MSET", b"ASPC", b"REGN"] {
            scape.read(sig, 1, &[], 0, 2);
            scape.read(sig, 1, b"MMRK\x00\x00NAM1\x02\x00\x01\x00", 0, 2);
        }
        assert!(scape.markers.is_empty() && scape.sets.is_empty() && scape.regions.is_empty());
    }

    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn the_mojave_has_its_music_and_its_beds() {
        let esm = crate::formats::esm::load_order::LoadOrder::find(&crate::vfs::installed_data(), "FalloutNV.esm", true).load(None).unwrap();
        let scape = &esm.soundscape;
        let markers: usize = scape.markers.values().map(Vec::len).sum();
        println!("{markers} repères, {} contrôleurs, {} jeux, {} espaces, {} régions, {} pièces, {} cellules",
            scape.controllers.len(), scape.sets.len(), scape.acoustics.len(), scape.regions.len(),
            scape.rooms.len(), scape.grounds.len());
        assert!(markers > 650 && scape.controllers.len() >= 90 && scape.sets.len() >= 140);
        let mojave = esm.worldspace_by_editor_id("WastelandNV").unwrap().form_id;
        let name = |at| scape.marker_at(mojave, at, 0).map(|(m, _)| scape.controllers[&m.controller].editor_id.as_str());
        assert_eq!(name([-70848.0, 3429.0, 8300.0]), Some("musCtrlGoodsprings"));
        // Tout ce qu'un repère ou une région nomme existe.
        for marker in scape.markers.values().flatten() {
            let controller = &scape.controllers[&marker.controller];
            for set in controller.places.iter().chain(&controller.battles).chain(&controller.neutral) {
                assert!(scape.sets.contains_key(set), "{} : {set:08X}", controller.editor_id);
            }
        }
        let desert = scape.acoustics_at(mojave, false, [-60000.0, 20000.0, 8000.0]).unwrap();
        assert!(desert.beds.iter().all(|bed| esm.sounds.contains_key(bed)), "{desert:?}");
        let region = &scape.regions[&desert.region];
        assert!(region.passing.len() > 10 && region.battles.len() >= 4, "{region:?}");
        assert_eq!(scape.sets[&region.incidental].kind, SetKind::Incidental);
    }
}
