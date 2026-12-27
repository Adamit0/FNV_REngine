//! Jeter un objet depuis le Pip-Boy, et le retrouver par terre.
//!
//! La machine sait ce qui traîne et où (`game::script::exec::strays`) ; ici, chaque objet du lieu reçoit
//! un corps, une image et une place sous le réticule. Rien ne se retient de plus : un lieu remonté ou une
//! partie relue retrouve ses objets parce qu'il lui en manque, et c'est tout.

use winit::keyboard::KeyCode;

use crate::App;
use crate::formats::esm::{ITEM_KINDS, Reference};
use crate::game::activate::STRAY_BODY;
use crate::game::container::Dropping;
use crate::game::menu::Screen;
use crate::game::outline::Outline;
use crate::render::world::activatable;

type V3 = [f32; 3];

/// Devant soi, à bout de bras.
const ARM: f32 = 45.0;
/// L'élan de ce qu'on lâche.
const LET_GO: f32 = 70.0;

impl App {
    /// La touche Suppr ou le clic droit sur une ligne du sac. Rend `true` si l'onglet montre des objets.
    pub(crate) fn consider_drop(&mut self) -> bool {
        let view = self.menu.pipboy_view();
        let Some(&kind) = ITEM_KINDS.get(view.sub) else { return false };
        if self.menu.screen != Screen::Pipboy || view.tab != 1 || !self.world_loaded || self.menu.mending.is_some() {
            return false;
        }
        let carried = crate::game::pipboy::Carried {
            contents: &self.scene.contents,
            player: self.scene.machine.player(),
            quests: self.scene.machine.quests(),
            followed: None,
        };
        let Some(line) = carried.lines(kind).get(view.row).cloned() else { return true };
        if self.scene.machine.is_quest_item(line.form, self.scene.contents.trade.quest_items.contains(&line.form)) {
            self.tell(self.text("sDropQuestItemWarning", "Vous ne pouvez pas jeter un objet de quête."));
            self.audio.play_interface("uimenucancel");
        } else if Dropping::asks(line.count) && self.menu.has_quantity() {
            self.menu.dropping = Some(Dropping::new(line.form, line.count));
            self.audio.play_interface("uimenuok");
        } else {
            self.drop_from_bag(line.form, 1);
        }
        true
    }

    pub(crate) fn dropping_key(&mut self, code: KeyCode) -> bool {
        let Some(dropping) = self.menu.dropping.as_mut() else { return false };
        match code {
            KeyCode::ArrowUp | KeyCode::KeyW => dropping.adjust(10),
            KeyCode::ArrowDown | KeyCode::KeyS => dropping.adjust(-10),
            KeyCode::ArrowLeft | KeyCode::KeyA => dropping.adjust(-1),
            KeyCode::ArrowRight | KeyCode::KeyD => dropping.adjust(1),
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => self.settle_drop(true),
            KeyCode::Escape | KeyCode::Tab | KeyCode::KeyE | KeyCode::Backspace => self.settle_drop(false),
            _ => {}
        }
        true
    }

    pub(crate) fn dropping_click(&mut self) -> bool {
        let hit = self.menu.talk_at(self.cursor);
        let Some(dropping) = self.menu.dropping.as_mut() else { return false };
        if let Some(settled) = hit.and_then(|hit| dropping.click(hit)) {
            self.settle_drop(settled);
        }
        true
    }

    fn settle_drop(&mut self, agreed: bool) {
        let Some(dropping) = self.menu.dropping.take() else { return };
        self.menu.clear_talk_hits();
        match agreed {
            true => _ = self.drop_from_bag(dropping.item, dropping.amount),
            false => self.audio.play_interface("uimenucancel"),
        }
    }

    /// Lâche `count` exemplaires devant le joueur. Ce qui n'a pas de modèle reste dans le sac.
    pub(crate) fn drop_from_bag(&mut self, item: u32, count: i32) -> bool {
        let model = self.scene.contents.base_objects.get(&item).map(|base| base.model.clone());
        let shown = model.and_then(|path| self.broken_model(&path));
        let free = shown.is_some_and(|model| self.scene.strays().has_room(&model));
        let Some(renderer) = self.renderer.as_ref().filter(|_| free) else {
            self.audio.play_interface("uimenucancel");
            return false;
        };
        let camera = renderer.camera();
        let (yaw, feet) = (camera.yaw, self.player.feet);
        let eye = [feet[0], feet[1], feet[2] + 80.0];
        let (sin, cos) = yaw.sin_cos();
        // Contre un mur, il tombe à nos pieds plutôt que de l'autre côté.
        let arm = self.scene.solid().ray(eye, [cos, sin, 0.0], ARM + 15.0).map_or(ARM, |wall| (wall - 15.0).max(0.0));
        let at = [eye[0] + cos * arm, eye[1] + sin * arm, eye[2]];
        let pose = [[sin, -cos, 0.0, 0.0], [cos, sin, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [at[0], at[1], at[2], 1.0]];
        let Some(form) = self.scene.machine.drop_item(item, count, self.scene.here, pose) else { return false };
        self.menu.after_removal(self.scene.machine.player(), item);
        self.mount_stray(form, [cos * LET_GO, sin * LET_GO, 20.0]);
        self.item_sound(item);
        self.apply_script_effects();
        true
    }

    /// Donne à un objet jeté son corps et son image.
    fn mount_stray(&mut self, form: u32, velocity: V3) {
        let contents = self.scene.contents.clone();
        let Some(stray) = self.scene.machine.stray(form).cloned() else { return };
        let Some(base) = contents.base_objects.get(&stray.item) else { return };
        let (Some(model), Some(vfs)) = (self.broken_model(&base.model), self.vfs.clone()) else { return };
        let Some(renderer) = self.renderer.as_mut() else { return };
        let Some(body) = self.scene.strays_mut().keep(renderer, &vfs, &contents, &model, form, stray.pose, velocity) else { return };
        let position = [stray.pose[3][0], stray.pose[3][1], stray.pose[3][2]];
        let reference = Reference { form_id: form, base_id: stray.item, position, scale: 1.0, count: stray.count, ..Default::default() };
        let Some(item) = activatable(&contents, &reference) else { return };
        let reachables = self.scene.reachables_mut();
        reachables.add(item);
        if let Some(shape) = Outline::of(&model.submeshes) {
            reachables.outline(form, shape, &crate::formats::nif::NifTransform { translation: position, ..crate::formats::nif::NifTransform::identity() });
        }
        reachables.bind_body(STRAY_BODY | body, form);
    }

    /// Accorde ce qu'on voit à ce que la machine sait : un objet ramassé s'efface, un objet qui manque
    /// paraît, et celui qui a roulé le lui dit.
    pub(crate) fn tick_strays(&mut self) {
        let here = self.scene.here;
        let machine = &self.scene.machine;
        let held = self.scene.strays().held();
        let there = |form: u32| machine.stray(form).is_some_and(|s| s.place == here) && machine.is_present(form);
        let gone: Vec<u32> = held.iter().map(|&(form, _)| form).filter(|&form| !there(form)).collect();
        let new: Vec<u32> = machine.strays().map(|(form, _)| form).filter(|&form| there(form) && !held.iter().any(|h| h.0 == form)).collect();
        if let Some(renderer) = self.renderer.as_mut() {
            for form in gone {
                self.scene.strays_mut().release(renderer, form);
            }
        }
        for form in new {
            self.mount_stray(form, [0.0; 3]);
        }
        for (form, body, pose, centre) in self.scene.strays().rolling() {
            self.scene.machine.move_stray(form, pose);
            self.scene.reachables_mut().move_body(STRAY_BODY | body, centre);
        }
    }
}
