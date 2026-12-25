//! L'établi côté application : l'ouvrir sur les recettes connues, et faire ce que le joueur demande.

use std::collections::BTreeMap;

use winit::keyboard::KeyCode;

use crate::App;
use crate::game::craft::{Bench, Wish};

impl App {
    /// `ShowRecipeMenu` : le feu de camp, l'établi, la presse, ou un distributeur.
    pub(crate) fn open_bench(&mut self, place: u32) {
        if self.talk_menu_open() || !self.menu.has_bench() {
            return;
        }
        let contents = self.scene.contents.clone();
        let player = self.scene.machine.player_form();
        let known: Vec<u32> = contents
            .recipes
            .iter()
            .filter(|(_, recipe)| recipe.place == place)
            .filter(|(_, recipe)| self.scene.machine.holds(&recipe.conditions, player, player))
            .map(|(&form, _)| form)
            .collect();
        let mut bench = Bench::new(&contents, place, &known);
        bench.refresh(&contents, self.bag(), self.current.skills);
        println!("[Établi] {place:08X} : {} recette(s) connue(s).", known.len());
        self.menu.bench = Some(bench);
        self.menu.clear_talk_hits();
        self.pressed.clear();
        self.trigger(false);
        self.set_mouse_capture(false);
    }

    fn bag(&self) -> BTreeMap<u32, i32> {
        self.scene.machine.player().inventory.iter().map(|(&item, &count)| (item, count)).collect()
    }

    /// Une touche à l'établi. Rend `true` s'il est ouvert.
    pub(crate) fn bench_key(&mut self, code: KeyCode) -> bool {
        let Some(bench) = self.menu.bench.as_mut() else { return false };
        let mut wish = Wish::Nothing;
        match code {
            KeyCode::ArrowUp | KeyCode::KeyW => bench.step(-1),
            KeyCode::ArrowDown | KeyCode::KeyS => bench.step(1),
            KeyCode::PageUp => (0..9).for_each(|_| bench.step(-1)),
            KeyCode::PageDown => (0..9).for_each(|_| bench.step(1)),
            KeyCode::ArrowLeft => bench.turn(-1),
            KeyCode::ArrowRight | KeyCode::KeyD => bench.turn(1),
            // Les raccourcis qu'affiche l'écran du jeu : A pour accepter, X pour quitter.
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space | KeyCode::KeyA | KeyCode::KeyQ => wish = bench.confirm(),
            KeyCode::KeyX | KeyCode::KeyE | KeyCode::Escape | KeyCode::Tab | KeyCode::Backspace => wish = bench.back(),
            KeyCode::F2 => self.screenshot(),
            _ => {}
        }
        self.settle_craft(wish);
        true
    }

    pub(crate) fn bench_click(&mut self) -> bool {
        let hit = self.menu.talk_at(self.cursor);
        let Some(bench) = self.menu.bench.as_mut() else { return false };
        let wish = hit.map_or(Wish::Nothing, |hit| bench.click(hit));
        self.settle_craft(wish);
        true
    }

    fn settle_craft(&mut self, wish: Wish) {
        self.menu.clear_talk_hits();
        match wish {
            Wish::Nothing => {}
            Wish::Refused => self.audio.play_interface("uimenucancel"),
            Wish::Make { recipe, times } => {
                let contents = self.scene.contents.clone();
                let Some(recipe) = contents.recipes.get(&recipe) else { return };
                self.scene.machine.craft(&recipe.needs, &recipe.yields, times);
                println!("[Établi] {} × {times}.", recipe.name);
                if let Some(&(item, _)) = recipe.yields.first() {
                    self.item_sound(item);
                }
                self.apply_script_effects();
                let (bag, skills) = (self.bag(), self.current.skills);
                if let Some(bench) = self.menu.bench.as_mut() {
                    bench.refresh(&contents, bag, skills);
                }
            }
            Wish::Close => {
                self.menu.bench = None;
                self.audio.play_interface("uimenucancel");
                self.set_mouse_capture(true);
            }
        }
    }
}
