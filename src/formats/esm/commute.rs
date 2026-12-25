//! Les trajets : qui passe sa journée en plusieurs lieux, et par quelles portes on va de l'un à l'autre.
//!
//! Un paquet d'IA nomme l'endroit où il se joue, qui n'est pas toujours celui où l'habitant est posé :
//! Jeannie May tient l'accueil du motel et dort dans sa maison, Ruby Nash passe la soirée chez elle et la
//! journée au casino. Le plugin de base en compte 716, pour 851 couples d'habitant et de lieu. Rien n'y
//! décrit le trajet : le jeu le déduit des portes, et nous aussi.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use super::{EsmContents, Place, Reference, Standing, package};

/// Quelqu'un que ses paquets mènent hors de chez lui.
#[derive(Debug, Clone)]
pub struct Commuter {
    pub form: u32,
    pub home: Standing,
    /// Tous ses paquets, du plus pressant au moins, et où chacun l'attend. `None` : là où il se trouve.
    pub jobs: Vec<(u32, Option<Standing>)>,
}

impl Commuter {
    /// Est-ce l'un des lieux de sa vie ordinaire ? Ailleurs, c'est qu'un script l'y a mis.
    pub fn frequents(&self, place: u32) -> bool {
        self.home.place == place || self.jobs.iter().flat_map(|(_, at)| at).any(|at| at.place == place)
    }
}

/// Une porte franchissable, dans un seul sens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Passage {
    pub door: u32,
    /// La porte d'en face.
    pub twin: u32,
    /// Où l'on se tient pour la franchir.
    pub from: Standing,
    /// Où l'on ressort.
    pub to: Standing,
}

/// Le paquet se joue quelque part, et l'on s'y rend. Les autres suivent quelqu'un, fuient ou tirent.
fn settles(kind: u8) -> bool {
    matches!(
        kind,
        package::FIND | package::EAT | package::SLEEP | package::WANDER | package::TRAVEL | package::USE_ITEM_AT
            | package::SANDBOX | package::PATROL | package::GUARD | package::DIALOGUE
    )
}

fn flat(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl EsmContents {
    /// Relève les portes et les trajets. `main` est le monde de la Mojave, le lieu 0.
    pub(crate) fn plan_commutes(&mut self, main: u32) {
        let outside = |list: &'_ [Reference]| -> Vec<(u32, Reference)> {
            list.iter().filter(|r| r.worldspace == main).map(|r| (0, r.clone())).collect()
        };
        let mut placed: HashMap<u32, Standing> = HashMap::new();
        let mut doors: Vec<(u32, Reference)> = Vec::new();
        let mut people: Vec<(u32, Reference)> = outside(&self.actor_refs);
        let standing = |place: u32, r: &Reference| Standing { place, position: r.position, yaw: r.rotation[2] };
        let mut note = |place: u32, r: &Reference| {
            placed.insert(r.form_id, standing(place, r));
            if r.teleport.is_some() && !r.initially_disabled {
                doors.push((place, r.clone()));
            }
        };
        self.references.iter().filter(|r| r.worldspace == main).for_each(|r| note(0, r));
        for (&place, room) in &self.interiors {
            room.references.iter().for_each(|r| note(place, r));
            people.extend(room.actors.iter().map(|r| (place, r.clone())));
        }
        for (place, r) in &people {
            placed.insert(r.form_id, standing(*place, r));
        }

        // Le seuil devant une porte est là où sa jumelle fait ressortir : le jeu y pose le joueur, il est
        // dégagé, alors que la porte elle-même est prise dans le mur, hors du plan de marche.
        let landings: HashMap<u32, Standing> = doors
            .iter()
            .filter_map(|(_, r)| {
                let way = r.teleport?;
                let place = placed.get(&way.door)?.place;
                Some((way.door, Standing { place, position: way.position, yaw: way.rotation[2] }))
            })
            .collect();
        let mut passages: Vec<Passage> = doors
            .iter()
            .filter_map(|(place, r)| {
                let way = r.teleport?;
                let to = Standing { place: placed.get(&way.door)?.place, position: way.position, yaw: way.rotation[2] };
                let from = landings.get(&r.form_id).copied().unwrap_or(standing(*place, r));
                (from.place == *place && to.place != *place).then_some(Passage { door: r.form_id, twin: way.door, from, to })
            })
            .collect();
        passages.sort_by_key(|p| p.door);
        self.passages = passages;

        let mut commuters = Vec::new();
        for (place, r) in &people {
            let Some(actor) = self.actors.get(&r.base_id) else { continue };
            let inherited = if actor.template == 0 { None } else { self.resolved_actor(r.base_id) };
            let packages = &inherited.as_ref().unwrap_or(actor).packages;
            let home = standing(*place, r);
            let jobs: Vec<(u32, Option<Standing>)> = packages
                .iter()
                .filter_map(|id| {
                    let pack = self.packages.get(id)?;
                    let at = match pack.place {
                        _ if !settles(pack.kind) => None,
                        Place::Reference(target) => placed.get(&target).copied(),
                        Place::Linked => placed.get(&r.linked).copied(),
                        // Patrouiller, c'est suivre son lien, quel que soit le lieu écrit.
                        Place::Mark => Some(home),
                        Place::Cell(cell) if cell == *place => Some(home),
                        // Quelque part dans une pièce : on y commence là où l'on y entre.
                        Place::Cell(cell) => self.way_in(home, cell),
                        Place::Current | Place::Nearest(_) | Place::Anywhere => None,
                    };
                    Some((*id, at))
                })
                .collect();
            if jobs.iter().flat_map(|(_, at)| at).any(|at| at.place != *place) {
                commuters.push(Commuter { form: r.form_id, home, jobs });
            }
        }
        commuters.sort_by_key(|c| c.form);
        self.commuters = commuters;
    }

    /// Une chose posée, et le lieu où elle est : 0 pour le dehors.
    pub fn fixture_ref(&self, form: u32) -> Option<(u32, &Reference)> {
        let inside = self.interiors.iter().find_map(|(&cell, room)| {
            room.references.iter().find(|r| r.form_id == form).map(|r| (cell, r))
        });
        inside.or_else(|| self.references.iter().find(|r| r.form_id == form).map(|r| (0, r)))
    }

    /// Où le plugin a posé ce personnage.
    pub fn actor_ref(&self, form: u32) -> Option<&Reference> {
        let inside = self.interiors.values().flat_map(|room| &room.actors);
        self.actor_refs.iter().chain(inside).find(|r| r.form_id == form)
    }

    /// Par où l'on entre dans ce lieu quand on vient de `home`.
    fn way_in(&self, home: Standing, place: u32) -> Option<Standing> {
        // Toutes les pièces ne se rejoignent pas : `FreesideNPCDump` n'a pas de porte, et ses dix Kings
        // vivent à l'école. À défaut de chemin, la première porte venue.
        self.route(home, place, None)
            .and_then(|legs| legs.last().map(|leg| leg.to))
            .or_else(|| self.passages.iter().find(|p| p.to.place == place).map(|p| p.to))
    }

    /// Les portes à franchir pour aller de `from` jusqu'à ce lieu, au plus court. `goal` départage les
    /// entrées d'un même lieu par ce qui reste à marcher.
    pub fn route(&self, from: Standing, place: u32, goal: Option<[f32; 3]>) -> Option<Vec<Passage>> {
        if from.place == place {
            return Some(Vec::new());
        }
        // En unités entières : l'ordre d'un tas ne se fait pas sur des flottants.
        let cost = |a, b| flat(a, b) as u64;
        // La boussole refait ce calcul en pleine partie : relire toutes les portes à chaque pièce coûterait.
        let mut exits: HashMap<u32, Vec<usize>> = HashMap::new();
        for (rank, way) in self.passages.iter().enumerate() {
            exits.entry(way.from.place).or_default().push(rank);
        }
        let exits = |place: u32| exits.get(&place).into_iter().flatten().map(|&rank| (rank, &self.passages[rank]));
        let mut best: HashMap<usize, (u64, Option<usize>)> = HashMap::new();
        let mut queue = BinaryHeap::new();
        for (rank, way) in exits(from.place) {
            let spent = cost(from.position, way.from.position);
            best.insert(rank, (spent, None));
            queue.push(Reverse((spent, rank, false)));
        }
        let mut end = None;
        while let Some(Reverse((spent, rank, last))) = queue.pop() {
            if last {
                end = Some(rank);
                break;
            }
            if best[&rank].0 < spent {
                continue;
            }
            let here = self.passages[rank].to;
            if here.place == place {
                queue.push(Reverse((spent + goal.map_or(0, |goal| cost(here.position, goal)), rank, true)));
                continue;
            }
            for (next, way) in exits(here.place) {
                let total = spent + cost(here.position, way.from.position);
                if best.get(&next).is_none_or(|&(known, _)| total < known) {
                    best.insert(next, (total, Some(rank)));
                    queue.push(Reverse((total, next, false)));
                }
            }
        }
        let mut legs = Vec::new();
        while let Some(rank) = end {
            legs.push(self.passages[rank]);
            end = best[&rank].1;
        }
        legs.reverse();
        (!legs.is_empty()).then_some(legs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::{Actor, Interior, Package, Teleport};

    const MAIN: u32 = 1;

    fn at(place: u32, x: f32) -> Standing {
        Standing { place, position: [x, 0.0, 0.0], yaw: 0.0 }
    }

    /// La rue (0), un hall (10) qui y donne par deux portes, et une chambre (11) derrière le hall.
    fn town() -> EsmContents {
        let mut esm = EsmContents::default();
        let mut rooms = [(10, Interior::default()), (11, Interior::default())];
        let door = |form_id, x: f32, twin, landing: f32, worldspace| Reference {
            form_id,
            worldspace,
            position: [x, 50.0, 0.0],
            teleport: Some(Teleport { door: twin, position: [landing, 0.0, 0.0], rotation: [0.0; 3] }),
            ..Default::default()
        };
        esm.references = vec![door(100, 0.0, 200, 10.0, MAIN), door(101, 5000.0, 201, 900.0, MAIN)];
        rooms[0].1.references =
            vec![door(200, 0.0, 100, 5.0, 0), door(201, 900.0, 101, 5005.0, 0), door(202, 500.0, 300, 20.0, 0)];
        rooms[1].1.references = vec![door(300, 0.0, 202, 510.0, 0)];
        esm.interiors.extend(rooms);
        esm
    }

    #[test]
    fn a_way_goes_through_the_doors_and_stops_at_their_thresholds() {
        let mut esm = town();
        esm.plan_commutes(MAIN);
        assert_eq!(esm.passages.len(), 6);
        let doors = |from, place, goal: Option<f32>| {
            esm.route(from, place, goal.map(|x| [x, 0.0, 0.0])).map(|legs| legs.iter().map(|l| l.door).collect::<Vec<_>>())
        };
        assert_eq!(doors(at(0, 0.0), 11, None), Some(vec![100, 202]));
        assert_eq!(doors(at(11, 0.0), 0, None), Some(vec![300, 201]), "la porte la plus proche en sortant de la chambre");
        // Le but départage deux entrées.
        assert_eq!(doors(at(0, 2600.0), 10, None), Some(vec![101]));
        assert_eq!(doors(at(0, 2600.0), 10, Some(0.0)), Some(vec![100]));
        assert_eq!(doors(at(0, 0.0), 0, None), Some(vec![]));
        assert_eq!(doors(at(0, 0.0), 99, None), None);
        // On se tient sur le seuil, pas dans le mur.
        assert_eq!(esm.passages[0].from, at(0, 5.0));
    }

    #[test]
    fn those_whose_packages_lead_elsewhere_travel_and_the_others_stay() {
        let mut esm = town();
        let pack = |kind, place| Package { kind, place, radius: 0.0, hour: None, duration: 0.0, sociable: true, address: None, leader: 0, distance: 0.0 };
        esm.packages.insert(1, pack(package::SLEEP, Place::Cell(11)));
        esm.packages.insert(2, pack(package::SANDBOX, Place::Mark));
        esm.packages.insert(3, pack(package::FOLLOW, Place::Reference(300)));
        esm.actors.insert(20, Actor { packages: vec![1, 3, 2], ..Default::default() });
        esm.actors.insert(21, Actor { packages: vec![3, 2], ..Default::default() });
        let actor = |form_id, base_id| Reference { form_id, base_id, worldspace: MAIN, ..Default::default() };
        esm.actor_refs = vec![actor(500, 20), actor(501, 21)];
        esm.plan_commutes(MAIN);
        assert_eq!(esm.commuters.iter().map(|c| c.form).collect::<Vec<_>>(), [500]);
        let who = &esm.commuters[0];
        assert_eq!(who.jobs, [(1, Some(at(11, 20.0))), (3, None), (2, Some(at(0, 0.0)))]);
        assert!(who.frequents(11) && who.frequents(0) && !who.frequents(10));
    }

    /// Jeannie May dort chez elle, et y va par deux portes.
    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn installed_jeannie_may_goes_home_through_two_doors() {
        let mut esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        let main = esm.worldspace_by_editor_id("WastelandNV").unwrap().form_id;
        esm.open_worlds(main);
        let started = std::time::Instant::now();
        esm.plan_commutes(main);
        println!("{} portes, {} habitants en {:.0?}", esm.passages.len(), esm.commuters.len(), started.elapsed());
        assert!((600..900).contains(&esm.commuters.len()));
        let jeannie = esm.commuters.iter().find(|c| c.form == 0x8d74c).unwrap();
        let bed = jeannie.jobs[0].1.unwrap();
        assert_eq!(bed.place, esm.forms_by_name["novacjeanniemayhouse"]);
        let legs = esm.route(jeannie.home, bed.place, Some(bed.position)).unwrap();
        assert_eq!(legs.iter().map(|l| l.to.place).collect::<Vec<_>>(), [0, bed.place]);
    }
}
