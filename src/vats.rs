//! Passage du jeu à la sélection des cibles et retour. Le menu ne connaît
//! ni les squelettes, ni les collisions, ni la machine à scripts.

use crate::game::vats::{self, Action, Aim, Limb, Selection, Target};
use crate::render::camera::vec3_dot;
use crate::{App, KeyCode, Screen};
use std::collections::HashMap;

impl App {
    pub(crate) fn highlight_vats(&mut self) {
        let Some(renderer) = &mut self.renderer else { return };
        let selected = self.menu.vats.as_ref().map(|view| {
            let (target, part) = view.current();
            (target.form, part.kind)
        });
        if !renderer.change_limb(selected) { return; }
        let Some((form, kind)) = selected else { return };
        let base = self.scene.machine.base_of(form);
        let data = self.scene.contents.clone();
        let Some(actor) = data.resolved_actor(base) else { return };
        let Some(parts) = data.body_parts.get(&actor.body_data) else { return };
        if let Some(cast) = self.scene.cast_here() {
            cast.highlight(renderer, form, parts, kind, self.menu.vats_color());
        }
    }

    fn vats_targets(&mut self) -> Option<Selection> {
        let renderer = self.renderer.as_mut()?;
        let eye = renderer.camera().position;
        let matrix = renderer.camera().build_view_projection_matrix();

        // Une commande de capture peut précéder la première animation.
        self.scene.sync_cast(renderer, self.dialogue.as_ref());
        let hour = self.scene.sky.hour();
        let cast = self.scene.cast_here()?;
        cast.animate(renderer, eye, hour, 0.);

        let machine = &self.scene.machine;
        let present: HashMap<_, _> = self
            .residents()
            .into_iter()
            .filter(|&(id, _)| id != machine.player_form() && !self.hidden.contains(&id) && machine.can_target(id))
            .map(|(id, _)| (id, machine.base_of(id)))
            .collect();
        let data = self.scene.contents.clone();
        let mut poses = Vec::new();
        self.scene.cast_here()?.visit_bones(eye, |form, position| {
            let Some(&base) = present.get(&form) else { return };
            let Some(actor) = data.resolved_actor(base) else { return };
            let Some(parts) = data.body_parts.get(&actor.body_data) else { return };
            let name = data.names.get(&base).cloned().unwrap_or(actor.name);
            let bones: Vec<_> = parts
                .iter()
                .filter_map(|part| {
                    let point = position(&part.bone)?;
                    Some((part, point, vats::project(&matrix, point)?))
                })
                .collect();
            if !bones.is_empty() {
                poses.push((form, name, bones));
            }
        });

        let aim = Aim::new(&data, &mut self.scene.machine, &self.current.skills);
        let mut targets = Vec::new();
        for (form, name, bones) in poses {
            let mut limbs = Vec::new();
            for (part, position, point) in bones {
                let Some(distance) = self.visible_distance(eye, position) else { continue };
                let chance = aim.as_ref().map(|a| a.estimate(&mut self.scene.machine, form, part, distance));
                let condition = self.scene.machine.limb(form, u32::from(part.value)) / 100.;
                limbs.push(Limb { name: part.name.clone(), kind: part.kind, point, chance, condition });
            }
            let health = self.scene.machine.health_fraction(form);
            targets.push(Target { form, name, health, limbs });
        }
        let mut view = Selection::new(targets)?;
        let ap = self.scene.machine.action_points();
        view.price(&data, &mut self.scene.machine, ap);
        Some(view)
    }

    /// Comme un tir, le rayon s'arrête au premier mur ou à la première crête.
    /// Une tête qui dépasse ne donne pas accès au reste du corps.
    fn visible_distance(&self, eye: [f32; 3], position: [f32; 3]) -> Option<f32> {
        let delta = std::array::from_fn(|i| position[i] - eye[i]);
        let distance = vec3_dot(delta, delta).sqrt();
        if !distance.is_finite() || distance <= 1. {
            return None;
        }
        let direction = delta.map(|v| v / distance);
        self.scene.solid().ray_surface(eye, direction, distance - 1., self.scene.relief()).is_none().then_some(distance)
    }

    pub(crate) fn open_vats(&mut self) {
        if !self.world_loaded || self.menu.screen != Screen::Playing || !self.in_control() || self.talk_menu_open() {
            return;
        }
        if !self.menu.has_vats() {
            self.console.print("Menu V.A.T.S. indisponible dans cette installation.");
            return;
        }
        let Some(view) = self.vats_targets() else {
            self.console.print("V.A.T.S. — aucune cible visible.");
            self.script_notices.push("Aucune cible visible.".into());
            return;
        };
        self.trigger(false);
        self.pressed.clear();
        if self.console.open {
            self.console.toggle();
        }
        self.set_mouse_capture(false);
        self.menu.vats = Some(view);
        self.describe_vats();
    }

    pub(crate) fn resize_vats(&mut self) {
        let Some(view) = &self.menu.vats else { return };
        let (target, part) = view.current();
        let (form, kind) = (target.form, part.kind);
        if let Some(mut next) = self.vats_targets() {
            next.restore(form, kind);
            self.menu.vats = Some(next);
        } else {
            self.vats_action(Action::Exit);
        }
    }

    fn describe_vats(&mut self) {
        let Some(view) = &self.menu.vats else { return };
        let (target, limb) = view.current();
        let price = view.readout().map(|s| format!(" {s}.")).unwrap_or_default();
        let chance = limb.chance.map_or_else(|| "sans estimation".into(), |n| format!("environ {n} %"));
        self.console.print(format!(
            "V.A.T.S. — {} cible(s), {} [{:08X}], {} partie(s) visible(s), {} ({chance}).{price}",
            view.count(),
            target.name,
            target.form,
            target.limbs.len(),
            limb.name,
        ));
    }

    pub(crate) fn vats_action(&mut self, action: Action) {
        let Some(view) = self.menu.vats.as_mut() else { return };
        if view.apply(action) {
            self.menu.vats = None;
            self.pressed.clear();
            self.set_mouse_capture(true);
            self.console.print("V.A.T.S. fermé.");
        } else {
            self.describe_vats();
        }
    }

    pub(crate) fn vats_key(&mut self, key: KeyCode) {
        use KeyCode::*;
        let action = match key {
            Escape | KeyV | Tab | KeyB => Action::Exit,
            ArrowLeft | KeyA => Action::NextTarget(-1),
            ArrowRight | KeyD => Action::NextTarget(1),
            ArrowUp | KeyW => Action::NextLimb(-1),
            ArrowDown | KeyS => Action::NextLimb(1),
            F2 => return self.screenshot(),
            _ => return,
        };
        self.vats_action(action);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_is_checked_for_each_bone() {
        let mut app = App::new(crate::Options::default());
        let wall = &mut app.scene.collision;
        let vertices = [[0., -50., 0.], [0., 50., 0.], [0., 50., 80.], [0., -50., 80.]];
        let id = wall.add_shape(&vertices, &[[0, 1, 2], [0, 2, 3]]).unwrap();
        wall.place(id, [100., 0., 0.], [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], 1.);
        let eye = [0., 0., 60.];
        assert_eq!(app.visible_distance(eye, eye), None);
        assert_eq!(app.visible_distance(eye, [50., 0., 60.]), Some(50.));
        assert_eq!(app.visible_distance(eye, [200., 0., 60.]), None);
        assert!(app.visible_distance(eye, [200., 0., 130.]).is_some());
    }

    #[test]
    fn targeting_suspends_time_movement_and_saves_until_exit() {
        let mut app = App::new(crate::Options::default());
        app.world_loaded = true;
        app.menu.go_to(Screen::Playing);
        assert!(app.can_save_here());
        app.character.action_points = 85.;
        let initial = (app.scene.sky.hour(), app.player.feet, app.scene.machine.player().clip);
        let selection = || {
            Selection::new(vec![Target {
                form: 42,
                name: String::new(),
                health: 1.,
                limbs: vec![Limb { name: String::new(), kind: 0, point: [0.5, 0.5], chance: Some(50), condition: 1. }],
            }])
        };
        for close in [KeyCode::KeyV, KeyCode::Escape, KeyCode::Tab] {
            app.menu.vats = selection();
            app.pressed.insert(KeyCode::KeyW);
            assert!(!app.can_save_here());
            for key in [KeyCode::F5, KeyCode::F9, KeyCode::KeyE, KeyCode::Enter] {
                app.vats_key(key);
            }
            app.frame(30.);
            assert!(app.menu.vats.is_some());
            assert_eq!(app.character.action_points, 85.);
            assert_eq!((app.scene.sky.hour(), app.player.feet, app.scene.machine.player().clip), initial);
            app.vats_key(close);
            assert!(app.menu.vats.is_none() && app.pressed.is_empty());
            assert!(app.can_save_here());
        }
        app.menu.vats = selection();
        app.menu.go_to(Screen::Main);
        assert!(app.menu.vats.is_none());
    }
}
