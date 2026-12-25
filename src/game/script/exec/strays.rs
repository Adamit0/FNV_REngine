//! Ce qu'on a laissé tomber.
//!
//! Un objet jeté devient une référence comme les autres : il a un numéro, un endroit, un état, et son
//! script s'il en a un répond à `OnDrop`. Le robot-jouet du parc REPCONN n'existe que par là : on le pose,
//! et le vrai robot prend sa place. Le numéro vient d'un rang qu'aucune installation n'atteint, à côté de
//! celui des doublures (`0xFF`).

use std::collections::BTreeMap;

use super::super::parse::Event;
use super::{Machine, ObjectState};
use crate::formats::esm;

const STRAY: u32 = 0xFE00_0000;

/// Cette référence est-elle un objet jeté ?
pub fn is_stray(form: u32) -> bool {
    form >> 24 == STRAY >> 24
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Stray {
    pub item: u32,
    pub count: i32,
    /// L'état de chaque exemplaire, pour ce qui s'use.
    wear: Vec<f32>,
    pub place: u32,
    /// Sa pose, en matrice rangée par colonnes.
    pub pose: [[f32; 4]; 4],
}

#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Strays {
    lying: BTreeMap<u32, Stray>,
    count: u32,
}

impl Machine {
    /// Le joueur lâche `count` exemplaires. Rend la référence qui en naît.
    pub fn drop_item(&mut self, item: u32, count: i32, place: u32, pose: [[f32; 4]; 4]) -> Option<u32> {
        let count = count.min(self.player.inventory.get(&item).copied().unwrap_or(0));
        if count <= 0 {
            return None;
        }
        let known = self.memory.get(&item).cloned();
        let wear = self.move_in_bag(item, -count);
        let form = self.lay_down(Stray { item, count, wear, place, pose }, self.player_form);
        if let Some(known) = known {
            self.memory.insert(form, known);
        }
        if !self.player.inventory.contains_key(&item) {
            self.memory.remove(&item);
        }
        Some(form)
    }

    /// `DropMe` : l'objet tombe aux pieds de qui le portait.
    pub(super) fn let_fall(&mut self, item: u32, holder: u32, wear: Vec<f32>) -> bool {
        let Some(at) = self.whereabouts(holder) else { return false };
        let (sin, cos) = at.yaw.sin_cos();
        let [x, y, z] = at.position;
        let pose = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [x + sin * 30.0, y + cos * 30.0, z + 40.0, 1.0]];
        self.lay_down(Stray { item, count: 1, wear, place: at.place, pose }, holder);
        true
    }

    fn lay_down(&mut self, stray: Stray, holder: u32) -> u32 {
        self.strays.count = self.strays.count % 0x00FF_FFFF + 1;
        let form = STRAY | self.strays.count;
        self.objects.insert(form, ObjectState { enabled: true, deleted: false });
        self.memory.remove(&form);
        self.strays.lying.insert(form, stray);
        self.bring_to_life(form);
        self.bag.dropped(form, holder);
        form
    }

    /// Lui donne sa place, et son script s'il en a un.
    fn bring_to_life(&mut self, form: u32) {
        let Some(stray) = self.strays.lying.get(&form) else { return };
        let (item, place) = (stray.item, stray.place);
        let position = [stray.pose[3][0], stray.pose[3][1], stray.pose[3][2]];
        // Une partie relue par-dessus une autre redonne parfois le même numéro à autre chose.
        if let Some(index) = self.by_form.remove(&form) {
            self.instances[index].form = 0;
        }
        if let Some(&script) = self.talk.object_scripts.get(&item) {
            let mut reference = esm::Reference { form_id: form, base_id: item, position, ..Default::default() };
            reference.cell_form = place;
            self.place(&reference, script);
            if let Some(&index) = self.by_form.get(&form) {
                self.instances[index].here = place;
            }
        }
    }

    /// La partie relue a ses objets jetés : leurs scripts reprennent.
    pub(super) fn wake_strays(&mut self) {
        let forms: Vec<u32> = self.strays.lying.keys().copied().collect();
        forms.into_iter().for_each(|form| self.bring_to_life(form));
    }

    pub fn stray(&self, form: u32) -> Option<&Stray> {
        self.strays.lying.get(&form)
    }

    pub fn strays(&self) -> impl Iterator<Item = (u32, &Stray)> {
        self.strays.lying.iter().map(|(&form, stray)| (form, stray))
    }

    /// Il a roulé jusque-là.
    pub fn move_stray(&mut self, form: u32, pose: [[f32; 4]; 4]) {
        let Some(stray) = self.strays.lying.get_mut(&form) else { return };
        stray.pose = pose;
        if let Some(&index) = self.by_form.get(&form) {
            self.instances[index].position = [pose[3][0], pose[3][1], pose[3][2]];
        }
    }

    /// Le joueur le reprend, dans l'état où il l'avait laissé.
    pub(super) fn take_back(&mut self, form: u32) -> bool {
        let Some(stray) = self.strays.lying.remove(&form) else { return false };
        self.carry_memory(form, stray.item);
        self.memory.remove(&form);
        self.give(stray.item, stray.count);
        self.receive(stray.item, stray.count, |rank| stray.wear.get(rank as usize).copied().unwrap_or(1.0));
        self.objects.insert(form, ObjectState { enabled: false, deleted: true });
        true
    }

    /// Un objet jeté que cette partie ne connaît pas n'existe pas.
    pub(super) fn is_lost(&self, form: u32) -> bool {
        is_stray(form) && !self.strays.lying.contains_key(&form)
    }

    pub(super) fn answer_drop(&mut self, form: u32, holder: u32) {
        self.run_with(form, &Event::OnDrop, holder);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: [[f32; 4]; 4] = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [10.0, 20.0, 30.0, 1.0]];

    #[test]
    fn a_dropped_stack_lies_there_until_it_is_taken_back() {
        let mut m = Machine::default();
        m.give(7, 5);
        let form = m.drop_item(7, 3, 42, AT).unwrap();
        assert_eq!(m.player.inventory[&7], 2);
        assert!(is_stray(form) && m.is_present(form));
        assert_eq!(m.whereabouts(form).map(|at| (at.place, at.position)), Some((42, [10.0, 20.0, 30.0])));
        assert_eq!(m.drop_item(7, 9, 42, AT).map(|f| m.stray(f).unwrap().count), Some(2), "jamais plus qu'on n'en a");
        assert_eq!(m.drop_item(7, 1, 42, AT), None);

        let saved = serde_json::to_string(&m.snapshot()).unwrap();
        m.pick_up(form, 7, 3, false);
        assert_eq!(m.player.inventory[&7], 3);
        assert!(!m.is_present(form));

        let mut again = Machine::default();
        again.restore(serde_json::from_str(&saved).unwrap());
        assert_eq!(again.strays().count(), 2);
        assert!(again.is_present(form));
    }

    /// Le robot-jouet qu'on pose : son script fait venir le vrai et s'efface.
    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn installed_the_toy_robot_wakes_when_it_is_dropped() {
        let esm = esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        let toy = *esm.object_scripts.iter().find(|(_, script)| **script == 0x0014_0c9a).unwrap().0;
        let robot = esm.forms_by_name["nvsentrybottoyref"];
        let mut m = Machine::load(&esm);
        m.give(toy, 1);
        m.tick_bag();
        m.effects.clear();
        let form = m.drop_item(toy, 1, 0, AT).unwrap();
        m.budget = 10_000;
        m.tick_bag();
        assert!(!m.is_present(form), "le jouet a disparu");
        assert!(m.effects.iter().any(|e| format!("{e:?}").contains(&robot.to_string())), "{:?}", m.effects);
    }
}
