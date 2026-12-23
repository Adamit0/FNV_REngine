//! Le rappel de quête du HUD. Un script peut changer un objectif sans passer d'étape.
//! On suit donc les mêmes cases que le journal, y compris après un chargement.

use std::collections::{HashMap, VecDeque};

use crate::formats::esm::EsmContents;
use crate::game::script::QuestState;
use crate::game::tile::{TileId, Tiles};

type Key = (u32, i32);

#[derive(Debug, Clone)]
pub struct Reminder {
    text: String,
    done: bool,
    left: f32,
}

#[derive(Default)]
pub struct Reminders {
    known: HashMap<Key, bool>,
    pending: VecDeque<(Key, Reminder)>,
}

fn visible(states: &HashMap<u32, QuestState>) -> impl Iterator<Item = (Key, bool)> + '_ {
    states.iter().filter(|(_, q)| !q.objectives_displayed.is_empty()).flat_map(|(&form, q)| {
        // D'une quête finie, il ne reste rien à faire : un objectif laissé en plan ne se suit plus.
        q.objectives_displayed
            .iter()
            .map(move |&i| ((form, i), q.objectives_completed.contains(&i)))
            .filter(|&(_, done)| done || !q.over())
    })
}

impl Reminders {
    /// Les objectifs présents dans la sauvegarde ont déjà été annoncés.
    pub fn restore(&mut self, states: &HashMap<u32, QuestState>) {
        *self = Self { known: visible(states).collect(), ..Self::default() };
    }

    /// Le journal ne propose pas encore de sélection de quête. Pour les
    /// objectifs ouverts, préférer la priorité de l'ESM puis le FormID.
    pub fn targets<'a>(&self, esm: &'a EsmContents) -> impl Iterator<Item = u32> + 'a {
        self.known.iter().filter_map(|(&(form, index), &done)| {
            if done { return None; }
            let quest = esm.quests.get(&form)?;
            let objective = quest.objectives.iter().find(|o| o.index == index && !o.targets.is_empty())?;
            Some(((std::cmp::Reverse(quest.priority), form, index), &objective.targets))
        }).min_by_key(|(key, _)| *key).into_iter().flat_map(|(_, targets)| targets.iter().copied())
    }

    pub fn current(&self) -> Option<Reminder> {
        Some(self.pending.front()?.1.clone())
    }

    pub fn update(&mut self, esm: &EsmContents, states: &HashMap<u32, QuestState>, dt: f32) {
        if let Some((_, current)) = self.pending.front_mut() {
            current.left -= dt;
            if current.left <= 0.0 {
                self.pending.pop_front();
            }
        }

        // Une consigne retirée pendant qu'une autre défile ne doit jamais apparaître.
        self.known.retain(|&(form, i), _| {
            states.get(&form).is_some_and(|q| q.objectives_displayed.contains(&i))
        });
        self.pending.retain(|(key, _)| self.known.contains_key(key));

        let mut changes = Vec::new();
        for (key, done) in visible(states) {
            if self.known.get(&key) == Some(&done) {
                continue;
            }
            self.known.insert(key, done);
            let (form, index) = key;
            let Some(q) = esm.quests.get(&form).filter(|q| !q.name.trim().is_empty()) else { continue };
            let Some(o) = q.objectives.iter().find(|o| o.index == index && !o.text.trim().is_empty()) else { continue };
            changes.push((!done, std::cmp::Reverse(q.priority), key, o));
        }
        // Une étape peut cocher un objectif et en ouvrir deux autres. Finir d'abord,
        // puis suivre la priorité du journal, indépendamment de l'ordre des tables.
        changes.sort_unstable_by_key(|&(open, priority, key, ..)| (open, priority, key));
        for (open, _, key, o) in changes {
            // Quatre secondes au moins pour lire, puis une seconde de fondu. Un long
            // paragraphe (jusqu'à 176 caractères en français) demande davantage de temps.
            let left = (o.text.chars().count() as f32 / 16.0).clamp(4.0, 12.0) + 1.0;
            let reminder = Reminder { text: o.text.clone(), done: !open, left };
            if let Some((_, old)) = self.pending.iter_mut().find(|r| r.0 == key) {
                *old = reminder;
            } else {
                self.pending.push_back((key, reminder));
            }
        }
    }
}

/// Le cadre et les deux cases définis par le menu du jeu.
pub(super) struct Panel {
    rect: TileId,
    stages: TileId,
    text: TileId,
    empty: TileId,
    filled: TileId,
}

impl Panel {
    pub(super) fn build(tiles: &mut Tiles, root: TileId) -> Option<Self> {
        let rect = tiles.find(root, "QuestReminder")?;
        tiles.set(rect, "visible", false);
        let stages = tiles.find(rect, "QuestStages")?;
        tiles.set(rect, "width", 520.);
        let text = tiles.instantiate(stages, "template_justify_left_text")?;
        let empty = tiles.instantiate(stages, "template_checkbox")?;
        let filled = tiles.instantiate(stages, "template_filled_checkbox")?;
        tiles.set(stages, "x", 22.);
        tiles.set(empty, "y", 12.);
        tiles.set(filled, "y", 7.);
        tiles.set(stages, "y", 0.);
        tiles.set(text, "wraplines", 6.);
        Some(Self { rect, stages, text, empty, filled })
    }

    pub(super) fn update(&self, tiles: &mut Tiles, reminder: Option<&Reminder>, margin: [f32; 2]) {
        tiles.set(self.rect, "visible", reminder.is_some());
        let Some(r) = reminder else { return };
        let width = tiles.num(self.rect, "width");
        // ScreenShot3.bmp : une case et sa consigne à gauche, sans titre.
        tiles.set(self.rect, "x", margin[0] - 14.);
        tiles.set(self.rect, "y", margin[1] + 202.);
        tiles.set(self.text, "wrapwidth", width - tiles.num(self.stages, "x"));
        tiles.set(self.text, "string", r.text.as_str());
        for (tile, show) in [(self.text, true), (self.empty, !r.done), (self.filled, r.done)] {
            tiles.set(tile, "visible", show);
            tiles.set(tile, "alpha", r.left.min(1.0) * 255.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::{Quest, QuestObjective};

    fn fixture() -> (EsmContents, HashMap<u32, QuestState>, Reminders) {
        let mut esm = EsmContents::default();
        let quest = Quest {
            editor_id: String::new(), name: "La livraison".into(), script: 0, start_enabled: true, repeats: false,
            priority: 4, delay: 1.0, stages: vec![],
            objectives: [10, 20, 30].map(|index| QuestObjective {
                index, text: format!("Étape {index}"), targets: vec![],
            }).into(),
        };
        esm.quests.insert(2, Quest { name: String::new(), ..quest.clone() });
        esm.quests.insert(1, quest);
        (esm, HashMap::from([(1, QuestState::default()), (2, QuestState::default())]), Reminders::default())
    }

    #[test]
    fn compass_follows_an_open_objective_and_forgets_it_on_completion() {
        let (mut esm, mut states, mut reminders) = fixture();
        esm.quests.get_mut(&1).unwrap().objectives[0].targets.push(123);
        states.get_mut(&1).unwrap().objectives_displayed.insert(10);
        reminders.restore(&states);
        assert_eq!(reminders.targets(&esm).collect::<Vec<_>>(), [123]);
        states.get_mut(&1).unwrap().objectives_completed.insert(10);
        reminders.update(&esm, &states, 0.);
        assert!(reminders.targets(&esm).next().is_none());
    }

    #[test]
    fn a_save_and_hidden_objectives_are_silent() {
        let (esm, mut states, mut reminders) = fixture();
        states.get_mut(&1).unwrap().objectives_displayed.insert(10);
        reminders.update(&esm, &states, 0.0);
        assert!(reminders.current().is_some());
        reminders.restore(&states);
        states.get_mut(&2).unwrap().objectives_displayed.insert(10);
        let q = states.get_mut(&1).unwrap();
        q.objectives_completed.insert(20);
        q.objectives_displayed.insert(99);
        reminders.update(&esm, &states, 0.0);
        assert!(reminders.current().is_none());
        states.get_mut(&1).unwrap().objectives_completed.insert(10);
        reminders.update(&esm, &states, 0.0);
        assert!(reminders.current().unwrap().done);
    }

    #[test]
    fn completing_a_displayed_task_renews_it_before_the_next_one() {
        let (esm, mut states, mut reminders) = fixture();
        states.get_mut(&1).unwrap().objectives_displayed.insert(10);
        reminders.update(&esm, &states, 0.0);
        assert!(!reminders.current().unwrap().done);
        reminders.update(&esm, &states, 4.5);
        assert_eq!(reminders.current().unwrap().left, 0.5);
        let q = states.get_mut(&1).unwrap();
        q.objectives_completed.insert(10);
        q.objectives_displayed.extend([30, 20]);
        reminders.update(&esm, &states, 0.0);
        let first = reminders.current().unwrap();
        assert!(first.done && first.left == 5.0 && first.text == "Étape 10");
        states.get_mut(&1).unwrap().objectives_displayed.remove(&30);
        reminders.update(&esm, &states, 5.0);
        let next = reminders.current().unwrap();
        assert!(!next.done && next.text == "Étape 20");
        reminders.update(&esm, &states, 5.0);
        assert!(reminders.current().is_none());
    }

    #[test]
    fn simultaneous_changes_follow_the_journal_and_only_the_first_ages() {
        let (mut esm, mut states, mut reminders) = fixture();
        let title = "Quête prioritaire";
        let q = esm.quests.get_mut(&2).unwrap();
        q.name = title.into();
        q.priority = 9;
        q.objectives[0].text = "è".repeat(160);
        states.get_mut(&2).unwrap().objectives_displayed.insert(10);
        let q = states.get_mut(&1).unwrap();
        q.objectives_displayed.extend([10, 20]);
        q.objectives_completed.insert(20);
        reminders.update(&esm, &states, 0.0);
        assert_eq!(reminders.current().unwrap().text, "Étape 20");
        reminders.update(&esm, &states, 5.0);
        let long = reminders.current().unwrap();
        assert_eq!(long.text, "è".repeat(160));
        assert_eq!(long.left, 11.0);
        states.get_mut(&2).unwrap().objectives_displayed.clear();
        reminders.update(&esm, &states, 1.0);
        let last = reminders.current().unwrap();
        assert_eq!(last.text, "Étape 10");
        assert_eq!(last.left, 5.0);
    }

    #[test]
    #[ignore = "nécessite les menus de Fallout New Vegas"]
    fn installed_quest_reminder() {
        use crate::{game::tile::Library, vfs};
        let vfs = std::sync::Arc::new(vfs::VirtualFileSystem::mount(vfs::installed_data()).unwrap());
        let settings = crate::render::world::game_settings(&vfs);
        let mut tiles = Tiles::new(Library::load(vfs, &settings, HashMap::new()));
        let root = tiles.load_menu("hud_main_menu.xml").unwrap();
        let panel = Panel::build(&mut tiles, root).unwrap();
        for done in [false, true] {
            let r = Reminder { text: "Consigne".into(), done, left: 0.5 };
            panel.update(&mut tiles, Some(&r), [32.0; 2]);
            assert!(tiles.get(panel.rect, "visible").truthy());
            assert_eq!(tiles.get(panel.empty, "visible").truthy(), !done);
            assert_eq!(tiles.get(panel.filled, "visible").truthy(), done);
            assert_eq!(tiles.get(panel.text, "string").text(), r.text);
            assert_eq!(tiles.num(panel.text, "alpha"), 127.5);
        }
        panel.update(&mut tiles, None, [32.0; 2]);
        assert!(!tiles.get(panel.rect, "visible").truthy());
    }
}
