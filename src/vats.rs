//! Passage du jeu à la sélection des cibles et retour. Le menu ne connaît
//! ni les squelettes, ni les collisions, ni la machine à scripts.
//!
//! Comme dans le jeu, la vue se tourne vers la cible et se resserre sur elle. Les chances, elles,
//! restent celles qu'on avait d'où l'on se tenait en ouvrant.

use crate::game::vats::flight::Flight;
use crate::game::vats::{self, Action, Aim, Limb, Outcome, Refusal, Selection, Target};
use crate::playback::Playback;
use crate::render::camera::vec3_dot;
use crate::{App, KeyCode, Screen};
use std::collections::HashMap;

/// La vue pendant le V.A.T.S. : d'où elle est partie, et où elle en est.
pub(crate) struct Focus {
    position: [f32; 3],
    yaw: f32,
    pitch: f32,
    fovy: f32,
    /// La cible regardée, et la vue au moment où l'on s'est tourné vers elle.
    target: u32,
    from: View,
    now: View,
    since: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct View {
    position: [f32; 3],
    look: [f32; 3],
    fovy: f32,
}

/// Le corps entier tient au moins dans l'image, avec un peu d'air : 170 unités pour les 128 d'un
/// habitant. Sans quoi une cible à bout portant ne montrerait que son torse.
const ROOM: f32 = 170.;

/// Le champ vertical, en radians, pour une cible à `distance` quand la vue ordinaire a `fovy`.
fn zoom(data: &crate::formats::esm::EsmContents, fovy: f32, distance: f32) -> f32 {
    let (near, far) = (data.setting("fVATSTargetFOVMultNear", 50.), data.setting("fVATSTargetFOVMultFar", 34.));
    let k = (distance / data.setting("fVATSTargetFOVMultFarDist", 2750.).max(1.)).clamp(0., 1.);
    let wanted = fovy * (near + (far - near) * k) / 100.;
    wanted.max((ROOM * 0.5 / distance.max(1.)).atan() * 2.).min(fovy)
}

impl App {
    /// Une image du choix des cibles : la vue finit de se tourner, les repères la suivent.
    pub(crate) fn tick_vats(&mut self, dt: f32) {
        let Some(view) = &self.menu.vats else { return };
        let (target, _) = view.current();
        let (form, heart) = (target.form, target.heart());
        let Some(focus) = self.focus.as_ref() else { return };
        let home = focus.position;
        let delta: [f32; 3] = std::array::from_fn(|k| heart[k] - home[k]);
        let far = vec3_dot(delta, delta).sqrt().max(1.);
        let way = delta.map(|v| v / far);
        // Une cible lointaine attire la caméra : elle avance vers elle, sans traverser les murs.
        let ahead = (far - self.scene.contents.setting("fVATSCameraDollyMin", 1536.)).max(0.);
        let ahead = match self.scene.solid().ray_surface(home, way, ahead + 20., self.scene.relief()) {
            Some((hit, ..)) => (hit - 20.).clamp(0., ahead),
            None => ahead,
        };
        let goal = View {
            position: std::array::from_fn(|k| home[k] + way[k] * ahead),
            look: way,
            fovy: zoom(&self.scene.contents, focus.fovy, far - ahead),
        };
        let time = self.scene.contents.setting("fVATSCameraDollyTime", 0.38).max(0.01);
        let Some(focus) = self.focus.as_mut() else { return };
        if focus.target != form {
            (focus.target, focus.from, focus.since) = (form, focus.now, 0.);
        }
        focus.since += dt;
        let k = (focus.since / time).clamp(0., 1.);
        let k = k * k * (3. - 2. * k);
        let mix = |a: [f32; 3], b: [f32; 3]| -> [f32; 3] { std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k) };
        let look = mix(focus.from.look, goal.look);
        let size = vec3_dot(look, look).sqrt().max(1e-3);
        focus.now = View {
            position: mix(focus.from.position, goal.position),
            look: look.map(|v| v / size),
            fovy: focus.from.fovy + (goal.fovy - focus.from.fovy) * k,
        };
        let now = focus.now;
        let Some(renderer) = self.renderer.as_mut() else { return };
        renderer.set_field_of_view(now.fovy.to_degrees());
        renderer.set_camera_view(now.position, now.look, [0., 0., 1.]);
        let matrix = renderer.camera().build_view_projection_matrix();
        if let Some(view) = &mut self.menu.vats {
            view.reproject(&matrix);
        }
    }

    /// La vue gardée tant que la première attaque n'a pas commencé.
    pub(crate) fn focus_view(&self) -> Option<([f32; 3], [f32; 3])> {
        self.focus.as_ref().map(|f| (f.now.position, f.now.look))
    }

    fn enter_focus(&mut self) {
        let Some(renderer) = &self.renderer else { return };
        let camera = renderer.camera();
        let now = View { position: camera.position, look: camera.forward(), fovy: camera.fovy };
        self.focus = Some(Focus {
            position: camera.position,
            yaw: camera.yaw,
            pitch: camera.pitch,
            fovy: camera.fovy,
            target: 0,
            from: now,
            now,
            since: 0.,
        });
    }

    /// Rend la vue telle qu'elle était, d'où qu'on sorte.
    pub(crate) fn leave_focus(&mut self) {
        let (Some(focus), Some(renderer)) = (self.focus.take(), self.renderer.as_mut()) else { return };
        renderer.set_field_of_view(focus.fovy.to_degrees());
        renderer.set_camera_pose(focus.position, focus.yaw.to_degrees(), focus.pitch.to_degrees());
    }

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
        let (cast, solid) = self.scene.cast_with_scenery(self.scene.here)?;
        cast.animate(renderer, solid, eye, hour, 0.);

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
                .filter_map(|part| Some((part, position(&part.bone)?)))
                .collect();
            // Il suffit d'apercevoir quelqu'un : la vue se tournera vers lui, tête comprise.
            if bones.iter().any(|&(_, point)| vats::project(&matrix, point).is_some()) {
                poses.push((form, name, bones));
            }
        });

        let aim = Aim::new(&data, &mut self.scene.machine, &self.current.skills);
        let form = vats::in_hand(&self.scene.machine);
        let flight = Flight::for_weapon(&data, &mut self.scene.machine, form, self.scene.movement.gravity);
        let hand = self.chest();
        let mut targets = Vec::new();
        for (form, name, bones) in poses {
            let mut limbs = Vec::new();
            // Un coup se mesure d'un corps à l'autre, une balle de l'œil au membre.
            let apart = aim.as_ref().and_then(|a| a.reach).map(|_| self.apart(form));
            for (part, position) in bones {
                let Some(distance) = self.visible_distance(eye, position) else { continue };
                let chance = aim.as_ref().map(|a| {
                    if flight.is_some() && self.vats_line(form, hand, Some(position), flight).is_none() {
                        return 0;
                    }
                    a.estimate(&mut self.scene.machine, form, part, apart.unwrap_or(distance))
                });
                let condition = self.scene.machine.limb(form, u32::from(part.value)) / 100.;
                limbs.push(Limb { name: part.name.clone(), kind: part.kind, world: position, point: [0.5; 2], chance, condition });
            }
            let health = self.scene.machine.health_fraction(form);
            targets.push(Target { form, name, health, limbs });
        }
        // De gauche à droite d'après ce qu'on voit à cet instant.
        for limb in targets.iter_mut().flat_map(|t| &mut t.limbs) {
            limb.point = vats::place(&matrix, limb.world).unwrap_or(limb.point);
        }
        let mut view = Selection::new(targets)?;
        let ap = self.scene.machine.action_points();
        view.price(&data, &mut self.scene.machine, ap);
        Some(view)
    }

    /// Ce qui sépare le joueur d'un habitant au sol, ou l'infini s'ils ne sont pas au même niveau.
    pub(crate) fn apart(&self, form: u32) -> f32 {
        /// De quoi se battre dans un escalier, pas d'un étage à l'autre.
        const LEVEL: f32 = 90.;
        let [x, y, z] = self.player.feet;
        match self.residents().into_iter().find(|&(id, _)| id == form) {
            Some((_, at)) if (at[2] - z).abs() <= LEVEL => (at[0] - x).hypot(at[1] - y),
            _ => f32::INFINITY,
        }
    }

    /// Entre le choix et chaque départ, la cible peut s'être abritée. Repartir du tireur,
    /// même si la caméra du ralenti voit encore le membre de l'autre côté du mur.
    pub(crate) fn vats_line(
        &self, form: u32, from: [f32; 3], limb: Option<[f32; 3]>, flight: Option<Flight>,
    ) -> Option<[f32; 3]> {
        if self.hidden.contains(&form) {
            return None;
        }
        limb.filter(|&at| match flight {
            None => self.visible_distance(from, at).is_some(),
            Some(flight) => flight.clear(from, at, |a, b, last| {
                self.clear_distance(a, b, if last { 1. } else { 0. }).is_some()
            }),
        })
    }

    /// Comme un tir, le rayon s'arrête au premier mur ou à la première crête.
    /// Une tête qui dépasse ne donne pas accès au reste du corps.
    fn visible_distance(&self, eye: [f32; 3], position: [f32; 3]) -> Option<f32> {
        self.clear_distance(eye, position, 1.)
    }

    // Une unité de marge devant l'os, aucune entre deux segments d'une trajectoire.
    fn clear_distance(&self, eye: [f32; 3], position: [f32; 3], margin: f32) -> Option<f32> {
        let delta = std::array::from_fn(|i| position[i] - eye[i]);
        let distance = vec3_dot(delta, delta).sqrt();
        if !distance.is_finite() || distance <= margin {
            return None;
        }
        let direction = delta.map(|v| v / distance);
        self.scene.solid().ray_surface(eye, direction, distance - margin, self.scene.relief()).is_none().then_some(distance)
    }

    pub(crate) fn open_vats(&mut self) {
        if !self.world_loaded || self.menu.screen != Screen::Playing || !self.in_control() || self.talk_menu_open() || self.player.swimming {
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
        self.let_go();
        self.pressed.clear();
        if self.console.open {
            self.console.toggle();
        }
        self.set_mouse_capture(false);
        self.enter_focus();
        self.menu.vats = Some(view);
        // Les bras et le corps s'effacent : la vue passe devant eux.
        self.tick_third_person(0.);
        self.tick_vats(0.);
        self.audio.play_interface("uivatsenter");
        self.describe_vats();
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
        let before = view.current().0.form;
        let outcome = view.apply(action);
        let moved = view.current().0.form != before;
        match outcome {
            Outcome::Moved => {
                match action {
                    Action::NextTarget(_) if moved => self.audio.play_interface("uivatsselecttarget"),
                    Action::NextLimb(_) => self.audio.play_interface("uivatsmove"),
                    _ => {}
                }
                self.describe_vats();
            }
            Outcome::Queued => {
                self.audio.play_interface("uivatsselecttargetpart");
                self.describe_queue();
            }
            Outcome::Removed => {
                self.audio.play_interface("uivatsinsufficientap");
                self.describe_queue();
            }
            Outcome::Refused(why) => {
                self.audio.play_interface("uivatsinsufficientap");
                let text = |name, fallback| self.scene.contents.text(name, fallback).to_owned();
                let reason = match why {
                    Refusal::LowPoints => format!("{} {}", text("sStatsAP", "PA"), text("sVATSMessageLowAP", "Limités").to_lowercase()),
                    Refusal::NoAmmo => text("sVATSMessageNoAmmo", "Vous n'avez pas assez de munitions."),
                    Refusal::NoChance => text("sVATSMessageZeroChance", "Aucune chance de frapper."),
                    Refusal::NoGun => "cette arme ne se vise pas dans le V.A.T.S.".into(),
                };
                self.console.print(format!("V.A.T.S. — {reason}"));
            }
            Outcome::Accepted => self.play_queue(),
            Outcome::Closed => {
                self.menu.vats = None;
                self.leave_focus();
                self.pressed.clear();
                self.set_mouse_capture(true);
                self.audio.play_interface("uivatsexit");
                self.console.print("V.A.T.S. fermé.");
            }
        }
    }

    fn describe_queue(&mut self) {
        let Some(view) = &self.menu.vats else { return };
        let limbs: Vec<_> = view.queue().iter().map(|o| format!("{} ({} %)", o.limb, o.chance)).collect();
        let (count, cost) = (limbs.len(), view.reserved());
        self.console.print(format!("V.A.T.S. — file de {count} : {} — {cost:.1} PA.", limbs.join(", ")));
    }

    /// Le joueur accepte : l'écran se ferme et la file se joue.
    fn play_queue(&mut self) {
        let Some(mut view) = self.menu.vats.take() else { return };
        self.pressed.clear();
        self.set_mouse_capture(true);
        self.audio.play_interface("uivatsready");
        // L'arme rangée se sort d'abord, comme au premier clic en jeu.
        let out = self.scene.machine.player().weapon_out;
        self.scene.machine.set_weapon_out(true);
        let pause = if out { self.scene.contents.setting("fVATSPlaybackDelay", 0.17) } else { 0.7 };
        let feet = self.player.feet;
        let heart = view.current().0.heart();
        let yaw = (heart[1] - feet[1]).atan2(heart[0] - feet[0]);
        let weapon = vats::in_hand(&self.scene.machine);
        self.playback = Some(Playback::new(view.take_queue(), weapon, yaw, pause));
    }

    pub(crate) fn vats_keyboard_hints(&mut self) {
        if let Some(view) = self.menu.vats.as_mut()
            && self.window.as_ref().is_some_and(|w| w.has_focus())
        {
            view.button_hints(None);
        }
    }

    /// Le clic gauche attaque le membre visé, comme la gâchette de la manette.
    pub(crate) fn vats_click(&mut self) {
        let Some(action) = self.menu.vats.as_ref().and_then(|view| view.at(self.cursor)) else { return };
        self.vats_keyboard_hints();
        if let (Action::Pick(_), Some(view)) = (action, self.menu.vats.as_mut()) {
            view.apply(action);
            return self.vats_action(Action::Attack);
        }
        self.vats_action(action);
    }

    pub(crate) fn vats_key(&mut self, key: KeyCode) {
        self.vats_key_from(key, false);
    }

    pub(crate) fn vats_key_from(&mut self, key: KeyCode, keyboard: bool) {
        use KeyCode::*;
        let action = match key {
            Escape | KeyV | Tab => Action::Exit,
            KeyB | Backspace => Action::Back,
            KeyE => Action::Accept,
            Enter | NumpadEnter | Space => Action::Attack,
            ArrowLeft | KeyA => Action::NextTarget(-1),
            ArrowRight | KeyD => Action::NextTarget(1),
            ArrowUp | KeyW => Action::NextLimb(-1),
            ArrowDown | KeyS => Action::NextLimb(1),
            F2 => return self.screenshot(),
            _ => return,
        };
        if keyboard {
            self.vats_keyboard_hints();
        }
        self.vats_action(action);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cover(app: &mut App) {
        let wall = &mut app.scene.collision;
        let vertices = [[0., -50., 0.], [0., 50., 0.], [0., 50., 80.], [0., -50., 80.]];
        let id = wall.add_shape(&vertices, &[[0, 1, 2], [0, 2, 3]]).unwrap();
        wall.place(id, [100., 0., 0.], [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], 1.);
    }

    #[test]
    fn cover_is_checked_for_each_bone() {
        let mut app = App::new(crate::Options::default());
        cover(&mut app);
        let eye = [0., 0., 60.];
        assert_eq!(app.visible_distance(eye, eye), None);
        assert_eq!(app.visible_distance(eye, [50., 0., 60.]), Some(50.));
        assert_eq!(app.visible_distance(eye, [200., 0., 60.]), None);
        assert!(app.visible_distance(eye, [200., 0., 130.]).is_some());
    }

    #[test]
    fn the_shooter_must_still_see_the_chosen_bone_at_release() {
        let mut app = App::new(crate::Options::default());
        let from = [0., 0., 60.];
        let bone = Some([200., 0., 60.]);
        assert_eq!(app.vats_line(1, from, bone, None), bone);
        assert_eq!(app.vats_line(1, from, None, None), None, "perdre l'os ne vise pas le torse");
        app.hidden.insert(1);
        assert_eq!(app.vats_line(1, from, bone, None), None);
        app.hidden.remove(&1);

        cover(&mut app);
        assert_eq!(app.vats_line(1, from, bone, None), None);
        assert_eq!(app.vats_line(1, [150., 0., 60.], bone, None), bone, "depuis la caméra");
        let head = Some([200., 0., 130.]);
        assert_eq!(app.vats_line(1, from, head, None), head);
    }

    #[test]
    fn a_visible_bone_under_a_roof_can_be_out_of_reach_for_a_knife() {
        use crate::formats::esm::{EsmContents, Projectile, Weapon};
        let mut app = App::new(crate::Options::default());
        let mut data = EsmContents::default();
        data.weapons.insert(1, Weapon { anim_type: 13, projectile: 4, ..Default::default() });
        data.projectiles.insert(4, Projectile { speed: 100., gravity: 1., range: 500. });
        let toss = Flight::for_weapon(&data, &mut app.scene.machine, 1, 100.).unwrap();
        let from = [0., 0., 60.];
        let to = Some([100., 0., 60.]);
        assert_eq!(app.vats_line(2, from, to, Some(toss)), to);
        // À la limite de portée le sommet est à 85, au-dessus du plafond à 80.
        let roof = &mut app.scene.collision;
        let vertices = [[0., -50., 0.], [0., 50., 0.], [100., 50., 0.], [100., -50., 0.]];
        let id = roof.add_shape(&vertices, &[[0, 1, 2], [0, 2, 3]]).unwrap();
        roof.place(id, [0., 0., 80.], [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], 1.);
        assert_eq!(app.vats_line(2, from, to, None), to);
        assert_eq!(app.vats_line(2, from, to, Some(toss)), None);
    }

    #[test]
    fn the_view_tightens_on_a_far_target_and_never_widens() {
        let data = crate::formats::esm::EsmContents::default();
        let fovy = 55f32.to_radians();
        assert_eq!(zoom(&data, fovy, 60.), fovy, "à bout portant, la vue ordinaire");
        assert!((zoom(&data, fovy, 2750.) - fovy * 0.34).abs() < 1e-4);
        let near = zoom(&data, fovy, 400.);
        assert!(near < fovy && near > fovy * 0.34);
        assert!((400. * (near / 2.).tan() * 2.) >= ROOM - 0.1);
    }

    #[test]
    fn accepting_plays_the_queue_and_takes_the_controls_away() {
        let mut app = App::new(crate::Options::default());
        app.world_loaded = true;
        app.menu.go_to(Screen::Playing);
        let mut data = crate::formats::esm::EsmContents::default();
        data.weapons.insert(1, crate::formats::esm::Weapon { anim_type: 3, vats_cost: Some(17.), ..Default::default() });
        app.scene.machine = crate::game::script::Machine::load(&data);
        app.scene.machine.equip_weapon(1);
        let limb = Limb { name: "Tronc".into(), kind: 0, world: [0., 90., 70.], point: [0.5, 0.5], chance: Some(50), condition: 1. };
        let mut view = Selection::new(vec![Target { form: 42, name: String::new(), health: 1., limbs: vec![limb] }]).unwrap();
        view.price(&data, &mut app.scene.machine, 40.);
        app.menu.vats = Some(view);
        app.vats_key(KeyCode::KeyE);
        assert!(app.playback.is_none() && app.menu.vats.is_some(), "file vide");
        app.vats_key(KeyCode::Enter);
        app.vats_key(KeyCode::Enter);
        app.vats_key(KeyCode::Enter);
        assert_eq!(app.menu.vats.as_ref().unwrap().reserved(), 34.);
        app.vats_key(KeyCode::KeyE);
        let play = app.playback.as_ref().unwrap();
        assert!((play.yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-5 && play.victim().is_some());
        assert!(app.menu.vats.is_none() && !app.in_control() && !app.can_save_here());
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
                limbs: vec![Limb { name: String::new(), kind: 0, world: [0.; 3], point: [0.5, 0.5], chance: Some(50), condition: 1. }],
            }])
        };
        for close in [KeyCode::KeyV, KeyCode::Escape, KeyCode::Tab] {
            app.menu.vats = selection();
            app.pressed.insert(KeyCode::KeyW);
            assert!(!app.can_save_here());
            // Sans arme à feu, rien ne s'ajoute à la file : accepter ne fait rien non plus.
            for key in [KeyCode::F5, KeyCode::F9, KeyCode::Enter, KeyCode::KeyE] {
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
