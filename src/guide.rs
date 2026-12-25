//! La quête que suit le joueur, et où elle l'envoie.
//!
//! Le jeu n'en montre qu'une à la fois, celle que le joueur choisit au Pip-Boy ou qu'un script impose
//! (`ForceActiveQuest`, 82 appels, surtout dans les extensions). Chacun de ses objectifs ouverts vise une
//! ou plusieurs références, et la moitié des cibles — 772 sur 1 469 — portent des conditions : la fleur de
//! broc tant qu'on ne l'a pas cueillie, la porte de la station météo tant qu'on est dehors.
//!
//! **Une cible derrière une porte se cherche à la porte.** Quand elle est ailleurs, la boussole montre la
//! première porte du chemin, comme dans le jeu, par le même calcul que les habitants
//! ([`EsmContents::route`](crate::formats::esm::EsmContents::route)).

use std::collections::HashMap;

use crate::App;
use crate::formats::esm::{EsmContents, Standing};
use crate::game::script::QuestState;

/// Une cible bouge moins vite qu'elle ne se recalcule : deux ou trois fois par seconde.
const EVERY: u8 = 24;

/// Une cible de la quête suivie.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Goal {
    pub form: u32,
    at: Standing,
    /// Où aller d'abord, dans le lieu où est le joueur.
    pub mark: Option<[f32; 3]>,
}

#[derive(Default)]
pub(crate) struct Guide {
    pub goals: Vec<Goal>,
    turn: u8,
    /// Pour quel lieu et quelle quête le calcul a été fait.
    for_: (u32, u32),
}

fn is_open(state: &QuestState) -> bool {
    !state.over() && state.objectives_displayed.iter().any(|i| !state.objectives_completed.contains(i))
}

/// La quête suivie : celle qu'on a choisie tant qu'il lui reste quelque chose à faire, sinon la plus
/// importante de celles qui mènent quelque part.
pub(crate) fn followed(esm: &EsmContents, states: &HashMap<u32, QuestState>, chosen: u32) -> Option<u32> {
    if states.get(&chosen).is_some_and(is_open) {
        return Some(chosen);
    }
    states
        .iter()
        .filter(|(_, state)| is_open(state))
        .filter_map(|(&form, state)| {
            let quest = esm.quests.get(&form)?;
            let leads = quest.objectives.iter().any(|o| {
                !o.targets.is_empty()
                    && state.objectives_displayed.contains(&o.index)
                    && !state.objectives_completed.contains(&o.index)
            });
            leads.then_some((std::cmp::Reverse(quest.priority), form))
        })
        .min()
        .map(|(_, form)| form)
}

impl App {
    pub(crate) fn followed_quest(&self) -> Option<u32> {
        followed(&self.scene.contents, self.scene.machine.quests(), self.scene.machine.tracked())
    }

    /// Le joueur suit cette quête, et relit ce qu'elle lui demande.
    pub(crate) fn follow_quest(&mut self, quest: u32) {
        self.scene.machine.track(quest);
        self.guide.turn = 0;
        self.reminders.recall(&self.scene.contents, self.scene.machine.quests(), quest);
    }

    /// Refait la liste des cibles, une fois sur [`EVERY`] ou dès que le lieu ou la quête a changé.
    pub(crate) fn update_guide(&mut self, residents: &[(u32, [f32; 3])]) {
        let quest = self.followed_quest().unwrap_or(0);
        let here = self.scene.here;
        if self.guide.for_ == (here, quest) && self.guide.turn > 0 {
            self.guide.turn -= 1;
            return;
        }
        self.scene.machine.chart(&self.discoveries.known);
        self.guide.goals = self.goals_of(quest, residents);
        self.guide.for_ = (here, quest);
        self.guide.turn = EVERY;
    }

    fn goals_of(&mut self, quest: u32, residents: &[(u32, [f32; 3])]) -> Vec<Goal> {
        let contents = self.scene.contents.clone();
        let here = Standing { place: self.scene.here, position: self.player.feet, yaw: 0.0 };
        let (Some(record), Some(state)) = (contents.quests.get(&quest), self.scene.machine.quests().get(&quest)) else {
            return Vec::new();
        };
        let open = |index: &i32| state.objectives_displayed.contains(index) && !state.objectives_completed.contains(index);
        let targets: Vec<_> = record.objectives.iter().filter(|o| open(&o.index)).flat_map(|o| &o.targets).collect();
        let mut goals: Vec<Goal> = Vec::new();
        for target in targets {
            let form = target.form;
            if goals.iter().any(|goal| goal.form == form)
                || self.hidden.contains(&form)
                || !self.scene.machine.is_present(form)
                || !self.scene.machine.holds(&target.conditions, form, self.scene.machine.player_form())
            {
                continue;
            }
            // Un habitant d'ici là où il est vraiment, puis ce que la partie sait, puis le plugin.
            let live = residents.iter().find(|(who, _)| *who == form).map(|&(_, position)| Standing { position, ..here });
            let thing = || self.scene.reachables().get(form).map(|r| Standing { position: r.position, ..here });
            let found = live.or_else(thing).or_else(|| self.scene.machine.whereabouts(form));
            let Some(at) = found.or_else(|| self.hud_events.destination(form)) else { continue };
            let mark = match at.place == here.place {
                true => Some(at.position),
                false => contents
                    .route(here, at.place, Some(at.position))
                    .and_then(|legs| legs.first().map(|leg| leg.from.position)),
            };
            goals.push(Goal { form, at, mark });
        }
        goals
    }

    /// Où chaque cible se montre sur la carte du monde : à sa place, ou à la porte du dehors qui y mène.
    pub(crate) fn goals_outside(&self, world: u32, feet: [f32; 3]) -> Vec<[f32; 2]> {
        let start = Standing { place: world, position: feet, yaw: 0.0 };
        let spot = |goal: &Goal| -> Option<[f32; 2]> {
            let [x, y, _] = match goal.at.place {
                place if place == world => goal.at.position,
                place => {
                    let legs = self.scene.contents.route(start, place, Some(goal.at.position))?;
                    legs.iter().rev().find(|leg| leg.from.place == world)?.from.position
                }
            };
            Some([x, y])
        };
        self.guide.goals.iter().filter_map(spot).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::{Quest, QuestObjective, QuestTarget};

    #[test]
    fn the_chosen_quest_wins_until_it_has_nothing_left_to_do() {
        let mut esm = EsmContents::default();
        let mut states = HashMap::new();
        for (form, priority) in [(1, 50), (2, 80), (3, 90)] {
            let targets = vec![QuestTarget { form: 100 + form, conditions: Vec::new() }];
            // La troisième ne mène nulle part.
            let targets = if form == 3 { Vec::new() } else { targets };
            esm.quests.insert(form, Quest {
                editor_id: String::new(), name: "Q".into(), script: 0, start_enabled: true, repeats: false, priority,
                delay: 1.0, stages: vec![], objectives: vec![QuestObjective { index: 10, text: "Aller".into(), targets }],
            });
            let mut state = QuestState::default();
            state.objectives_displayed.insert(10);
            states.insert(form, state);
        }
        assert_eq!(followed(&esm, &states, 0), Some(2), "la plus importante qui mène quelque part");
        assert_eq!(followed(&esm, &states, 1), Some(1));
        assert_eq!(followed(&esm, &states, 3), Some(3), "un choix se respecte même sans repère");
        states.get_mut(&1).unwrap().objectives_completed.insert(10);
        assert_eq!(followed(&esm, &states, 1), Some(2));
    }

    /// `Ils sont partis par là` commence à la sortie de Goodsprings : ses cibles existent, et une porte y
    /// mène toujours depuis le dehors.
    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn installed_targets_can_be_reached_from_outside() {
        let mut contents = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        let main = contents.worldspace_by_editor_id("WastelandNV").unwrap().form_id;
        contents.open_worlds(main);
        contents.plan_commutes(main);
        let started = std::time::Instant::now();
        let events = crate::game::hud::Events::new(&contents, "WastelandNV");
        let start = Standing { place: 0, position: [-70000.0, 3000.0, 8000.0], yaw: 0.0 };
        let (mut known, mut lost, mut shut) = (0, 0, Vec::new());
        for quest in contents.quests.values() {
            for target in quest.objectives.iter().flat_map(|o| &o.targets) {
                let Some(at) = events.destination(target.form) else {
                    lost += 1;
                    continue;
                };
                known += 1;
                if at.place != 0 && contents.route(start, at.place, None).is_none() {
                    shut.push((quest.editor_id.clone(), at.place));
                }
            }
        }
        shut.sort();
        shut.dedup();
        println!("{known} cibles situées, {lost} inconnues, en {:.0?}, sans chemin : {shut:x?}", started.elapsed());
        assert!(known > 1300 && lost < 60, "{known} {lost}");
        assert!(shut.len() < 40, "{}", shut.len());
    }
}
