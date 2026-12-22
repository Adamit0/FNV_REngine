//! Ce qui relie la machine à scripts au monde : les conversations, les volumes de déclenchement,
//! les meubles, et les paquets d'IA que les quêtes font changer.
//!
//! La machine décide — elle exécute le code du plugin — mais ne voit rien : ni où sont les gens,
//! ni ce que le joueur presse. Ce module lui apporte ces faits et applique ce qu'elle demande.
//! Il ne connaît aucune quête : le réveil chez Doc Mitchell n'y est écrit nulle part, il découle
//! de `VCG01` et des scripts qu'elle déclenche.

use winit::keyboard::KeyCode;

use crate::formats::esm::{self, package};
use crate::game::activate::{ResidentAction, resident_action};
use crate::game::dialogue::{Cue, Dialogue};
use crate::game::character::{SKILLS, SPECIAL};
use crate::game::script::{Effect, Menu as ScriptMenu, actor_value_code};
use crate::game::chargen::{self, Choice, ChoiceView, Chooser};
use crate::game::talk::{DialogView, MessageView};
use crate::game::vigor::{self, Vigor};
use crate::formats::nif::NifTransform;
use crate::game::reflectron::{self, Appearance, Reflectron, ReflectronView};
use crate::render::bust::Bust;
use crate::render::machine::Machine;
use crate::render::world::Rig;
use crate::App;

/// Le Reflectron ouvert : l'écran, la tête qu'il montre, et le regard d'avant.
pub(crate) struct Mirror {
    state: Reflectron,
    bust: Bust,
    rig: Rig,
    /// L'apparence que la tête montre : quand elle diffère de celle de l'écran, la tête est à
    /// refaire.
    built: Option<Appearance>,
    origin: [f32; 3],
    camera: ([f32; 3], f32, f32, f32),
}

/// Champ de vision vertical du Reflectron, en degrés.
///
/// Le `RaceSexMenu` réserve à la tête la zone que le joueur peut saisir pour la tourner
/// (`RSM_Face_Grab`) : de 50 à 670 sur 960 de haut, les deux tiers de l'écran. Du sommet des
/// cheveux au menton, la tête du joueur mesure environ 16,5 unités ; pour qu'elle en occupe
/// 57 %, il faut 29 unités de haut à [`MIRROR_DISTANCE`], soit 2·atan(14,5 / 110) ≈ 15°.
const MIRROR_FIELD: f32 = 15.0;
/// Distance de la caméra au visage.
const MIRROR_DISTANCE: f32 = 110.0;
/// Le visage est à gauche de l'écran : le milieu de `RSM_Face_Grab` tombe à 490 des 1 280
/// unités de large, soit 150 à gauche du milieu, 18 % de la demi-largeur. Sous 15° et en 16:9,
/// la demi-largeur vaut 25,7 unités à 110 unités : 4,5 unités de côté.
const MIRROR_SHIFT: f32 = 4.5;
/// Et un peu haut : le milieu de la même zone est à 360 des 960 de haut, 12,5 % au-dessus du
/// milieu, soit un quart des 14,5 unités de la demi-hauteur.
const MIRROR_LIFT: f32 = 3.6;
/// Le visage est un peu au-dessus et en avant de l'os de la tête, qui est à la nuque.
const MIRROR_FACE: [f32; 3] = [0.0, 3.0, 6.0];

/// Le modèle du testeur de VIGUEUR que montre `ShowLoveTesterMenu`.
const VIGOR_TESTER: &str = "meshes\\architecture\\goodsprings\\nv_vitomaticvigortester_activate.nif";
/// Profondeur sous le joueur où l'on pose la machine, en unités : 300 m, sous le sol de toute
/// cellule du jeu — la plus basse, les égouts de Freeside, ne descend pas à 60 m.
const VIGOR_DEPTH: f32 = 20_000.0;
/// Où la caméra regarde la machine, dans le repère du modèle. Les cartes regardent vers +Y ;
/// les deux panneaux vont de z = 60 à 118, les gâchettes LT / RT descendent à z = 47, soit
/// 71 unités de haut à cadrer.
///
/// De loin et au téléobjectif plutôt que de près : les pages sont des rangées de cartes
/// empilées tous les 0,5 à 5,7 unités en profondeur, et vues à 46 unités sous le champ de 75°
/// du jeu, celles de derrière glissaient de deux unités sous celles de devant — on lisait la
/// page précédente entre les lignes. À 230 unités sous [`VIGOR_FIELD`], le glissement tombe
/// sous la demi-unité, que les jours entre les cartes cachent.
const VIGOR_EYE: [f32; 3] = [3.0, 230.0, 83.0];
/// Champ de vision vertical de la caméra du testeur, en degrés : 2·atan(40 / 230), les 71
/// unités de la machine et une marge.
const VIGOR_FIELD: f32 = 20.0;

/// Le testeur de VIGUEUR ouvert : la machine, sa pose et ce que le joueur y règle.
pub(crate) struct VigorScreen {
    state: Vigor,
    machine: Machine,
    /// La pose locale où les séquences achevées ont laissé chaque nœud.
    pose: Vec<NifTransform>,
    /// Où la machine est posée dans le monde.
    origin: [f32; 3],
    /// Le regard d'avant, rendu à la fermeture : position, lacet et tangage en degrés, champ de
    /// vision.
    camera: ([f32; 3], f32, f32, f32),
    /// Ouvert par une quête, qui attend la fermeture pour reprendre.
    quest: bool,
}

/// Les choix de l'écran, sans le modèle ni sa caméra de présentation.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) enum CreationSave {
    Vigor { quest: bool, edit: vigor::Edit },
    Reflectron { quest: bool, edit: reflectron::Edit },
}

impl CreationSave {
    pub(crate) fn capture(
        vigor: Option<&VigorScreen>, mirror: Option<&Mirror>, esm: &esm::EsmContents,
    ) -> Option<Self> {
        if let Some(v) = vigor {
            return Some(Self::Vigor { quest: v.quest, edit: v.state.edit() });
        }
        mirror.map(|m| Self::Reflectron { quest: m.state.quest, edit: m.state.edit(esm) })
    }

    pub(crate) fn resume(self, app: &mut App) {
        // En l'absence du modèle, même repli qu'à l'ouverture ordinaire :
        // la quête peut continuer avec la fiche inchangée.
        let (opened, quest, menu) = match self {
            Self::Vigor { quest, edit } => {
                let state = Vigor::resume(app.character.special, edit);
                (app.show_vigor(quest, state), quest, ScriptMenu::Special)
            }
            Self::Reflectron { quest, edit } => {
                (app.show_reflectron(quest, Some(edit)), quest, ScriptMenu::Race)
            }
        };
        if !opened && quest {
            app.scene.machine.menu_closed(menu);
        }
    }
}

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

/// La saisie et la reprise du brouillon partagent la limite du champ du jeu.
pub(crate) fn name_chars(text: &str, used: usize) -> impl Iterator<Item = char> + '_ {
    text.chars().filter(|c| !c.is_control()).take(24usize.saturating_sub(used))
}

impl App {
    /// Le menu de dialogue, la boîte de message ou la saisie du nom est ouvert : le jeu est en
    /// mode menu, les blocs `GameMode` s'arrêtent et les minuteries des quêtes avec eux.
    pub(crate) fn talk_menu_open(&self) -> bool {
        self.message_box.is_some()
            || self.menu.terminal.is_some()
            || self.menu.exchange.is_some()
            || self.menu.hack.is_some()
            || self.picking.is_some()
            || self.name_entry.is_some()
            || self.vigor.is_some()
            || self.choice.is_some()
            || self.levelup.is_some()
            || self.mirror.is_some()
            || self.dialogue.as_ref().is_some_and(Dialogue::menu_open)
    }

    /// F9 peut arriver en plein choix. Ranger les modèles et rendre le champ
    /// de vision sans valider le personnage ni relancer les scripts du menu.
    pub(crate) fn cancel_creation(&mut self) {
        self.wake = None;
        self.choice = None;
        self.levelup = None;
        self.close_picking();
        if let Some(mut mirror) = self.mirror.take() && let Some(r) = &mut self.renderer {
            mirror.bust.hide(r);
            r.set_field_of_view(mirror.camera.3);
        }
        if let Some(mut screen) = self.vigor.take() {
            if let Some(r) = &mut self.renderer {
                screen.machine.hide(r);
                r.set_field_of_view(screen.camera.3);
            }
            self.vigor_machine = Some(screen.machine);
        }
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
            Effect::Converse { speaker, target, topic } => {
                self.converse(speaker, target, topic);
            }
            Effect::Reconsider(actor) => self.reconsider(actor),
            Effect::Ask { message, owner } => {
                let contents = &self.scene.contents;
                let Some(view) = MessageView::from_message(contents, message) else {
                    self.scene.machine.answer(owner, 0);
                    return true;
                };
                match headless {
                    // Une capture n'a personne pour répondre : le premier bouton.
                    true => self.scene.machine.answer(owner, 0),
                    false => {
                        self.message_box = Some((owner, view));
                        self.set_mouse_capture(false);
                    }
                }
            }
            Effect::Resume(form) => self.use_default(form),
            Effect::Open(menu) => self.open_menu(menu),
            _ => return false,
        }
        true
    }

    /// Annonce un changement de karma : le message du jeu, son image et son bruit.
    pub(crate) fn announce_karma(&mut self, gained: bool, major: bool) {
        use crate::game::hud::Mood;
        let (setting, mood, fallback) = match (gained, major) {
            (true, false) => ("sKarmaMinorGained", Mood::KarmaUp, "Votre karma a augmenté !"),
            (true, true) => ("sKarmaMajorGained", Mood::KarmaHigh, "Votre karma a augmenté !"),
            (false, false) => ("sKarmaMinorLost", Mood::KarmaDown, "Votre karma a diminué !"),
            (false, true) => ("sKarmaMajorLost", Mood::KarmaLow, "Votre karma a diminué !"),
        };
        let text = self.text(setting, fallback);
        self.console.print(text.clone());
        self.script_notices.push_with(text, mood);
        self.audio.play_interface(if gained { "UIKarmaUp" } else { "UIKarmaDown" });
    }

    /// Annonce un changement de réputation. Un nouveau titre ouvre la boîte de message du jeu ; une
    /// simple hausse passe par un message en haut à gauche.
    pub(crate) fn announce_reputation(&mut self, form: u32, fame: bool, gained: bool, retitled: bool) {
        use crate::game::hud::Mood;
        let contents = self.scene.contents.clone();
        let Some(community) = contents.reputations.get(&form) else { return };
        let good = fame == gained;
        if !retitled {
            let (setting, fallback) = match (fame, gained) {
                (true, true) => ("sRepPositiveGain", "Bonne réputation accrue !"),
                (true, false) => ("sRepPositiveLoss", "Bonne réputation perdue"),
                (false, true) => ("sRepNegativeGain", "Mauvaise réputation accrue !"),
                (false, false) => ("sRepNegativeLoss", "Mauvaise réputation perdue"),
            };
            let text = format!("{} : {}", community.name, contents.text(setting, fallback));
            self.console.print(text.clone());
            return self.script_notices.push_with(text, if good { Mood::Happy } else { Mood::Sad });
        }
        let (fame, infamy) = self.scene.machine.standing(form);
        let (title, text) = crate::game::script::standing_title(&contents, (fame, infamy));
        let face = match fame.cmp(&infamy) {
            std::cmp::Ordering::Greater => "very_happy",
            std::cmp::Ordering::Less => "sad",
            std::cmp::Ordering::Equal => "neutral",
        };
        self.console.print(format!("{} : {title}.", community.name));
        self.audio.play_interface(if good { "UIRepGood" } else { "UIRepBad" });
        // Deux changements de suite auprès des mêmes gens : seul le dernier titre compte.
        self.announcements.retain(|view| view.title != community.name);
        self.announcements.push_back(MessageView {
            title: community.name.clone(),
            text: format!("{title}\n\n{text}"),
            buttons: vec![contents.text("sOK", "OK").to_owned()],
            icon: format!(r"Interface\Icons\Message Icons\glow_message_vaultboy_{face}.dds"),
            ..Default::default()
        });
    }

    /// Ouvre la prochaine annonce, quand rien d'autre n'occupe l'écran.
    pub(crate) fn tick_announcements(&mut self) {
        if !self.talk_menu_open()
            && let Some(view) = self.announcements.pop_front()
        {
            self.message_box = Some((0, view));
            self.pressed.clear();
            self.trigger(false);
            self.set_mouse_capture(false);
        }
    }

    /// Un écran de création du personnage : le nom, le visage, le S.P.E.C.I.A.L., les compétences
    /// marquées et les traits passent par les écrans du jeu. En capture, personne ne choisit :
    /// l'écran se referme aussitôt, ce qui laisse la quête reprendre exactement comme si le
    /// joueur l'avait validé sans rien changer.
    fn open_menu(&mut self, menu: ScriptMenu) {
        match menu {
            ScriptMenu::Name if self.opts.screenshot.is_none() => {
                self.name_entry = Some(self.character.name.clone());
                self.set_mouse_capture(false);
                return;
            }
            ScriptMenu::Race if self.opts.screenshot.is_none() && self.open_reflectron(true) => return,
            ScriptMenu::Special if self.opts.screenshot.is_none() && self.open_vigor(true, 0) => return,
            ScriptMenu::TagSkills if self.opts.screenshot.is_none() => return self.open_choice(Chooser::TagSkills, true),
            ScriptMenu::Traits if self.opts.screenshot.is_none() => return self.open_choice(Chooser::Traits, true),
            // Une capture n'a personne pour choisir : les suggestions du test, et aucun trait.
            ScriptMenu::TagSkills => {
                let suggested = self.suggested_tags().into_iter().map(|t| t as u32).collect();
                let options = (0..SKILLS.len() as u32).collect();
                let choice = Choice::new(Chooser::TagSkills, options, suggested, Vec::new(), true);
                return self.apply_choice(choice);
            }
            _ => {}
        }
        self.scene.machine.menu_closed(menu);
    }

    /// Le testeur et le visage sont filmés sous le sol. Une sauvegarde doit
    /// garder le regard auquel on reviendra en refermant l'écran.
    pub(crate) fn creation_view(&self) -> Option<([f32; 3], f32, f32)> {
        let (eye, yaw, pitch, _) = self.vigor.as_ref().map(|v| v.camera)
            .or_else(|| self.mirror.as_ref().map(|m| m.camera))?;
        Some((eye, yaw, pitch))
    }

    // --- Le testeur de VIGUEUR ------------------------------------------------------------

    /// Ouvre le testeur sur la page donnée. Rend `false` si la machine est illisible : le menu
    /// se referme alors comme avant, et la quête continue.
    pub(crate) fn open_vigor(&mut self, quest: bool, page: usize) -> bool {
        let mut state = Vigor::new(self.character.special);
        state.page = page.min(vigor::PAGES - 1);
        self.show_vigor(quest, state)
    }

    fn show_vigor(&mut self, quest: bool, state: Vigor) -> bool {
        if self.vigor.is_some() {
            return true;
        }
        let Some(vfs) = self.vfs.clone() else { return false };
        let Some(renderer) = self.renderer.as_mut() else { return false };
        let settings = crate::render::world::game_settings(&vfs);
        let language = settings.get("General", "sLanguage");
        let machine = match self.vigor_machine.take() {
            Some(machine) => machine,
            None => match Machine::load(&vfs, VIGOR_TESTER, language) {
                Ok(machine) => machine,
                Err(e) => {
                    eprintln!("[VIGUEUR] {e}");
                    return false;
                }
            },
        };
        let camera = renderer.camera();
        let saved = (camera.position, camera.yaw.to_degrees(), camera.pitch.to_degrees(), camera.fovy.to_degrees());
        let mut origin = self.player.feet;
        origin[2] -= VIGOR_DEPTH;
        let mut pose = machine.rest();
        // Arriver directement sur une page : rejouer jusqu'au bout les séquences qui y mènent.
        for from in 0..state.page {
            if let Some(sequence) = machine.sequence(vigor::FORWARD[from]) {
                machine.play(&mut pose, sequence, machine.sequences[sequence].stop);
            }
        }
        renderer.set_field_of_view(VIGOR_FIELD);
        println!("[VIGUEUR] Testeur ouvert, {} points à placer.", state.remaining());
        self.vigor = Some(VigorScreen { state, machine, pose, origin, camera: saved, quest });
        self.audio.play_interface("uimenuok");
        self.set_mouse_capture(false);
        self.tick_vigor(0.0);
        true
    }

    /// Une image du testeur : la page qui tourne, les chiffres, la caméra.
    pub(crate) fn tick_vigor(&mut self, dt: f32) {
        let Some(screen) = self.vigor.as_mut() else { return };
        let Some(renderer) = self.renderer.as_mut() else { return };
        let Some(vfs) = self.vfs.clone() else { return };
        let machine = &screen.machine;
        let length = |name: &str| machine.sequence(name).map_or(0.0, |s| machine.sequences[s].duration());
        if let Some(done) = screen.state.advance(dt, length) {
            // La séquence achevée se pose pour de bon ; la suivante, s'il y en a une en file,
            // part de là.
            if let Some(sequence) = machine.sequence(done) {
                machine.play(&mut screen.pose, sequence, machine.sequences[sequence].stop);
            }
        }
        let mut pose = screen.pose.clone();
        if let Some(turn) = screen.state.turning {
            if let Some(sequence) = machine.sequence(turn.sequence) {
                machine.play(&mut pose, sequence, machine.sequences[sequence].start + turn.time);
            }
        }
        for (node, texture) in screen.state.textures() {
            screen.machine.set_texture(&node, &texture);
        }
        let shown = screen.machine.shown(&|_| false);
        screen.machine.show(renderer, &vfs, &pose, &shown, screen.origin, 0.0);
        let eye = std::array::from_fn(|a| screen.origin[a] + VIGOR_EYE[a]);
        renderer.set_camera_pose(eye, -90.0, 0.0);
    }

    /// Une touche, tant que le testeur est ouvert. Rend `true` s'il l'est.
    ///
    /// Les touches suivent les commandes de `love_tester_menu.xml`, transposées au clavier :
    /// gâchettes pour tourner les pages (ici Entrée et Retour arrière, ou Page suivante et
    /// précédente), croix gauche-droite pour la valeur, haut-bas pour choisir une ligne de la
    /// revue, et le bouton X pour sortir (Échap ou Tab).
    pub(crate) fn vigor_key(&mut self, code: KeyCode) -> bool {
        let Some(screen) = self.vigor.as_mut() else { return false };
        let input = match code {
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space | KeyCode::PageDown | KeyCode::KeyE => {
                vigor::Input::Next
            }
            KeyCode::Backspace | KeyCode::PageUp | KeyCode::KeyQ => vigor::Input::Previous,
            KeyCode::ArrowRight | KeyCode::KeyD | KeyCode::NumpadAdd | KeyCode::Equal => vigor::Input::Increase,
            KeyCode::ArrowLeft | KeyCode::KeyA | KeyCode::NumpadSubtract | KeyCode::Minus => {
                vigor::Input::Decrease
            }
            KeyCode::ArrowUp | KeyCode::KeyW => vigor::Input::IndexUp,
            KeyCode::ArrowDown | KeyCode::KeyS => vigor::Input::IndexDown,
            KeyCode::Escape | KeyCode::Tab => vigor::Input::Done,
            KeyCode::F2 => {
                self.screenshot();
                return true;
            }
            _ => return true,
        };
        let outcome = screen.state.input(input);
        self.vigor_outcome(outcome);
        true
    }

    /// Le rayon part de la caméra du testeur. La machine n'est que translatée : les axes
    /// de la caméra valent aussi dans le repère où ses boutons sont animés.
    fn vigor_click(&mut self) {
        let Some(screen) = self.vigor.as_mut() else { return };
        let Some(renderer) = self.renderer.as_ref() else { return };
        let [w, h] = crate::render::ui::canvas_size(renderer.size.width, renderer.size.height);
        let camera = renderer.camera();
        let step = (camera.fovy * 0.5).tan() * 2.0 / h;
        let x = (self.cursor[0] - w * 0.5) * step;
        let y = (h * 0.5 - self.cursor[1]) * step;
        let forward = camera.forward();
        let (right, up) = camera.screen_axes();
        let ray = std::array::from_fn(|i| forward[i] + right[i] * x + up[i] * y);
        if let Some(name) = screen.machine.button(VIGOR_EYE, ray) {
            let outcome = screen.state.click(name);
            self.vigor_outcome(outcome);
        }
    }

    fn vigor_outcome(&mut self, outcome: vigor::Outcome) {
        let sound = match outcome {
            vigor::Outcome::Nothing => None,
            vigor::Outcome::Turned => Some("uimenuprevnext"),
            vigor::Outcome::Changed => Some("uimenufocus"),
            vigor::Outcome::Refused => Some("uimenucancel"),
            vigor::Outcome::Done => {
                self.close_vigor();
                return;
            }
        };
        if let Some(sound) = sound {
            self.audio.play_interface(sound);
        }
    }

    /// Valide le testeur : les valeurs passent au personnage et à la machine à scripts, le
    /// regard revient où il était, et la quête reprend.
    fn close_vigor(&mut self) {
        let Some(mut screen) = self.vigor.take() else { return };
        let tags = self.character.tags.clone();
        self.character = self.character.rebuilt(&self.game_data, screen.state.values, &tags);
        println!("[VIGUEUR] S.P.E.C.I.A.L. retenus : {:?}.", screen.state.values);
        if let Some(renderer) = self.renderer.as_mut() {
            screen.machine.hide(renderer);
            let (position, yaw, pitch, field) = screen.camera;
            renderer.set_field_of_view(field);
            renderer.set_camera_pose(position, yaw, pitch);
        }
        self.vigor_machine = Some(screen.machine);
        self.audio.play_interface("uimenuok");
        self.sync_player_values();
        if screen.quest {
            self.scene.machine.menu_closed(ScriptMenu::Special);
        }
        self.after_talk(true);
    }

    // --- Le Reflectron ----------------------------------------------------------------------

    /// Ouvre le Reflectron. Rend `false` si le squelette ou le record du joueur manque : la
    /// quête reprend alors comme avant.
    pub(crate) fn open_reflectron(&mut self, quest: bool) -> bool {
        self.show_reflectron(quest, None)
    }

    fn show_reflectron(&mut self, quest: bool, edit: Option<reflectron::Edit>) -> bool {
        if self.mirror.is_some() {
            return true;
        }
        let Some(vfs) = self.vfs.clone() else { return false };
        let contents = self.scene.contents.clone();
        let appearance = self.character.appearance.clone().or_else(|| {
            let mut appearance = Appearance::of_player(&contents)?;
            // `SexChange` a pu passer avant : le réveil le décide.
            appearance.female |= self.scene.machine.player().female;
            Some(appearance)
        });
        let Some(appearance) = appearance else {
            eprintln!("[Reflectron] Le plugin ne déclare pas le joueur.");
            return false;
        };
        let Some(rig) = Rig::load(&vfs) else {
            eprintln!("[Reflectron] Squelette illisible.");
            return false;
        };
        let Some(renderer) = self.renderer.as_mut() else { return false };
        let camera = renderer.camera();
        let saved = (camera.position, camera.yaw.to_degrees(), camera.pitch.to_degrees(), camera.fovy.to_degrees());
        renderer.set_field_of_view(MIRROR_FIELD);
        let mut origin = self.player.feet;
        // Sous le sol, comme le testeur de VIGUEUR, et à côté de lui : les deux ne s'ouvrent
        // jamais ensemble, mais rien ne doit dépasser de l'un dans l'autre.
        origin[2] -= VIGOR_DEPTH;
        origin[0] += 1_000.0;
        println!("[Reflectron] Ouvert.");
        let mut state = Reflectron::new(appearance, quest);
        if let Some(saved) = edit {
            state.resume(&contents, saved);
        }
        self.mirror = Some(Mirror {
            state,
            bust: Bust::new(),
            rig,
            built: None,
            origin,
            camera: saved,
        });
        self.audio.play_interface("uimenuok");
        self.set_mouse_capture(false);
        self.tick_reflectron();
        true
    }

    /// Une image du Reflectron : la tête refaite si l'apparence a changé, et la caméra.
    pub(crate) fn tick_reflectron(&mut self) {
        let Some(mirror) = self.mirror.as_mut() else { return };
        let Some(renderer) = self.renderer.as_mut() else { return };
        let Some(vfs) = self.vfs.clone() else { return };
        let contents = self.scene.contents.clone();
        if mirror.built.as_ref() != Some(&mirror.state.appearance) {
            if let Some(actor) = mirror.state.appearance.actor(&contents) {
                let owner = crate::render::face::register_player(actor.clone());
                mirror.bust.rebuild(&vfs, &contents, &mirror.rig, &actor, owner);
            }
            mirror.built = Some(mirror.state.appearance.clone());
        }
        // Le buste regarde vers +Y ; la caméra se tient devant lui et regarde vers −Y, sa droite
        // est donc −X.
        mirror.bust.show(renderer, &vfs, &contents, mirror.origin, 0.0);
        let face: [f32; 3] = std::array::from_fn(|a| mirror.origin[a] + mirror.bust.head[a] + MIRROR_FACE[a]);
        let eye = [face[0] - MIRROR_SHIFT, face[1] + MIRROR_DISTANCE, face[2] - MIRROR_LIFT];
        renderer.set_camera_pose(eye, -90.0, 0.0);
    }

    pub(crate) fn reflectron_view(&self) -> Option<ReflectronView> {
        Some(self.mirror.as_ref()?.state.view(&self.scene.contents))
    }

    /// Une touche, tant que le Reflectron est ouvert. Rend `true` s'il l'est.
    ///
    /// Comme sur les autres écrans : les flèches, Entrée pour choisir, Retour arrière ou Échap
    /// pour revenir aux catégories, et `A` (le Q d'un clavier AZERTY) ou Tab pour valider.
    pub(crate) fn reflectron_key(&mut self, code: KeyCode) -> bool {
        let Some(mirror) = self.mirror.as_mut() else { return false };
        let contents = self.scene.contents.clone();
        let outcome = match code {
            KeyCode::ArrowUp | KeyCode::KeyW => mirror.state.move_cursor(&contents, -1),
            KeyCode::ArrowDown | KeyCode::KeyS => mirror.state.move_cursor(&contents, 1),
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space | KeyCode::KeyE => {
                let cursor = mirror.state.cursor;
                return self.reflectron_press(cursor);
            }
            KeyCode::Backspace | KeyCode::Escape => return self.reflectron_press(reflectron::BACK),
            KeyCode::KeyA | KeyCode::Tab => return self.reflectron_press(reflectron::DONE),
            KeyCode::F2 => {
                self.screenshot();
                return true;
            }
            _ => reflectron::Outcome::Nothing,
        };
        self.reflectron_sound(outcome);
        true
    }

    /// Un geste sur le Reflectron : une ligne par son rang, ou l'un des deux boutons.
    pub(crate) fn reflectron_press(&mut self, what: usize) -> bool {
        let Some(mirror) = self.mirror.as_mut() else { return false };
        let contents = self.scene.contents.clone();
        let outcome = match what {
            reflectron::BACK => mirror.state.back(),
            reflectron::DONE => {
                self.close_reflectron();
                return true;
            }
            row => mirror.state.press(&contents, row),
        };
        self.reflectron_sound(outcome);
        true
    }

    fn reflectron_sound(&mut self, outcome: reflectron::Outcome) {
        let sound = match outcome {
            reflectron::Outcome::Nothing => return,
            reflectron::Outcome::Moved => "uimenufocus",
            reflectron::Outcome::Opened | reflectron::Outcome::Changed => "uimenuok",
            reflectron::Outcome::Closed => "uimenuprevnext",
        };
        self.audio.play_interface(sound);
    }

    /// Valide le Reflectron : le visage passe sur la fiche et dans la machine à scripts, le
    /// regard revient où il était, et la quête reprend.
    fn close_reflectron(&mut self) {
        let Some(mut mirror) = self.mirror.take() else { return };
        let appearance = mirror.state.appearance.clone();
        println!("[Reflectron] Visage retenu : ethnie 0x{:08X}, {}.", appearance.race, if appearance.female { "femme" } else { "homme" });
        self.scene.machine.set_appearance(appearance.female, appearance.race);
        self.character.appearance = Some(appearance);
        if let Some(renderer) = self.renderer.as_mut() {
            mirror.bust.hide(renderer);
            let (position, yaw, pitch, field) = mirror.camera;
            renderer.set_field_of_view(field);
            renderer.set_camera_pose(position, yaw, pitch);
        }
        self.audio.play_interface("uimenuok");
        if mirror.state.quest {
            self.scene.machine.menu_closed(ScriptMenu::Race);
        }
        self.after_talk(true);
    }

    // --- Les compétences marquées et les traits -------------------------------------------

    /// Les trois compétences les mieux notées au test de Doc, par rang dans `SKILLS`.
    ///
    /// Chaque réponse du test incrémente une variable de `VCG01Test` nommée d'après une
    /// compétence (`nSneak`, `nMedicine`…). Le jeu ouvre ensuite l'écran avec les trois
    /// premières déjà marquées, et le joueur peut en changer.
    fn suggested_tags(&self) -> Vec<usize> {
        let Some(&test) = self.scene.contents.forms_by_name.get("vcg01test") else { return Vec::new() };
        // `nBigGuns` reste déclarée mais la compétence n'existe plus : on l'écarte.
        let mut scores: Vec<(f32, usize)> = self
            .scene
            .machine
            .quest_variables(test)
            .into_iter()
            // Un score nul n'est pas une suggestion : hors de la scène de Doc, le test n'a pas
            // été passé et toutes les variables valent 0.
            .filter(|&(_, value)| value > 0.0)
            .filter_map(|(name, value)| {
                let skill = name.strip_prefix('n')?;
                let code = actor_value_code(skill).filter(|&c| c != 33 && c >= 32)?;
                let rank = SKILLS.iter().position(|s| actor_value_code(s.editor_id) == Some(code))?;
                Some((value, rank))
            })
            .collect();
        // Tri stable : à égalité, l'ordre des variables du script décide, comme dans le jeu.
        scores.sort_by(|a, b| b.0.total_cmp(&a.0));
        scores.iter().take(chargen::TAGS).map(|&(_, rank)| rank).collect()
    }

    /// Les traits du plugin, jouables et visibles, dans l'ordre alphabétique de leur nom.
    fn trait_options(&self) -> Vec<u32> {
        let mut traits: Vec<(&str, u32)> = self
            .game_data
            .perks
            .iter()
            .filter(|(_, p)| p.is_trait && p.playable && !p.hidden && !p.name.is_empty())
            .map(|(&form, p)| (p.name.as_str(), form))
            .collect();
        traits.sort();
        traits.into_iter().map(|(_, form)| form).collect()
    }

    /// Ouvre l'écran des compétences marquées ou celui des traits.
    pub(crate) fn open_choice(&mut self, chooser: Chooser, quest: bool) {
        if self.choice.is_some() {
            return;
        }
        let choice = match chooser {
            Chooser::TagSkills => {
                let options = (0..SKILLS.len() as u32).collect();
                let mut suggested: Vec<u32> = self.suggested_tags().into_iter().map(|t| t as u32).collect();
                // Ouvert à la console, hors de la scène de Doc : ce qui est déjà marqué.
                if suggested.is_empty() {
                    suggested = self.character.tags.iter().map(|&t| t as u32).collect();
                }
                Choice::new(chooser, options, suggested.clone(), suggested, quest)
            }
            Chooser::Traits => {
                let options = self.trait_options();
                if options.is_empty() {
                    eprintln!("[Traits] Le plugin ne déclare aucun trait jouable.");
                }
                Choice::new(chooser, options, self.character.traits.clone(), Vec::new(), quest)
            }
        };
        self.choice = Some(choice);
        self.set_mouse_capture(false);
    }

    /// Ce que le joueur a choisi passe sur la fiche, avec ce qui en découle, et dans la machine
    /// à scripts.
    fn apply_choice(&mut self, choice: Choice) {
        match choice.chooser {
            Chooser::TagSkills => {
                let tags: Vec<usize> = choice.chosen.iter().map(|&t| t as usize).collect();
                let special = self.character.special;
                self.character = self.character.rebuilt(&self.game_data, special, &tags);
                let codes: Vec<u32> = tags.iter().filter_map(|&t| actor_value_code(SKILLS[t].editor_id)).collect();
                println!("[VCG01] Compétences marquées : {}.", tags.len());
                self.scene.machine.tag_skills(codes);
            }
            Chooser::Traits => {
                println!("[VCG01] Traits retenus : {}.", choice.chosen.len());
                self.character.traits = choice.chosen.clone();
            }
        }
        self.sync_player_values();
        if choice.quest {
            self.scene.machine.menu_closed(match choice.chooser {
                Chooser::TagSkills => ScriptMenu::TagSkills,
                Chooser::Traits => ScriptMenu::Traits,
            });
        }
    }

    /// Ce que l'écran montre, recalculé à chaque image.
    pub(crate) fn choice_view(&self) -> Option<(Chooser, ChoiceView)> {
        let choice = self.choice.as_ref()?;
        let esm = &self.game_data;
        let count = choice.chosen.len();
        let max = choice.chooser.max();
        let left = max - count.min(max);
        let view = match choice.chooser {
            Chooser::TagSkills => {
                let tags: Vec<usize> = choice.chosen.iter().map(|&t| t as usize).collect();
                let preview = self.character.rebuilt(esm, self.character.special, &tags);
                let rows = SKILLS
                    .iter()
                    .enumerate()
                    .map(|(i, skill)| {
                        let name = esm.actor_value(skill.editor_id, skill.fallback_name).to_string();
                        (name, Some(preview.skills[i]), tags.contains(&i))
                    })
                    .collect();
                let described = SKILLS.get(choice.cursor).and_then(|s| esm.actor_values.get(&s.editor_id.to_lowercase()));
                ChoiceView {
                    title: chargen::printf(esm.text("sSkillsTitle", "COMPÉTENCES MARQUÉES : %d/%d"), &[count, max]),
                    rows,
                    cursor: choice.cursor,
                    icon: described.map(|v| v.icon.clone()).unwrap_or_default(),
                    description: described.map(|v| v.description.clone()).unwrap_or_default(),
                    counter: match left {
                        0 => String::new(),
                        n => chargen::printf(esm.text("sSkillsCount", "Spécialiser %d compétence"), &[n]),
                    },
                    chosen: count,
                    max,
                }
            }
            Chooser::Traits => {
                let perk = |form: &u32| esm.perks.get(form);
                let rows = choice
                    .options
                    .iter()
                    .map(|form| (perk(form).map(|p| p.name.clone()).unwrap_or_default(), None, choice.chosen.contains(form)))
                    .collect();
                let described = choice.options.get(choice.cursor).and_then(perk);
                let title = match max {
                    1 => esm.text("sTraitMenuTitleTextSingular", "CHOISIR %d TRAIT"),
                    _ => esm.text("sTraitMenuTitleText", "CHOISIR JUSQU'À %d TRAIT(S)"),
                };
                let counter = match left {
                    1 => esm.text("sTraitMenuCounterSingular", "%d TRAIT RESTANT"),
                    _ => esm.text("sTraitMenuCounter", "%d TRAITS RESTANTS"),
                };
                ChoiceView {
                    title: chargen::printf(title, &[max]),
                    rows,
                    cursor: choice.cursor,
                    icon: described.map(|p| p.icon.clone()).unwrap_or_default(),
                    description: described.map(|p| p.description.clone()).unwrap_or_default(),
                    counter: chargen::printf(counter, &[left]),
                    chosen: count,
                    max,
                }
            }
        };
        Some((choice.chooser, view))
    }

    /// Une touche, tant qu'un écran de choix est ouvert. Rend `true` s'il l'est.
    ///
    /// Les touches du jeu sur PC : les flèches pour la liste, Entrée pour cocher, et les lettres
    /// que les fichiers affichent à côté des boutons — `R` pour « Rétablir » (`_PCButton_R`),
    /// `A` pour « OK » (`_PCButton_A`). Ce sont des touches physiques : `A` est le Q d'un
    /// clavier AZERTY, et c'est bien « Q) » que le jeu français affiche.
    pub(crate) fn choice_key(&mut self, code: KeyCode) -> bool {
        let Some(choice) = self.choice.as_mut() else { return false };
        match code {
            KeyCode::ArrowUp | KeyCode::KeyW => {
                choice.move_cursor(-1);
                self.audio.play_interface("uimenufocus");
            }
            KeyCode::ArrowDown | KeyCode::KeyS => {
                choice.move_cursor(1);
                self.audio.play_interface("uimenufocus");
            }
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space | KeyCode::KeyE => {
                let cursor = choice.cursor;
                self.choice_press(cursor);
            }
            KeyCode::KeyR => self.choice_press(chargen::RESET),
            KeyCode::KeyA | KeyCode::Tab => self.choice_press(chargen::DONE),
            KeyCode::F2 => self.screenshot(),
            _ => {}
        }
        true
    }

    /// Un geste sur l'écran : une ligne par son rang, ou l'un des deux boutons.
    fn choice_press(&mut self, what: usize) {
        let Some(choice) = self.choice.as_mut() else { return };
        let sound = match what {
            chargen::RESET => {
                choice.reset();
                "uimenuprevnext"
            }
            chargen::DONE if choice.complete() => {
                let Some(choice) = self.choice.take() else { return };
                self.audio.play_interface("uimenuok");
                self.apply_choice(choice);
                self.after_talk(true);
                return;
            }
            chargen::DONE => "uimenucancel",
            row => match choice.toggle(row) {
                true => "uimenuprevnext",
                false => "uimenucancel",
            },
        };
        self.audio.play_interface(sound);
    }

    /// Recopie la fiche du joueur dans la machine : `VCG01` lit ses S.P.E.C.I.A.L. pour choisir
    /// ce que Doc dira du testeur de VIGUEUR, le test psychologique pour pondérer les
    /// compétences, et les dialogues testent les traits par `HasPerk`.
    pub(crate) fn sync_player_values(&mut self) {
        let codes: Vec<(u32, usize, bool)> = SPECIAL
            .iter()
            .enumerate()
            .map(|(index, special)| (special.editor_id(), index, true))
            .chain(SKILLS.iter().enumerate().map(|(index, skill)| (skill.editor_id, index, false)))
            .filter_map(|(name, index, special)| Some((actor_value_code(name)?, index, special)))
            .collect();
        let machine = &mut self.scene.machine;
        for &(code, index, special) in &codes {
            let value = if special { self.character.special[index] } else { self.character.skills[index] };
            machine.set_permanent(code, f32::from(value));
        }
        machine.set_traits(self.character.traits.clone());
        // Puis ce que les effets en cours en font : c'est cela que `GetActorValue` rend.
        self.applied = machine.modifiers().clone();
        self.current = self.character.under(&self.game_data, &self.applied);
        for &(code, index, special) in &codes {
            let value = if special { self.current.special[index] } else { self.current.skills[index] };
            machine.set_actor_value(code, f32::from(value));
        }
        machine.sync_health(self.character.level, self.character.health, self.character.max_health);
    }

    fn converse(&mut self, speaker: u32, target: u32, topic: u32) -> bool {
        let Some(vfs) = self.vfs.clone() else { return false };
        let Some(dialogue) = self.dialogue.as_mut() else { return false };
        let contents = self.scene.contents.clone();
        if !dialogue.converse(speaker, target, topic, &contents, &mut self.scene.machine, &vfs) {
            return false;
        }
        self.set_mouse_capture(false);
        true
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
            self.voice = self.audio.play_clip(clip, crate::audio::mixer::Bus::Speech);
        }
    }

    /// Après un geste dans la parole : ce que les scripts des répliques ont demandé, et la
    /// souris rendue au regard si le dernier menu s'est refermé.
    pub(crate) fn after_talk(&mut self, was_open: bool) {
        self.play_cue();
        self.apply_script_effects();
        if was_open && !self.talk_menu_open() && self.wake.is_none() {
            self.set_mouse_capture(true);
        }
    }

    /// Une touche, tant que la parole tient le jeu. Rend `true` si elle a servi.
    pub(crate) fn talk_key(&mut self, code: KeyCode) -> bool {
        if self.exchange_key(code) || self.picking_key(code) || self.hacking_key(code) {
            return true;
        }
        if let Some(reader) = &mut self.menu.terminal {
            let stay = match code {
                KeyCode::ArrowUp | KeyCode::ArrowLeft | KeyCode::PageUp | KeyCode::KeyW => {
                    reader.step(-1);
                    true
                }
                KeyCode::ArrowDown | KeyCode::ArrowRight | KeyCode::PageDown | KeyCode::KeyS => {
                    reader.step(1);
                    true
                }
                KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space | KeyCode::KeyE => {
                    reader.confirm(&self.scene.contents, &mut self.scene.machine)
                }
                KeyCode::Tab | KeyCode::Escape | KeyCode::Backspace => {
                    reader.back(&self.scene.contents, &mut self.scene.machine)
                }
                KeyCode::F2 => { self.screenshot(); true }
                _ => true,
            };
            self.menu.clear_talk_hits();
            if !stay {
                self.menu.terminal = None;
                self.pressed.clear();
                self.set_mouse_capture(true);
            }
            // Une entrée a pu ouvrir une porte ou faire sonner une alarme.
            self.apply_script_effects();
            return true;
        }
        let was_open = self.talk_menu_open();
        if let Some((owner, view)) = self.message_box.as_mut() {
            match code {
                KeyCode::PageUp | KeyCode::ArrowLeft => view.page = view.page.saturating_sub(1),
                KeyCode::PageDown | KeyCode::ArrowRight => {
                    view.page = (view.page + 1).min(self.menu.message_pages() - 1);
                }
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
        // Les annonces du moteur n'ont pas de script qui attende une réponse.
        if owner != 0 {
            self.scene.machine.answer(owner, index);
        }
        self.after_talk(true);
    }

    /// Un clic sur un menu de la parole ou pour passer une phrase au réveil.
    pub(crate) fn talk_click(&mut self) -> bool {
        if self.level_click() || self.exchange_click() || self.picking_click() || self.hacking_click() {
            return true;
        }
        if self.menu.terminal.is_some() {
            if let Some(i) = self.menu.talk_at(self.cursor)
                && let Some(reader) = &mut self.menu.terminal
            {
                reader.hover(i);
                self.talk_key(KeyCode::Enter);
            }
            return true;
        }
        if self.mirror.is_some() {
            if let Some(hit) = self.menu.talk_at(self.cursor) {
                self.reflectron_press(hit);
            }
            return true;
        }
        if self.vigor.is_some() {
            self.vigor_click();
            return true;
        }
        if self.choice.is_some() {
            if let Some(hit) = self.menu.talk_at(self.cursor) {
                self.choice_press(hit);
            }
            return true;
        }
        if self.name_entry.is_some() {
            if self.menu.name_ok_at(self.cursor) {
                self.name_key(KeyCode::Enter, None, false);
            }
            return true;
        }
        if !self.talk_menu_open() {
            // Au lit, les SayTo se disent en sous-titre, sans ouvrir de menu.
            // Debout, le clic reste à l'arme, même si quelqu'un parle.
            return self.wake.is_some() && self.talk_key(KeyCode::Space);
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
        if self.vigor.is_some() || self.level_hover() || self.picking_hover() || self.hacking_hover() {
            return;
        }
        let Some(index) = self.menu.talk_at(self.cursor) else { return };
        if let Some(exchange) = &mut self.menu.exchange {
            exchange.hover(index);
            return;
        }
        if let Some(reader) = &mut self.menu.terminal {
            reader.hover(index);
            return;
        }
        if let Some(mirror) = self.mirror.as_mut() {
            if index < reflectron::BACK {
                mirror.state.cursor = index;
            }
            return;
        }
        if let Some(choice) = self.choice.as_mut() {
            if index < choice.options.len() {
                choice.cursor = index;
            }
            return;
        }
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
            KeyCode::F5 if !repeat => self.quick_save(),
            KeyCode::F9 if !repeat => self.quick_load(),
            _ => name.extend(name_chars(text.unwrap_or(""), name.chars().count())),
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
        if self.residents().iter().any(|&(r, _)| r == actor) {
            self.reconsider_resident(actor);
        }
    }

    /// Le parcours collectif connaît déjà les présents. Refaire cette liste pour
    /// chacun d'eux rendrait chaque changement d'étape quadratique.
    fn reconsider_resident(&mut self, actor: u32) {
        let contents = self.scene.contents.clone();
        let base = self.scene.machine.base_of(actor);
        // Sans modèle, ses paquets sont déjà complets. Inutile de copier le visage
        // et l'inventaire de chaque habitant pour décider où il va.
        let Some(actor_data) = contents.actors.get(&base) else { return };
        let inherited = if actor_data.template == 0 { None } else { contents.resolved_actor(base) };
        let npc = inherited.as_ref().unwrap_or(actor_data);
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

        // À la reprise, la consigne peut encore viser le siège qu'il occupe.
        let seat = self.scene.machine.furniture_of(actor);
        let seated = seat != 0 && furniture && target == seat;
        if seat != 0 && !seated {
            self.scene.machine.sit(actor, 0);
        }
        self.scene.machine.set_package(actor, chosen);
        if let Some(cast) = self.scene.cast_here() {
            cast.direct(actor, goal);
        }
        let talk = self.should_greet(actor, chosen, pack.kind);
        self.directed.insert(actor, Directed {
            package: chosen,
            goal: goal.unwrap_or([f32::NAN; 3]),
            target,
            furniture,
            talk,
            arrived: seated || goal.is_none(),
        });
    }

    /// Reconstituer la même consigne ne doit pas rouvrir le dialogue en
    /// sortant du menu. Une autre consigne met fin à cette salutation.
    fn should_greet(&mut self, actor: u32, chosen: u32, kind: u8) -> bool {
        if self.greeted.get(&actor) == Some(&chosen) {
            return false;
        }
        self.greeted.remove(&actor);
        kind == package::DIALOGUE
    }

    /// Tous les habitants de la pièce réévaluent leurs paquets : une étape de quête vient de
    /// changer ce que leurs conditions lisent.
    pub(crate) fn reconsider_all(&mut self) {
        self.scene.refresh_packages = false;
        for (actor, _) in self.residents() {
            self.reconsider_resident(actor);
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
                    talk.push((actor, directed.package));
                }
            }
        }
        for (actor, package) in talk {
            let player = self.scene.machine.player_form();
            if self.converse(actor, player, 0) {
                self.greeted.insert(actor, package);
            }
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
        // Debout contre un tabouret, on est dans sa sphère : il est « touché » à distance nulle dans
        // toutes les directions. Il ne l'emporte alors sur quelqu'un que s'il est mieux visé.
        let around = self.aimed.as_ref().filter(|t| t.distance <= 0.0).map(|t| {
            let at = self.scene.reachables().get(t.form).map_or(eye, |item| item.position);
            let to: [f32; 3] = std::array::from_fn(|a| at[a] + if a == 2 { 16.0 } else { 0.0 } - eye[a]);
            let along = (0..3).map(|a| to[a] * forward[a]).sum::<f32>().max(0.0);
            (0..3).map(|a| (to[a] - forward[a] * along).powi(2)).sum::<f32>().sqrt()
        });
        let limit = match (&self.aimed, around) {
            (Some(t), None) => t.distance.min(TALK_REACH),
            _ => TALK_REACH,
        };
        let mut best: Option<(f32, u32, ResidentAction)> = None;
        let residents = self.residents();
        self.aim_hostile(eye, forward, &residents);
        for (reference, position) in residents {
            if self.hidden.contains(&reference) || !self.scene.machine.is_present(reference) {
                continue;
            }
            // Un corps est à terre, et se fouille.
            let dead = self.scene.machine.is_dead(reference);
            let center = [position[0], position[1], position[2] + if dead { 12.0 } else { HEAD * 0.7 }];
            let to: [f32; 3] = std::array::from_fn(|a| center[a] - eye[a]);
            let along: f32 = (0..3).map(|a| to[a] * forward[a]).sum();
            if along <= 0.0 || along > limit {
                continue;
            }
            let off: f32 = (0..3).map(|a| (to[a] - forward[a] * along).powi(2)).sum::<f32>().sqrt();
            if off < around.unwrap_or(45.0).min(45.0) && best.is_none_or(|(d, ..)| along < d)
                && let Some(action) = match dead {
                    true => Some(ResidentAction::Search),
                    false => resident_action(&self.scene.machine, reference),
                }
            {
                best = Some((along, reference, action));
            }
        }
        let Some((distance, reference, action)) = best else { return };
        let contents = &self.scene.contents;
        let base = self.scene.machine.base_of(reference);
        let name = contents.names.get(&base).cloned().unwrap_or_default();
        let verb = match action {
            ResidentAction::Talk => contents.text("sTalk", "Parler"),
            ResidentAction::Activate => contents.text("sActivate", "Activer"),
            ResidentAction::Search => contents.text("sSearch", "Fouiller"),
        }.to_string();
        self.aimed = Some(crate::Target {
            form: reference,
            prompt: format!("{verb} {name}"),
            verb,
            name,
            count: 1,
            item: 0,
            distance,
            crime: false,
        });
    }

    /// E sur quelqu'un : il salue.
    pub(crate) fn talk_to(&mut self, reference: u32) -> bool {
        if !self.scene.machine.can_target(reference)
            || !self.residents().iter().any(|&(r, _)| r == reference)
            || resident_action(&self.scene.machine, reference) != Some(ResidentAction::Talk)
        {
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
        self.player.vertical_speed = 0.0;
        self.last_feet = position;
        if self.player.mode == crate::Mode::FirstPerson && let Some(r) = &mut self.renderer {
            r.set_camera_position(self.player.seated_eye(&self.scene.movement));
        }
    }

    pub(crate) fn stand_up(&mut self) {
        if self.seated.take().is_some() {
            let player = self.scene.machine.player_form();
            self.scene.machine.sit(player, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_greeting_belongs_to_one_actor_and_one_order() {
        let mut app = App::new(crate::Options::default());
        assert!(app.should_greet(1, 70, package::DIALOGUE));
        // Avoir reçu la consigne ne signifie pas avoir parlé.
        assert!(app.should_greet(1, 70, package::DIALOGUE));
        app.greeted.insert(1, 70);
        assert!(!app.should_greet(1, 70, package::DIALOGUE));
        assert!(app.should_greet(2, 70, package::DIALOGUE));
        assert!(!app.should_greet(1, 80, package::TRAVEL));
        assert!(app.should_greet(1, 70, package::DIALOGUE));
        app.greeted.insert(1, 70);
        assert!(app.should_greet(1, 71, package::DIALOGUE));
    }
}
