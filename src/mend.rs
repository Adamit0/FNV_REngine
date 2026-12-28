//! Réparer, côté application : la touche R du Pip-Boy, et les marchands qui remettent en état.

use winit::keyboard::KeyCode;

use crate::App;
use crate::formats::esm::ItemKind;
use crate::game::mend::{self, Entry, Mending, Wish};
use crate::game::menu::Screen;
use crate::game::script;

/// Le rang de la Réparation parmi les compétences.
const REPAIR: usize = 7;

impl App {
    /// Ce qu'un objet du joueur vaut au combat dans cet état : ses dégâts, ou son seuil.
    fn figure(&self, item: u32, state: f32) -> f32 {
        let contents = &self.scene.contents;
        match contents.weapons.get(&item) {
            Some(weapon) => weapon.damage * script::vigour(contents, weapon.anim_type <= 2, state),
            None => contents.armors.get(&item).map_or(0.0, |armor| armor.threshold * script::protection(state)),
        }
    }

    /// La touche R sur une arme ou une tenue. Rend `true` si l'onglet montre des objets qui s'usent.
    pub(crate) fn open_mending(&mut self) -> bool {
        let view = self.menu.pipboy_view();
        let kind = crate::formats::esm::ITEM_KINDS.get(view.sub).copied();
        if self.menu.screen != Screen::Pipboy || view.tab != 1 || !matches!(kind, Some(ItemKind::Weapon | ItemKind::Apparel)) {
            return false;
        }
        let carried = crate::game::pipboy::Carried {
            contents: &self.scene.contents,
            player: self.scene.machine.player(),
            quests: self.scene.machine.quests(),
            followed: None,
        };
        let Some(line) = carried.lines(kind.unwrap_or(ItemKind::Weapon)).get(view.row).cloned() else { return true };
        // Le jeu l'interdit en pleine bagarre.
        let refusal = match self.hindrance() {
            Some(crate::voyage::Hindrance::Fighting) => Some(("sNoRepairInCombat", "Impossible de réparer des objets au combat.")),
            Some(crate::voyage::Hindrance::Hostile) => {
                Some(("sNoRepairHostileActorsNear", "Vous ne pouvez pas réparer d'objet quand un ennemi est à proximité."))
            }
            _ => None,
        };
        if let Some((setting, usual)) = refusal {
            self.tell(self.text(setting, usual));
            return true;
        }
        let state = self.scene.machine.condition(line.form);
        if state.is_none_or(|state| state >= 1.0) || self.scene.machine.spares_for(line.form).is_empty() || !self.menu.has_mending() {
            self.audio.play_interface("uimenucancel");
            return true;
        }
        self.menu.mending = Some(Mending::new(0, line.form, line.name));
        self.refresh_mending();
        self.audio.play_interface("uimenuok");
        true
    }

    /// `ShowRepairMenu` : ce marchand remet en état ce que le joueur a d'abîmé.
    pub(crate) fn open_repair_services(&mut self, merchant: u32) {
        if self.menu.barter.is_some() || self.menu.exchange.is_some() || self.menu.mending.is_some() || !self.menu.has_mending() {
            return;
        }
        let base = self.scene.machine.base_of(merchant);
        let name = self.scene.contents.names.get(&base).cloned().unwrap_or_default();
        self.menu.mending = Some(Mending::new(merchant.max(1), 0, name));
        self.refresh_mending();
        self.menu.clear_talk_hits();
        self.pressed.clear();
        self.let_go();
        self.set_mouse_capture(false);
    }

    fn refresh_mending(&mut self) {
        let Some(mut mending) = self.menu.mending.take() else { return };
        let contents = self.scene.contents.clone();
        let machine = &self.scene.machine;
        let skill = f32::from(self.current.skills[REPAIR]);
        let name = |form: u32| contents.names.get(&form).cloned().unwrap_or_default();
        let entries: Vec<Entry> = if mending.merchant == 0 {
            mending.state = machine.condition(mending.item).unwrap_or(1.0);
            mending.weapon = contents.weapons.contains_key(&mending.item);
            let before = self.figure(mending.item, mending.state);
            let spares = if mending.state < 1.0 { machine.spares_for(mending.item) } else { Vec::new() };
            spares.into_iter().map(|(form, state)| {
                let fixed = script::mended(mending.state, state, skill);
                Entry { form, name: name(form), state, fixed, figure: [before, self.figure(mending.item, fixed)], worn: false, cost: 0 }
            }).collect()
        } else {
            let rate = contents.setting("fItemRepairCostMult", 2.0);
            let player = machine.player();
            let mut entries: Vec<Entry> = player.inventory.keys().filter(|item| !contents.concealed.contains(item)).filter_map(|&form| {
                let state = machine.condition(form).filter(|state| *state < 1.0)?;
                let value = contents.items.get(&form).map_or(0, |item| item.value);
                Some(Entry {
                    form, name: name(form), state, fixed: 1.0,
                    figure: [self.figure(form, state), self.figure(form, 1.0)],
                    worn: player.weapon == form || player.worn.contains(&form),
                    cost: mend::cost(value, state, rate),
                })
            }).collect();
            entries.sort_by_cached_key(|e| (!e.worn, e.name.to_lowercase(), e.form));
            entries
        };
        mending.skill = skill;
        mending.caps = machine.player().inventory.get(&self.money()).copied().unwrap_or(0);
        mending.fill(entries);
        if let Some(chosen) = mending.chosen().filter(|_| mending.merchant != 0) {
            mending.weapon = contents.weapons.contains_key(&chosen.form);
        }
        self.menu.mending = Some(mending);
    }

    pub(crate) fn mending_key(&mut self, code: KeyCode) -> bool {
        let Some(mending) = self.menu.mending.as_mut() else { return false };
        let mut wish = Wish::Nothing;
        match code {
            KeyCode::ArrowUp | KeyCode::KeyW => mending.step(-1),
            KeyCode::ArrowDown | KeyCode::KeyS => mending.step(1),
            KeyCode::PageUp => mending.step(-9),
            KeyCode::PageDown => mending.step(9),
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => wish = Wish::Mend,
            KeyCode::KeyA | KeyCode::KeyQ if mending.merchant != 0 => wish = Wish::MendAll,
            KeyCode::KeyE | KeyCode::Escape | KeyCode::Tab | KeyCode::Backspace => wish = Wish::Close,
            KeyCode::F2 => self.screenshot(),
            _ => {}
        }
        self.settle_mending(wish);
        true
    }

    pub(crate) fn mending_click(&mut self) -> bool {
        let hit = self.menu.talk_at(self.cursor);
        let Some(mending) = self.menu.mending.as_mut() else { return false };
        let wish = hit.map_or(Wish::Nothing, |hit| mending.click(hit));
        self.settle_mending(wish);
        true
    }

    pub(crate) fn mending_hover(&mut self) -> bool {
        let hit = self.menu.talk_at(self.cursor);
        let Some(mending) = self.menu.mending.as_mut() else { return false };
        if let Some(hit) = hit {
            mending.hover(hit);
        }
        self.refresh_mending();
        true
    }

    fn settle_mending(&mut self, wish: Wish) {
        let Some(mending) = self.menu.mending.as_ref() else { return };
        // La même ligne peut déjà désigner une autre pièce ou un autre prix.
        if self.menu.repair_pending && matches!(wish, Wish::Mend | Wish::MendAll) {
            return;
        }
        let (merchant, item) = (mending.merchant, mending.item);
        let work: Vec<Entry> = match wish {
            Wish::Nothing => Vec::new(),
            Wish::Mend => mending.chosen().cloned().into_iter().collect(),
            Wish::MendAll => mending.entries().to_vec(),
            Wish::Close => {
                self.menu.mending = None;
                self.menu.clear_talk_hits();
                self.audio.play_interface("uimenucancel");
                if merchant != 0 {
                    self.after_talk(true);
                }
                return;
            }
        };
        if !work.is_empty() {
            let bill: i32 = work.iter().map(|entry| entry.cost).sum();
            let done = match merchant {
                0 => work.first().is_some_and(|e| self.scene.machine.repair(item, e.form, e.state, f32::from(self.current.skills[REPAIR]))),
                _ if bill > mending.caps => false,
                _ => {
                    self.scene.machine.give(self.money(), -bill);
                    work.iter().for_each(|entry| self.scene.machine.renovate(entry.form));
                    true
                }
            };
            println!("[Réparation] {} objet(s), {bill} capsule(s) : {}.", work.len(), if done { "fait" } else { "refusé" });
            self.menu.repair_pending = done;
            self.audio.play_interface(if done { "uirepairweapon" } else { "uimenucancel" });
        }
        self.menu.clear_talk_hits();
        self.refresh_mending();
        // Remis à neuf, ou plus rien à sacrifier : on revient au sac.
        if merchant == 0 && self.menu.mending.as_ref().is_some_and(|m| m.entries().is_empty()) {
            self.menu.mending = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_repair_waits_for_the_new_bill() {
        use crate::formats::esm::{EsmContents, Item};
        let mut data = EsmContents::default();
        for form in [7, 8] {
            data.items.insert(form, Item { kind: ItemKind::Weapon, weight: 1., value: 10 });
            data.durability.health.insert(form, 100.);
        }
        let mut app = App::new(crate::Options::default());
        app.scene.machine = crate::game::script::Machine::load(&data);
        app.scene.contents = std::sync::Arc::new(data);
        let caps = app.money();
        app.scene.machine.give(caps, 500);
        for form in [7, 8] {
            app.scene.machine.give(form, 1);
            app.scene.machine.equip_weapon(form);
            app.scene.machine.wear_weapon();
        }
        app.scene.machine.equip_weapon(0);
        app.menu.mending = Some(Mending::new(1, 0, String::new()));
        app.refresh_mending();
        assert_eq!(app.menu.mending.as_ref().unwrap().entries().len(), 2);
        app.mending_key(KeyCode::Enter);
        let balance = app.scene.machine.player().inventory[&caps];
        assert!(balance < 500);
        app.mending_key(KeyCode::Enter);
        app.mending_key(KeyCode::KeyA);
        assert_eq!(app.scene.machine.player().inventory[&caps], balance);
        assert_eq!(app.menu.mending.as_ref().unwrap().entries().len(), 1);
    }
}
