//! Les deux écrans qui forcent un passage : l'épingle dans la serrure, et le mot de passe d'un
//! terminal. Leurs règles sont dans [`crate::game::lockpick`] et [`crate::game::hacking`] ; ce
//! module les ouvre, leur passe les touches et la souris, et applique ce qui en sort.
//!
//! La serrure et l'épingle sont les modèles du jeu, posés devant l'œil dans la scène elle-même : on
//! voit la porte derrière, comme dans l'original. La focale se resserre le temps de l'opération.

use winit::keyboard::KeyCode;

use crate::App;
use crate::formats::esm::Lock;
use crate::formats::nif::NifTransform;
use crate::game::hacking::{DICTIONARY, Hack, Outcome};
use crate::game::lockpick::{self, Event, Lockpick, Phase};
use crate::interact::level_name;
use crate::render::machine::Machine;

const LOCK_MODEL: &str = r"meshes\terminals\lockinterface01.nif";
const PIN_MODEL: &str = r"meshes\terminals\bobbypin01.nif";
/// Champ de vision pendant l'opération, en degrés.
const FIELD: f32 = 34.0;
/// Échelle des modèles et point d'où on les regarde, dans leur repère. À la moitié de sa taille la
/// serrure est à trente unités de l'œil : en deçà du battant qu'on crochète, au-delà du plan proche.
const SCALE: f32 = 0.5;
const VIEWPOINT: [f32; 3] = [0.0, -62.0, 0.0];

/// Les deux modèles, gardés d'une serrure à l'autre.
pub(crate) struct LockModels {
    lock: Machine,
    pin: Machine,
}

pub(crate) struct Picking {
    pub(crate) state: Lockpick,
    models: Option<LockModels>,
    /// Le champ de vision à rendre en refermant.
    field: f32,
    status: Option<String>,
}

/// Un nombre qui change à chaque appel : les serrures n'ont pas à être rejouables.
fn seed() -> u32 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(1, |d| d.subsec_nanos() ^ d.as_secs() as u32)
}

impl App {
    // --- Crochetage ----------------------------------------------------------------------------

    pub(crate) fn start_picking(&mut self, form: u32, lock: Lock, skill: u8) {
        if self.talk_menu_open() {
            return;
        }
        let chance = (seed() / 7 % 1000) as f32 / 999.0;
        let mut models = self.lock_models.take();
        let mut field = 0.0;
        if let (Some(renderer), Some(vfs)) = (self.renderer.as_mut(), self.vfs.as_ref()) {
            if models.is_none() {
                let load = |path| Machine::load(vfs, path, None).map(Machine::textured_only);
                match (load(LOCK_MODEL), load(PIN_MODEL)) {
                    (Ok(lock), Ok(pin)) => models = Some(LockModels { lock, pin }),
                    (lock, pin) => {
                        for error in [lock.err(), pin.err()].into_iter().flatten() {
                            eprintln!("[Serrure] {error}");
                        }
                    }
                }
            }
            field = renderer.set_field_of_view(FIELD);
        }
        self.picking = Some(Picking { state: Lockpick::new(form, lock, skill, chance), models, field, status: None });
        self.menu.clear_talk_hits();
        self.pressed.clear();
        self.let_go();
        self.audio.play_interface("UILockpickingEnter");
        self.set_mouse_capture(false);
        self.tick_picking(0.0);
    }

    /// Referme l'écran sans rien décider.
    pub(crate) fn close_picking(&mut self) {
        let Some(mut picking) = self.picking.take() else { return };
        self.suspend_pad();
        self.menu.lockpick = None;
        self.menu.clear_talk_hits();
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_field_of_view(picking.field);
            if let Some(models) = picking.models.as_mut() {
                models.lock.hide(renderer);
                models.pin.hide(renderer);
            }
        }
        self.lock_models = picking.models;
        self.pressed.clear();
        self.set_mouse_capture(true);
    }

    pub(crate) fn tick_picking(&mut self, dt: f32) {
        const PUSH: [KeyCode; 6] = [
            KeyCode::KeyA, KeyCode::KeyD, KeyCode::ArrowLeft, KeyCode::ArrowRight, KeyCode::Space, KeyCode::KeyW,
        ];
        let (pin, turn) = self.pad.lock();
        if let (Some(angle), Some(picking)) = (pin, self.picking.as_mut())
            && let Some(event) = picking.state.lean(angle * lockpick::REACH)
        {
            self.picking_event(event);
        }
        let forcing = turn || PUSH.iter().any(|key| self.pressed.contains(key));
        let Some(picking) = self.picking.as_mut() else { return };
        if let Some(event) = picking.state.advance(dt, forcing) {
            self.picking_event(event);
        }
        self.show_lock();
    }

    fn picking_event(&mut self, event: Event) {
        let sound = match event {
            Event::PinMoved => "UILockpickingPickMovement",
            Event::Turning => "UILockpickingCylinderTurn",
            Event::Stopped => "UILockpickingCylinderStop",
            Event::PinBroke => "UILockpickingPickBreak",
            Event::Unlocked => "UILockpickingUnlock",
            Event::Finished => "",
        };
        self.audio.play_interface(sound);
        self.pad.pick_event(event, self.menu.options.controls.current.pad.rumble);
        match event {
            Event::PinBroke => {
                let pin = self.pin_form();
                self.scene.machine.give(pin, -1);
                if self.pins() == 0 {
                    self.close_picking();
                    self.tell(self.text("sOutOfLockpicks", "Vous êtes à court de crochets."));
                }
            }
            Event::Finished => {
                let Some((form, lock)) = self.picking.as_ref().map(|p| (p.state.form, p.state.lock)) else { return };
                self.close_picking();
                self.lock_defeated(form, lock);
            }
            _ => {}
        }
    }

    /// Pose la serrure et l'épingle devant l'œil, et remplit l'encart.
    fn show_lock(&mut self) {
        let pins = self.pins();
        let Some(picking) = self.picking.as_mut() else { return };
        let state = &picking.state;
        self.menu.lockpick = Some(lockpick::View {
            skill: state.skill,
            pins,
            level: level_name(&self.scene.contents, state.lock),
            chance: state.force_chance(),
            status: picking.status.clone(),
        });
        let (Some(models), Some(renderer), Some(vfs)) =
            (picking.models.as_mut(), self.renderer.as_mut(), self.vfs.as_ref())
        else {
            return;
        };
        let camera = renderer.camera();
        let (eye, forward) = (camera.position, camera.forward());
        let (right, up) = camera.screen_axes();
        let rotation: [[f32; 3]; 3] = std::array::from_fn(|i| [right[i], forward[i], up[i]]);
        let turned = |p: [f32; 3]| -> [f32; 3] {
            std::array::from_fn(|i| (0..3).map(|k| rotation[i][k] * p[k]).sum::<f32>() * SCALE)
        };
        let root = NifTransform { rotation, translation: turned(VIEWPOINT).map(|v| -v), scale: SCALE };

        let play = |machine: &Machine, pose: &mut [NifTransform], name: &str, time: f32| {
            if let Some(sequence) = machine.sequence(name) {
                machine.play(pose, sequence, time.min(machine.sequences[sequence].stop));
            }
        };
        let length = |machine: &Machine, name: &str| {
            machine.sequence(name).map_or(0.0, |s| machine.sequences[s].stop)
        };

        let lock = &mut models.lock;
        let mut pose = lock.rest();
        let entered = if let Phase::Entering(t) = state.phase { t } else { f32::INFINITY };
        play(lock, &mut pose, "Forward", entered);
        if state.turn > 0.0 {
            play(lock, &mut pose, "Backward", state.turn * length(lock, "Backward"));
        }
        pose[0] = root;
        let shown = lock.shown(&|_| false);
        lock.show(renderer, vfs, &pose, &shown, eye, 0.0);

        let pin = &mut models.pin;
        let mut pose = pin.rest();
        // L'épingle arrive en dernier, serrure en place ; une neuve attend que l'ancienne tombe.
        let coming = match state.phase {
            Phase::Entering(t) => t - (lockpick::ENTER - lockpick::PIN_ENTER),
            Phase::Broken(t) if t >= lockpick::SNAP => t - lockpick::SNAP,
            _ => f32::INFINITY,
        };
        play(pin, &mut pose, "Forward", coming.max(0.0));
        if state.turn > 0.0 && coming.is_infinite() {
            play(pin, &mut pose, "Backward", state.turn * length(pin, "Backward"));
        }
        if let Phase::Broken(t) = state.phase
            && t < lockpick::SNAP
        {
            play(pin, &mut pose, "Left", t);
        }
        if let Some(bone) = pin.skeleton.find("bobbypin")
            && !matches!(state.phase, Phase::Entering(_))
        {
            let shiver = state.strain() * 3.0 * if (state.strain() * 90.0) as i32 % 2 == 0 { 1.0 } else { -1.0 };
            let (s, c) = (state.pin + shiver).to_radians().sin_cos();
            let lean = [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]];
            let old = pose[bone].rotation;
            pose[bone].rotation =
                std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| lean[i][k] * old[k][j]).sum()));
        }
        pose[0] = root;
        let shown = pin.shown(&|_| false);
        pin.show(renderer, vfs, &pose, &shown, eye, 0.0);
    }

    /// Une touche pendant le crochetage. Rend `true` s'il est ouvert.
    pub(crate) fn picking_key(&mut self, code: KeyCode) -> bool {
        let Some(picking) = &mut self.picking else { return false };
        match code {
            KeyCode::PageUp | KeyCode::PageDown => {
                let step = if code == KeyCode::PageUp { -3.0 } else { 3.0 };
                if let Some(event) = picking.state.lean(picking.state.pin + step) {
                    self.picking_event(event);
                }
            }
            KeyCode::KeyF => self.force_lock(),
            KeyCode::KeyE | KeyCode::Escape | KeyCode::Tab => {
                self.audio.play_interface("uimenucancel");
                self.close_picking();
            }
            KeyCode::F2 => self.screenshot(),
            _ => {}
        }
        true
    }

    pub(crate) fn picking_click(&mut self) -> bool {
        if self.picking.is_none() {
            return false;
        }
        match self.menu.talk_at(self.cursor) {
            Some(lockpick::FORCE) => self.picking_key(KeyCode::KeyF),
            Some(lockpick::EXIT) => self.picking_key(KeyCode::KeyE),
            _ => true,
        }
    }

    /// La souris incline l'épingle : d'un bord à l'autre de l'écran, toute sa course.
    pub(crate) fn picking_hover(&mut self) -> bool {
        let Some(picking) = self.picking.as_mut() else { return false };
        let Some(renderer) = self.renderer.as_ref() else { return true };
        let width = crate::render::ui::canvas_size(renderer.size.width, renderer.size.height)[0];
        let angle = (self.cursor[0] / width * 2.0 - 1.0) * lockpick::REACH * 1.15;
        if let Some(event) = picking.state.lean(angle) {
            self.picking_event(event);
        }
        true
    }

    /// Le tout pour le tout : la serrure cède, ou reste coincée.
    fn force_lock(&mut self) {
        let roll = (seed() / 11 % 1000) as f32 / 10.0;
        let Some(picking) = self.picking.as_mut() else { return };
        if picking.state.phase != Phase::Working {
            return;
        }
        if picking.state.force(roll) {
            self.audio.play_interface("UILockpickingUnlock");
            return;
        }
        let form = picking.state.form;
        self.scene.machine.break_lock(form);
        self.audio.play_interface("UILockpickingForceFail");
        self.close_picking();
        self.tell(self.text("sLockBroken", "La serrure a été cassée."));
    }

    // --- Piratage ------------------------------------------------------------------------------

    pub(crate) fn start_hacking(&mut self, form: u32, lock: Lock, skill: u8) {
        if self.talk_menu_open() {
            return;
        }
        let words = self.vfs.as_ref().and_then(|vfs| vfs.read(DICTIONARY).ok()).unwrap_or_default();
        let hack = Hack::new(form, lock, skill, &String::from_utf8_lossy(&words), seed());
        let Some(hack) = hack.filter(|_| self.menu.has_hacking()) else {
            self.tell(self.text("sTerminalLocked", "Impossible de pirater cet ordinateur."));
            return;
        };
        self.menu.hack = Some(hack);
        self.menu.clear_talk_hits();
        self.pressed.clear();
        self.let_go();
        self.audio.play_interface("UIHackingCharScroll");
        self.set_mouse_capture(false);
    }

    fn close_hacking(&mut self) {
        self.menu.hack = None;
        self.menu.clear_talk_hits();
        self.pressed.clear();
        self.set_mouse_capture(true);
    }

    pub(crate) fn hacking_key(&mut self, code: KeyCode) -> bool {
        let Some(hack) = self.menu.hack.as_mut() else { return false };
        // Bloqué, l'écran n'a plus qu'un message à montrer.
        if hack.locked_out && code != KeyCode::F2 {
            self.close_hacking();
            return true;
        }
        let step = match code {
            KeyCode::ArrowUp | KeyCode::KeyW => (0, -1),
            KeyCode::ArrowDown | KeyCode::KeyS => (0, 1),
            KeyCode::ArrowLeft | KeyCode::KeyA => (-1, 0),
            KeyCode::ArrowRight | KeyCode::KeyD => (1, 0),
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space | KeyCode::KeyE => {
                self.hacking_confirm();
                return true;
            }
            KeyCode::Escape | KeyCode::Tab => {
                self.close_hacking();
                return true;
            }
            KeyCode::F2 => {
                self.screenshot();
                return true;
            }
            _ => return true,
        };
        hack.steer(step.0, step.1);
        self.audio.play_interface("UIHackingCharSingle");
        true
    }

    fn hacking_confirm(&mut self) {
        let Some(hack) = self.menu.hack.as_mut() else { return };
        let outcome = hack.confirm(&self.scene.contents);
        let (form, lock) = (hack.form, hack.lock);
        self.audio.play_interface(match outcome {
            Outcome::Nothing => return,
            Outcome::Granted => "UIHackingPassGood",
            Outcome::Refused | Outcome::LockedOut => "UIHackingPassBad",
            Outcome::Noise | Outcome::Gift => "UIHackingCharEnter",
        });
        match outcome {
            Outcome::Granted => {
                self.close_hacking();
                self.lock_defeated(form, lock);
            }
            Outcome::LockedOut => self.scene.machine.break_lock(form),
            _ => {}
        }
    }

    pub(crate) fn hacking_click(&mut self) -> bool {
        let hit = self.menu.talk_at(self.cursor);
        let Some(hack) = self.menu.hack.as_mut() else { return false };
        if hack.locked_out {
            self.close_hacking();
        } else if let Some(cell) = hit {
            hack.point(cell);
            self.hacking_confirm();
        }
        true
    }

    pub(crate) fn hacking_hover(&mut self) -> bool {
        let hit = self.menu.talk_at(self.cursor);
        let Some(hack) = self.menu.hack.as_mut() else { return false };
        if let Some(cell) = hit {
            let before = hack.selection();
            hack.point(cell);
            if hack.selection() != before {
                self.audio.play_interface("UIHackingCharSingle");
            }
        }
        true
    }
}
