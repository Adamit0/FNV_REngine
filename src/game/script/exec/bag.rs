//! Les scripts des objets qu'on porte.
//!
//! Un objet a un script comme une référence en a un, et il vit dans le sac : `OnAdd` quand on le
//! ramasse, `OnEquip` et `OnUnequip` quand on l'enfile ou qu'on le retire, `GameMode` tant qu'on l'a
//! sur soi. L'histoire y tient. Prendre la puce de platine sur Benny, c'est son `OnAdd` qui boucle la
//! quête du Tops et ouvre les quatre fins ; les tenues de faction échangent la réputation du joueur
//! dans leur `OnEquip`, et la rendent dans leur `OnUnequip`.
//!
//! Les événements attendent le tour suivant, comme dans le jeu : une réplique qui donne trois objets
//! finit son propre code avant que le premier réponde.

use std::collections::{HashSet, VecDeque};

use super::super::parse::Event;
use super::{Machine, Value};

/// Ce qui arrive à un objet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Fate {
    Added,
    Equipped,
    Unequipped,
    /// C'est ici la référence qui vient de naître, et non l'objet.
    Dropped,
}

/// Les objets à script, et ce qui leur est arrivé depuis le dernier tour.
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Bag {
    /// L'événement, l'objet, et celui dans le sac de qui il est.
    events: VecDeque<(Fate, u32, u32)>,
    /// L'objet dont le script tourne, et son porteur.
    #[serde(skip)]
    running: Option<(u32, u32)>,
    /// Les objets dont le script a un bloc `GameMode`.
    #[serde(skip)]
    living: HashSet<u32>,
}

/// Au-delà, on ne compte plus : mille capsules n'ont pas mille scripts, et une erreur de plugin ne doit
/// pas figer l'image.
const COPIES: i32 = 50;
/// Autant d'événements par tour, le reste attend.
const PER_TURN: usize = 256;

impl Bag {
    pub(super) fn new(living: HashSet<u32>) -> Self {
        Self { living, ..Default::default() }
    }

    pub(super) fn dropped(&mut self, form: u32, holder: u32) {
        self.events.push_back((Fate::Dropped, form, holder));
    }

    pub(super) fn restore(&mut self, saved: Bag) {
        *self = Bag { living: std::mem::take(&mut self.living), running: None, ..saved };
    }
}

impl Machine {
    /// Note ce qui arrive à un objet, s'il a un script pour s'en soucier.
    pub(super) fn note_item(&mut self, fate: Fate, item: u32, holder: u32, count: i32) {
        if self.talk.object_scripts.get(&item).is_some_and(|script| self.routines.contains_key(script)) {
            for _ in 0..count.clamp(0, COPIES) {
                self.bag.events.push_back((fate, item, holder));
            }
        }
    }

    /// Le sac où se trouve l'objet dont le script tourne, ou 0.
    pub(super) fn holder_of(&self, item: u32) -> u32 {
        self.bag.running.filter(|&(running, _)| running == item).map_or(0, |(_, holder)| holder)
    }

    /// `RemoveMe` : l'objet disparaît du sac où il est. `DropMe`, celui qu'un compagnon refuse : il tombe à
    /// ses pieds, ou revient à qui le lui tendait si l'on ne sait pas où ils sont.
    pub(super) fn discard(&mut self, item: u32, dropped: bool) {
        match self.holder_of(item) {
            0 => {}
            holder if holder == self.player_form => {
                let wear = self.move_in_bag(item, -1);
                if dropped {
                    self.let_fall(item, holder, wear);
                }
            }
            holder => {
                if self.stow(holder, item, -1) != 0 && dropped && !self.let_fall(item, holder, Vec::new()) {
                    self.give(item, 1);
                }
            }
        }
    }

    /// Fait répondre les objets à ce qui leur est arrivé, puis fait vivre ceux que porte le joueur.
    pub(super) fn tick_bag(&mut self) {
        for _ in 0..PER_TURN {
            let Some((fate, item, holder)) = self.bag.events.pop_front() else { break };
            let event = match fate {
                Fate::Added => Event::OnAdd,
                Fate::Equipped => Event::OnEquip,
                Fate::Unequipped => Event::OnUnequip,
                Fate::Dropped => {
                    self.answer_drop(item, holder);
                    continue;
                }
            };
            self.run_item(item, &event, holder);
        }
        let player = self.player_form;
        let carried: Vec<u32> = self
            .player
            .inventory
            .keys()
            .filter(|item| self.bag.living.contains(item))
            .copied()
            .collect();
        for item in carried {
            self.run_item(item, &Event::GameMode, player);
        }
    }

    /// Le joueur tire : le script de l'arme répond (`OnFire`). Les détonateurs et le téléporteur
    /// d'« Old World Blues » ne tiennent qu'à ça.
    pub fn weapon_fired(&mut self, weapon: u32) {
        self.budget = self.budget.max(1);
        self.run_item(weapon, &Event::OnFire, self.player_form);
    }

    fn run_item(&mut self, item: u32, event: &Event, holder: u32) {
        let script = self.talk.object_scripts.get(&item);
        let Some(routine) = script.and_then(|s| self.routines.get(s)).cloned() else { return };
        let block = routine.blocks.iter().find(|b| &b.event == event && self.talk.passes(&b.filter, holder));
        let Some(body) = block.map(|b| b.body.clone()) else { return };
        let outer = self.bag.running.replace((item, holder));
        self.run_body(item, routine, &body, holder);
        self.bag.running = outer;
        // Le dernier exemplaire est parti : le prochain qu'on trouvera sera un autre objet, tout neuf.
        if holder == self.player_form && !self.player.inventory.contains_key(&item) {
            self.memory.remove(&item);
        }
    }

    /// Un objet ramassé garde ce que son script savait déjà quand il était posé.
    pub(super) fn carry_memory(&mut self, reference: u32, item: u32) {
        if let Some(cells) = self.memory.get(&reference).cloned() {
            let known = |v: &Value| *v != Value::ZERO;
            if cells.iter().any(known) {
                self.memory.entry(item).or_insert(cells);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Effect;
    use super::*;

    /// Le détonateur du jeu fait sauter les charges posées par son script, et non par son nom.
    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn installed_the_detonator_answers_the_trigger() {
        let esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        let mut m = Machine::load(&esm);
        let detonator = esm.forms_by_name["weapnvdetonator"];
        m.effects.clear();
        m.weapon_fired(detonator);
        assert!(m.effects.iter().any(|e| matches!(e, Effect::SetOff(who) if *who == m.player_form)));
    }
}
