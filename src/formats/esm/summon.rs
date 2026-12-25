//! Les doublures : ceux que les scripts font venir de nulle part (`PlaceAtMe`).
//!
//! Le jeu crée un légionnaire au moment où un script le demande. Ici, un corps se lit et se place avec
//! son lieu ; chaque lieu prépare donc d'avance, éteints, ceux qu'un script peut y appeler : la relève
//! du barrage Hoover, les voyous de Freeside, les charognards de Goodsprings. Le script les allume, et
//! un mort qu'on ne voit plus resservira.
//!
//! Le lieu se déduit du script. `UnTel.PlaceAtMe` le nomme ; une variable (`LinkedRef`, `Respawner`)
//! tient presque toujours la référence liée au porteur du script, ou une voisine : on prépare alors le
//! lieu de chaque porteur.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use super::{lowest_entry, shuffle, EsmContents, Reference, Standing};

/// Au moins tant de doublures là où un script en rappelle, au plus tant en tout.
const LEAST: usize = 6;
const MOST: usize = 24;
/// Le rang de plugin réservé à ce qui naît en jeu : voir `load_order`.
pub const BORN: u32 = 0xFF00_0000;

/// Les doublures d'un lieu pour un objet de base : leur FormID.
pub type Spares = HashMap<(u32, u32), Vec<u32>>;

/// Un appel relevé dans un script : le record qui le porte, qui appelle (vide : le porteur), quoi,
/// combien.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Call {
    owner: u32,
    marker: String,
    base: String,
    count: u32,
}

/// Relève les `PlaceAtMe` d'une source.
pub(super) fn note(owner: u32, source: &str, calls: &mut Vec<Call>) {
    for line in source.lines() {
        let line = line.split(';').next().unwrap_or_default().to_ascii_lowercase();
        if !line.contains("atme") {
            continue;
        }
        let line = line.replace('.', " . ");
        let words: Vec<&str> = line
            .split(|c: char| c.is_whitespace() || matches!(c, ',' | '"' | '(' | ')'))
            .filter(|word| !word.is_empty())
            .collect();
        for (rank, _) in words.iter().enumerate().filter(|(_, w)| matches!(**w, "placeatme" | "placeleveledactoratme")) {
            let Some(base) = words.get(rank + 1) else { continue };
            let marker = match rank >= 2 && words[rank - 1] == "." {
                true => words[rank - 2],
                false => "",
            };
            let count = words.get(rank + 2).and_then(|n| n.parse().ok()).unwrap_or(1).clamp(1, 16);
            calls.push(Call { owner, marker: marker.to_string(), base: base.to_string(), count });
        }
    }
}

impl EsmContents {
    /// Prépare les doublures de chaque lieu. À appeler quand les lieux sont rangés.
    pub(super) fn plan_summons(&mut self, main: u32) {
        let mut calls = std::mem::take(&mut self.calls);
        let is_actor = |form: u32| self.actors.contains_key(&form) || self.leveled_actors.contains_key(&form);
        calls.retain(|call| {
            self.forms_by_name.get(&call.base).is_some_and(|&base| {
                is_actor(base) || self.base_objects.contains_key(&base) && !self.explosions.contains_key(&base) && !self.charges.contains_key(&base)
            })
        });
        if calls.is_empty() {
            return;
        }

        // Les repères nommés, et ceux qui portent un des scripts qui appellent.
        let named: HashSet<u32> = calls.iter().filter_map(|c| self.forms_by_name.get(&c.marker)).copied().collect();
        let callers: HashSet<u32> = calls.iter().map(|c| c.owner).collect();
        let outside = self.references.iter().chain(&self.actor_refs).filter(|r| r.worldspace == main).map(|r| (0, r));
        let inside = self.interiors.iter().flat_map(|(&place, c)| c.references.iter().chain(&c.actors).map(move |r| (place, r)));
        let mut spots: HashMap<u32, (u32, Reference)> = HashMap::new();
        let mut holders: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut wanted: HashSet<u32> = HashSet::new();
        for (place, r) in outside.chain(inside) {
            let script = self.object_scripts.get(&r.base_id).filter(|script| callers.contains(script));
            if script.is_some() || named.contains(&r.form_id) {
                spots.insert(r.form_id, (place, r.clone()));
            }
            if let Some(&script) = script {
                holders.entry(script).or_default().push(r.form_id);
                wanted.insert(r.linked);
            }
        }
        for (&form, at) in self.places.iter().filter(|(form, _)| wanted.contains(form)) {
            // La référence liée d'un porteur : elle donne la place, son porteur le reste.
            let world = match at.place {
                0 => main,
                place if self.interiors.get(&place).is_some_and(|c| c.open) => place,
                _ => 0,
            };
            spots.entry(form).or_insert_with(|| (at.place, Reference {
                form_id: form, position: at.position, rotation: [0.0, 0.0, at.yaw], scale: 1.0,
                worldspace: world, cell_form: at.place, count: 1, ..Reference::default()
            }));
        }
        holders.values_mut().for_each(|list| list.sort_unstable());

        // Qui appelle quoi, et d'où. Une doublure peut porter un script qui en appelle une autre : trois
        // passages suffisent à la relève du barrage.
        let mut needs: BTreeMap<(u32, u32), Vec<(u32, u32, bool)>> = BTreeMap::new();
        let mut seen: HashSet<(usize, u32)> = HashSet::new();
        for _ in 0..3 {
            let mut heirs: Vec<(u32, u32)> = Vec::new();
            for (rank, call) in calls.iter().enumerate() {
                let base = self.forms_by_name[&call.base];
                let known = self.forms_by_name.get(&call.marker).filter(|form| spots.contains_key(form));
                let markers = match known {
                    Some(&form) => vec![form],
                    None => {
                        let around = holders.get(&call.owner).into_iter().flatten();
                        around.map(|form| {
                            let linked = spots[form].1.linked;
                            if !call.marker.is_empty() && spots.contains_key(&linked) { linked } else { *form }
                        }).collect()
                    }
                };
                for marker in markers {
                    if !seen.insert((rank, marker)) {
                        continue;
                    }
                    let place = spots[&marker].0;
                    needs.entry((place, base)).or_default().push((marker, call.count, known.is_none()));
                    if let Some(script) = self.object_scripts.get(&base).filter(|script| callers.contains(script)) {
                        heirs.push((*script, marker));
                    }
                }
            }
            if heirs.is_empty() {
                break;
            }
            for (script, marker) in heirs {
                let list = holders.entry(script).or_default();
                if !list.contains(&marker) {
                    list.push(marker);
                }
            }
        }

        let mut spares = Spares::new();
        let mut taken: HashSet<u32> = HashSet::new();
        let mut dormant = Vec::new();
        for ((place, base), sites) in needs {
            let actor = self.actors.contains_key(&base) || self.leveled_actors.contains_key(&base);
            let mut posts: Vec<(u32, u32)> = Vec::new();
            for &(marker, count, _) in &sites {
                match actor {
                    true => posts.extend((0..count).map(|_| (marker, 1))),
                    // Une pile de munitions est un seul objet, qui en vaut six.
                    false if posts.iter().all(|&(other, _)| other != marker) => posts.push((marker, count)),
                    false => {}
                }
            }
            if actor && sites.iter().any(|&(.., relayed)| relayed) {
                posts = (0..posts.len().max(LEAST)).map(|n| posts[n % posts.len()]).collect();
            }
            posts.truncate(MOST);
            let mut forms = Vec::with_capacity(posts.len());
            for (n, (marker, count)) in posts.into_iter().enumerate() {
                let seed = shuffle(place ^ shuffle(base) ^ (n as u32).wrapping_mul(0x9E37_79B9));
                let mut form = BORN | (seed & 0x00FF_FFFF);
                while form == BORN || !taken.insert(form) {
                    form = BORN | (form.wrapping_add(1) & 0x00FF_FFFF);
                }
                let Some(real) = self.drawn_actor(base, form) else { continue };
                let spare = Reference {
                    form_id: form,
                    base_id: real,
                    scale: 1.0,
                    initially_disabled: true,
                    linked: 0,
                    teleport: None,
                    radius_delta: None,
                    primitive: None,
                    count: count as i32,
                    ..spots[&marker].1.clone()
                };
                self.bases.insert(form, real);
                dormant.push((form, Standing { place, position: spare.position, yaw: spare.rotation[2] }));
                match (actor, place) {
                    (true, 0) => self.actor_refs.push(spare),
                    (false, 0) => self.references.push(spare),
                    (true, _) => self.interiors.get_mut(&place).expect("lieu d'un repère").actors.push(spare),
                    (false, _) => self.interiors.get_mut(&place).expect("lieu d'un repère").references.push(spare),
                }
                if actor {
                    self.disabled_actors.push(form);
                }
                forms.push(form);
            }
            spares.insert((place, base), forms);
        }
        Arc::make_mut(&mut self.stage).add_dormant(dormant.iter().map(|(form, _)| *form));
        Arc::make_mut(&mut self.places).extend(dormant);
        self.spares = Arc::new(spares);
    }

    /// Ce qu'une liste de niveau donne à cette doublure ; un objet simple se donne lui-même.
    fn drawn_actor(&self, base: u32, form: u32) -> Option<u32> {
        let mut drawn = base;
        for depth in 0..8 {
            let Some(entries) = self.leveled_actors.get(&drawn) else { return Some(drawn) };
            drawn = lowest_entry(entries, shuffle(form ^ depth))?;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calls_of_a_script_are_read_whoever_makes_them() {
        let mut calls = Vec::new();
        note(7, "set Trooper to (LinkedRef.PlaceAtMe VHDTrooper) ; X.PlaceAtMe Y\nPlaceAtMe Nymph 3, 1 0\nif x\nM1.placeleveledactoratme Lvl 2", &mut calls);
        let call = |marker: &str, base: &str, count| Call { owner: 7, marker: marker.into(), base: base.into(), count };
        assert_eq!(calls, [call("linkedref", "vhdtrooper", 1), call("", "nymph", 3), call("m1", "lvl", 2)]);
    }

    /// Les scènes du jeu qui font venir du monde ont de qui puiser, au même nom d'un lancement à l'autre.
    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn installed_battles_find_their_understudies() {
        let load = || {
            let mut esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
            let main = esm.worldspace_by_editor_id("WastelandNV").unwrap().form_id;
            esm.open_worlds(main);
            esm
        };
        let esm = load();
        let total: usize = esm.spares.values().map(Vec::len).sum();
        println!("{total} doublures, {} lieux", esm.spares.keys().map(|k| k.0).collect::<HashSet<_>>().len());
        for ((place, base), forms) in esm.spares.iter() {
            let label = esm.forms_by_name.iter().find(|(_, form)| *form == base).map_or("?", |(name, _)| name);
            println!("  {place:08X} {label} ×{}", forms.len());
        }
        for name in [
            "HVEvilBenefitPaladinAttacker", "VFSFreesideThugRandom", "VHDLegionPowerPlant04Legionary", "VHDLegionPowerPlant03Trooper",
            "VHDIntakeTowerLegionary", "vHDLVLCLLegionary", "VSpawnScavTier0Raven", "VHDLegionWestDamRanger04",
        ] {
            let base = esm.forms_by_name[&name.to_lowercase()];
            // Écrit pour le barrage, puis jamais posé.
            if name == "VHDLegionWestDamRanger04" && !esm.bases.values().any(|&b| b == base) {
                continue;
            }
            assert!(esm.spares.keys().any(|key| key.1 == base), "{name} n'a pas de doublure");
        }
        assert!((60..900).contains(&total), "{total}");
        for form in esm.spares.values().flatten() {
            assert!(esm.stage.is_dormant(*form) && form >> 24 == 0xFF && esm.bases.contains_key(form));
        }
        assert_eq!(*esm.spares, *load().spares);
    }
}
