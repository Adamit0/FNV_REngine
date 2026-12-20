//! Ce qui relie la machine à scripts au monde : les conversations, les volumes de déclenchement,
//! les meubles, et les paquets d'IA que les quêtes font changer.
//!
//! La machine décide — elle exécute le code du plugin — mais ne voit rien : ni où sont les gens,
//! ni ce que le joueur presse. Ce module lui apporte ces faits et applique ce qu'elle demande.
//! Il ne connaît aucune quête : le réveil chez Doc Mitchell n'y est écrit nulle part, il découle
//! de `VCG01` et des scripts qu'elle déclenche.

use winit::keyboard::KeyCode;

use crate::formats::esm::{self, package};
use crate::game::dialogue::{Cue, Dialogue};
use crate::game::character::{SKILLS, SPECIAL};
use crate::game::script::{Effect, Menu as ScriptMenu, actor_value_code};
use crate::game::talk::{DialogView, MessageView};
use crate::App;

/// Où une quête a envoyé un personnage.
pub(crate) struct Directed {
    package: u32,
    goal: [f32; 3],
    /// La référence visée par le paquet : le fauteuil où s'asseoir, le marqueur où attendre.
    target: u32,
    /// Le but est un meuble : il s'y assoit en arrivant.
    furniture: bool,
    /// Un paquet de dialogue : il engage la conversation quand le joueur est à portée.
    talk: bool,
    arrived: bool,
}

/// Distance à laquelle un personnage est arrivé, en unités : une demi-largeur de lit.
const ARRIVED: f32 = 72.0;
/// Distance à laquelle un paquet de dialogue aborde le joueur : un peu plus de six mètres,
/// celle à laquelle Doc vous interpelle sur le pas de sa porte.
const ADDRESS: f32 = 450.0;
/// Hauteur du point du joueur que testent les volumes : le bassin plutôt que les pieds, qui
/// frôlent le bas d'un volume posé au ras du sol.
const PLAYER_CENTER: f32 = 40.0;
/// Portée à laquelle on adresse la parole à quelqu'un.
const TALK_REACH: f32 = 220.0;
/// Hauteur de la tête d'un personnage, que vise le réticule pour lui parler.
const HEAD: f32 = 110.0;

impl App {
    /// Le menu de dialogue, la boîte de message ou la saisie du nom est ouvert : le jeu est en
    /// mode menu, les blocs `GameMode` s'arrêtent et les minuteries des quêtes avec eux.
    pub(crate) fn talk_menu_open(&self) -> bool {
        self.message_box.is_some()
            || self.name_entry.is_some()
            || self.dialogue.as_ref().is_some_and(Dialogue::menu_open)
    }

    /// Ce que le HUD doit montrer de la parole : (sous-titre, dialogue, message, nom).
    pub(crate) fn talk_views(&self) -> (Option<String>, Option<DialogView>, Option<MessageView>, Option<String>) {
        let subtitle = self.dialogue.as_ref().and_then(|d| d.subtitle()).map(|(_, text)| text.to_string());
        let dialog = self.dialogue.as_ref().and_then(|d| d.current.as_ref()).filter(|c| c.menu).map(|c| DialogView {
            name: c.name.clone(),
            text: c.line.as_ref().map(|l| l.text.clone()),
            choices: c.choices.iter().map(|choice| choice.text.clone()).collect(),
            selected: c.selected,
        });
        let message = self.message_box.as_ref().map(|(_, view)| view.clone());
        (subtitle, dialog, message, self.name_entry.clone())
    }

    /// Applique ce que la machine demande de la parole et des personnages. Rend `false` pour un
    /// effet qui n'est pas de son ressort.
    pub(crate) fn apply_talk_effect(&mut self, effect: &Effect) -> bool {
        let headless = self.opts.screenshot.is_some();
        match *effect {
            Effect::Say { speaker, topic, target } => {
                if let Some(dialogue) = self.dialogue.as_mut() {
                    dialogue.say(speaker, topic, target);
                }
            }
            Effect::Converse { speaker, target, topic } => self.converse(speaker, target, topic),
            Effect::Reconsider(actor) => self.reconsider(actor),
            Effect::Ask { message, owner } => {
                let contents = &self.scene.contents;
                let Some(entry) = contents.message_boxes.get(&message) else {
                    self.scene.machine.answer(owner, 0);
                    return true;
                };
                match headless {
                    // Une capture n'a personne pour répondre : le premier bouton.
                    true => self.scene.machine.answer(owner, 0),
                    false => {
                        let view = MessageView {
                            title: String::new(),
                            text: entry.title.clone(),
                            buttons: entry.buttons.clone(),
                            selected: 0,
                        };
                        self.message_box = Some((owner, view));
                        self.set_mouse_capture(false);
                    }
                }
            }
            Effect::Open(menu) => self.open_menu(menu),
            _ => return false,
        }
        true
    }

    /// Un écran de création du personnage. Le nom passe par l'écran du jeu ; les autres —
    /// Reflectron, VIGUEUR, compétences et traits — n'existent pas encore et se referment
    /// aussitôt, ce qui laisse la quête reprendre exactement comme si le joueur les avait
    /// validés sans rien changer.
    fn open_menu(&mut self, menu: ScriptMenu) {
        match menu {
            ScriptMenu::Name if self.opts.screenshot.is_none() => {
                self.name_entry = Some(self.character.name.clone());
                self.set_mouse_capture(false);
                return;
            }
            ScriptMenu::TagSkills => self.tag_skills_from_test(),
            _ => {}
        }
        self.scene.machine.menu_closed(menu);
    }

    /// Les trois compétences les mieux notées au test de Doc, marquées sans menu.
    ///
    /// Chaque réponse du test incrémente une variable de `VCG01Test` nommée d'après une
    /// compétence (`nSneak`, `nMedicine`…). Le jeu propose ensuite les trois premières, que le
    /// joueur peut changer ; sans écran, on les accepte.
    fn tag_skills_from_test(&mut self) {
        let contents = self.scene.contents.clone();
        let Some(&test) = contents.forms_by_name.get("vcg01test") else { return };
        // `nBigGuns` reste déclarée mais la compétence n'existe plus : on l'écarte.
        let mut scores: Vec<(f32, u32)> = self
            .scene
            .machine
            .quest_variables(test)
            .into_iter()
            .filter_map(|(name, value)| {
                let skill = name.strip_prefix('n')?;
                let code = actor_value_code(skill).filter(|&c| c != 33 && c >= 32)?;
                Some((value, code))
            })
            .collect();
        scores.sort_by(|a, b| b.0.total_cmp(&a.0));
        let tags: Vec<u32> = scores.iter().take(3).map(|&(_, form)| form).collect();
        println!("[VCG01] Compétences marquées d'après le test : {}.", tags.len());
        self.scene.machine.tag_skills(tags);
    }

    /// Recopie la fiche du joueur dans la machine : `VCG01` lit ses S.P.E.C.I.A.L. pour choisir
    /// ce que Doc dira du testeur de VIGUEUR, et le test psychologique pour pondérer les
    /// compétences.
    pub(crate) fn sync_player_values(&mut self) {
        for (index, special) in SPECIAL.iter().enumerate() {
            if let Some(code) = actor_value_code(special.editor_id()) {
                self.scene.machine.set_actor_value(code, f32::from(self.character.special[index]));
            }
        }
        for (index, skill) in SKILLS.iter().enumerate() {
            if let Some(code) = actor_value_code(skill.editor_id) {
                self.scene.machine.set_actor_value(code, f32::from(self.character.skills[index]));
            }
        }
    }

    fn converse(&mut self, speaker: u32, target: u32, topic: u32) {
        let Some(vfs) = self.vfs.clone() else { return };
        let Some(dialogue) = self.dialogue.as_mut() else { return };
        let contents = self.scene.contents.clone();
        if dialogue.converse(speaker, target, topic, &contents, &mut self.scene.machine, &vfs) {
            self.set_mouse_capture(false);
        }
    }

    /// Fait avancer la parole : phrase en cours, `SayTo` en attente, voix.
    pub(crate) fn tick_dialogue(&mut self, dt: f32) {
        let Some(vfs) = self.vfs.clone() else { return };
        let contents = self.scene.contents.clone();
        let was_open = self.talk_menu_open();
        if let Some(dialogue) = self.dialogue.as_mut() {
            dialogue.update(dt, &contents, &mut self.scene.machine, &vfs);
            // Une capture n'a personne pour choisir : la première réponse, tant que la scène du
            // réveil se joue. Une conversation ouverte à la console reste affichée.
            if self.opts.screenshot.is_some() && self.wake.is_some() {
                dialogue.choose(&contents, &mut self.scene.machine, &vfs);
            }
        }
        self.play_cue();
        self.after_talk(was_open);
    }

    /// Lance ou coupe la voix que le dialogue demande.
    fn play_cue(&mut self) {
        let Some(cue) = self.dialogue.as_mut().and_then(|d| d.cue.take()) else { return };
        if let Some(id) = self.voice.take() {
            self.audio.stop_voice(id);
        }
        if let Cue::Play(Some(clip)) = cue {
            self.voice = self.audio.play_clip(clip);
        }
    }

    /// Après un geste dans la parole : ce que les scripts des répliques ont demandé, et la
    /// souris rendue au regard si le dernier menu s'est refermé.
    fn after_talk(&mut self, was_open: bool) {
        self.play_cue();
        self.apply_script_effects();
        if was_open && !self.talk_menu_open() && self.wake.is_none() {
            self.set_mouse_capture(true);
        }
    }

    /// Une touche, tant que la parole tient le jeu. Rend `true` si elle a servi.
    pub(crate) fn talk_key(&mut self, code: KeyCode) -> bool {
        let was_open = self.talk_menu_open();
        if let Some((owner, view)) = self.message_box.as_mut() {
            match code {
                KeyCode::ArrowUp | KeyCode::KeyW => view.selected = view.selected.saturating_sub(1),
                KeyCode::ArrowDown | KeyCode::KeyS => {
                    view.selected = (view.selected + 1).min(view.buttons.len().saturating_sub(1))
                }
                KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space | KeyCode::KeyE => {
                    let (owner, index) = (*owner, view.selected);
                    self.answer_box(owner, index);
                }
                KeyCode::F2 => self.screenshot(),
                _ => {}
            }
            return true;
        }
        let Some(vfs) = self.vfs.clone() else { return false };
        let contents = self.scene.contents.clone();
        let Some(dialogue) = self.dialogue.as_mut() else { return false };
        let menu = dialogue.menu_open();
        let speaking = dialogue.current.as_ref().is_some_and(|c| c.line.is_some());
        match code {
            KeyCode::ArrowUp | KeyCode::KeyW if menu => dialogue.select(-1),
            KeyCode::ArrowDown | KeyCode::KeyS if menu => dialogue.select(1),
            // Passer une phrase : dans le menu comme dans le jeu, et en sous-titre tant que le
            // joueur est cloué au lit — sinon Espace est le saut.
            KeyCode::Space | KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::KeyE
                if speaking && (menu || self.wake.is_some()) =>
            {
                dialogue.skip(&contents, &mut self.scene.machine, &vfs)
            }
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space | KeyCode::KeyE if menu => {
                dialogue.choose(&contents, &mut self.scene.machine, &vfs)
            }
            KeyCode::Tab | KeyCode::Escape if menu => dialogue.leave(&mut self.scene.machine),
            KeyCode::F2 if menu => self.screenshot(),
            _ => return menu,
        }
        self.after_talk(was_open);
        true
    }

    fn answer_box(&mut self, owner: u32, index: usize) {
        self.message_box = None;
        self.audio.play_interface("uimenuok");
        self.scene.machine.answer(owner, index);
        self.after_talk(true);
    }

    /// Un clic, tant qu'un menu de la parole est ouvert. Rend `true` s'il l'est.
    pub(crate) fn talk_click(&mut self) -> bool {
        if !self.talk_menu_open() || self.name_entry.is_some() {
            return self.name_entry.is_some();
        }
        let hit = self.menu.talk_at(self.cursor);
        if let Some((owner, _)) = self.message_box.as_ref() {
            if let Some(index) = hit {
                let owner = *owner;
                self.answer_box(owner, index);
            }
            return true;
        }
        let Some(vfs) = self.vfs.clone() else { return true };
        let contents = self.scene.contents.clone();
        if let Some(dialogue) = self.dialogue.as_mut() {
            let speaking = dialogue.current.as_ref().is_some_and(|c| c.line.is_some());
            match (speaking, hit) {
                (true, _) => dialogue.skip(&contents, &mut self.scene.machine, &vfs),
                (false, Some(index)) => {
                    dialogue.hover(index);
                    dialogue.choose(&contents, &mut self.scene.machine, &vfs);
                }
                (false, None) => return true,
            }
        }
        self.after_talk(true);
        true
    }

    pub(crate) fn talk_hover(&mut self) {
        let Some(index) = self.menu.talk_at(self.cursor) else { return };
        if let Some((_, view)) = self.message_box.as_mut() {
            view.selected = index;
        } else if let Some(dialogue) = self.dialogue.as_mut() {
            dialogue.hover(index);
        }
    }

    /// La saisie du nom (`GetPlayerName`).
    pub(crate) fn name_key(&mut self, code: KeyCode, text: Option<&str>, repeat: bool) {
        let Some(name) = self.name_entry.as_mut() else { return };
        match code {
            KeyCode::Enter | KeyCode::NumpadEnter if !repeat => {
                let chosen = name.trim().to_owned();
                if !chosen.is_empty() {
                    self.character.name = chosen;
                }
                self.name_entry = None;
                self.audio.play_interface("uimenuok");
                self.scene.machine.menu_closed(ScriptMenu::Name);
                self.after_talk(true);
            }
            KeyCode::Backspace => {
                name.pop();
            }
            KeyCode::F2 if !repeat => self.screenshot(),
            _ => {
                // Vingt-quatre caractères, la limite du champ du jeu.
                let free = 24usize.saturating_sub(name.chars().count());
                name.extend(text.unwrap_or("").chars().filter(|c| !c.is_control()).take(free));
            }
        }
    }

    // --- Les personnages ------------------------------------------------------------------

    /// Où se trouve une référence de la pièce : un habitant là où il marche, sinon là où
    /// l'éditeur l'a posée.
    fn position_of(&self, form: u32) -> Option<[f32; 3]> {
        if let Some(position) = self.residents().into_iter().find(|&(r, _)| r == form).map(|(_, p)| p) {
            return Some(position);
        }
        let room = self.scene.contents.interiors.get(&self.scene.here)?;
        room.references.iter().chain(&room.actors).find(|r| r.form_id == form).map(|r| r.position)
    }

    /// Les habitants animés de la pièce, par référence.
    pub(crate) fn residents(&self) -> Vec<(u32, [f32; 3])> {
        let cast = match self.scene.here {
            0 => self.scene.cast.as_ref(),
            cell => self.scene.interiors.get(&cell).and_then(|m| m.cast.as_ref()),
        };
        cast.map(|c| c.residents()).unwrap_or_default()
    }

    /// Réévalue les paquets d'un personnage, comme `EVP` : le premier dont les conditions
    /// tiennent l'emporte.
    ///
    /// Seuls les personnages dont un paquet porte des conditions sont concernés : les autres
    /// suivent leur emploi du temps, que ce module ne touche pas. Doc Mitchell en a sept, de
    /// « reste à son chevet » (étape 40) à « attend le joueur à la porte » (étape 115).
    pub(crate) fn reconsider(&mut self, actor: u32) {
        // Ceux d'ailleurs attendront qu'on entre chez eux : leurs paquets ne mènent nulle part
        // qu'on puisse voir, et leurs positions sont dans un autre repère.
        if !self.residents().iter().any(|&(r, _)| r == actor) {
            return;
        }
        let contents = self.scene.contents.clone();
        let base = self.scene.machine.base_of(actor);
        let Some(npc) = contents.resolved_actor(base) else { return };
        if !npc.packages.iter().any(|p| contents.package_conditions.contains_key(p)) {
            return;
        }
        let player = self.scene.machine.player_form();
        let chosen = npc.packages.iter().copied().find(|p| {
            contents.packages.contains_key(p)
                && contents.package_conditions.get(p).is_none_or(|c| self.scene.machine.holds(c, actor, player))
        });
        let Some(chosen) = chosen else { return };
        if self.directed.get(&actor).is_some_and(|d| d.package == chosen) {
            return;
        }
        let pack = contents.packages[&chosen];
        let target = match pack.place {
            esm::Place::Reference(form) => form,
            _ => 0,
        };
        let goal = match pack.place {
            esm::Place::Reference(form) => self.position_of(form),
            esm::Place::Mark => contents
                .interiors
                .get(&self.scene.here)
                .and_then(|room| room.actors.iter().find(|r| r.form_id == actor))
                .map(|r| r.position),
            _ => None,
        };
        let moving = matches!(
            pack.kind,
            package::TRAVEL | package::DIALOGUE | package::USE_ITEM_AT | package::GUARD | package::SANDBOX | package::FIND
        );
        let goal = goal.filter(|_| moving);
        let furniture = self.base_kind(target) == Some(*b"FURN");
        println!("[IA] 0x{actor:08X} suit le paquet 0x{chosen:08X} ({}).", pack.kind_str());

        // Il quitte son siège s'il en avait un.
        if self.scene.machine.furniture_of(actor) != 0 {
            self.scene.machine.sit(actor, 0);
        }
        self.scene.machine.set_package(actor, chosen);
        if let Some(cast) = self.scene.cast_here() {
            cast.direct(actor, goal);
        }
        self.directed.insert(actor, Directed {
            package: chosen,
            goal: goal.unwrap_or([f32::NAN; 3]),
            target,
            furniture,
            talk: pack.kind == package::DIALOGUE,
            arrived: goal.is_none(),
        });
    }

    /// Tous les habitants de la pièce réévaluent leurs paquets : une étape de quête vient de
    /// changer ce que leurs conditions lisent.
    pub(crate) fn reconsider_all(&mut self) {
        for (actor, _) in self.residents() {
            self.reconsider(actor);
        }
    }

    fn base_kind(&self, form: u32) -> Option<[u8; 4]> {
        let room = self.scene.contents.interiors.get(&self.scene.here)?;
        let reference = room.references.iter().find(|r| r.form_id == form)?;
        self.scene.contents.base_objects.get(&reference.base_id).map(|b| b.kind)
    }

    /// Les personnages arrivés : s'asseoir, ou aborder le joueur.
    pub(crate) fn arrivals(&mut self, player: [f32; 3]) {
        let residents = self.residents();
        let mut talk = Vec::new();
        for (&actor, directed) in self.directed.iter_mut() {
            let Some(&(_, position)) = residents.iter().find(|(r, _)| *r == actor) else { continue };
            if !directed.arrived {
                let d = (position[0] - directed.goal[0]).hypot(position[1] - directed.goal[1]);
                if d > ARRIVED {
                    continue;
                }
                directed.arrived = true;
                if directed.furniture {
                    self.scene.machine.sit(actor, directed.target);
                }
            }
            if directed.talk {
                let d = (position[0] - player[0]).hypot(position[1] - player[1]);
                if d < ADDRESS {
                    directed.talk = false;
                    talk.push(actor);
                }
            }
        }
        for actor in talk {
            let player = self.scene.machine.player_form();
            self.converse(actor, player, 0);
        }
    }

    /// Les volumes de déclenchement, contre le joueur et les habitants.
    pub(crate) fn test_triggers(&mut self, player: [f32; 3]) {
        let mut occupants = vec![(
            self.scene.machine.player_form(),
            [player[0], player[1], player[2] + PLAYER_CENTER],
        )];
        occupants.extend(self.residents().into_iter().map(|(r, p)| (r, [p[0], p[1], p[2] + PLAYER_CENTER])));
        self.scene.machine.triggers(&occupants);
    }

    /// Le personnage que vise le réticule, s'il est plus proche que l'objet visé.
    pub(crate) fn aim_resident(&mut self, eye: [f32; 3], forward: [f32; 3]) {
        let limit = self.aimed.as_ref().map_or(TALK_REACH, |t| t.distance.min(TALK_REACH));
        let mut best: Option<(f32, u32)> = None;
        for (reference, position) in self.residents() {
            if self.hidden.contains(&reference) {
                continue;
            }
            let center = [position[0], position[1], position[2] + HEAD * 0.7];
            let to: [f32; 3] = std::array::from_fn(|a| center[a] - eye[a]);
            let along: f32 = (0..3).map(|a| to[a] * forward[a]).sum();
            if along <= 0.0 || along > limit {
                continue;
            }
            let off: f32 = (0..3).map(|a| (to[a] - forward[a] * along).powi(2)).sum::<f32>().sqrt();
            if off < 45.0 && best.is_none_or(|(d, _)| along < d) {
                best = Some((along, reference));
            }
        }
        let Some((distance, reference)) = best else { return };
        let contents = &self.scene.contents;
        let base = self.scene.machine.base_of(reference);
        let name = contents.names.get(&base).cloned().unwrap_or_default();
        let verb = contents.text("sTalk", "Parler").to_string();
        self.aimed = Some(crate::Target {
            form: reference,
            prompt: format!("{verb} {name}"),
            verb,
            name,
            count: 1,
            item: 0,
            distance,
        });
    }

    /// E sur quelqu'un : il salue.
    pub(crate) fn talk_to(&mut self, reference: u32) -> bool {
        if !self.residents().iter().any(|&(r, _)| r == reference) {
            return false;
        }
        let player = self.scene.machine.player_form();
        self.converse(reference, player, 0);
        self.apply_script_effects();
        true
    }

    /// E sur un meuble : le joueur s'y assoit, ce que lisent `IsCurrentFurnitureRef` et le
    /// déclencheur du canapé de Doc.
    pub(crate) fn sit_on(&mut self, form: u32, position: [f32; 3]) {
        let player = self.scene.machine.player_form();
        self.scene.machine.sit(player, form);
        self.seated = Some((form, position));
        self.player.feet = position;
        self.last_feet = position;
    }

    pub(crate) fn stand_up(&mut self) {
        if self.seated.take().is_some() {
            let player = self.scene.machine.player_form();
            self.scene.machine.sit(player, 0);
        }
    }
}
