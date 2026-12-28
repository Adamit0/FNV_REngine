//! Les trajets : qui passe sa journée en plusieurs lieux, et par quelles portes on va de l'un à l'autre.
//!
//! Un paquet d'IA nomme l'endroit où il se joue, qui n'est pas toujours celui où l'habitant est posé :
//! Jeannie May tient l'accueil du motel et dort dans sa maison, Ruby Nash passe la soirée chez elle et la
//! journée au casino. Le plugin de base en compte 716, pour 851 couples d'habitant et de lieu. Rien n'y
//! décrit le trajet : le jeu le déduit des portes, et nous aussi.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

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

/// Les sorties par lieu, préparées une fois avec les portes pour les habitants et la boussole.
/// Les portes éteintes au départ suivent les autres. Dans chaque groupe, le numéro de
/// porte départage les trajets de même longueur.
#[derive(Default)]
pub struct Passages {
    list: Vec<Passage>,
    initial: usize,
    exits: HashMap<u32, Vec<usize>>,
}

impl Passages {
    fn new(mut doors: Vec<(bool, Passage)>) -> Self {
        doors.sort_by_key(|(disabled, p)| (*disabled, p.door));
        let initial = doors.partition_point(|(disabled, _)| !*disabled);
        let list: Vec<_> = doors.into_iter().map(|(_, p)| p).collect();
        let mut exits: HashMap<u32, Vec<usize>> = HashMap::new();
        for (rank, way) in list.iter().enumerate() {
            exits.entry(way.from.place).or_default().push(rank);
        }
        Self { list, initial, exits }
    }
}

impl std::ops::Deref for Passages {
    type Target = [Passage];
    fn deref(&self) -> &Self::Target { &self.list[..self.initial] }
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
        let objects = self.references.iter().filter(|r| r.worldspace == main).map(|r| (0, r));
        let objects = objects.chain(self.interiors.iter().flat_map(|(&place, room)| room.references.iter().map(move |r| (place, r))));
        let actors = self.actor_refs.iter().filter(|r| r.worldspace == main).map(|r| (0, r));
        let people = actors.chain(self.interiors.iter().flat_map(|(&place, room)| room.actors.iter().map(move |r| (place, r))));
        let doors: Vec<_> = objects.clone().filter(|(_, r)| r.teleport.is_some()).collect();

        // Parmi les centaines de milliers de choses posées, seules les destinations
        // des portes et des paquets servent ici. La cible d'une porte à sens unique
        // peut être un simple repère, sans téléportation en retour.
        let mut targets: HashSet<u32> = self.packages.values().filter_map(|pack| match pack.place {
            Place::Reference(form) => Some(form),
            _ => None,
        }).collect();
        targets.extend(people.clone().map(|(_, r)| r.linked));
        targets.extend(doors.iter().filter_map(|(_, r)| r.teleport.map(|t| t.door)));
        let standing = |place: u32, r: &Reference| Standing { place, position: r.position, yaw: r.rotation[2] };
        let placed: HashMap<_, _> = objects.chain(people.clone())
            .filter(|(_, r)| targets.contains(&r.form_id))
            .map(|(place, r)| (r.form_id, standing(place, r)))
            .collect();

        // Le seuil devant une porte est là où sa jumelle fait ressortir : le jeu y pose le joueur, il est
        // dégagé, alors que la porte elle-même est prise dans le mur, hors du plan de marche.
        let landings: HashMap<u32, Standing> = doors
            .iter()
            .filter(|(_, r)| !r.initially_disabled)
            .filter_map(|(_, r)| {
                let way = r.teleport?;
                let place = placed.get(&way.door)?.place;
                Some((way.door, Standing { place, position: way.position, yaw: way.rotation[2] }))
            })
            .collect();
        let passages = doors
            .iter()
            .filter_map(|(place, r)| {
                let way = r.teleport?;
                let to = Standing { place: placed.get(&way.door)?.place, position: way.position, yaw: way.rotation[2] };
                let from = landings.get(&r.form_id).copied().unwrap_or(standing(*place, r));
                let way = Passage { door: r.form_id, twin: way.door, from, to };
                (from.place == *place && to.place != *place).then_some((r.initially_disabled, way))
            })
            .collect();
        self.passages = Passages::new(passages);

        let mut commuters = Vec::new();
        for (place, r) in people {
            let Some(actor) = self.actors.get(&r.base_id) else { continue };
            let inherited = if actor.template == 0 { None } else { self.resolved_actor(r.base_id) };
            let packages = &inherited.as_ref().unwrap_or(actor).packages;
            let home = standing(place, r);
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
                        Place::Cell(cell) if cell == place => Some(home),
                        // Quelque part dans une pièce : on y commence là où l'on y entre.
                        Place::Cell(cell) => self.way_in(home, cell),
                        Place::Current | Place::Nearest(_) | Place::Anywhere => None,
                    };
                    Some((*id, at))
                })
                .collect();
            if jobs.iter().flat_map(|(_, at)| at).any(|at| at.place != place) {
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
        // Une seule arrivée possible ? Aucun calcul de trajet ne changera le seuil.
        // Même sans chemin, on retient la première porte : les Kings partis de
        // FreesideNPCDump, sans sortie, vivent à l'école.
        let mut entries = self.passages.iter().filter(|p| p.to.place == place);
        let first = entries.next()?.to;
        if entries.next().is_none() {
            return Some(first);
        }
        self.route(home, place, None)
            .and_then(|legs| legs.last().map(|leg| leg.to))
            .or(Some(first))
    }
    /// Les portes à franchir pour aller de `from` jusqu'à ce lieu, au plus court. `goal` départage les
    /// entrées d'un même lieu par ce qui reste à marcher.
    pub fn route(&self, from: Standing, place: u32, goal: Option<[f32; 3]>) -> Option<Vec<Passage>> {
        self.route_in(&self.passages, from, place, goal, |_| true)
    }

    /// Une porte peut disparaître en cours de partie. L'écarter avant de
    /// choisir le trajet permet encore de passer par une autre sortie.
    pub(crate) fn route_if(
        &self, from: Standing, place: u32, goal: Option<[f32; 3]>, open: impl Fn(u32) -> bool,
    ) -> Option<Vec<Passage>> {
        // Seul le guidage du joueur connaît aussi les portes rallumées en cours de partie.
        self.route_in(&self.passages.list, from, place, goal, open)
    }

    fn route_in(
        &self, ways: &[Passage], from: Standing, place: u32, goal: Option<[f32; 3]>, open: impl Fn(u32) -> bool,
    ) -> Option<Vec<Passage>> {
        if from.place == place {
            return Some(Vec::new());
        }
        // En unités entières : l'ordre d'un tas ne se fait pas sur des flottants.
        let cost = |a, b| flat(a, b) as u64;
        let exits = |cell| self.passages.exits.get(&cell).into_iter().flatten()
            .map_while(|&rank| Some((rank, ways.get(rank)?)));
        let mut best = vec![None; ways.len()];
        let mut queue = BinaryHeap::new();
        for (rank, way) in exits(from.place) {
            if !open(way.door) {
                continue;
            }
            let spent = cost(from.position, way.from.position);
            best[rank] = Some((spent, None));
            queue.push(Reverse((spent, rank, false)));
        }
        let mut end = None;
        while let Some(Reverse((spent, rank, last))) = queue.pop() {
            if last {
                end = Some(rank);
                break;
            }
            if best[rank]?.0 < spent {
                continue;
            }
            let here = ways[rank].to;
            if here.place == place {
                queue.push(Reverse((spent + goal.map_or(0, |goal| cost(here.position, goal)), rank, true)));
                continue;
            }
            for (next, way) in exits(here.place) {
                let total = spent + cost(here.position, way.from.position);
                if best[next].is_none_or(|(known, _)| total < known) && open(way.door) {
                    best[next] = Some((total, Some(rank)));
                    queue.push(Reverse((total, next, false)));
                }
            }
        }
        let mut legs = Vec::new();
        while let Some(rank) = end {
            legs.push(ways[rank]);
            end = best[rank]?.1;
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
    fn finding_an_entrance_keeps_the_nearest_choice_and_the_first_fallback() {
        let mut esm = town();
        esm.plan_commutes(MAIN);
        let absent = at(12, 0.);
        assert_eq!(esm.way_in(at(0, 0.), 12), None);
        assert_eq!(esm.way_in(at(0, 0.), 11), Some(at(11, 20.)));
        assert_eq!(esm.way_in(absent, 11), Some(at(11, 20.)));
        assert_eq!(esm.way_in(absent, 10), Some(at(10, 10.)));
        assert_eq!(esm.way_in(at(0, 5000.), 10), Some(at(10, 900.)));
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
    fn a_hidden_door_changes_the_route_even_beyond_the_first_threshold() {
        let mut esm = town();
        esm.plan_commutes(MAIN);
        let doors = |blocked: u32| {
            esm.route_if(at(11, 0.), 0, Some([0.; 3]), |door| door != blocked)
                .map(|legs| legs.iter().map(|l| l.door).collect::<Vec<_>>())
        };
        assert_eq!(doors(0), Some(vec![300, 200]));
        assert_eq!(doors(200), Some(vec![300, 201]));
        assert_eq!(doors(300), None);
        // Une arrivée n'a pas besoin d'être une sortie praticable.
        assert_eq!(doors(100), Some(vec![300, 200]));
    }

    #[test]
    fn the_player_can_use_a_reopened_door_without_rerouting_residents() {
        let mut esm = town();
        esm.interiors.get_mut(&10).unwrap().references[0].initially_disabled = true;
        esm.plan_commutes(MAIN);
        let from = at(11, 0.);
        let goal = Some([0.; 3]);
        let exit = |enabled| esm.route_if(from, 0, goal, |id| id != 200 || enabled).unwrap()[1].door;
        assert_eq!(exit(false), 201);
        assert_eq!(exit(true), 200);
        assert_eq!(exit(false), 201);
        assert_eq!(esm.route(from, 0, goal).unwrap()[1].door, 201);
        assert!(!esm.passages.iter().any(|p| p.door == 200));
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

    #[test]
    fn a_one_way_door_and_jobs_can_lead_to_unmarked_targets() {
        let mut esm = town();
        // La porte débouche sur un repère, sans jumelle pour revenir.
        esm.interiors.get_mut(&11).unwrap().references[0].teleport = None;
        let mark = Reference { form_id: 400, position: [16.0, 0.0, 0.0], ..Default::default() };
        esm.interiors.get_mut(&10).unwrap().references.push(mark);
        let actor = Reference { form_id: 501, position: [42.0, 0.0, 0.0], ..Default::default() };
        esm.interiors.get_mut(&11).unwrap().actors.push(actor);
        esm.actor_refs.push(Reference { form_id: 500, base_id: 20, linked: 400, worldspace: MAIN, ..Default::default() });
        let job = |place| Package {
            kind: package::TRAVEL, place, radius: 0.0, hour: None, duration: 0.0, sociable: false,
            address: None, leader: 0, distance: 0.0,
        };
        esm.packages.insert(1, job(Place::Reference(501)));
        esm.packages.insert(2, job(Place::Linked));
        esm.packages.insert(3, job(Place::Reference(999)));
        esm.actors.insert(20, Actor { packages: vec![1, 2, 3], ..Default::default() });
        esm.plan_commutes(MAIN);
        let door = esm.passages.iter().find(|p| p.door == 202).unwrap();
        assert_eq!(door.to, at(11, 20.0));
        assert!(!esm.passages.iter().any(|p| p.door == 300));
        assert_eq!(esm.commuters[0].jobs, [(1, Some(at(11, 42.0))), (2, Some(at(10, 16.0))), (3, None)]);
    }

    #[test]
    fn equal_routes_keep_the_first_door_and_rebuilding_forgets_old_exits() {
        let mut esm = town();
        esm.references.reverse();
        esm.plan_commutes(MAIN);
        let start = at(0, 2505.0);
        let first = |e: &EsmContents| e.route(start, 10, None).map(|path| path[0].door);
        assert_eq!(first(&esm), Some(100));
        esm.references.retain(|r| r.form_id != 100);
        esm.plan_commutes(MAIN);
        assert_eq!(first(&esm), Some(101));
        esm.references.clear();
        esm.plan_commutes(MAIN);
        assert_eq!(first(&esm), None);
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
